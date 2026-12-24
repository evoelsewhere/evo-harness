//! The area at the bottom of the terminal while `evo` works (FR-27): what the
//! agent does, the input box or a question, and a footer.
//!
//! The conversation itself stays in the terminal's own scrollback: finished
//! text is printed above the area ([`above`]) and never drawn again. One
//! thread reads the keys and moves the activity mark; everything that is
//! printed meanwhile must come through here (`say!`, [`crate::text::print`]).

use std::collections::VecDeque;
use std::io::{IsTerminal, Write};
use std::sync::{Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::sync::Notify;
use unicode_width::UnicodeWidthStr;

use crate::editor::Editor;
use crate::markdown::without_codes;
use crate::ui::{self, Style};

static PANE: Mutex<Option<Pane>> = Mutex::new(None);
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
/// A line or an answer is there.
static CHANGED: Notify = Notify::const_new();
static STOP: Notify = Notify::const_new();
/// A message for the turn that runs.
static STEER: Notify = Notify::const_new();

/// Pasted text comes as one piece. On Windows its marks would arrive as keys,
/// the first of them Esc.
const BRACKETED_PASTE: bool = cfg!(unix);

const TICK: Duration = Duration::from_millis(80);
/// Keys that come this soon after a question, or after each other from
/// before it, were meant for something else (NFR-5).
const SETTLE: Duration = Duration::from_millis(400);
/// The same for someone who is in the middle of a message.
const SETTLE_WRITING: Duration = Duration::from_millis(1500);
/// Two keys closer than this were not typed.
const AT_ONCE: Duration = Duration::from_millis(5);
const AGAIN: Duration = Duration::from_secs(2);
const MENU_ROWS: usize = 8;
const INPUT_ROWS: usize = 10;

/// Print a line for the person, above the area when it is there.
#[macro_export]
macro_rules! say {
    () => { $crate::pane::write("\n") };
    ($($part:tt)*) => { $crate::pane::write(&format!("{}\n", format_args!($($part)*))) };
}

/// The same without the end of the line.
#[macro_export]
macro_rules! say_part {
    ($($part:tt)*) => { $crate::pane::write(&format!($($part)*)) };
}

/// Something to choose or to answer.
#[derive(Default)]
pub struct Question {
    pub title: String,
    /// Each with a word about it.
    pub options: Vec<(String, String)>,
    pub several: bool,
    /// The person may write an answer of their own.
    pub free: bool,
    /// Typing narrows the options.
    pub filter: bool,
    /// The option that Esc stands for.
    pub deny: Option<usize>,
    pub selected: usize,
}

#[derive(Debug, PartialEq, Clone)]
pub enum Answer {
    Picks(Vec<usize>),
    Text(String),
    Cancelled,
}

struct Asked {
    question: Question,
    typed: Editor,
    checked: Vec<usize>,
    /// No key before this moment counts; each one puts it off by `settle`.
    from: Instant,
    settle: Duration,
    /// A letter that is no answer: the first of a message, if more follow.
    held: Option<char>,
}

/// What the input box knows about the chat.
#[derive(Default)]
pub struct Chat {
    /// `/name` and what it does.
    pub commands: Vec<(String, String)>,
    pub files: Vec<String>,
}

#[derive(Default)]
struct Pane {
    /// `None`: only the activity and questions, for `evo run`.
    chat: Option<Chat>,
    keyboard: bool,
    /// Something runs: Esc and Ctrl+C stop it.
    busy: bool,
    /// Esc stopped it already. A second one would leave `evo`.
    stopping: bool,
    activity: Option<(String, Instant)>,
    /// The reply's text that is not finished.
    live: Vec<String>,
    footer: String,
    mode: String,

    input: Editor,
    history: Vec<String>,
    /// The place in the history, and what was written before going there.
    recalled: Option<(usize, String)>,
    menu_at: usize,
    menu_closed: bool,
    help: bool,
    hint: Option<(String, Instant)>,
    leaving: Option<Instant>,

    queue: VecDeque<String>,
    /// Messages for the turn that runs.
    steer: VecDeque<String>,
    closed: bool,
    asked: Option<Asked>,
    answer: Option<Answer>,
    /// All of the last tool's output, for Ctrl+O.
    output: Option<(String, String)>,

    frame: usize,
    /// What is on the screen: the rows' widths, and the cursor's row
    /// and column.
    drawn: Vec<usize>,
    cursor: (usize, usize),
    last: String,
}

type View = (Vec<String>, Option<(usize, usize)>);

fn lock() -> MutexGuard<'static, Option<Pane>> {
    PANE.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// Change the area and draw it again; nothing without one.
fn with(change: impl FnOnce(&mut Pane)) {
    if let Some(pane) = lock().as_mut() {
        change(pane);
        pane.draw();
    }
}

// ── for the rest of evo ──────────────────────────────────────────────────────

/// The area is there as long as this is.
#[must_use]
pub struct Open;

impl Drop for Open {
    fn drop(&mut self) {
        close();
    }
}

/// Show the area where the terminal can. `keyboard`: read the keys too,
/// instead of lines.
pub fn open(chat: Option<Chat>, keyboard: bool) -> Option<Open> {
    let terminal = std::io::stderr().is_terminal() && ui::on();
    let keys = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if !terminal || (keyboard && !keys) {
        return None;
    }
    if keyboard {
        crossterm::terminal::enable_raw_mode().ok()?;
        // A panic must not leave the terminal without its line input.
        static HOOK: std::sync::Once = std::sync::Once::new();
        HOOK.call_once(|| {
            let before = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |panic| {
                let _ = crossterm::terminal::disable_raw_mode();
                before(panic);
            }));
        });
    }
    if keyboard && BRACKETED_PASTE {
        eprint!("\u{1b}[?2004h");
    }
    let busy = chat.is_none();
    *lock() = Some(Pane {
        chat,
        keyboard,
        busy,
        ..Pane::default()
    });
    let thread = std::thread::spawn(move || read_keys(keyboard));
    *THREAD.lock().unwrap_or_else(|broken| broken.into_inner()) = Some(thread);
    with(|_| {});
    Some(Open)
}

