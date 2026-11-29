# Notifications — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-11-30 |
| ADD sections | [9. Cross-cutting concepts](../../architecture/README.md#9-cross-cutting-concepts) |
| ADRs | none |

## 1. Context and constraints

The pipeline lives in the desktop webview (`apps/desktop/src/`) with OS
notifications from the Tauri shell through `tauri-plugin-notification`.
Read this before adding a toast, a badge or an OS notification anywhere in
the app — there is one pipeline, and features should not build their own.

Platform constraints:

- **OS permission** is requested the first time an OS notification is sent,
  not at startup. Windows grants it by default; macOS asks once.
- **Windows** groups notifications under the app's identifier
  (`com.evoelsewhere.evo`); in a debug build they may show as coming from
  PowerShell until the app is installed.
- **Clicking an OS notification** brings the app forward but cannot run the
  target: the plugin has no click callback on desktop.
- In the **browser preview** (`bun run dev`), OS notifications use the web
  Notification API.

## 2. Architecture check

| Rule | Result | Notes |
| --- | --- | --- |
| The engine owns agent logic; the shell relays and provides native features | ok | The shell only provides OS notifications (a native feature); the webview decides what to notify about from engine events. |
| Layers point down; library crates stay free of engine/desktop concerns | n/a | No crate changes. |
| Protocol changes update `evo-protocol`, the engine and the desktop together | n/a | No protocol change. |
| Models come from models.dev; no hardcoded model facts | n/a | No model data. |
| Real engine in the app; settings and credentials reload live | n/a | No engine settings; the store's state applies at once. |
| Untrusted input stays untrusted; permissions, sandbox and project trust stay in the path | ok | Bodies are plain text (no markdown); notifications only point at places in the app or a link. See 3.7. Allow / Deny on a toast (FR-14) answer through the same `ui_dialog_response` the approval panel sends, for the request the engine raised; the button carries no permission of its own. |
| Desktop UI structure and `DESIGN.md` | ok | Features call `notify()`; components read the notification store through selectors. |

## 3. Design

### 3.1 Overview

Every notification is a record (`AppNotification`) in one store. It always
lands in the notification center and, on top of that, is delivered on one
channel chosen from where the user is:

| User is…                     | Channel                                     | Unless           |
| ---------------------------- | ------------------------------------------- | ---------------- |
| in the app (window focused)  | **toast**, bottom right                     | `toast: false`   |
| elsewhere (window unfocused) | **OS notification** (Windows, macOS, Linux) | `system: false`  |

```text
feature ──notify()──► notification store ──► bell (always, persisted)
                         │
                         ├─ focused & not muted   ──► toast
                         └─ unfocused & not muted ──► OS notification
```

### 3.2 Components

| Layer | Path | Responsibility | Requirements |
| --- | --- | --- | --- |
| desktop UI | `apps/desktop/src/features/notifications/notify.ts` | `notify()`, `windowFocused()`, channel choice, OS notifications | FR-1, FR-3, FR-4, FR-5, FR-12, NFR-1 |
| desktop UI | `apps/desktop/src/stores/notification-store.ts` | records, unread state, toasts on screen, Do not disturb, muted sources (persisted as `evo.notifications`, newest 200); `NotificationTarget` | FR-2, FR-4, FR-6, FR-13 |
| desktop UI | `apps/desktop/src/features/notifications/notification-center.tsx` | the bell and its popover (All / Unread, mark all read, clear, Do not disturb) | FR-9 |
| desktop UI | `apps/desktop/src/features/notifications/toaster.tsx` | in-app toasts (max 3 visible, pause on hover), mounted in `apps/desktop/src/app/app.tsx` | FR-7, FR-10 |
| desktop UI | `apps/desktop/src/features/notifications/open-target.ts` | what a click does (`openNotification()`) | FR-8 |
| desktop UI | `apps/desktop/src/features/notifications/notification-icon.tsx` | level icons, relative time | FR-7 |
| desktop UI | `apps/desktop/src/stores/engine-store.ts` (`notifyFromEngine`, `onExit`, `start`) | the built-in agent and engine notifications | FR-11 |
| desktop shell | `apps/desktop/src-tauri` — `tauri-plugin-notification` | OS notifications; permission `notification:default` in `apps/desktop/src-tauri/capabilities/default.json` | FR-3, FR-12, NFR-1 |

### 3.3 Interfaces

`notify()` is a plain function: call it from stores, event handlers or
effects — no hook, no provider needed. It returns the new notification's id.

```ts
import { notify } from "@/features/notifications/notify";

notify({
  source: "scheduler",            // required: who raised it
  level: "success",               // info | success | warning | error (default info)
  title: "Nightly tests finished",
  body: "42 passed, 0 failed",    // optional, keep it to a line or two
  target: { type: "panel", id: "scheduler" }, // optional: where a click goes
  key: "scheduler:nightly-tests", // optional: replace the previous one with this key
});
```

Options:

| Option   | Default | Use |
| -------- | ------- | --- |
| `source` | —       | The feature's id (`engine`, `agent`, `scheduler`, `plugins`, …). Shown in the bell; mutes go by it. |
| `level`  | `info`  | Icon and toast duration (errors stay 10 s, warnings 8 s, others 5 s). |
| `title`  | —       | Short and specific: "Reply ready", "Approval needed", not "Notification". |
| `body`   | —       | One or two lines of detail. |
| `target` | —       | Where clicking it (toast or bell row) goes. See below. |
| `key`    | —       | Dedupe: a new notification with the same key replaces the old one (and is unread again). Use it for anything that can repeat — a status, a job, a chat. |
| `toast`  | `true`  | `false` when the user is already looking at the result in the app. |
| `system` | `true`  | `false` for things not worth pulling the user back for. |
| `quiet`  | `false` | Record it in the bell, already read, with no toast or OS notification — a log entry. |
| `actions` | — | Buttons on the toast and the bell row: `{ label, command }`. The command runs a handler registered with `registerNotificationCommand(command, run)` (`open-target.ts`); a button without a handler is hidden. OS notifications have no buttons. |

`windowFocused()` (exported next to `notify`) tells whether the user is
looking at the app.

Targets are plain data (they are persisted), handled in
`features/notifications/open-target.ts`:

| `target`                          | Click does |
| --------------------------------- | ---------- |
| `{ type: "session", id }`         | opens that chat (if it still exists) |
| `{ type: "panel", id: PanelId }`  | opens that side panel tool |
| `{ type: "settings", section? }`  | opens Settings on that section |
| `{ type: "url", href }`           | opens the link in the browser |

To add a kind of target, extend `NotificationTarget` in
`stores/notification-store.ts` and handle it in `openNotification()`.

Rules for callers:

- **Notify about outcomes the user would otherwise miss**: a run finished
  while they were away, something needs their decision, something broke. Do
  not notify about things they just did or can already see.
- **Check focus when it matters** with `windowFocused()`. The engine only
  notifies about finished runs and approvals when the window is *not*
  focused — focused, the thread already shows them.
- **Always use a `key` for repeating events** so the bell shows the latest
  state instead of a pile of duplicates.
- **Errors get a target** that helps fix them (Settings › Engine, a log, a
  docs URL).
- Titles are sentence case, no trailing period; bodies are plain text (no
  markdown).

### 3.4 Data and storage

The notification store is persisted under the key `evo.notifications` and
keeps the newest 200 records (`AppNotification`), with their read state, the
Do not disturb flag and `mutedSources`. Toasts on screen are in-memory only.

### 3.5 Behaviour

`notify()` adds the record to the store, then picks one channel: a toast if
the window is focused, an OS notification if not, each unless turned off by
the caller. `quiet`, Do not disturb and a muted source skip both channels.

Built-in notifications:

| Source   | When                                         | Level   | Target            |
| -------- | -------------------------------------------- | ------- | ----------------- |
| `agent`  | a run finishes while the window is unfocused | success | the chat          |
| `agent`  | the agent asks for approval while unfocused  | warning | the chat          |
| `engine` | the engine process stops                     | error   | Settings › Engine |
| `engine` | the engine fails to start                    | error   | Settings › Engine |

### 3.6 Errors and edge cases

- An OS notification click only brings the app forward (no click callback on
  desktop); the notification stays in the bell, unread, for the user to
  open.
- A `session` target opens the chat only if it still exists (3.3).
- In a Windows debug build OS notifications may show as coming from
  PowerShell until the app is installed.

### 3.7 Security and trust

Notifications run no tools and hold no credentials. Titles and bodies are
shown as plain text (no markdown), and targets only open a chat, a panel,
Settings or a link in the browser. The agent's `notify` tool goes through
this pipeline, with its own rate limit (see
[agent tools](../agent-tools/plan.md)). OS notifications need the
`notification:default` capability.

### 3.8 Configuration

| Setting | Type | Default | Stored | Edited in |
| --- | --- | --- | --- | --- |
| Notification preferences (`NotificationPrefs`: kinds × Toast / Desktop / Sound, long runs, bundle, reminders, Do not disturb until, quiet hours, urgent through, hide content, badge, muted sources) | JSON record | see 3.9 | app database, `notifications.prefs` (shell), shared with every window | Settings → Notifications; Do not disturb also from the bell |

Both apply at once.

### 3.9 Smart notifications (2026-11-30; FR-13 – FR-25)

Where each decision is made:

```text
engine line ─► shell supervisor ─► notices::announce(kind, facts) ─► prefs + policy ─┬─► bell entry (+ toast, sound flags) ─► window
                                                                                      ├─► desktop now, or into the bundler (60 s)
                                                                                      └─► reminder timer (Needs you)
feature ─► notify({ kind }) ─► prefs + policy (TS) ─► bell, toast, desktop (bundled), chime
```

**Preferences** (FR-24): one `NotificationPrefs` record in the app database
(`evo_store::settings`, key `notifications.prefs`, JSON; no schema change).
The shell owns it: `notification_prefs_get` / `notification_prefs_set`
read and save it, keep a copy in memory for the shell's own decisions, and
emit `notifications://prefs` to every window. The window keeps it in
`stores/notification-prefs-store.ts` (loaded on start, updated by the
event); in the browser preview it lives in `localStorage`. On the first load
with nothing saved, the window's old `doNotDisturb` and `mutedSources`
(`evo.notifications`) are carried over. `agent_notify_muted` and its
`MUTED` flag go: the shell reads the preferences instead.

```ts
interface NotificationPrefs {
  kinds: Record<NotificationKind, { toast: boolean; desktop: boolean; sound: boolean }>;
  longRunSeconds: number;        // 0 = every reply pings; default 30
  bundle: boolean;               // default true
  remindMinutes: number;         // 0 = off; default 5
  dndUntil: number | null;       // ms; Number.MAX_SAFE_INTEGER = until turned off; null = off
  quiet: { on: boolean; from: string; to: string }; // "22:00", "08:00"
  urgentThrough: boolean;        // default true
  hideContent: boolean;          // default false
  badge: boolean;                // default true
  mutedSources: string[];
}
type NotificationKind = "needs-you" | "reply" | "problem" | "mates" | "agent" | "scheduled" | "app";
```

**Policy** (pure, the same rules on both sides, each with its tests):
`features/notifications/policy.ts` and `src-tauri/src/notification_prefs.rs`.
`held(kind, prefs, now)` — Do not disturb or quiet hours, unless the kind is
Needs you and `urgentThrough`; `channels(kind, source, prefs, now, focused)`
→ `{ toast, desktop, sound }`: toast when focused and the kind's toast is
on, desktop when not focused and the kind's desktop is on, sound with
either when the kind's sound is on; nothing when held or the source is
muted. `longEnough(seconds, watchedAtStart, watchingNow, prefs)` for FR-17.
Quiet hours compare minutes of the local day and wrap past midnight.

**Shell notices** (`supervisor/notices.rs`): each `Event` has a kind
(Approval, Question → needs-you; ReplyReady → reply; RunFailed and the
engine events → problem; Mention, Retro → mates; the scheduler's →
scheduled; spending limits → mates). The supervisor notes when a run starts
and whether a focused window showed the chat then (`notices::run_started`),
and hands the reply's first line (`finalText` of `agent_settled`) and an
approval's title to the notice. A short run that does not pass
`longEnough` goes to the bell only (unread, no toast, no desktop, no
sound). The bell entry gains `kind`, `toast`, `sound`, `requestId` (an
approval's or question's) and a preview line in `body` ("<chat> — <first
line>"; the chat's name alone with `hideContent` for the desktop, always
for an incognito chat).

**Bundler** (FR-18, `notices::Bundler`, and a twin in `notify.ts` for the
few desktop notifications a window raises): a desktop notification of a
kind other than Needs you opens a 60 s window; the next ones in it are
counted by kind and go out once when it closes ("3 more updates: 2 replies
ready, 1 run failed"), or as themselves when only one was held. Toasts of
one kind on screen at once merge (the store counts the merged toast:
"2 replies ready").

**Reminders** (FR-19): when an approval or question opens, the supervisor
starts a timer of `remindMinutes`; if the same request is still open then,
it announces `Event::Reminder` ("Still waiting", needs-you) once.

**Buttons** (FR-14): the window builds an approval's buttons from the
request in its own transcript (`runtimes[chat].transcript.permissions`):
the first allow option and the deny option, as commands
`approval.answer:<chat>:<requestId>:<index>`; a question gets **Answer**
(opens the chat). `registerNotificationCommand` takes a prefix and an
`available(argument)` check, so a button disappears once its request is
answered anywhere. `answerPermission` takes the chat (it used the active
chat only).

**Badge** (FR-15): the main window counts chats waiting for the person (an
open approval or question in a runtime, or the shell's `waiting` work) and
sets it with the shell's badge command (`mates/badge.rs`, now also used for
`main`); the overlay drawing moves from `features/mates/badge.ts` to
`lib/taskbar-badge.ts` so both windows share it.

**Sound** (FR-23): `features/notifications/chime.ts` plays a short two-note
chime with Web Audio when a delivered notification has `sound`; one at most
every 2 s.

**UI**: Settings → **Notifications**
(`features/settings/sections/notification-settings.tsx`, registry id
`notifications`): the kinds grid (Toast, Desktop, Sound), Smart (only long
runs ping, bundle bursts, remind after), Do not disturb (now: 1 hour, until
8:00, until turned off) and Quiet hours (from, to, let approvals and
questions through), Content (hide content), Badge, Muted sources (the
sources seen in the bell) and **Send a test notification**. The bell's Do
not disturb button opens the same durations and shows until when.

| Layer | Path | Responsibility | Requirements |
| --- | --- | --- | --- |
| desktop shell | `src-tauri/src/notification_prefs.rs` (new) | prefs record, commands, policy, bundler, tests | FR-16 – FR-18, FR-20, FR-21, FR-24 |
| desktop shell | `src-tauri/src/supervisor/notices.rs`, `supervisor.rs`, `agent_tools/user.rs`, `agent_tools/scheduler/run.rs`, `mates/spend.rs` | kinds, long runs, previews, reminders, prefs instead of `MUTED` | FR-17 – FR-19, FR-22 |
| desktop UI | `src/stores/notification-prefs-store.ts` (new), `features/notifications/policy.ts` (new), `chime.ts` (new), `notify.ts`, `open-target.ts`, `toaster.tsx`, `notification-center.tsx` | prefs, policy, delivery, toast merge, buttons, Do not disturb durations | FR-13, FR-14, FR-16 – FR-23 |
| desktop UI | `src/features/settings/sections/notification-settings.tsx` (new), `settings-registry.ts` | the settings page | FR-13, FR-15, FR-25 |
| desktop UI | `src/lib/taskbar-badge.ts` (moved), `features/notifications/badge.ts` (new), `stores/engine-store.ts` | badge, `answerPermission(…, chat)` | FR-14, FR-15 |

## 4. Alternatives considered

| Option | Why not |
| --- | --- |
| Each feature builds its own toasts, badges or OS notifications | There is one pipeline; features should not build their own. |
| Keep the preferences in each window's `localStorage` | The shell sends most desktop notifications (runs, approvals) without a window; it must read the same record, and Evo Mates must agree with Evo Harness. |
| Let the window decide every shell notice | The shell notifies with no window open (tray), so its own decisions must follow the preferences; the policy is small enough to keep twice, with mirrored tests. |
| Buttons on desktop notifications | `tauri-plugin-notification` has no actions or click callback on desktop; toasts and the bell carry them. |

## 5. As-built notes

- Clicking an OS notification does not yet run the target (no click
  callback in the plugin on desktop).
- Per-source mutes, once only in the window's store, now live in the shared
  preferences with a UI in Settings → Notifications (2026-11-30).
- 2026-11-10: notification buttons (`actions`, `registerNotificationCommand`,
  `features/notifications/notification-actions.tsx`) were added for
  [app updates](../app-updates/plan.md) (**Restart to update**). Allow / Deny
  on approval notifications came with smart notifications (2026-11-30).
- 2026-11-30, smart notifications (3.9) as built: the shell's
  `agent_notify_muted` command and its `MUTED` flag are gone; the Evo Mates
  heartbeat (`mates/initiative.rs`) and plugin-AI questions (`plugin_ai`)
  read the preferences instead (Do not disturb or quiet hours hold a mate's
  first message; a plugin's question is Needs you). Commands with an
  argument are registered as families (`registerNotificationFamily`, e.g.
  `approval.answer:<chat>:<request>:<index>`, `chat.open:<chat>`). The bell
  gained a **Needs you** filter and a settings button. Window-raised desktop
  notifications bundle with their own timer in `notify.ts`, apart from the
  shell's bundle. The appearance store skips styling when tests give a bare
  `document` (the Evo face pulls it into component tests).
- Checked against the code on 2026-11-07: `engine-store.ts` has no function
  named `notifyFromEngine`; the agent and engine notifications are `notify()`
  calls in its event handling, `onExit` and `start`. The "engine stopped"
  notification there targets the chat (not Settings › Engine) and is raised
  for the active chat or a busy run. Other features (scheduler, providers,
  code intelligence, shell) also call `notify()`.
