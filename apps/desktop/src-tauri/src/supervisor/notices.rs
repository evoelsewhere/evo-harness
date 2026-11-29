//! Notices the shell sends about chats no focused window shows
//! (docs/features/shell-hosted-engines/spec.md, FR-9, FR-10; plan 3.5
//! "Open questions", 3.7 "Notification contents").
//!
//! A question that waits for the person and the end of a run (reply ready,
//! run failed, engine stopped, engine could not start or keeps stopping) are
//! announced once, by the shell, whatever number of windows are open
//! (NFR-1), and only when no focused window shows the chat. Each notice is:
//!
//! - a bell entry: `notify://entry` to one window (the main one first), or,
//!   with no window open, kept in the `notifications.inbox` app setting (at
//!   most [`INBOX_MAX`]) until a window takes them (`notifications_take`);
//! - an OS notification when no window is focused, as the person's
//!   notification preferences allow (`notification_prefs`: the kind's
//!   Desktop switch, Do not disturb, quiet hours, muted sources), bundled
//!   with others that come within a minute. Clicking it opens the chat
//!   (`app://open-chat`).
//!
//! Smart notifications (docs/features/notifications/spec.md, FR-16 – FR-22):
//! every notice has a kind; a reply after a short run the person did not
//! leave goes to the bell only; a notice shows the reply's first line or the
//! approval's title after the chat's name, except on the desktop with
//! "Hide content" on; an approval or question still open after the set time
//! is announced once more ("Still waiting"). An incognito chat is "A chat"
//! and shows no content.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use evo_store::logs::NewLog;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::db::Db;
use crate::notification_prefs::{self as prefs, Kind};

/// The app setting that keeps bell entries recorded with no window open.
pub const INBOX_KEY: &str = "notifications.inbox";
/// Bell entries kept in the inbox, at most; the oldest go first.
pub const INBOX_MAX: usize = 100;
/// What an incognito chat is called in a notice.
pub const INCOGNITO_NAME: &str = "A chat";

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    ReplyReady,
    RunFailed,
    /// An approval waits (an engine's or a shell tool's).
    Approval,
    /// The agent's questions (`ask_user`) wait.
    Question,
    /// The engine ended by itself while the chat worked or was shown.
    EngineStopped,
    /// The shell could not start the engine for the chat's mail.
    CouldNotStart,
    /// The engine crashed more than the restart limit allows (FR-4).
    KeepsStopping,
    /// A channel job's retro after a limit, a stop or a failure
    /// (docs/features/learning-layers/spec.md, FR-19).
    Retro,
    /// A mate's channel line mentioned the person (`@you`;
    /// docs/features/evo-mates-messaging/spec.md, FR-18).
    Mention,
    /// An approval or question still waits after the set time (notifications FR-19).
    Reminder,
}

impl Event {
    /// The bell's and the OS notification's title, its level and the source
    /// it is muted by in the bell (`notify.ts`).
    fn text(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Event::ReplyReady => ("Reply ready", "success", "agent"),
            Event::RunFailed => ("A run failed", "error", "agent"),
            Event::Approval => ("Approval needed", "warning", "agent"),
            Event::Question => ("A question for you", "warning", "agent"),
            Event::EngineStopped => ("The engine stopped", "error", "engine"),
            Event::CouldNotStart => ("The engine could not start", "error", "engine"),
            Event::KeepsStopping => ("The engine keeps stopping", "error", "engine"),
            Event::Retro => ("A retro of your channel's job", "warning", "agent"),
            Event::Mention => ("A mate mentioned you", "info", "agent"),
            Event::Reminder => ("Still waiting", "warning", "agent"),
        }
    }

    /// What the notice is about (notifications FR-16).
    pub fn kind(self) -> Kind {
        match self {
            Event::Approval | Event::Question | Event::Reminder => Kind::NeedsYou,
            Event::ReplyReady => Kind::Reply,
            Event::RunFailed | Event::EngineStopped | Event::CouldNotStart | Event::KeepsStopping => Kind::Problem,
            Event::Retro | Event::Mention => Kind::Mates,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Event::ReplyReady => "reply-ready",
            Event::RunFailed => "run-failed",
            Event::Approval => "approval",
            Event::Question => "question",
            Event::EngineStopped => "engine-stopped",
            Event::CouldNotStart => "could-not-start",
            Event::KeepsStopping => "keeps-stopping",
            Event::Retro => "retro",
            Event::Mention => "mention",
            Event::Reminder => "reminder",
        }
    }
}

