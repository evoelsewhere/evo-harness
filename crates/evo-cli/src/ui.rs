//! The look of `evo` in a terminal (FR-23). Anywhere else (a pipe, a file,
//! `NO_COLOR`, `TERM=dumb`) the same words are printed plainly.

use std::io::IsTerminal;
use std::sync::OnceLock;

use unicode_width::UnicodeWidthStr;

use crate::{pane, text, theme};

#[derive(Clone, Copy, PartialEq)]
pub enum Style {
    Plain,
    Border,
    /// What the person wrote.
    Mine,
    Accent,
    Bold,
    Dim,
    Good,
    Warn,
    Bad,
}

/// Whether standard error, where the chat and the progress are, takes styles.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| styled(std::io::stderr().is_terminal()))
}

/// The same for standard output, where replies and lists are.
pub fn on_output() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| styled(std::io::stdout().is_terminal()))
}

fn styled(terminal: bool) -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if set("NO_COLOR") {
        return false;
    }
    // The usual name to ask for styles without a terminal.
    if std::env::var_os("CLICOLOR_FORCE").is_some_and(|value| !value.is_empty() && value != "0") {
        return true;
    }
    terminal && std::env::var_os("TERM").is_none_or(|term| term != "dumb") && understands_codes()
}

/// Windows' own console shows the codes as text until it is told.
#[cfg(windows)]
fn understands_codes() -> bool {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };
    [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .all(|stream| {
            let mut mode = 0;
            // SAFETY: the handle is this process's own and `mode` outlives the call.
            unsafe {
                let handle = GetStdHandle(stream);
                // A stream that is no console needs nothing.
                GetConsoleMode(handle, &mut mode) == 0
                    || SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
            }
        })
}

#[cfg(not(windows))]
fn understands_codes() -> bool {
    true
}

/// How wide text may be. Long lines are hard to read, so not all of it.
pub fn width() -> usize {
    let size = terminal_size::terminal_size_of(std::io::stderr())
        .or_else(|| terminal_size::terminal_size_of(std::io::stdout()));
    let columns = size.map_or(80, |(width, _)| usize::from(width.0));
    columns.saturating_sub(1).clamp(20, 110)
}

fn code(style: Style) -> String {
    let palette = theme::now();
    match style {
        Style::Plain => String::new(),
        Style::Bold => "1".into(),
        Style::Mine => format!(
            "{};{}",
            theme::text(palette.text),
            theme::behind(palette.surface)
        ),
        Style::Accent => theme::text(palette.accent),
        Style::Dim => theme::text(palette.muted),
        Style::Border => theme::text(palette.border),
        Style::Good => theme::text(palette.good),
        Style::Warn => theme::text(palette.warn),
        Style::Bad => theme::text(palette.bad),
    }
}

/// The person's own message, set apart from what the agent says.
pub fn mine(message: &str) -> String {
    let columns = width();
    let lines = crate::markdown::lines(&text::clean(message), columns.saturating_sub(4));
    let mut shown = String::from("\n");
    for (at, line) in lines.iter().enumerate() {
        let mark = if at == 0 { "›" } else { " " };
        let space = " ".repeat(columns.saturating_sub(line.width() + 3));
        shown.push_str(&paint(Style::Mine, &format!(" {mark} {line}{space}")));
        shown.push('\n');
    }
    shown
}

/// `text`, already clean, in `style` for standard error.
pub fn paint(style: Style, text: &str) -> String {
    paint_if(on(), style, text)
}

pub fn paint_if(on: bool, style: Style, text: &str) -> String {
    if on && !text.is_empty() && style != Style::Plain {
        format!("\u{1b}[{}m{text}\u{1b}[0m", code(style))
    } else {
        text.to_string()
    }
}

/// A word of a list on standard output that says how something is.
pub fn status(word: &str, width: usize) -> String {
    let style = match word {
        "ok" | "connected" | "allow" => Style::Good,
        "warn" | "pending" | "needs-auth" | "ask" => Style::Warn,
        "fail" | "failed" | "error" | "block" => Style::Bad,
        _ => Style::Dim,
    };
    paint_if(on_output(), style, &format!("{word:<width$}"))
}

/// Something the person should know; the task goes on.
pub fn warn(message: &str) {
    say(Style::Warn, "!", message);
}

/// What went wrong.
pub fn error(message: &str) {
    say(Style::Bad, "✗", message);
}

fn say(style: Style, mark: &str, message: &str) {
    let message = text::clean(message);
    if on() {
        pane::write(&format!("{} {message}\n", paint(style, mark)));
    } else {
        pane::write(&format!("evo: {message}\n"));
    }
}

/// A small answer to a chat command.
pub fn done(message: &str) {
    let message = text::clean(message);
    if on() {
        pane::write(&format!("{} {message}\n", paint(Style::Good, "✓")));
    } else {
        pane::write(&format!("{message}\n"));
    }
}

