//! The person's notification preferences and the rules that apply them
//! (docs/features/notifications/spec.md, FR-16 – FR-24; plan 3.9).
//!
//! One record (`notifications.prefs` in the app database) is shared by the
//! shell and every window: the shell keeps a copy for its own notices (runs,
//! approvals, the agent's `notify`, scheduled runs) and tells the windows of
//! every change (`notifications://prefs`). The same rules live in the window
//! (`features/notifications/policy.ts`); their tests mirror these.

use std::collections::HashMap;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::db::Db;

/// The app setting that keeps the preferences.
pub const PREFS_KEY: &str = "notifications.prefs";
/// Sent to every window with the new preferences.
pub const PREFS_EVENT: &str = "notifications://prefs";
/// `dnd_until` for "until turned off" (JavaScript's largest safe integer); the
/// window writes it (`policy.ts`), the shell only compares.
#[cfg_attr(not(test), allow(dead_code))]
pub const FOREVER: u64 = 9_007_199_254_740_991;
/// How long a desktop notification holds the next ones back (FR-18).
pub const BUNDLE_MS: u64 = 60_000;

/// What a notification is about (FR-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    NeedsYou,
    Reply,
    Problem,
    Mates,
    Agent,
    Scheduled,
    App,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::NeedsYou => "needs-you",
            Kind::Reply => "reply",
            Kind::Problem => "problem",
            Kind::Mates => "mates",
            Kind::Agent => "agent",
            Kind::Scheduled => "scheduled",
            Kind::App => "app",
        }
    }

    /// How a bundle counts it: one, many.
    fn counted(self) -> (&'static str, &'static str) {
        match self {
            Kind::NeedsYou => ("thing needs you", "things need you"),
            Kind::Reply => ("reply ready", "replies ready"),
            Kind::Problem => ("problem", "problems"),
            Kind::Mates => ("from your mates", "from your mates"),
            Kind::Agent => ("agent message", "agent messages"),
            Kind::Scheduled => ("scheduled run", "scheduled runs"),
            Kind::App => ("app notice", "app notices"),
        }
    }

    const ORDER: [Kind; 7] = [Kind::NeedsYou, Kind::Reply, Kind::Problem, Kind::Mates, Kind::Agent, Kind::Scheduled, Kind::App];
}

/// How one kind reaches the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channels {
    pub toast: bool,
    pub desktop: bool,
    pub sound: bool,
}

impl Channels {
    pub const NONE: Channels = Channels { toast: false, desktop: false, sound: false };
}

/// The defaults of FR-16.
pub fn default_channels(kind: Kind) -> Channels {
    match kind {
        Kind::NeedsYou => Channels { toast: true, desktop: true, sound: true },
        Kind::App => Channels { toast: true, desktop: false, sound: false },
        _ => Channels { toast: true, desktop: true, sound: false },
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Quiet {
    pub on: bool,
    /// "22:00", local time.
    pub from: String,
    pub to: String,
}

impl Default for Quiet {
    fn default() -> Self {
        Quiet { on: false, from: "22:00".into(), to: "08:00".into() }
    }
}

/// The preferences record (plan 3.9). Missing fields take their defaults,
/// so an older record still reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    pub kinds: HashMap<Kind, Channels>,
    /// A reply pings only after a run this long; 0: every reply (FR-17).
    pub long_run_seconds: u64,
    pub bundle: bool,
    /// Remind about a waiting approval after this long; 0: never (FR-19).
    pub remind_minutes: u64,
    /// Do not disturb until this time (ms since the epoch; [`FOREVER`]: until turned off).
    pub dnd_until: Option<u64>,
    pub quiet: Quiet,
    /// Needs you comes through quiet hours and Do not disturb (FR-21).
    pub urgent_through: bool,
    /// Desktop notifications name the event and the chat only (FR-22).
    pub hide_content: bool,
    pub badge: bool,
    pub muted_sources: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            kinds: Kind::ORDER.iter().map(|kind| (*kind, default_channels(*kind))).collect(),
            long_run_seconds: 30,
            bundle: true,
            remind_minutes: 5,
            dnd_until: None,
            quiet: Quiet::default(),
            urgent_through: true,
            hide_content: false,
            badge: true,
            muted_sources: Vec::new(),
        }
    }
}

impl Prefs {
    pub fn channels_of(&self, kind: Kind) -> Channels {
        self.kinds.get(&kind).copied().unwrap_or_else(|| default_channels(kind))
    }

    /// The record saved, or the defaults.
    pub fn from_saved(saved: Option<Value>) -> Prefs {
        saved.and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
    }
}