/// One bell entry, as a window adds it (`notification-store.ts`): clicking
/// it opens `chat`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BellEntry {
    pub id: String,
    pub title: String,
    /// The chat's title, or "A chat" for an incognito one.
    pub body: String,
    pub level: String,
    pub source: String,
    pub chat: String,
    /// Replaces an earlier entry of the same chat and source.
    pub key: String,
    /// ms since the epoch.
    pub at: u64,
    /// What it is about: `needs-you`, `reply`, … (notifications FR-16); an
    /// entry kept by an older version reads as `app`.
    #[serde(default)]
    pub kind: String,
    /// Whether a focused window shows it as a toast (FR-13, FR-17).
    #[serde(default = "shown")]
    pub toast: bool,
    /// Whether the window plays the chime (FR-23).
    #[serde(default)]
    pub sound: bool,
    /// The approval's or question's request, for its buttons (FR-14).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub request_id: String,
}

fn shown() -> bool {
    true
}

/// The kind an entry names; an unknown one is `app`.
pub fn kind_of(name: &str) -> Kind {
    serde_json::from_value(Value::String(name.to_string())).unwrap_or(Kind::App)
}

/// What a notice says after the event: the chat's name (or "A chat"), then
/// the preview unless the chat is incognito or the content is hidden (FR-22).
pub fn body_of(name: Option<&str>, preview: Option<&str>, hide: bool) -> String {
    let name = name.filter(|name| !name.trim().is_empty());
    let shown = name.unwrap_or(INCOGNITO_NAME);
    match preview.filter(|preview| !preview.trim().is_empty()) {
        Some(preview) if name.is_some() && !hide => format!("{shown} — {preview}"),
        _ => shown.to_string(),
    }
}

/// The entry for `event` in `chat`, called `name` (`None`: incognito, or no title).
pub fn entry(event: Event, chat: &str, name: Option<&str>, id: String, at: u64) -> BellEntry {
    let (title, level, source) = event.text();
    BellEntry {
        id,
        title: title.to_string(),
        body: name.filter(|name| !name.trim().is_empty()).unwrap_or(INCOGNITO_NAME).to_string(),
        level: level.to_string(),
        source: source.to_string(),
        chat: chat.to_string(),
        key: format!("{source}:{chat}"),
        at,
        kind: event.kind().as_str().to_string(),
        toast: true,
        sound: false,
        request_id: String::new(),
    }
}

/// Whether the shell announces something in a chat shown by `viewers`
/// (window labels): not when one of them is focused, since the person sees it.
pub fn wanted(viewers: &[String], focused: impl Fn(&str) -> bool) -> bool {
    !viewers.iter().any(|label| focused(label))
}

/// Whether a notice of `event` in a chat of `kind` goes out, for a mate's
/// chat whose **Notifications** switch is `switch` (evo-mates FR-52): none
/// with the switch off; in a seat, a mate's place in a channel, only what
/// needs the person or failed, since a seat's finished work answers the
/// channel (or another mate), not the person. Other chats always.
pub fn mate_wanted(kind: &str, switch: Option<bool>, event: Event) -> bool {
    // What needs the person always notifies, whatever the old switch says
    // (evo-mates-messaging FR-15: only a level of Nothing silences it).
    if matches!(event, Event::Approval | Event::Question) {
        return true;
    }
    if switch == Some(false) {
        return false;
    }
    !(kind == "seat" && event == Event::ReplyReady)
}