/// Remove the area and give the terminal back. Safe to call at any time.
pub fn close() {
    let Some(mut pane) = lock().take() else {
        return;
    };
    let mut out = String::new();
    pane.erase(&mut out);
    out.push_str("\u{1b}[?25h");
    if pane.keyboard && BRACKETED_PASTE {
        out.push_str("\u{1b}[?2004l");
    }
    eprint!("{out}");
    if pane.keyboard {
        let _ = crossterm::terminal::disable_raw_mode();
    }
    let thread = THREAD
        .lock()
        .unwrap_or_else(|broken| broken.into_inner())
        .take();
    if let Some(thread) = thread.filter(|t| t.thread().id() != std::thread::current().id()) {
        let _ = thread.join();
    }
}

pub fn active() -> bool {
    lock().is_some()
}

/// Whether the person answers here, with keys.
pub fn has_keyboard() -> bool {
    lock().as_ref().is_some_and(|pane| pane.keyboard)
}

/// Print `text` for the person.
pub fn write(text: &str) {
    if !above(text) {
        eprint!("{text}");
    }
}

/// Print `text` above the area; `false` when there is none.
pub fn above(text: &str) -> bool {
    let mut pane = lock();
    let Some(pane) = pane.as_mut() else {
        return false;
    };
    let mut out = String::from("\u{1b}[?2026h");
    pane.erase(&mut out);
    // Raw mode takes line ends as they are.
    out.push_str(&text.replace('\n', "\r\n"));
    if !text.ends_with('\n') {
        out.push_str("\r\n");
    }
    pane.last.clear();
    pane.paint(out);
    true
}

/// What the agent does now; `None`: nothing.
pub fn activity(what: Option<&str>) {
    with(|pane| {
        pane.activity = what.map(|what| {
            let since = pane
                .activity
                .take()
                .map_or_else(Instant::now, |(_, since)| since);
            (what.to_string(), since)
        });
    });
}

/// The end of the reply that is still being written, already styled.
pub fn live(lines: Vec<String>) {
    with(|pane| pane.live = lines);
}

pub fn footer(text: String, mode: &str) {
    with(|pane| {
        pane.footer = text;
        pane.mode = mode.to_string();
    });
}

/// The files of the folder, for `@`.
pub fn files(files: Vec<String>) {
    with(|pane| {
        if let Some(chat) = &mut pane.chat {
            chat.files = files;
        }
    });
}

/// Keep all of a tool's output for Ctrl+O.
pub fn keep_output(title: String, output: &str) {
    with(|pane| pane.output = Some((title, output.to_string())));
}

/// What the person writes next; `None` to leave. Can be dropped.
pub async fn next_line() -> Option<String> {
    loop {
        {
            let mut pane = lock();
            let pane = pane.as_mut()?;
            if let Some(line) = pane.queue.pop_front() {
                pane.busy = true;
                pane.draw();
                return Some(line);
            }
            if pane.closed {
                return None;
            }
            // Too late for the turn it was meant for: the next one.
            if let Some(line) = pane.steer.pop_front() {
                pane.busy = true;
                pane.draw();
                return Some(line);
            }
            pane.stopping = false;
            if std::mem::take(&mut pane.busy) {
                pane.draw();
            }
        }
        CHANGED.notified().await;
    }
}

/// What the person tells the agent while it works. Can be dropped.
pub async fn steered() -> String {
    loop {
        if let Some(line) = lock().as_mut().and_then(|pane| pane.steer.pop_front()) {
            return line;
        }
        STEER.notified().await;
    }
}

/// Put `text` into the input box; `false` when there is none.
pub fn set_input(text: &str) -> bool {
    let mut there = false;
    with(|pane| {
        if pane.chat.is_some() && pane.input.is_empty() {
            pane.input.insert(text);
            there = true;
        }
    });
    there
}

/// Ask in the place of the input box. Dropped, the question goes away.
pub async fn ask(question: Question) -> Answer {
    struct Gone;
    impl Drop for Gone {
        fn drop(&mut self) {
            with(|pane| pane.asked = None);
        }
    }
    let _gone = Gone;
    with(|pane| {
        let writing = pane.chat.is_some() && !pane.input.is_empty();
        let settle = if writing { SETTLE_WRITING } else { SETTLE };
        pane.answer = None;
        pane.asked = Some(Asked {
            question,
            typed: Editor::default(),
            checked: Vec::new(),
            from: Instant::now() + settle,
            settle,
            held: None,
        });
    });
    loop {
        match lock().as_mut() {
            None => return Answer::Cancelled,
            Some(pane) => {
                if let Some(answer) = pane.answer.take() {
                    return answer;
                }
            }
        }
        CHANGED.notified().await;
    }
}

/// The person wants to stop what runs: Ctrl+C, or Esc in the area. With raw
/// keys the system sends no signal.
pub async fn stopped() {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = STOP.notified() => {}
    }
}

/// Forget a stop that came when nothing ran any more.
pub async fn forget_stop() {
    let _ = tokio::time::timeout(Duration::ZERO, STOP.notified()).await;
}

// ── keys ─────────────────────────────────────────────────────────────────────

fn read_keys(keyboard: bool) {
    let mut waiting: Option<Event> = None;
    // Keys that came one right after the other. Where a paste comes as single
    // keys this tells it from a person, who is not that fast.
    let mut burst = 0;
    loop {
        let at_once = waiting.is_some() || keyboard && event::poll(AT_ONCE).unwrap_or(false);
        let ready = at_once
            || if keyboard {
                event::poll(TICK).unwrap_or(false)
            } else {
                std::thread::sleep(TICK);
                false
            };
        // Not while another part reads the terminal after `close`.
        if !active() {
            return;
        }
        if !ready {
            with(|pane| pane.frame += 1);
            continue;
        }
        let Some(event) = waiting.take().or_else(|| event::read().ok()) else {
            continue;
        };
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                burst = if at_once { burst + 1 } else { 0 };
                // These send or answer: not when they are part of a paste.
                if matches!(key.code, KeyCode::Enter | KeyCode::Char('0'..='9' | ' ')) {
                    waiting = next_press();
                }
                let pasted = waiting.is_some() || burst >= 3;
                with(|pane| pane.key(key, pasted, Instant::now()));
            }
            Event::Paste(text) => with(|pane| pane.paste(&text, Instant::now())),
            Event::Resize(..) => with(|pane| pane.last.clear()),
            _ => {}
        }
    }
}