/// "22:00" as minutes into the day.
fn minute_of(text: &str) -> Option<u32> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let (hours, minutes): (u32, u32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

/// Whether `minute` falls in quiet hours from `from` to `to`, which may wrap
/// past midnight; equal ends mean the whole day.
pub fn in_quiet(minute: u32, from: &str, to: &str) -> bool {
    let (Some(from), Some(to)) = (minute_of(from), minute_of(to)) else {
        return false;
    };
    if from == to {
        true
    } else if from < to {
        (from..to).contains(&minute)
    } else {
        minute >= from || minute < to
    }
}

/// Whether Do not disturb or quiet hours hold `kind` back at `now` (ms) and
/// `minute` (local minutes into the day; FR-20, FR-21).
pub fn held(kind: Kind, prefs: &Prefs, now: u64, minute: u32) -> bool {
    let dnd = prefs.dnd_until.is_some_and(|until| now < until);
    let quiet = prefs.quiet.on && in_quiet(minute, &prefs.quiet.from, &prefs.quiet.to);
    (dnd || quiet) && !(kind == Kind::NeedsYou && prefs.urgent_through)
}

/// How a notification of `kind` from `source` goes out: a toast when a
/// window is focused, a desktop notification when none is, a sound with
/// either; nothing when held or its source is muted (FR-13, FR-23).
pub fn channels(kind: Kind, source: &str, prefs: &Prefs, now: u64, minute: u32, focused: bool) -> Channels {
    if held(kind, prefs, now, minute) || prefs.muted_sources.iter().any(|muted| muted == source) {
        return Channels::NONE;
    }
    let wanted = prefs.channels_of(kind);
    let toast = focused && wanted.toast;
    let desktop = !focused && wanted.desktop;
    Channels { toast, desktop, sound: wanted.sound && (toast || desktop) }
}

/// Whether a finished run pings (FR-17): long enough, or the person watched
/// it start and has looked away since.
pub fn long_enough(seconds: u64, watched_at_start: bool, watching_now: bool, prefs: &Prefs) -> bool {
    prefs.long_run_seconds == 0 || seconds >= prefs.long_run_seconds || (watched_at_start && !watching_now)
}

/// The local minute of the day now.
pub fn local_minute() -> u32 {
    use chrono::Timelike;
    let now = chrono::Local::now();
    now.hour() * 60 + now.minute()
}

// ── Bundles (FR-18) ─────────────────────────────────────────────────────────

/// A desktop notification held back for the bundle.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    pub kind: Kind,
    pub title: String,
    pub body: String,
    pub chat: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Offer {
    /// Send it now.
    Send,
    /// Held; `flush_at` is when the bundle goes, and `first` says to start its timer.
    Hold { flush_at: u64, first: bool },
}

/// One desktop notification opens a minute in which the next ones (but
/// Needs you) wait, to go out once when it closes.
#[derive(Debug, Default)]
pub struct Bundler {
    open_until: Option<u64>,
    held: Vec<Held>,
}

impl Bundler {
    pub fn offer(&mut self, notice: Held, now: u64, bundle: bool) -> Offer {
        if !bundle || notice.kind == Kind::NeedsYou {
            return Offer::Send;
        }
        match self.open_until {
            Some(until) if now < until => {
                self.held.push(notice);
                Offer::Hold { flush_at: until, first: self.held.len() == 1 }
            }
            _ => {
                self.open_until = Some(now + BUNDLE_MS);
                self.held.clear();
                Offer::Send
            }
        }
    }

    /// The bundle to send as the minute closes: the one held notice as itself,
    /// or a summary of several; `None` when nothing waits.
    pub fn flush(&mut self) -> Option<Held> {
        self.open_until = None;
        let held = std::mem::take(&mut self.held);
        match held.len() {
            0 => None,
            1 => held.into_iter().next(),
            count => Some(Held { kind: held[0].kind, title: format!("{count} more updates"), body: summary(&held), chat: None }),
        }
    }
}

/// "2 replies ready, 1 problem", in the kinds' order.
pub fn summary(held: &[Held]) -> String {
    Kind::ORDER
        .iter()
        .filter_map(|kind| {
            let count = held.iter().filter(|notice| notice.kind == *kind).count();
            (count > 0).then(|| {
                let (one, many) = kind.counted();
                format!("{count} {}", if count == 1 { one } else { many })
            })
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The first line of `text`, at most 120 characters (FR-22).
pub fn preview(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let line = line.trim_start_matches(['#', '>', '*', '-', ' ']);
    if line.chars().count() <= 120 {
        line.to_string()
    } else {
        format!("{}…", line.chars().take(119).collect::<String>().trim_end())
    }
}

// ── The shell's copy and the commands ───────────────────────────────────────

/// The preferences as the shell applies them.
#[derive(Default)]
pub struct PrefsState(RwLock<Prefs>);

/// The current preferences.
pub fn current(app: &AppHandle) -> Prefs {
    app.state::<PrefsState>().0.read().map(|prefs| prefs.clone()).unwrap_or_default()
}

/// Read the saved record at start.
pub fn load(app: &AppHandle) {
    let saved = app.state::<Db>().with(|conn| evo_store::settings::get(conn, PREFS_KEY)).ok().flatten();
    if let Ok(mut prefs) = app.state::<PrefsState>().0.write() {
        *prefs = Prefs::from_saved(saved);
    }
}

/// The preferences, and whether they were ever saved (a window carries its
/// old Do not disturb and mutes over once when not).
#[tauri::command]
pub fn notification_prefs_get(db: State<'_, Db>) -> Value {
    let saved = db.with(|conn| evo_store::settings::get(conn, PREFS_KEY)).ok().flatten();
    let was_saved = saved.is_some();
    serde_json::json!({ "prefs": Prefs::from_saved(saved), "saved": was_saved })
}

/// Save the preferences, apply them in the shell and tell every window.
#[tauri::command]
pub fn notification_prefs_set(app: AppHandle, prefs: Prefs) -> Result<(), String> {
    let value = serde_json::to_value(&prefs).map_err(|error| error.to_string())?;
    app.state::<Db>()
        .with(|conn| evo_store::settings::set(conn, PREFS_KEY, &value))
        .map_err(|error| error.to_string())?;
    if let Ok(mut current) = app.state::<PrefsState>().0.write() {
        *current = prefs;
    }
    let _ = app.emit(PREFS_EVENT, value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    fn notice(kind: Kind) -> Held {
        Held { kind, title: kind.as_str().into(), body: String::new(), chat: None }
    }

    #[test]
    fn defaults_follow_the_spec() {
        let prefs = Prefs::default();
        assert_eq!(prefs.channels_of(Kind::NeedsYou), Channels { toast: true, desktop: true, sound: true });
        assert_eq!(prefs.channels_of(Kind::Reply), Channels { toast: true, desktop: true, sound: false });
        assert_eq!(prefs.channels_of(Kind::App), Channels { toast: true, desktop: false, sound: false });
        assert_eq!((prefs.long_run_seconds, prefs.bundle, prefs.remind_minutes), (30, true, 5));
        assert!(prefs.urgent_through && prefs.badge && !prefs.hide_content && !prefs.quiet.on);
    }

    #[test]
    fn a_partial_or_broken_record_reads_with_defaults() {
        let prefs = Prefs::from_saved(Some(serde_json::json!({ "longRunSeconds": 60, "kinds": { "reply": { "toast": false, "desktop": true, "sound": false } } })));
        assert_eq!(prefs.long_run_seconds, 60);
        assert!(!prefs.channels_of(Kind::Reply).toast);
        assert!(prefs.channels_of(Kind::NeedsYou).sound);
        assert_eq!(Prefs::from_saved(Some(serde_json::json!("nonsense"))), Prefs::default());
        let round = serde_json::to_value(Prefs::default()).unwrap();
        assert!(round["kinds"]["needs-you"]["sound"].as_bool().unwrap());
    }

    #[test]
    fn quiet_hours_wrap_past_midnight() {
        assert!(in_quiet(23 * 60, "22:00", "08:00"));
        assert!(in_quiet(7 * 60 + 59, "22:00", "08:00"));
        assert!(!in_quiet(8 * 60, "22:00", "08:00"));
        assert!(!in_quiet(12 * 60, "22:00", "08:00"));
        assert!(in_quiet(13 * 60, "12:30", "14:00"));
        assert!(!in_quiet(14 * 60, "12:30", "14:00"));
        assert!(in_quiet(5, "09:00", "09:00"));
        assert!(!in_quiet(5, "nope", "09:00"));
    }

    #[test]
    fn quiet_hours_and_do_not_disturb_hold_all_but_what_needs_you() {
        let mut prefs = Prefs { quiet: Quiet { on: true, ..Quiet::default() }, ..Prefs::default() };
        assert!(held(Kind::Reply, &prefs, NOW, 23 * 60));
        assert!(!held(Kind::NeedsYou, &prefs, NOW, 23 * 60));
        assert!(!held(Kind::Reply, &prefs, NOW, 12 * 60));
        prefs.urgent_through = false;
        assert!(held(Kind::NeedsYou, &prefs, NOW, 23 * 60));

        let dnd = Prefs { dnd_until: Some(NOW + 1), ..Prefs::default() };
        assert!(held(Kind::Problem, &dnd, NOW, 12 * 60));
        assert!(!held(Kind::Problem, &dnd, NOW + 1, 12 * 60));
        assert!(!held(Kind::NeedsYou, &dnd, NOW, 12 * 60));
        assert!(held(Kind::App, &Prefs { dnd_until: Some(FOREVER), ..Prefs::default() }, NOW, 0));
    }

    #[test]
    fn channels_follow_focus_kind_mutes_and_holds() {
        let prefs = Prefs::default();
        assert_eq!(channels(Kind::Reply, "agent", &prefs, NOW, 600, true), Channels { toast: true, desktop: false, sound: false });
        assert_eq!(channels(Kind::Reply, "agent", &prefs, NOW, 600, false), Channels { toast: false, desktop: true, sound: false });
        assert_eq!(channels(Kind::NeedsYou, "agent", &prefs, NOW, 600, false), Channels { toast: false, desktop: true, sound: true });
        assert_eq!(channels(Kind::App, "updates", &prefs, NOW, 600, false), Channels::NONE);
        let muted = Prefs { muted_sources: vec!["agent".into()], ..Prefs::default() };
        assert_eq!(channels(Kind::NeedsYou, "agent", &muted, NOW, 600, false), Channels::NONE);
        let quiet = Prefs { dnd_until: Some(FOREVER), ..Prefs::default() };
        assert_eq!(channels(Kind::Reply, "agent", &quiet, NOW, 600, true), Channels::NONE);
    }

    #[test]
    fn only_long_runs_or_runs_left_behind_ping() {
        let prefs = Prefs::default();
        assert!(!long_enough(8, false, false, &prefs));
        assert!(!long_enough(8, true, true, &prefs));
        assert!(long_enough(8, true, false, &prefs));
        assert!(long_enough(30, false, false, &prefs));
        assert!(long_enough(1, false, false, &Prefs { long_run_seconds: 0, ..Prefs::default() }));
    }

    #[test]
    fn a_burst_goes_out_as_the_first_and_one_summary() {
        let mut bundler = Bundler::default();
        assert_eq!(bundler.offer(notice(Kind::Reply), NOW, true), Offer::Send);
        assert_eq!(bundler.offer(notice(Kind::Reply), NOW + 10, true), Offer::Hold { flush_at: NOW + BUNDLE_MS, first: true });
        assert_eq!(bundler.offer(notice(Kind::Problem), NOW + 20, true), Offer::Hold { flush_at: NOW + BUNDLE_MS, first: false });
        assert_eq!(bundler.offer(notice(Kind::NeedsYou), NOW + 30, true), Offer::Send);
        let sent = bundler.flush().unwrap();
        assert_eq!(sent.title, "2 more updates");
        assert_eq!(sent.body, "1 reply ready, 1 problem");
        assert_eq!(bundler.flush(), None);
        // After the minute, the next one goes at once and opens a new minute.
        assert_eq!(bundler.offer(notice(Kind::Reply), NOW + BUNDLE_MS + 1, true), Offer::Send);
    }

    #[test]
    fn one_held_notice_goes_out_as_itself_and_bundling_can_be_off() {
        let mut bundler = Bundler::default();
        assert_eq!(bundler.offer(notice(Kind::Agent), NOW, true), Offer::Send);
        assert!(matches!(bundler.offer(notice(Kind::Mates), NOW + 5, true), Offer::Hold { .. }));
        assert_eq!(bundler.flush().unwrap().title, "mates");
        let mut off = Bundler::default();
        assert_eq!(off.offer(notice(Kind::Reply), NOW, false), Offer::Send);
        assert_eq!(off.offer(notice(Kind::Reply), NOW + 1, false), Offer::Send);
    }

    #[test]
    fn a_preview_is_the_first_line_cut_to_120_characters() {
        assert_eq!(preview("\n\n## Done\nmore"), "Done");
        assert_eq!(preview("- All 5 tests pass"), "All 5 tests pass");
        let long = "x".repeat(200);
        let cut = preview(&long);
        assert_eq!(cut.chars().count(), 120);
        assert!(cut.ends_with('…'));
        assert_eq!(preview(""), "");
    }
}