/// A failure: it always reaches the bell; muting only spares the OS notification.
pub fn is_failure(event: Event) -> bool {
    matches!(event, Event::RunFailed | Event::EngineStopped | Event::CouldNotStart | Event::KeepsStopping)
}

// ── Runs, previews and bundles (notifications FR-17, FR-18, FR-22) ─────────

/// When each chat's run started, and whether a focused window showed the chat then.
static RUNS: LazyLock<Mutex<HashMap<String, (Instant, bool)>>> = LazyLock::new(Default::default);
/// The first line of each chat's last reply, for its notice.
static PREVIEWS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
/// Desktop notifications held back for the minute's bundle.
static BUNDLER: LazyLock<Mutex<prefs::Bundler>> = LazyLock::new(Default::default);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A run of `chat` started; `watched`: a focused window showed the chat.
pub(crate) fn run_started(chat: &str, watched: bool) {
    lock(&RUNS).insert(chat.to_string(), (Instant::now(), watched));
}

/// The reply a run of `chat` ended with, for its notice's preview.
pub(crate) fn reply_text(chat: &str, text: &str) {
    let preview = prefs::preview(text);
    let mut previews = lock(&PREVIEWS);
    if preview.is_empty() {
        previews.remove(chat);
    } else {
        previews.insert(chat.to_string(), preview);
    }
}

/// Send a desktop notification, or hold it for the minute's bundle (FR-18).
pub(crate) fn desktop(app: &AppHandle, kind: Kind, title: &str, body: &str, chat: Option<&str>, bundle: bool) {
    let held = prefs::Held { kind, title: title.to_string(), body: body.to_string(), chat: chat.map(str::to_string) };
    let offer = lock(&BUNDLER).offer(held, super::now_ms(), bundle);
    match offer {
        prefs::Offer::Send => crate::agent_tools::user::send_os(app, title, Some(body), chat),
        prefs::Offer::Hold { flush_at, first: true } => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(flush_at.saturating_sub(super::now_ms()))).await;
                let bundled = lock(&BUNDLER).flush();
                // Back in the app by now: the bell has them all.
                if let Some(bundled) = bundled.filter(|_| !crate::agent_tools::user::any_window_focused(&app)) {
                    crate::agent_tools::user::send_os(&app, &bundled.title, Some(&bundled.body), bundled.chat.as_deref());
                }
            });
        }
        prefs::Offer::Hold { .. } => {}
    }
}

/// The window that adds the bell entry: the main one, else any but the
/// quick entry box, which has no bell (quick-entry FR-19); `None` with no
/// such window open (the entry goes to the inbox).
pub fn route(windows: &[String]) -> Option<String> {
    let windows: Vec<&String> = windows.iter().filter(|label| label.as_str() != crate::quick_entry::LABEL).collect();
    windows.iter().find(|label| label.as_str() == "main").or_else(|| windows.iter().min()).map(|label| (*label).clone())
}

/// The inbox (`notifications.inbox`) with `entry` added: an older entry with
/// its key goes, and at most [`INBOX_MAX`] stay, the newest last.
pub fn push_inbox(saved: Option<Value>, entry: BellEntry) -> Vec<BellEntry> {
    let mut inbox = read_inbox(saved);
    inbox.retain(|kept| kept.key != entry.key);
    inbox.push(entry);
    let over = inbox.len().saturating_sub(INBOX_MAX);
    inbox.drain(..over);
    inbox
}

/// The saved inbox; anything unreadable is dropped.
pub fn read_inbox(saved: Option<Value>) -> Vec<BellEntry> {
    let Some(Value::Array(items)) = saved else {
        return Vec::new();
    };
    items.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect()
}

// ── The app ─────────────────────────────────────────────────────────────────