/// The next key that is pressed already.
fn next_press() -> Option<Event> {
    while event::poll(AT_ONCE).unwrap_or(false) {
        match event::read().ok()? {
            Event::Key(key) if key.kind == KeyEventKind::Release => {}
            event => return Some(event),
        }
    }
    None
}

impl Pane {
    fn key(&mut self, key: KeyEvent, pasted: bool, now: Instant) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && key.code == KeyCode::Char('c') {
            return self.control_c(now);
        }
        if control && key.code == KeyCode::Char('o') {
            return self.show_output();
        }
        if self.asked.is_some() {
            return self.answer_key(key, pasted, now);
        }
        if self.chat.is_some() {
            self.write_key(key, pasted, now);
        } else if key.code == KeyCode::Esc {
            self.stop_once();
        }
    }

    fn stop_once(&mut self) {
        if !std::mem::replace(&mut self.stopping, true) {
            STOP.notify_one();
        }
    }

    fn control_c(&mut self, now: Instant) {
        if self.busy {
            self.stopping = true;
            STOP.notify_one();
        } else if self.asked.take().is_some() {
            self.answer = Some(Answer::Cancelled);
            CHANGED.notify_one();
        } else if !self.input.is_empty() {
            self.input.take();
        } else if self.leaving.is_some_and(|since| now < since + AGAIN) {
            self.leave();
        } else {
            self.leaving = Some(now);
            self.hint = Some(("Ctrl+C again to leave".into(), now + AGAIN));
        }
    }

    fn leave(&mut self) {
        self.closed = true;
        CHANGED.notify_one();
    }

    fn show_output(&mut self) {
        const MOST: usize = 2000;
        let Some((title, output)) = self.output.take() else {
            return;
        };
        let lines: Vec<&str> = output.lines().collect();
        let skipped = lines.len().saturating_sub(MOST);
        let mut out = String::new();
        self.erase(&mut out);
        out.push_str(&format!("\r\n{}\r\n", ui::paint(Style::Bold, &title)));
        if skipped > 0 {
            out.push_str(&format!("  … {skipped} lines before\r\n"));
        }
        for line in &lines[skipped..] {
            out.push_str(&format!("  {line}\r\n"));
        }
        self.last.clear();
        self.paint(out);
    }

    fn paste(&mut self, text: &str, now: Instant) {
        match &mut self.asked {
            Some(asked) if now < asked.from => {
                asked.from = now + asked.settle;
                self.input.insert(text);
            }
            Some(asked) if asked.question.free || asked.question.filter => {
                asked.typed.insert(&text.replace(['\n', '\r'], " "));
            }
            Some(_) => {}
            None => {
                self.input.insert(text);
                self.edited();
            }
        }
    }

    // ── writing ──

    fn write_key(&mut self, key: KeyEvent, pasted: bool, now: Instant) {
        let KeyEvent {
            code, modifiers, ..
        } = key;
        let control = modifiers.contains(KeyModifiers::CONTROL);
        let alt = modifiers.contains(KeyModifiers::ALT);
        // AltGr is both, and writes a character.
        let writes = control == alt;
        let menu = self.menu();
        let width = self.input_width();
        if self.help && code != KeyCode::Char('?') {
            self.help = false;
            if code == KeyCode::Esc {
                return;
            }
        }
        match code {
            KeyCode::Enter if pasted || alt || modifiers.contains(KeyModifiers::SHIFT) => {
                self.input.insert("\n");
                self.edited();
            }
            KeyCode::Char('j') if control => {
                self.input.insert("\n");
                self.edited();
            }
            KeyCode::Enter if !menu.is_empty() => self.take_choice(&menu, true),
            KeyCode::Enter => self.submit(),
            KeyCode::Tab if !menu.is_empty() => self.take_choice(&menu, false),
            KeyCode::Tab if self.busy && !self.input.is_empty() => {
                let line = self.input.take().trim().to_string();
                self.edited();
                if !line.is_empty() {
                    self.history.push(line.clone());
                    self.steer.push_back(line);
                    STEER.notify_one();
                }
            }
            KeyCode::BackTab => self.next_mode(now),
            KeyCode::Up if !menu.is_empty() => {
                self.menu_at = self.menu_at.checked_sub(1).unwrap_or(menu.len() - 1);
            }
            KeyCode::Down if !menu.is_empty() => self.menu_at = (self.menu_at + 1) % menu.len(),
            KeyCode::Esc if !menu.is_empty() => self.menu_closed = true,
            KeyCode::Esc if self.busy => self.stop_once(),
            KeyCode::Up => {
                if !self.input.up_or_down(false, width) {
                    self.recall(false);
                }
            }
            KeyCode::Down => {
                if !self.input.up_or_down(true, width) {
                    self.recall(true);
                }
            }
            KeyCode::Char('d') if control && self.input.is_empty() => {
                if !self.busy {
                    self.leave();
                }
            }
            KeyCode::Char('?') if self.input.is_empty() => self.help = !self.help,
            KeyCode::Char(c) if writes => {
                self.input.insert(c.encode_utf8(&mut [0; 4]));
                self.edited();
            }
            _ => {
                if edit(&mut self.input, key) {
                    self.edited();
                }
            }
        }
    }

    fn edited(&mut self) {
        self.menu_at = 0;
        self.menu_closed = false;
        self.recalled = None;
        self.help = false;
    }

    fn submit(&mut self) {
        // `\` and Enter: a new line in every terminal.
        if self.input.text().ends_with('\\') {
            self.input.backspace();
            self.input.insert("\n");
            return;
        }
        let text = self.input.take();
        self.edited();
        let line = text.trim().to_string();
        if !line.is_empty() && self.history.last() != Some(&line) {
            self.history.push(line.clone());
        }
        // An empty line reads the reports of background agents.
        if !line.is_empty() || !self.busy {
            self.queue.push_back(line);
            CHANGED.notify_one();
        }
    }

    /// Asking and auto-edits in turn. Everything unasked takes `/approval`:
    /// it must not be one slip of a key away.
    fn next_mode(&mut self, now: Instant) {
        if self.busy {
            self.hint = Some(("wait for the end of the turn".into(), now + AGAIN));
            return;
        }
        let next = if self.mode == "ask" {
            "auto-edits"
        } else {
            "ask"
        };
        self.queue.push_back(format!("/approval {next}"));
        CHANGED.notify_one();
    }

    /// Earlier messages. A queued one comes back first.
    fn recall(&mut self, down: bool) {
        if !down && self.input.is_empty() {
            if let Some(line) = self.queue.pop_back() {
                return self.input.set(&line);
            }
        }
        let (at, draft) = match self.recalled.take() {
            Some(place) => place,
            None => (self.history.len(), self.input.text()),
        };
        let next = if down { at + 1 } else { at.saturating_sub(1) };
        if at == self.history.len() && down {
            return;
        }
        match self.history.get(next) {
            Some(line) => {
                self.input.set(line);
                self.recalled = Some((next, draft));
            }
            None => self.input.set(&draft),
        }
        self.menu_closed = true;
    }

    /// What fits the word at the cursor: the text to put there, and a word
    /// about it.
    fn menu(&self) -> Vec<(String, String)> {
        let Some(chat) = self.chat.as_ref().filter(|_| !self.menu_closed) else {
            return Vec::new();
        };
        let text = self.input.text();
        if let Some(part) = text
            .strip_prefix('/')
            .filter(|t| !t.contains(char::is_whitespace))
        {
            let part = part.to_lowercase();
            let fits = |name: &str| name[1..].to_lowercase().starts_with(&part);
            return chat
                .commands
                .iter()
                .filter(|(name, _)| fits(name))
                .cloned()
                .collect();
        }
        let Some(word) = self.input.word('@') else {
            return Vec::new();
        };
        let part = word[1..].to_lowercase();
        let mut files: Vec<(bool, usize, &String)> = chat
            .files
            .iter()
            .filter(|file| file.to_lowercase().contains(&part))
            .map(|file| {
                let name = file.rsplit('/').next().unwrap_or(file).to_lowercase();
                (!name.starts_with(&part), file.len(), file)
            })
            .collect();
        files.sort();
        let files = files.into_iter().take(50);
        files
            .map(|(_, _, file)| (file.clone(), String::new()))
            .collect()
    }

    fn take_choice(&mut self, menu: &[(String, String)], run: bool) {
        let name = menu[self.menu_at.min(menu.len() - 1)].0.clone();
        if !name.starts_with('/') || self.input.word('@').is_some() {
            self.input.replace_word(&format!("{name} "));
            return self.edited();
        }
        self.input.set(&name);
        if run {
            self.submit();
        } else {
            self.input.insert(" ");
            self.edited();
        }
    }

    // ── answering ──

    /// The options that fit what was typed.
    fn shown_options(asked: &Asked) -> Vec<usize> {
        let part = asked.typed.text().to_lowercase();
        let all = 0..asked.question.options.len();
        if !asked.question.filter {
            return all.collect();
        }
        let fits = |at: &usize| {
            let name = asked.question.options[*at].0.to_lowercase();
            part.split_whitespace().all(|word| name.contains(word))
        };
        all.filter(fits).collect()
    }

    fn answer_key(&mut self, key: KeyEvent, pasted: bool, now: Instant) {
        let Some(asked) = &mut self.asked else {
            return;
        };
        // Ctrl+1 or Alt+Enter is for the terminal, not an answer.
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !control && !key.modifiers.contains(KeyModifiers::ALT);
        let letter = match key.code {
            // AltGr is both, and writes a character.
            KeyCode::Char(c) if control == key.modifiers.contains(KeyModifiers::ALT) => Some(c),
            _ => None,
        };
        if now < asked.from {
            asked.from = now + asked.settle;
            // It belongs to the message that was being written.
            if let (Some(c), true) = (letter, self.chat.is_some()) {
                for c in asked.held.take().into_iter().chain([c]) {
                    self.input.insert(c.encode_utf8(&mut [0; 4]));
                }
            }
            return;
        }
        asked.held = None;
        let shown = Self::shown_options(asked);
        let question = &mut asked.question;
        let writes = question.free || question.filter;
        let answer = match key.code {
            KeyCode::Esc => match question.deny {
                Some(deny) => Answer::Picks(vec![deny]),
                None => Answer::Cancelled,
            },
            KeyCode::Up | KeyCode::Down if !shown.is_empty() => {
                let count = shown.len();
                let step = if key.code == KeyCode::Up {
                    count - 1
                } else {
                    1
                };
                question.selected = (question.selected.min(count - 1) + step) % count;
                return;
            }
            KeyCode::Char(' ')
                if question.several && asked.typed.is_empty() && !shown.is_empty() && !pasted =>
            {
                toggle(&mut asked.checked, question.selected);
                return;
            }
            KeyCode::Char(c) if !writes && plain && !pasted && c.is_ascii_digit() => {
                let at = (c as usize - '0' as usize).wrapping_sub(1);
                if at >= question.options.len() {
                    return;
                }
                Answer::Picks(vec![at])
            }
            KeyCode::Enter if !plain || pasted => return,
            KeyCode::Enter => {
                let typed = asked.typed.text().trim().to_string();
                let picked = shown.get(question.selected.min(shown.len().saturating_sub(1)));
                match picked {
                    _ if question.free && !typed.is_empty() => Answer::Text(typed),
                    _ if question.several && !asked.checked.is_empty() => {
                        asked.checked.sort_unstable();
                        Answer::Picks(asked.checked.clone())
                    }
                    Some(at) => Answer::Picks(vec![*at]),
                    None => return,
                }
            }
            KeyCode::Char(c) if writes && letter.is_some() => {
                asked.typed.insert(c.encode_utf8(&mut [0; 4]));
                question.selected = if question.filter {
                    0
                } else {
                    question.selected
                };
                return;
            }
            _ => {
                if writes {
                    edit(&mut asked.typed, key);
                } else if letter.is_some() {
                    // No answer starts so: the person writes something else.
                    asked.held = letter;
                    asked.from = now + SETTLE_WRITING;
                }
                return;
            }
        };
        self.answer = Some(answer);
        self.asked = None;
        CHANGED.notify_one();
    }

    // ── drawing ──

    fn input_width(&self) -> usize {
        ui::width().saturating_sub(6).max(10)
    }

    /// The rows of the area for a terminal of `columns`, and the cursor.
    fn view(&self, columns: usize, now: Instant) -> View {
        let mut rows = self.live.clone();
        // While a question is open the agent waits.
        if let (Some((what, since)), None) = (&self.activity, &self.asked) {
            const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
            let time = ui::seconds(now.saturating_duration_since(*since));
            let keys = if self.keyboard {
                "esc to stop"
            } else {
                "Ctrl+C stops"
            };
            let hint = format!("  {time} · {keys}");
            let room = columns.saturating_sub(hint.width() + 2);
            rows.push(String::new());
            rows.push(format!(
                "{} {}{}",
                ui::paint(Style::Accent, FRAMES[self.frame % FRAMES.len()]),
                ui::fit(what, room),
                ui::paint(Style::Dim, &hint)
            ));
        }
        for line in &self.queue {
            let line = ui::fit(line, columns.saturating_sub(10));
            rows.push(ui::paint(Style::Dim, &format!("  queued  {line}")));
        }
        if let Some(asked) = &self.asked {
            return Self::view_question(asked, rows, columns);
        }
        if self.chat.is_none() {
            return (rows, None);
        }
        rows.push(String::new());
        self.view_input(rows, columns, now)
    }

    fn view_input(&self, mut rows: Vec<String>, columns: usize, now: Instant) -> View {
        let inner = columns.saturating_sub(6).max(10);
        let edge = |text: &str| ui::paint(Style::Border, text);
        let line = "─".repeat(inner + 4);
        rows.push(edge(&format!("╭{line}╮")));
        let (text, (row, column)) = self.input.rows(inner);
        // A long text shows the part with the cursor.
        let first = (row + 1).saturating_sub(INPUT_ROWS);
        let cursor = (rows.len() + row - first, 4 + column);
        for (at, line) in text.iter().enumerate().skip(first).take(INPUT_ROWS) {
            let mark = if at == 0 {
                ui::paint(Style::Accent, "›")
            } else {
                " ".into()
            };
            let shown = if self.input.is_empty() {
                let words = if self.busy {
                    "Write the next message"
                } else {
                    "Ask Evo to do something"
                };
                (ui::paint(Style::Dim, words), words.len())
            } else {
                (line.clone(), line.width())
            };
            let space = " ".repeat(inner.saturating_sub(shown.1) + 1);
            rows.push(format!(
                "{} {mark} {}{space}{}",
                edge("│"),
                shown.0,
                edge("│")
            ));
        }
        rows.push(edge(&format!("╰{line}╯")));

        let menu = self.menu();
        if !menu.is_empty() {
            let at = self.menu_at.min(menu.len() - 1);
            rows.extend(list(&menu, &[], at, false, columns));
        } else if self.help {
            rows.extend(help(columns));
        } else {
            rows.push(self.view_footer(columns, now));
        }
        (rows, Some(cursor))
    }

    fn view_footer(&self, columns: usize, now: Instant) -> String {
        let hint = self.hint.as_ref().filter(|(_, until)| now < *until);
        if let Some((hint, _)) = hint {
            return format!("  {}", ui::paint(Style::Warn, hint));
        }
        let mode = match self.mode.as_str() {
            "auto" => ui::paint(Style::Warn, "auto: asks nothing"),
            "auto-edits" => ui::paint(Style::Accent, "auto-edits"),
            mode => ui::paint(Style::Dim, mode),
        };
        let used = without_codes(&mode).width();
        let help = "? for help";
        let room = columns.saturating_sub(used + help.len() + 8);
        let text = ui::fit(&self.footer, room);
        let space = " ".repeat(room.saturating_sub(text.width()) + 2);
        let rest = ui::paint(Style::Dim, &format!(" · {text}{space}{help}"));
        format!("  {mode}{rest}")
    }

    fn view_question(asked: &Asked, mut rows: Vec<String>, columns: usize) -> View {
        let question = &asked.question;
        rows.push(String::new());
        // The app's focus ring: what waits for the person has the accent.
        rows.push(ui::paint(Style::Accent, &"─".repeat(columns)));
        let title = ui::fit(&question.title, columns.saturating_sub(2));
        rows.push(format!("  {}", ui::paint(Style::Bold, &title)));
        let mut cursor = None;
        if question.free || question.filter {
            let typed = asked.typed.text();
            // The end of a long answer is where the person writes.
            let room = columns.saturating_sub(8);
            let mut start = 0;
            while typed[start..].width() > room {
                start += typed[start..].chars().next().map_or(1, char::len_utf8);
            }
            let shown = &typed[start..];
            cursor = Some((rows.len(), 4 + shown.width()));
            let words = if question.filter {
                "Type to search"
            } else {
                "Your own answer"
            };
            let shown = if typed.is_empty() {
                ui::paint(Style::Dim, words)
            } else {
                shown.into()
            };
            rows.push(format!("  {} {shown}", ui::paint(Style::Accent, "›")));
        }
        let options = Self::shown_options(asked);
        let shown: Vec<(String, String)> = options
            .iter()
            .map(|at| {
                let (name, about) = &question.options[*at];
                let number = if question.filter {
                    String::new()
                } else {
                    format!("{}. ", at + 1)
                };
                (format!("{number}{name}"), about.clone())
            })
            .collect();
        let at = question.selected.min(shown.len().saturating_sub(1));
        rows.extend(list(&shown, &asked.checked, at, question.several, columns));
        let keys = match (question.several, question.filter, question.free) {
            (true, ..) => "space marks · enter sends · esc cancels",
            (_, true, _) => "↑↓ choose · enter uses it · esc keeps what is",
            (_, _, true) => "↑↓ choose or write · enter sends · esc cancels",
            _ if question.deny.is_some() => "↑↓ or a number · enter confirms · esc denies",
            _ => "↑↓ or a number · enter confirms · esc cancels",
        };
        rows.push(ui::paint(
            Style::Dim,
            &format!("  {}", ui::fit(keys, columns.saturating_sub(2))),
        ));
        (rows, cursor)
    }

    /// Go to the first row and clear from there.
    fn erase(&mut self, out: &mut String) {
        if self.drawn.is_empty() {
            return;
        }
        let columns = crossterm::terminal::size().map_or(0, |(columns, _)| usize::from(columns));
        let up = self.rows_above(columns);
        if up > 0 {
            out.push_str(&format!("\u{1b}[{up}A"));
        }
        out.push_str("\r\u{1b}[J");
        self.drawn.clear();
        self.cursor = (0, 0);
    }

    /// The rows between the first and the cursor. A narrower terminal broke
    /// those that no longer fit.
    fn rows_above(&self, columns: usize) -> usize {
        let columns = if columns == 0 { usize::MAX } else { columns };
        let (row, column) = self.cursor;
        let broken = |width: &usize| width.saturating_sub(1) / columns;
        row + self.drawn.iter().take(row).map(broken).sum::<usize>() + column / columns
    }

    fn draw(&mut self) {
        let (view, text) = self.current();
        if text != self.last {
            let mut out = String::from("\u{1b}[?2026h");
            self.erase(&mut out);
            self.put(view, text, out);
        }
    }

    /// Print `out`, then the area under it.
    fn paint(&mut self, out: String) {
        let (view, text) = self.current();
        self.put(view, text, out);
    }

    fn current(&self) -> (View, String) {
        let height = crossterm::terminal::size().map_or(24, |(_, rows)| usize::from(rows).max(4));
        // As wide as the text above, which leaves the last column free.
        let (mut rows, mut cursor) = self.view(ui::width(), Instant::now());
        // What does not fit is cut above, where the live text is.
        let over = rows.len().saturating_sub(height.saturating_sub(1).max(1));
        rows.drain(..over);
        cursor = cursor.and_then(|(row, column)| Some((row.checked_sub(over)?, column)));
        let text = format!("{}{cursor:?}", rows.join("\r\n"));
        ((rows, cursor), text)
    }

    fn put(&mut self, (rows, cursor): View, text: String, mut out: String) {
        out.push_str("\u{1b}[?25l");
        out.push_str(&rows.join("\r\n"));
        self.drawn = rows.iter().map(|row| without_codes(row).width()).collect();
        let last = rows.len().saturating_sub(1);
        let width = self.drawn.last().map_or(0, |width| width.saturating_sub(1));
        self.cursor = (last, width);
        if let Some((row, column)) = cursor {
            let up = last - row;
            if up > 0 {
                out.push_str(&format!("\u{1b}[{up}A"));
            }
            out.push_str(&format!("\r\u{1b}[{column}C\u{1b}[?25h"));
            self.cursor = (row, column);
        }
        self.last = text;
        out.push_str("\u{1b}[?2026l");
        let mut error = std::io::stderr().lock();
        let _ = error.write_all(out.as_bytes());
        let _ = error.flush();
    }
}