/// The chat's prompt; the input box is one already.
pub fn prompt() {
    if pane::active() {
        return;
    }
    eprint!("\n{} ", paint(Style::Accent, if on() { "›" } else { ">" }));
}

/// `rows` of a name and a value in a box under `title`.
pub fn boxed(title: &str, rows: &[(&str, String)]) -> String {
    let room = width().saturating_sub(4);
    let names = rows.iter().map(|(name, _)| name.width()).max().unwrap_or(0) + 2;
    let rows: Vec<(&str, String)> = rows
        .iter()
        .map(|(name, value)| (*name, fit(value, room.saturating_sub(names))))
        .collect();
    let inner = rows
        .iter()
        .map(|(_, value)| names + value.width())
        .chain([title.width() + 2])
        .max()
        .unwrap_or(0);
    let edge = |text: &str| paint(Style::Border, text);
    let line = "─".repeat(inner + 2);
    let mut shown = format!("{}\n", edge(&format!("╭{line}╮")));
    let mut row = |plain: usize, text: String| {
        let space = " ".repeat(inner - plain);
        shown.push_str(&format!("{} {text}{space} {}\n", edge("│"), edge("│")));
    };
    let head = format!(
        "{} {}",
        paint(Style::Accent, "◆"),
        paint(Style::Bold, title)
    );
    row(title.width() + 2, head);
    for (name, value) in rows {
        let space = " ".repeat(names - name.width());
        let text = format!("{}{space}{value}", paint(Style::Dim, name));
        row(names + value.width(), text);
    }
    shown + &edge(&format!("╰{line}╯")) + "\n"
}

/// `text` on one line of at most `columns` columns.
pub fn fit(text: &str, columns: usize) -> String {
    fit_spaced(&text::short(text, usize::MAX), columns)
}

/// The same for one line whose spaces matter: columns, or code.
pub fn fit_spaced(line: &str, columns: usize) -> String {
    let line = text::clean(line).replace('\t', "    ");
    if line.width() <= columns {
        return line;
    }
    let mut cut = String::new();
    let mut used = 1;
    for c in line.chars() {
        used += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if used > columns {
            break;
        }
        cut.push(c);
    }
    cut.push('…');
    cut
}

/// One line in rows of at most `columns`. A line of a change is never cut: a
/// person agrees to all of it.
pub fn broken(line: &str, columns: usize) -> Vec<String> {
    let mut rows = vec![String::new()];
    let mut used = 0;
    for c in text::clean(line).replace('\t', "    ").chars() {
        let width = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if used + width > columns.max(2) {
            rows.push(String::new());
            used = 0;
        }
        used += width;
        rows.last_mut().expect("there is a row").push(c);
    }
    rows
}

/// Lines of a change: `+` green, `-` red, the others dim.
pub fn diff(lines: &str, indent: &str) -> String {
    let columns = width().saturating_sub(indent.len());
    let mut shown = String::new();
    for line in text::clean(lines).lines() {
        let style = match line.as_bytes().first() {
            Some(b'+') => Style::Good,
            Some(b'-') => Style::Bad,
            _ => Style::Dim,
        };
        if !on() {
            shown.push_str(&format!("{indent}{}\n", line.replace('\t', "    ")));
            continue;
        }
        for row in broken(line, columns) {
            shown.push_str(&format!("{indent}{}\n", paint(style, &row)));
        }
    }
    shown
}

/// `8.9k`, `1.2M`: a count of tokens.
pub fn count(number: f64) -> String {
    match number {
        n if n >= 1e9 => format!("{:.1}B", n / 1e9),
        n if n >= 1e6 => format!("{:.1}M", n / 1e6),
        n if n >= 1e3 => format!("{:.1}k", n / 1e3),
        n => format!("{n:.0}"),
    }
}

pub fn seconds(time: std::time::Duration) -> String {
    match time.as_secs() {
        all @ 60.. => format!("{}m {:02}s", all / 60, all % 60),
        all => format!("{all}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_by_columns_not_characters() {
        assert_eq!(fit("one  two", 20), "one two");
        assert_eq!(fit("日本語日本語", 7), "日本語…");
        assert_eq!(fit("\u{1b}[31mred", 20), "[31mred");
    }

    #[test]
    fn a_box_is_as_wide_on_every_line() {
        let shown = boxed(
            "Evo",
            &[("model", "日本/x".into()), ("folder", "y".repeat(300))],
        );
        let widths: Vec<usize> = shown.lines().map(UnicodeWidthStr::width).collect();
        assert!(widths.iter().all(|w| *w == widths[0]), "{shown}");
        assert!(widths[0] <= width(), "{shown}");
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(
            [count(130.0), count(8911.0), count(2.5e6)],
            ["130", "8.9k", "2.5M"]
        );
        assert_eq!(seconds(std::time::Duration::from_secs(74)), "1m 14s");
    }
}