/// One writer of the inbox at a time (read, add, write).
static INBOX: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Announce `event` of `chat`, off the caller: nothing when a focused window
/// shows the chat; otherwise a bell entry and, with no window focused, an OS
/// notification (FR-9, FR-10).
pub(crate) fn announce(app: &AppHandle, chat: String, event: Event) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let viewers = app.state::<super::EngineSupervisor>().viewers_of(&chat);
        let focused = |label: &str| {
            app.get_webview_window(label)
                .is_some_and(|window| window.is_visible().unwrap_or(false) && window.is_focused().unwrap_or(false))
        };
        if !wanted(&viewers, focused) {
            return;
        }
        let db = app.state::<Db>();
        let row = db.with(|conn| evo_store::chats::get_chat(conn, &chat)).ok().flatten();
        // Muting spares a failure's OS notification only (evo-mates-messaging FR-15).
        let mut os = true;
        if let Some(row) = row.as_ref().filter(|row| row.mate_id.is_some()) {
            let mate = db.with(|conn| evo_store::mates::mate_of_chat(conn, &chat)).ok().flatten();
            if !mate_wanted(&row.kind, mate.map(|mate| mate.notifications), event) {
                if !is_failure(event) {
                    return;
                }
                os = false;
            }
        }
        // A muted mate or channel, or a channel's level (evo-mates-messaging FR-15):
        // a seat follows its channel.
        if let Some(row) = row.as_ref().filter(|row| matches!(row.kind.as_str(), "mate" | "channel" | "seat")) {
            let place = if row.kind == "seat" {
                db.with(|conn| Ok::<_, evo_store::DbError>(crate::mates::mentions::channel_chat_of_seat(conn, &chat)))
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| chat.clone())
            } else {
                chat.clone()
            };
            let mutes = db.with(|conn| evo_store::settings::get(conn, crate::mates::mentions::MUTE_KEY)).ok().flatten();
            let kind = match event {
                Event::Approval | Event::Question => crate::mates::mentions::NoticeKind::NeedsYou,
                Event::Mention => crate::mates::mentions::NoticeKind::Mention,
                _ => crate::mates::mentions::NoticeKind::Reply,
            };
            if !crate::mates::mentions::mute_wanted(mutes.as_ref(), &place, kind, super::now_ms() as i64) {
                if !is_failure(event) {
                    return;
                }
                os = false;
            }
        }
        db.log(NewLog::new("info", "shell", format!("notice: {}", event.as_str())).chat(Some(&chat)));
        let settings = prefs::current(&app);
        // What it is about: the reply's first line, or the question waiting (FR-22).
        let waiting = matches!(event, Event::Approval | Event::Question | Event::Reminder)
            .then(|| app.state::<super::EngineSupervisor>().questions.of(&chat).pop())
            .flatten();
        let preview = match event {
            Event::ReplyReady | Event::RunFailed => lock(&PREVIEWS).remove(&chat),
            _ => waiting.as_ref().map(|question| question.title.clone()),
        };
        // Only long runs, or runs the person left, ping (FR-17).
        let run = matches!(event, Event::ReplyReady | Event::RunFailed).then(|| lock(&RUNS).remove(&chat)).flatten();
        let interrupt = match (event, run) {
            (Event::ReplyReady, Some((started, watched))) => prefs::long_enough(started.elapsed().as_secs(), watched, false, &settings),
            _ => true,
        };
        // Nothing an incognito chat says is kept, its title included.
        let name = row.filter(|row| !row.incognito).map(|row| row.title);
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let at = super::now_ms();
        let id = format!("shell-{at:x}-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let mut entry = entry(event, &chat, name.as_deref(), id, at);
        entry.body = body_of(name.as_deref(), preview.as_deref(), false);
        entry.request_id = waiting.as_ref().map(|question| question.request_id.clone()).unwrap_or_default();
        let desktop_body = body_of(name.as_deref(), preview.as_deref(), settings.hide_content);
        // Remind once about a question still open later (FR-19).
        if matches!(event, Event::Approval | Event::Question) && settings.remind_minutes > 0 && !entry.request_id.is_empty() {
            remind_later(&app, &chat, &entry.request_id, settings.remind_minutes);
        }
        deliver_with(&app, entry, Some(chat), os && interrupt, Some(desktop_body));
    });
}

