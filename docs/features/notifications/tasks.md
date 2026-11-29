# Notifications — Tasks

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Plan | [plan.md](plan.md) |
| Updated | 2026-11-30 |

## 1. Phases

### Phase 1 — One pipeline

Done when: a feature calls `notify()` and the notification lands in the bell
and on the right channel, with Do not disturb, mutes, keys and targets
working.

- [x] T1 [FR-2, FR-4, FR-5, FR-6] Notification store: records, unread state, toasts on screen, Do not disturb, muted sources, key replacement, persisted as `evo.notifications` (newest 200) — `apps/desktop/src/stores/notification-store.ts` — check: manual check in the running app
- [x] T2 [FR-1, FR-3, FR-4, FR-5] `notify()`, `windowFocused()` and the channel choice — `apps/desktop/src/features/notifications/notify.ts` — check: manual check in the running app, focused and unfocused
- [x] T3 [P] [FR-9] The bell and its popover (All / Unread, mark all read, clear, Do not disturb) — `apps/desktop/src/features/notifications/notification-center.tsx` — check: manual check in the running app
- [x] T4 [P] [FR-7, FR-10] In-app toaster (max 3 visible, pause on hover, duration by level), mounted in the app — `apps/desktop/src/features/notifications/toaster.tsx`, `apps/desktop/src/app/app.tsx` — check: manual check in the running app
- [x] T5 [P] [FR-7] Level icons and relative time — `apps/desktop/src/features/notifications/notification-icon.tsx` — check: manual check in the running app
- [x] T6 [P] [FR-8] Click targets (`session`, `panel`, `settings`, `url`) — `apps/desktop/src/features/notifications/open-target.ts` — check: manual check, one click per target type
- [x] T7 [FR-3, FR-12, NFR-1] OS notifications through `tauri-plugin-notification`, permission `notification:default`, permission asked on first send, web Notification API in the browser preview — `apps/desktop/src-tauri/Cargo.toml`, `apps/desktop/src-tauri/capabilities/default.json`, `apps/desktop/src/features/notifications/notify.ts` — check: manual check on Windows, macOS, Linux and `bun run dev`

### Phase 2 — Built-in notifications

Done when: finished runs and approvals notify while the window is
unfocused, and engine stops and start failures notify with a target.

- [x] T8 [FR-11] Agent and engine notifications (`notifyFromEngine`, `onExit`, `start`) — `apps/desktop/src/stores/engine-store.ts` — check: manual check in the running app with the window unfocused

### Phase 3 — Preferences and policy

Done when: one preferences record is shared by the shell and every window,
and the policy decides toast, desktop and sound per kind, with tests on
both sides.

- [x] T9 [FR-16, FR-20, FR-21, FR-24] Tests, then code: `NotificationPrefs` with defaults, `held`, `channels`, quiet hours across midnight, timed Do not disturb, urgent through; `notification_prefs_get` / `_set` saving `notifications.prefs` and emitting `notifications://prefs` — `apps/desktop/src-tauri/src/notification_prefs.rs`, `lib.rs` — check: `bun run test:shell notification_prefs`
- [ ] T10 [FR-16, FR-17, FR-20, FR-21, FR-24] Tests, then code: the same policy in TS (`policy.ts`) and the prefs store with the one-time carry-over of `doNotDisturb` / `mutedSources` — `apps/desktop/src/features/notifications/policy.ts`, `apps/desktop/src/stores/notification-prefs-store.ts` — check: `bun test policy`

### Phase 4 — Smart delivery

Done when: shell notices carry a kind and a preview, short runs stay in the
bell, desktop bursts bundle, waiting approvals remind, and windows deliver
by kind with a chime.

- [x] T11 [FR-17, FR-18, FR-19, FR-22] Tests, then code: kinds per `Event`, `run_started` and the long-run rule, previews and hidden content, the bundler, `Event::Reminder` and its timer; prefs instead of `MUTED` in `agent_tools/user.rs` — `apps/desktop/src-tauri/src/supervisor/notices.rs`, `supervisor.rs`, `agent_tools/user.rs`, `agent_tools/scheduler/run.rs`, `mates/spend.rs` — check: `bun run test:shell notices`
- [ ] T12 [FR-16, FR-18, FR-22, FR-23] `notify()` by kind through the policy, shell entries with their flags, toast merging, the window's desktop bundler, the chime — `apps/desktop/src/features/notifications/notify.ts`, `chime.ts`, `toaster.tsx`, `apps/desktop/src/stores/notification-store.ts` — check: `bun run typecheck`; manual in the app

### Phase 5 — Buttons, badge, settings

Done when: approvals can be answered from a toast, the taskbar shows what
waits, and Settings → Notifications sets everything above.

- [ ] T13 [FR-14] Allow / Deny / Answer on approval and question notifications; prefixed commands with `available`; `answerPermission` for any chat — `apps/desktop/src/features/notifications/open-target.ts`, `notify.ts`, `apps/desktop/src/stores/engine-store.ts` — check: manual: Allow on a toast continues the run
- [ ] T14 [FR-15] Badge of chats waiting, overlay drawing shared with Evo Mates — `apps/desktop/src/lib/taskbar-badge.ts`, `apps/desktop/src/features/notifications/badge.ts`, `apps/desktop/src/features/mates/badge.ts` — check: manual on Windows
- [ ] T15 [FR-13, FR-15, FR-20, FR-21, FR-25] Settings → Notifications and the bell's Do not disturb durations — `apps/desktop/src/features/settings/sections/notification-settings.tsx`, `settings-registry.ts`, `apps/desktop/src/features/notifications/notification-center.tsx` — check: screenshots light and dark; `bun run build`
- [ ] T16 [FR-13 – FR-25] Verification rows, plan as-built notes, `apps/desktop/README.md` UI map — check: rows filled

## 2. Verification

| Requirement | Test or check | Result |
| --- | --- | --- |
| FR-1 | Manual check: a feature's `notify()` call returns an id and the bell shows the notification | not run |
| FR-2 | Manual check: the bell keeps the newest 200 across an app restart | not run |
| FR-3 | Manual check: toast when focused, OS notification when unfocused, each off with `toast: false` / `system: false` | not run |
| FR-4 | Manual check: Do not disturb and a muted source silence both channels; the bell records | not run |
| FR-5 | Manual check: a `quiet` notification is recorded as read with no channel | not run |
| FR-6 | Manual check: a repeated `key` replaces the entry and marks it unread | not run |
| FR-7 | Manual check: icons per level; toasts stay 10 s / 8 s / 5 s | not run |
| FR-8 | Manual check: each target type opens the right place | not run |
| FR-9 | Manual check: bell popover All / Unread, mark all read, clear, Do not disturb | not run |
| FR-10 | Manual check: at most 3 toasts, hover pauses | not run |
| FR-11 | Manual check: finished run and approval while unfocused; engine stop and start failure | not run |
| FR-12 | Manual check: no permission prompt at startup; prompt on the first OS notification (macOS) | not run |
| FR-13 | see T15 | not run |
| FR-14 | see T13 | not run |
| FR-15 | see T14 | not run |
| FR-16 | see tasks | not run |
| FR-17 | see tasks | not run |
| FR-18 | see tasks | not run |
| FR-19 | see tasks | not run |
| FR-20 | see tasks | not run |
| FR-21 | see tasks | not run |
| FR-22 | see tasks | not run |
| FR-23 | see tasks | not run |
| FR-24 | see tasks | not run |
| FR-25 | see tasks | not run |
| NFR-1 | Manual check on Windows, macOS, Linux and the browser preview | not run |
