# Notifications — Spec

| | |
| --- | --- |
| Status | In progress (smart notifications, FR-13 – FR-25) |
| Area | desktop UI, desktop shell |
| Created | 2026-11-06 |
| Updated | 2026-11-30 |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |
| Related | [Agent tools for working with the person](../agent-tools/spec.md) (the agent's `notify` tool) |

## 1. Summary

The desktop app tells the person that something happened through one
pipeline. Every notification is kept in a notification center (the bell in
the title bar) and is also delivered on one channel chosen from where the
person is: a toast when they are in the app, an OS notification when they
are elsewhere. Do not disturb and muted sources silence the channels but
never the bell, so nothing is lost. Features use this pipeline instead of
building their own toasts, badges or OS notifications.

## 2. Scope

### 2.1 Goals

- One way for every feature to raise a notification.
- Every notification is kept in the bell, across restarts.
- The channel follows the person: toast when the app is focused, OS
  notification when it is not.
- Do not disturb and per-source mutes quiet the app without losing anything.
- A click on a notification goes where the person can act on it.
- Repeating events show as one entry with the latest state.
- Notifications are smart about when they interrupt: a quick reply the
  person watched does not ping, bursts arrive as one, an approval left
  waiting is brought up again, and quiet hours keep the evening quiet while
  what needs the person can still come through.
- The person decides, per kind of event, whether it shows as a toast, a
  desktop notification and with a sound, in one Settings page.

### 2.2 Non-goals

- Per-feature notification systems (toasts, badges or OS notifications built
  outside this pipeline).
- Notifying about things the person just did or can already see.

## 3. User scenarios

### US-1 Learn about an outcome while away (priority P1)

A person who switched to another app wants to know when a run finishes or
the agent needs their approval, so that they come back at the right time.

Acceptance scenarios:

1. **Given** the window is not focused, **when** a run finishes, **then** an
   OS notification appears and a click on the bell row opens that chat.
2. **Given** the window is not focused, **when** the agent asks for
   approval, **then** a warning notification appears and the bell row opens
   that chat.
3. **Given** the window is focused, **when** something worth notifying
   happens, **then** a toast appears at the bottom right instead of an OS
   notification.

### US-2 Review what happened (priority P1)

A person wants to see everything the app reported, read or unread, so that
they miss nothing.

Acceptance scenarios:

1. **Given** several notifications, **when** the person opens the bell,
   **then** they see them under All and Unread, and can mark all read or
   clear them.
2. **Given** an event that repeats with the same key, **when** it fires
   again, **then** the bell shows one entry, unread again, with the latest
   state.

### US-3 Quiet the app (priority P2)

A person wants to work without interruptions, so that they can focus.

Acceptance scenarios:

1. **Given** Do not disturb is on, **when** a notification is raised,
   **then** no toast and no OS notification appear, and the bell still
   records it.

### US-4 Be interrupted only when it matters (priority P1)

A person who sends a quick question and watches the answer, or who gets
several chats finishing at once, wants to be pinged only when it helps.

Acceptance scenarios:

1. **Given** a run that took 8 s while the person watched the chat,
   **when** it finishes, **then** no toast, desktop notification or sound
   goes out.
2. **Given** a run that took 2 minutes while the person was in another app,
   **when** it finishes, **then** a desktop notification shows the chat's
   name and the reply's first line.
3. **Given** three chats finish within a minute while the person is away,
   **when** the first one finishes, **then** it notifies at once; the other
   two come as one desktop notification "2 more updates" at the end of the
   minute.
4. **Given** an approval nobody answered, **when** 5 minutes pass, **then**
   it notifies once more as "Still waiting".

### US-5 Choose how each kind of event reaches me (priority P1)

A person wants approvals loud, replies quiet and app messages in-app only.

Acceptance scenarios:

1. **Given** Settings → Notifications, **when** the person turns off Desktop
   for Replies ready, **then** finished runs show a toast when in the app
   and nothing outside it; the bell still records them.
2. **Given** quiet hours 22:00 – 08:00 with "Let approvals and questions
   through" on, **when** an approval comes at 23:00, **then** it notifies;
   a finished run at 23:00 only reaches the bell.
3. **Given** an approval toast, **when** the person clicks **Allow**,
   **then** the run goes on without opening the chat.
4. **Given** two chats waiting for approval, **when** the person looks at
   the taskbar or dock, **then** the icon shows 2.

### Edge cases

- A notification points to a chat that was deleted: the click opens the
  chat only if it still exists.
- Clicking an OS notification brings the app forward but does not yet open
  the target; the notification waits in the bell, unread.
- The first OS notification triggers the OS permission request; Windows
  grants it by default, macOS asks once.
- An approval answered elsewhere (another window, the chat itself) closes
  its reminder and drops out of the badge; its toast's buttons do nothing
  and the toast goes.
- An incognito chat's notifications never carry content: the chat shows as
  "A chat" and no reply text or command is shown.
- Quiet hours that cross midnight (22:00 – 08:00) cover both evenings and
  mornings; equal times mean the whole day.
- A bundle that would hold only one event is sent as that event.

## 4. Requirements

### 4.1 Functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| FR-1 | A feature raises a notification through one shared entry point with a source, a level (`info`, `success`, `warning`, `error`; default `info`), a title, and optionally a body, a target and a key, and gets the new notification's id back. | Given a feature calls the entry point, when it returns, then an id is returned and the notification is in the bell. |
| FR-2 | Every notification is recorded in the notification center and kept across restarts (newest 200). | Given 201 notifications, when the app restarts, then the bell shows the newest 200. |
| FR-3 | A notification is delivered on one channel: a toast when the window is focused (unless the caller turned toasts off), an OS notification when it is not (unless the caller turned OS notifications off). | Given the window is unfocused, when a notification is raised, then an OS notification appears and no toast. |
| FR-4 | Do not disturb and muted sources silence both channels; the bell still records the notification. | Given Do not disturb is on, when a notification is raised, then it is in the bell and nothing else shows. |
| FR-5 | A quiet notification is recorded in the bell already read, with no toast and no OS notification. | Given a quiet notification, when it is raised, then the bell shows it as read and no channel fires. |
| FR-6 | A notification with the same key as an earlier one replaces it and is unread again. | Given a read notification with key K, when a new one with key K is raised, then the bell has one entry for K, unread, with the new content. |
| FR-7 | The level sets the icon and the toast duration: errors stay 10 s, warnings 8 s, others 5 s. | Given an error toast, when it shows, then it stays 10 s. |
| FR-8 | Clicking a toast or a bell row goes to the notification's target: open a chat (if it still exists), open a side panel tool, open Settings on a section, or open a link in the browser. | Given a notification targeting a chat, when it is clicked, then that chat opens. |
| FR-9 | The bell shows All / Unread, unread state, mark all read, clear, and the Do not disturb switch. | Manual check in the running app. |
| FR-10 | Toasts show at the bottom right, at most 3 at a time, and pause while hovered. | Given 4 toasts at once, when they show, then 3 are visible; hovering one keeps it open. |
| FR-11 | The app notifies when a run finishes while the window is unfocused (success, opens the chat), when the agent asks for approval while unfocused (warning, opens the chat), when the engine process stops (error, Settings › Engine) and when the engine fails to start (error, Settings › Engine). | Given the window is unfocused, when a run finishes, then a success notification targets that chat. |
| FR-12 | The OS notification permission is asked the first time an OS notification is sent, not at startup. | Given a fresh install, when the app starts, then no permission prompt appears until the first OS notification. |
| FR-13 | Settings → Notifications lets the person choose, for each kind of event (FR-16), whether it shows as a **Toast** (in the app), a **Desktop** notification (outside it) and with a **Sound**; the bell always records. It also holds the smart options (FR-17 – FR-19), Do not disturb and quiet hours (FR-20, FR-21), content (FR-22), the badge (FR-15), mutes per source and **Send a test notification** (FR-25). | Given Desktop off for Replies ready, when a run finishes while away, then no desktop notification shows and the bell has it. |
| FR-14 | An approval's toast and bell row carry its first allow option (e.g. **Allow**) and its deny option (**Deny**); a question's carry **Answer** (opens the chat). A button answers without opening the chat when this window runs the chat's engine; otherwise it opens the chat. Desktop notifications carry no buttons. | Given an approval toast, when the person clicks Allow, then the run continues and the toast goes. |
| FR-15 | The taskbar (Windows overlay) or dock / launcher (macOS, Linux) icon of Evo Harness shows how many chats wait for the person (approvals and questions); none at 0. A switch in Settings turns the badge off. | Given two chats with an approval each, then the badge shows 2; when one is answered, then 1. |
| FR-16 | Every notification has a kind: **Needs you** (approvals, questions, their reminders), **Replies ready**, **Problems** (failed runs, engine stops), **Mentions & mates** (mentions, retros, spending limits), **Agent messages** (the agent's `notify`), **Scheduled runs** and **App** (everything else). Defaults: Needs you toast + desktop + sound; Replies ready, Problems, Mentions & mates, Agent messages and Scheduled runs toast + desktop; App toast only. | Given a fresh install, then Settings shows those defaults; an update notice never shows on the desktop. |
| FR-17 | **Only long runs ping**: a Replies ready notice shows as a toast, desktop notification or sound only when the run took at least the set time (Off, 10 s, 30 s default, 1 min, 2 min, 5 min) or the person watched the chat when the run started and does not now; otherwise it only reaches the bell (unread). | Given 30 s, when an 8 s run of a chat the person did not watch finishes, then only the bell records it. |
| FR-18 | **Bundle bursts** (on by default): after a desktop notification of a kind other than Needs you, the next ones of those kinds within 60 s are held and go out as one at the end of the minute ("3 more updates: 2 replies ready, 1 run failed"; one held event goes out as itself). Toasts of the same kind showing at once merge into one ("2 replies ready"). Needs you is never held. | Given three runs finishing within a minute while away, then two desktop notifications show: the first, and one summary. |
| FR-19 | **Remind about waiting approvals** (5 min by default; Off, 2, 5, 10, 15 min): an approval or question still unanswered after that time notifies once more as Needs you, titled "Still waiting", with the chat's name. | Given 5 min, when an approval waits 5 min, then a "Still waiting" notification shows once. |
| FR-20 | Do not disturb can be turned on for 1 hour, until 8:00 tomorrow, or until turned off, from the bell and Settings; the bell shows until when. | Given Do not disturb for 1 hour, when an hour passes, then it turns off by itself. |
| FR-21 | **Quiet hours** (off by default; 22:00 – 08:00 when turned on) silence toasts, desktop notifications and sounds every day in that span. **Let approvals and questions through** (on by default) lets Needs you through quiet hours and Do not disturb. The bell records everything. | Given quiet hours 22:00 – 08:00, when a run finishes at 23:00, then only the bell records it; an approval at 23:00 notifies. |
| FR-22 | Toasts and desktop notifications show what happened: the chat's name and the reply's first line (at most 120 characters), or the command or title waiting for approval. **Hide content in desktop notifications** (off by default) keeps desktop notifications to the event and the chat's name. Incognito chats never show content. | Given hide content on, when a run finishes while away, then the desktop notification shows "Reply ready" and the chat's name only. |
| FR-23 | A kind with Sound on plays a short chime when it is delivered as a toast or a desktop notification, unless quiet hours or Do not disturb hold it back. | Given Sound on for Needs you only, when an approval comes, then a chime plays; when a run finishes, then none. |
| FR-24 | The notification preferences are one record shared by every window (Evo Harness, Evo Mates) and the shell, kept in the app database; a change applies at once everywhere. Do not disturb and source mutes kept by earlier versions in a window are carried over once. | Given Do not disturb turned on in Evo Mates, then Evo Harness's bell shows it on too, and the shell sends no desktop notification. |
| FR-25 | **Send a test notification** in Settings raises one notification of the chosen kind through the same rules, as a toast now and as a desktop notification 5 s later (so the person can switch away). | Given the test button, when clicked and the person switches away, then a desktop notification arrives. |

### 4.2 Non-functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| NFR-1 | OS notifications work on Windows, macOS and Linux; the browser preview uses the web Notification API. | Manual check on each platform and in the browser preview. |

## 5. Success criteria

- SC-1 A person away from the app learns that a run finished or needs them
  without checking the app.
- SC-2 Nothing raised is lost: every notification, including those raised
  during Do not disturb, can be found in the bell.
- SC-3 An event that repeats shows as one entry in the bell, not a pile of
  duplicates.

## 6. Clarifications

### 6.1 Open

n/a — no open questions.

### 6.2 Resolved

- 2026-11-30 — Q: Which smart behaviours? → A: all four proposed — only
  long runs ping (FR-17), bundle bursts (FR-18), remind about waiting
  approvals (FR-19), quiet hours with urgent pass-through (FR-21).
- 2026-11-30 — Q: How detailed is the settings page? → A: a grid of kinds
  by Toast / Desktop / Sound (FR-13, FR-16).
- 2026-11-30 — Q: Should desktop notifications show content? → A: yes, the
  reply's first line or the command, with a switch to hide it (FR-22).
- 2026-11-30 — Q: Buttons and badge? → A: Allow / Deny / Answer on toasts
  and bell rows; the badge counts only what waits for the person (FR-14,
  FR-15).

### 6.3 Assumptions

- A-1 The 60 s bundle window, the 120-character preview and the 5 s test
  delay are fixed, not settings.
- A-2 The chime is generated in the window (Web Audio), so it plays only
  while a window exists; desktop notifications keep the OS's own sound
  behaviour.
- A-3 "Let approvals and questions through" also lets them through Do not
  disturb, so one switch covers both.

## 7. History

- 2026-11-06 — Implemented; documented in the legacy single-file format.
- 2026-11-07 — Moved to the spec / plan / tasks format.
- 2026-11-30 — Smart notifications (owner's request): kinds with Toast / Desktop / Sound per kind, only long runs ping, bundles, reminders, timed Do not disturb and quiet hours, content previews, Allow / Deny on toasts, a badge for what waits; FR-13 – FR-15 changed, FR-16 – FR-25 added; status Draft.
- 2026-11-30 — Gates A and B: the owner accepted the spec and the plan; status In progress.
- 2026-11-30 — Smart notifications built (T9 – T16); checks on sample data and unit tests passed; the real app, the taskbar badge, the reminder's wait and the chime on a device are not run yet, so the status stays In progress.