/// Announce [`Event::Reminder`] for `request_id` in `chat` if it is still open after `minutes`.
fn remind_later(app: &AppHandle, chat: &str, request_id: &str, minutes: u64) {
    let (app, chat, request_id) = (app.clone(), chat.to_string(), request_id.to_string());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(minutes * 60)).await;
        let open = app.state::<super::EngineSupervisor>().questions.of(&chat).iter().any(|question| question.request_id == request_id);
        if open {
            announce(&app, chat, Event::Reminder);
        }
    });
}

/// Hand `entry` to one window's bell, or keep it in the inbox with no window
/// open; the toast, the chime and an OS notification that opens `chat` as the
/// person's preferences allow for its kind (FR-10; the Scheduler's run notices
/// too, FR-7; notifications FR-13).
pub(crate) fn deliver(app: &AppHandle, entry: BellEntry, chat: Option<String>) {
    deliver_with(app, entry, chat, true, None);
}

/// [`deliver`]; `interrupt: false` for a notice that goes to the bell only
/// (no toast, sound or OS notification), `desktop_body` for what the OS
/// notification says when it differs from the bell (hidden content).
pub(crate) fn deliver_with(app: &AppHandle, mut entry: BellEntry, chat: Option<String>, interrupt: bool, desktop_body: Option<String>) {
    let settings = prefs::current(app);
    let kind = kind_of(&entry.kind);
    let ways = if interrupt {
        prefs::channels(kind, &entry.source, &settings, super::now_ms(), prefs::local_minute(), crate::agent_tools::user::any_window_focused(app))
    } else {
        prefs::Channels::NONE
    };
    entry.toast = ways.toast;
    entry.sound = ways.sound;
    let db = app.state::<Db>();
    let windows: Vec<String> = app.webview_windows().into_keys().collect();
    match route(&windows) {
        Some(window) => {
            let _ = app.emit("notify://entry", json!({ "entry": entry, "window": window }));
        }
        None => {
            let _one = INBOX.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let saved = db.with(|conn| evo_store::settings::get(conn, INBOX_KEY)).ok().flatten();
            let inbox = push_inbox(saved, entry.clone());
            if let Err(error) = db.with(|conn| evo_store::settings::set(conn, INBOX_KEY, &json!(inbox))) {
                db.log(NewLog::new("warn", "shell", format!("notice not kept: {error}")).chat(chat.as_deref()));
            }
        }
    }
    if ways.desktop {
        let body = desktop_body.unwrap_or_else(|| entry.body.clone());
        desktop(app, kind, &entry.title, &body, chat.as_deref(), settings.bundle);
    }
}

/// The bell entries the shell kept while no window was open; they are
/// handed over once (`notifications_take`, FR-10).
#[tauri::command]
pub fn notifications_take(db: State<'_, Db>) -> Vec<BellEntry> {
    let _one = INBOX.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let inbox = read_inbox(db.with(|conn| evo_store::settings::get(conn, INBOX_KEY)).ok().flatten());
    if !inbox.is_empty() {
        let _ = db.with(|conn| evo_store::settings::set(conn, INBOX_KEY, &Value::Null));
    }
    inbox
}