fn toggle(checked: &mut Vec<usize>, at: usize) {
    match checked.iter().position(|one| *one == at) {
        Some(place) => {
            checked.remove(place);
        }
        None => checked.push(at),
    }
}

/// The keys that move and delete; whether the text changed.
fn edit(editor: &mut Editor, key: KeyEvent) -> bool {
    let before = editor.text();
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    let word = control || key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Left if word => editor.word_left(),
        KeyCode::Right if word => editor.word_right(),
        KeyCode::Left => editor.left(),
        KeyCode::Right => editor.right(),
        KeyCode::Home => editor.home(),
        KeyCode::End => editor.end(),
        KeyCode::Backspace if word => editor.delete_word(),
        KeyCode::Backspace => editor.backspace(),
        KeyCode::Delete => editor.delete(),
        KeyCode::Char('a') if control => editor.home(),
        KeyCode::Char('e') if control => editor.end(),
        KeyCode::Char('d') if control => editor.delete(),
        KeyCode::Char('w') if control => editor.delete_word(),
        KeyCode::Char('u') if control => editor.delete_to_start(),
        KeyCode::Char('k') if control => editor.delete_to_end(),
        _ => {}
    }
    editor.text() != before
}

/// Rows of names and what they are, the chosen one marked. Long lists show
/// the part around it.
fn list(
    rows: &[(String, String)],
    checked: &[usize],
    at: usize,
    marks: bool,
    columns: usize,
) -> Vec<String> {
    let first = (at + 1).saturating_sub(MENU_ROWS);
    let names = rows.iter().map(|(name, _)| name.width()).max().unwrap_or(0);
    let names = names.min(columns / 2);
    let mut shown: Vec<String> = rows
        .iter()
        .enumerate()
        .skip(first)
        .take(MENU_ROWS)
        .map(|(row, (name, about))| {
            let mark = if row == at {
                ui::paint(Style::Accent, "›")
            } else {
                " ".into()
            };
            let check = match (marks, checked.contains(&row)) {
                (false, _) => "",
                (true, true) => "☑ ",
                (true, false) => "☐ ",
            };
            let room = columns.saturating_sub(6);
            if about.is_empty() {
                let name = ui::fit(name, room);
                let style = if row == at {
                    Style::Accent
                } else {
                    Style::Plain
                };
                return format!("  {mark} {check}{}", ui::paint(style, &name));
            }
            let name = ui::fit(name, names);
            let space = " ".repeat(names.saturating_sub(name.width()) + 2);
            let about = ui::fit(about, room.saturating_sub(names + 2));
            let style = if row == at {
                Style::Accent
            } else {
                Style::Plain
            };
            format!(
                "  {mark} {check}{}{space}{}",
                ui::paint(style, &name),
                ui::paint(Style::Dim, &about)
            )
        })
        .collect();
    if rows.len() > MENU_ROWS {
        let count = format!("    {} of {}", at + 1, rows.len());
        shown.push(ui::paint(Style::Dim, &count));
    }
    shown
}