/// Show `chat` to the person: the chat window that shows it, else the main
/// window, which opens it (`app://open-chat`; built again first when it was
/// destroyed, FR-11).
pub(crate) fn open_chat(app: &AppHandle, chat: &str) {
    // A mate's chat opens in Evo Mates (docs/features/evo-mates/spec.md, FR-12).
    let kind = app
        .state::<crate::db::Db>()
        .with(|conn| evo_store::chats::get_chat(conn, chat))
        .ok()
        .flatten()
        .map(|row| row.kind);
    if kind.as_deref().is_some_and(|kind| kind != evo_store::chats::KIND_CHAT) {
        crate::app_identity::open_mates_chat(app, chat);
        return;
    }
    // The quick entry box's own chat: the box decides between itself and
    // the main window (quick-entry FR-19).
    if crate::quick_entry::notice_clicked(app, chat) {
        return;
    }
    let shown = app
        .state::<super::EngineSupervisor>()
        .viewers_of(chat)
        .into_iter()
        .find(|label| label != "main" && label != crate::quick_entry::LABEL);
    if let Some(window) = shown.and_then(|label| app.get_webview_window(&label)) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    crate::system::open_in_main(app, chat);
}

/// A click on one of the shell's OS notifications opens its chat.
pub(crate) fn setup(app: &AppHandle) {
    use tauri_plugin_notification::NotificationExt;
    let handle = app.clone();
    let _ = app.notification().on_action(move |action| {
        if action.action_id() != "tap" {
            return;
        }
        let chat = action.notification().and_then(|notification| notification.extra().get("chat")).and_then(Value::as_str);
        if let Some(chat) = chat {
            open_chat(&handle, chat);
        }
    });
}

// docs/features/shell-hosted-engines/spec.md, FR-9, FR-10 (T14).
#[cfg(test)]
mod tests {
    use super::*;

    // evo-mates FR-52.
    #[test]
    fn mate_notices_follow_the_switch_and_skip_finished_seat_work() {
        let all = [
            Event::ReplyReady,
            Event::RunFailed,
            Event::Approval,
            Event::Question,
            Event::EngineStopped,
            Event::CouldNotStart,
            Event::KeepsStopping,
        ];
        for event in all {
            assert!(
                mate_wanted("chat", None, event),
                "a Harness chat: {event:?}"
            );
            assert!(
                mate_wanted("mate", Some(true), event),
                "a mate, switch on: {event:?}"
            );
            let needs_you = matches!(event, Event::Approval | Event::Question);
            assert_eq!(
                mate_wanted("mate", Some(false), event),
                needs_you,
                "a mate, switch off: only what needs the person ({event:?})"
            );
            assert_eq!(
                mate_wanted("seat", Some(false), event),
                needs_you,
                "a seat, switch off: only what needs the person ({event:?})"
            );
        }
        assert!(!mate_wanted("seat", Some(true), Event::ReplyReady));
        assert!(mate_wanted("seat", Some(true), Event::Approval));
        assert!(mate_wanted("seat", Some(true), Event::RunFailed));
        assert!(is_failure(Event::RunFailed) && is_failure(Event::KeepsStopping));
        assert!(!is_failure(Event::Approval) && !is_failure(Event::ReplyReady));
    }
    use serde_json::json;

    #[test]
    fn a_notice_says_what_happened_and_the_chats_title_only() {
        let reply = entry(Event::ReplyReady, "c", Some("Fix the build"), "n1".into(), 5);
        assert_eq!((reply.title.as_str(), reply.body.as_str(), reply.level.as_str()), ("Reply ready", "Fix the build", "success"));
        assert_eq!((reply.source.as_str(), reply.key.as_str(), reply.chat.as_str()), ("agent", "agent:c", "c"));
        let approval = entry(Event::Approval, "c", Some("Fix the build"), "n2".into(), 6);
        assert_eq!((approval.title.as_str(), approval.level.as_str()), ("Approval needed", "warning"));
        let stopped = entry(Event::EngineStopped, "c", Some("Fix the build"), "n3".into(), 7);
        assert_eq!((stopped.source.as_str(), stopped.key.as_str()), ("engine", "engine:c"));
        for event in [Event::RunFailed, Event::Question, Event::CouldNotStart, Event::KeepsStopping] {
            assert!(!entry(event, "c", Some("t"), "n".into(), 0).title.is_empty());
        }
    }

    #[test]
    fn an_incognito_chat_is_a_chat() {
        assert_eq!(entry(Event::Approval, "c", None, "n".into(), 0).body, "A chat");
        assert_eq!(entry(Event::Approval, "c", Some("  "), "n".into(), 0).body, "A chat");
    }

    #[test]
    fn notices_wait_for_no_focused_window_showing_the_chat() {
        let viewers = vec!["main".to_string(), "chat-c".to_string()];
        assert!(wanted(&[], |_| true), "no window shows it");
        assert!(wanted(&viewers, |_| false), "shown, but nobody looks");
        assert!(!wanted(&viewers, |label| label == "chat-c"), "a focused window shows it");
    }

    // notifications FR-16, FR-22.
    #[test]
    fn a_notice_has_a_kind_and_says_what_happened_unless_hidden() {
        assert_eq!(entry(Event::Approval, "c", Some("t"), "n".into(), 0).kind, "needs-you");
        assert_eq!(entry(Event::Reminder, "c", Some("t"), "n".into(), 0).title, "Still waiting");
        assert_eq!(Event::ReplyReady.kind(), Kind::Reply);
        assert_eq!(Event::KeepsStopping.kind(), Kind::Problem);
        assert_eq!(Event::Mention.kind(), Kind::Mates);
        assert_eq!(kind_of("scheduled"), Kind::Scheduled);
        assert_eq!(kind_of(""), Kind::App);
        assert_eq!(body_of(Some("Fix the build"), Some("All 5 tests pass"), false), "Fix the build — All 5 tests pass");
        assert_eq!(body_of(Some("Fix the build"), Some("All 5 tests pass"), true), "Fix the build");
        assert_eq!(body_of(None, Some("secret"), false), "A chat");
        assert_eq!(body_of(Some("Fix the build"), None, false), "Fix the build");
        // An entry an older version kept reads with a toast and no sound.
        let old: BellEntry = serde_json::from_value(json!({ "id": "n", "title": "t", "body": "b", "level": "info", "source": "agent", "chat": "c", "key": "k", "at": 1 })).unwrap();
        assert!(old.toast && !old.sound && old.kind.is_empty());
    }

    #[test]
    fn the_bell_entry_goes_to_the_main_window_else_any_else_the_inbox() {
        assert_eq!(route(&["chat-b".into(), "main".into()]), Some("main".into()));
        assert_eq!(route(&["chat-b".into(), "chat-a".into()]), Some("chat-a".into()));
        assert_eq!(route(&[]), None);
        // Never the quick entry box (quick-entry FR-19).
        assert_eq!(route(&["quick-entry".into(), "main".into()]), Some("main".into()));
        assert_eq!(route(&["quick-entry".into(), "chat-z".into()]), Some("chat-z".into()));
        assert_eq!(route(&["quick-entry".into()]), None);
    }

    #[test]
    fn the_inbox_keeps_the_newest_hundred_and_one_entry_per_key() {
        let mut saved = None;
        for n in 0..(INBOX_MAX as u64 + 5) {
            let inbox = push_inbox(saved, entry(Event::ReplyReady, &format!("c{n}"), Some("t"), format!("n{n}"), n));
            saved = Some(serde_json::to_value(inbox).unwrap());
        }
        let inbox = read_inbox(saved.clone());
        assert_eq!(inbox.len(), INBOX_MAX);
        assert_eq!((inbox[0].chat.as_str(), inbox.last().unwrap().chat.as_str()), ("c5", "c104"));
        // The same chat again: its earlier entry goes.
        let inbox = push_inbox(saved, entry(Event::RunFailed, "c50", Some("t"), "x".into(), 200));
        assert_eq!(inbox.iter().filter(|e| e.chat == "c50").count(), 1);
        assert_eq!(inbox.last().unwrap().title, "A run failed");
        // Something unreadable is dropped.
        assert_eq!(read_inbox(Some(json!([{ "nope": 1 }, 3]))), Vec::new());
        assert_eq!(read_inbox(Some(json!({}))), Vec::new());
    }
}