fn help(columns: usize) -> Vec<String> {
    const KEYS: [(&str, &str); 13] = [
        ("/", "commands and skills"),
        ("@", "name a file"),
        ("enter", "send, or queue while Evo works"),
        ("tab", "while Evo works: tell it now"),
        ("shift+enter, ctrl+j, \\ enter", "new line"),
        ("↑ ↓", "earlier messages"),
        ("esc", "stop the reply"),
        ("shift+tab", "ask or auto-edits"),
        ("ctrl+o", "all output of the last tool"),
        (
            "ctrl+w, ctrl+u, ctrl+k",
            "delete a word, to the start, to the end",
        ),
        ("ctrl+c", "stop, clear the text, or leave"),
        ("ctrl+d", "leave"),
        ("?", "close this"),
    ];
    let widest = KEYS.iter().map(|(key, _)| key.width()).max().unwrap_or(0);
    let row = |(key, does): &(&str, &str)| {
        let space = " ".repeat(widest - key.width() + 2);
        let does = ui::fit(does, columns.saturating_sub(widest + 4));
        format!(
            "  {}{space}{}",
            ui::paint(Style::Accent, key),
            ui::paint(Style::Dim, &does)
        )
    };
    KEYS.iter().map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat() -> Pane {
        let commands = ["/model", "/mcp", "/quit"];
        Pane {
            chat: Some(Chat {
                commands: commands
                    .map(|name| (name.to_string(), "does it".into()))
                    .to_vec(),
                files: ["src/main.rs", "docs/domain.md", "main.py"]
                    .map(String::from)
                    .to_vec(),
            }),
            keyboard: true,
            mode: "ask".into(),
            ..Pane::default()
        }
    }

    fn press(pane: &mut Pane, code: KeyCode, modifiers: KeyModifiers) {
        pane.key(KeyEvent::new(code, modifiers), false, Instant::now());
    }

    fn write(pane: &mut Pane, text: &str) {
        for c in text.chars() {
            let code = if c == '\n' {
                KeyCode::Enter
            } else {
                KeyCode::Char(c)
            };
            press(pane, code, KeyModifiers::NONE);
        }
    }

    fn seen(pane: &Pane) -> String {
        let rows = pane.view(60, Instant::now()).0;
        rows.iter().map(|row| without_codes(row) + "\n").collect()
    }

    #[test]
    fn a_message_is_sent_and_recalled() {
        let mut pane = chat();
        write(&mut pane, "one\ntwo");
        assert_eq!(pane.queue, ["one"]);
        press(&mut pane, KeyCode::Enter, KeyModifiers::SHIFT);
        write(&mut pane, "three\\\nfour\n");
        assert_eq!(pane.queue[1], "two\nthree\nfour");
        pane.queue.clear();
        write(&mut pane, "draft");
        press(&mut pane, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(pane.input.text(), "two\nthree\nfour");
        for _ in 0..3 {
            press(&mut pane, KeyCode::Up, KeyModifiers::NONE);
        }
        assert_eq!(pane.input.text(), "one");
        press(&mut pane, KeyCode::Down, KeyModifiers::NONE);
        press(&mut pane, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(pane.input.text(), "draft");
    }

    #[test]
    fn a_paste_as_keys_is_not_sent_at_its_line_ends() {
        let mut pane = chat();
        pane.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            true,
            Instant::now(),
        );
        assert!(pane.queue.is_empty());
        assert_eq!(pane.input.text(), "\n");
    }

    #[test]
    fn tab_tells_a_working_agent() {
        let mut pane = chat();
        write(&mut pane, "stay");
        press(&mut pane, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(pane.input.text(), "stay", "nobody works");
        pane.busy = true;
        press(&mut pane, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(pane.steer, ["stay"]);
        assert!(pane.queue.is_empty() && pane.input.is_empty());
    }

    #[test]
    fn a_queued_message_comes_back_to_be_changed() {
        let mut pane = chat();
        pane.busy = true;
        write(&mut pane, "later\n");
        assert!(seen(&pane).contains("queued  later"));
        press(&mut pane, KeyCode::Up, KeyModifiers::NONE);
        assert!(pane.queue.is_empty());
        assert_eq!(pane.input.text(), "later");
    }

    #[test]
    fn commands_and_files_are_offered() {
        let mut pane = chat();
        write(&mut pane, "/m");
        assert!(seen(&pane).contains("› /model  does it"), "{}", seen(&pane));
        press(&mut pane, KeyCode::Down, KeyModifiers::NONE);
        press(&mut pane, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(pane.queue, ["/mcp"]);
        write(&mut pane, "/mo");
        press(&mut pane, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(pane.input.text(), "/model ");
        pane.input.take();
        write(&mut pane, "read @main");
        press(&mut pane, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(pane.input.text(), "read main.py ");
        // An unknown one is a message like any other.
        pane.input.take();
        write(&mut pane, "/x y\n");
        assert_eq!(pane.queue[1], "/x y");
    }

    #[test]
    fn a_key_can_never_switch_all_questions_off() {
        let mut pane = chat();
        for mode in ["ask", "auto-edits", "auto"] {
            pane.mode = mode.into();
            press(&mut pane, KeyCode::BackTab, KeyModifiers::SHIFT);
        }
        assert_eq!(
            pane.queue,
            ["/approval auto-edits", "/approval ask", "/approval ask"]
        );
    }

    fn asks(question: Question) -> Pane {
        let mut pane = chat();
        pane.asked = Some(Asked {
            question,
            typed: Editor::default(),
            checked: Vec::new(),
            from: Instant::now().checked_sub(SETTLE).unwrap(),
            settle: SETTLE,
            held: None,
        });
        pane
    }

    fn three() -> Question {
        Question {
            title: "Edit file?".into(),
            options: ["Allow", "Always", "Deny"]
                .map(|name| (name.to_string(), String::new()))
                .to_vec(),
            deny: Some(2),
            ..Question::default()
        }
    }

    #[test]
    fn a_question_is_answered_by_choice_number_or_esc() {
        for (keys, answer) in [
            (vec![KeyCode::Enter], 0),
            (vec![KeyCode::Down, KeyCode::Enter], 1),
            (vec![KeyCode::Up, KeyCode::Enter], 2),
            (
                vec![KeyCode::Char('9'), KeyCode::Char('0'), KeyCode::Char('2')],
                1,
            ),
            (vec![KeyCode::Esc], 2),
        ] {
            let mut pane = asks(three());
            for key in keys {
                press(&mut pane, key, KeyModifiers::NONE);
            }
            assert_eq!(pane.answer, Some(Answer::Picks(vec![answer])));
        }
    }

    #[test]
    fn keys_typed_before_a_question_do_not_answer_it() {
        let mut pane = asks(three());
        let start = Instant::now();
        pane.asked.as_mut().unwrap().from = start + SETTLE;
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        // Someone who types on keeps the question closed to them.
        for tenth in 0..8 {
            pane.key(enter, false, start + Duration::from_millis(tenth * 100));
        }
        assert_eq!(pane.answer, None);
        pane.key(enter, false, start + Duration::from_secs(2));
        assert_eq!(pane.answer, Some(Answer::Picks(vec![0])));
    }

    #[test]
    fn a_message_being_written_does_not_answer() {
        let mut pane = asks(three());
        pane.asked.as_mut().unwrap().from = Instant::now() + SETTLE;
        write(&mut pane, "use 2 ");
        assert_eq!(pane.input.text(), "use 2 ");
        let mut pane = asks(three());
        write(&mut pane, "use 2 spaces\n");
        assert_eq!(pane.answer, None);
        assert!(pane.queue.is_empty());
    }

    #[test]
    fn only_a_plain_key_answers() {
        for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
            let mut pane = asks(three());
            press(&mut pane, KeyCode::Char('1'), modifiers);
            press(&mut pane, KeyCode::Enter, modifiers);
            assert_eq!(pane.answer, None);
        }
        let mut pane = asks(three());
        for code in [KeyCode::Char('1'), KeyCode::Enter] {
            pane.key(
                KeyEvent::new(code, KeyModifiers::NONE),
                true,
                Instant::now(),
            );
        }
        assert_eq!(pane.answer, None, "a paste is no answer");
    }

    #[test]
    fn nothing_to_mark_is_no_answer() {
        let mut pane = asks(Question {
            several: true,
            free: true,
            ..Question::default()
        });
        write(&mut pane, " \n");
        assert_eq!(pane.answer, None);
    }

    #[test]
    fn a_narrower_terminal_breaks_rows_above_the_cursor() {
        let pane = Pane {
            drawn: vec![80, 80, 80],
            cursor: (2, 4),
            ..Pane::default()
        };
        assert_eq!(pane.rows_above(100), 2);
        assert_eq!(pane.rows_above(40), 4);
        let end = Pane {
            cursor: (2, 50),
            ..pane
        };
        assert_eq!(end.rows_above(40), 5);
    }

    #[test]
    fn several_answers_own_words_and_a_search() {
        let mut pane = asks(Question {
            several: true,
            free: true,
            deny: None,
            ..three()
        });
        write(&mut pane, " ");
        press(&mut pane, KeyCode::Up, KeyModifiers::NONE);
        write(&mut pane, " \n");
        assert_eq!(pane.answer, Some(Answer::Picks(vec![0, 2])));

        let mut pane = asks(Question {
            free: true,
            deny: None,
            ..three()
        });
        write(&mut pane, "7 days\n");
        assert_eq!(pane.answer, Some(Answer::Text("7 days".into())));

        let mut pane = asks(Question {
            filter: true,
            deny: None,
            ..three()
        });
        write(&mut pane, "zzz\n");
        assert_eq!(pane.answer, None);
        press(&mut pane, KeyCode::Char('u'), KeyModifiers::CONTROL);
        write(&mut pane, "den\n");
        assert_eq!(pane.answer, Some(Answer::Picks(vec![2])));
    }

    #[test]
    fn no_row_is_wider_than_the_terminal() {
        let mut pane = chat();
        pane.footer = "a very long model name ".repeat(9);
        pane.activity = Some(("Running ".to_string() + &"x".repeat(300), Instant::now()));
        pane.queue.push_back("日本".repeat(80));
        pane.input.set(&"word 日本 ".repeat(60));
        let mut long = three();
        long.title = "t".repeat(200);
        long.options[0].0 = "o".repeat(200);
        long.options[1].1 = "a".repeat(200);
        let mut question = asks(Question { free: true, ..long });
        question.asked.as_mut().unwrap().typed.set(&"日".repeat(90));
        let mut help = chat();
        help.help = true;
        for pane in [&pane, &question, &help] {
            for columns in [19, 40, 79, 200] {
                for row in pane.view(columns, Instant::now()).0 {
                    let width = without_codes(&row).width();
                    // Under 40 only the box keeps its smallest size.
                    assert!(width <= columns.max(40), "{columns} {width} {row}");
                }
            }
        }
    }

    #[test]
    fn ctrl_c_stops_then_clears_then_leaves() {
        let mut pane = chat();
        write(&mut pane, "text");
        for closed in [false, false, true] {
            press(&mut pane, KeyCode::Char('c'), KeyModifiers::CONTROL);
            assert_eq!(pane.closed, closed);
        }
        let mut pane = chat();
        pane.busy = true;
        for _ in 0..3 {
            press(&mut pane, KeyCode::Char('c'), KeyModifiers::CONTROL);
        }
        assert!(!pane.closed);
    }
}
