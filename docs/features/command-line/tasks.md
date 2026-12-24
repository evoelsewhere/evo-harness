# Command line — Tasks

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Plan | [plan.md](plan.md) |
| Updated | 2026-12-23 |

Gate: `.proof/contract.toml`, frozen with `proof start` before the first line of
code. Tests use a scripted model on 127.0.0.1 and an agent folder of their own.

## Review focus

What the spec implies and a person will meet first:

1. `evo` run by a tool of `evo` acts as a client, not an engine (T3).
2. A task from a pipe with Windows line ends or a byte order mark (T4).
3. Text typed before an approval question does not answer it (T5).
4. Settings that cannot be read stop the start (T2).
5. The engine ends in the middle of a turn: an error, not a hang (T4).

## 1. Phases

### Phase 1 — Engine link and `evo run`

Done when: US-1 passes against the scripted model.

- [x] T1 [FR-2] Crate, arguments, test support with the scripted model — `crates/evo-cli/tests/support/mod.rs`
- [x] T2 [FR-9, NFR-4] Saved settings as engine arguments — `crates/evo-cli/src/settings.rs`
- [x] T3 [FR-1, NFR-3] Start, request, stop, end with the client — `crates/evo-cli/src/engine.rs`
- [x] T4 [FR-2, FR-3, FR-4, FR-8] One turn and its result — `crates/evo-cli/src/turn.rs`

### Phase 2 — Chat, sessions, information

Done when: US-2 to US-4 pass.

- [x] T5 [FR-4, FR-5, NFR-2, NFR-5] Approvals, questions, clean text — `crates/evo-cli/src/dialog.rs`, `crates/evo-cli/src/text.rs`
- [x] T6 [FR-5] Chat loop — `crates/evo-cli/src/chat.rs`
- [x] T7 [FR-6, FR-7] Sessions, models, providers, tools, prompt, doctor — `crates/evo-cli/src/info.rs`

### Phase 3 — Parity and documentation

Done when: `proof verify` says Verified.

- [x] T8 [FR-1] Tools and prompt equal the engine's — `crates/evo-cli/tests/parity.rs`
- [x] T9 Skill, README, ADD, `AGENTS.md`, catalogue — `crates/evo-cli/SKILL.md`, `crates/evo-cli/README.md`

### Phase 4 — Login, agents, worktrees

Done when: US-5 to US-7 pass and `proof verify` says Verified.

- [x] T10 [FR-11, FR-12, FR-13] Login and logout — `crates/evo-cli/src/login.rs`, `crates/evo-cli/tests/login.rs`
- [x] T11 [FR-14, FR-15] Agents, skills, hooks, subagents — `crates/evo-cli/src/agents.rs`, `crates/evo-cli/tests/agents.rs`
- [x] T12 [FR-16, FR-17, NFR-6] Worktrees — `crates/evo-cli/src/worktree.rs`, `crates/evo-cli/tests/worktrees.rs`

### Phase 5 — Connectors

Done when: US-8 passes and `proof verify` says Verified.

- [x] T13 [FR-19, FR-20, FR-21] Connector tools in a session — `crates/evo-cli/src/connectors.rs`
- [x] T14 [FR-22] `evo mcp` — `crates/evo-cli/src/mcp.rs`, `crates/evo-cli/tests/connectors.rs`

### Phase 6 — The look in a terminal

Done when: US-9 passes, real sessions were looked at in a console, and
`proof verify` says Verified.

- [x] T15 [FR-23] Styles, the moving line, results — `crates/evo-cli/src/ui.rs`, `crates/evo-cli/src/turn.rs`
- [x] T16 [FR-24] Markdown and `evo-ui` — `crates/evo-cli/src/markdown.rs`
- [x] T17 [FR-25, FR-26] Changes in questions, lists in the chat — `crates/evo-cli/src/dialog.rs`, `crates/evo-cli/src/chat.rs`

### Phase 7 — The input box and the app's theme

Done when: US-10 passes, real sessions were looked at in a console, and
`proof verify` says Verified.

- [x] T18 [FR-29] The app's palettes, code colours — `crates/evo-cli/src/theme.rs`, `crates/evo-cli/src/highlight.rs`
- [x] T19 [FR-27, FR-28] The area at the bottom — `crates/evo-cli/src/pane.rs`, `crates/evo-cli/src/editor.rs`
- [x] T20 [FR-30] Limits and clean ends for connectors — `crates/evo-cli/src/connectors.rs`, `crates/evo-cli/src/mcp.rs`

### Phase 8 — What the engine has and `evo` lacked

Done when: US-11 and US-12 pass, a real model was used, and `proof verify`
says Verified.

- [x] T21 [FR-31, FR-32, FR-33] In the chat — `crates/evo-cli/src/session.rs`, `chat.rs`, `pane.rs`
- [x] T22 [FR-34] Pictures — `crates/evo-cli/src/images.rs`
- [x] T23 [FR-35, FR-37] What the app's pages manage — `crates/evo-cli/src/manage.rs`
- [x] T24 [FR-36] Plugins — `crates/evo-cli/src/plugins.rs`
- [x] T25 [FR-38, FR-39] Commits, sessions, flags — `crates/evo-cli/src/commit.rs`, `info.rs`, `cli.rs`

### Phase 9 — Backup models, Linux and macOS

Done when: US-13 passes, `.github/workflows/cli.yml` is green on both systems,
and `proof verify` says Verified.

- [x] T26 [FR-40] Backup models — `crates/evo-cli/src/fallback.rs`, `prefs.rs`, `turn.rs`
- [x] T27 [FR-41] The key page — `crates/evo-cli/src/login.rs`
- [x] T28 Tests on Linux and macOS — `.github/workflows/cli.yml`

### Phase 10 — In releases

Done when: a manual run of the workflow has an `evo` archive for each system.

- [ ] T29 [FR-42] Package `evo` — `.github/workflows/desktop-packages.yml`, `crates/evo-cli/src/cli.rs`

## 2. Verification

| Requirement | Test or check | Result |
| --- | --- | --- |
| FR-1 | `cargo test -p evo-cli --test parity` | passed (2026-12-23) |
| FR-2, FR-3 | `run_*`, `an_empty_task_is_wrong_usage`, `every_end_has_its_exit_code` | passed (2026-12-23) |
| FR-4 | `unattended_edits_are_refused_with_their_own_exit_code`, `an_approval_nobody_answers_counts_as_refused`, `approval_auto_allows_edits`, `the_apps_saved_approval_mode_is_not_used` | passed (2026-12-23) |
| FR-5 | `chat_*` | passed (2026-12-23) |
| FR-6 | `a_session_is_listed_shown_and_resumed`, `an_id_must_name_one_session`, `ephemeral_leaves_no_session`, `a_session_resumed_from_another_folder_keeps_its_messages_and_folder` | passed (2026-12-23) |
| FR-7 | `models_and_providers_come_from_the_engine`, `doctor_tells_a_working_setup_from_a_broken_one` | passed (2026-12-23) |
| FR-8 | `run_json_is_one_value_with_the_result`, `errors_are_json_too` | passed (2026-12-23) |
| FR-9, NFR-4 | `denied_files_stay_unread_by_default_and_as_saved`, `unreadable_settings_stop_the_start`, `settings::tests` | passed (2026-12-23) |
| FR-10, FR-12 | Ctrl+C in a run, the chat and a sign-in, and a typed key, in a real Windows console driven by a script | passed on Windows (2026-12-23) |
| FR-11, FR-12 | `cargo test -p evo-cli --test login`; no real provider was signed in to | passed (2026-12-23) |
| FR-13 | `a_piped_key_connects_and_logout_forgets_it`, `logout_says_when_the_environment_still_connects` | passed (2026-12-23) |
| FR-14, FR-15 | `cargo test -p evo-cli --test agents` | passed (2026-12-23) |
| FR-16, FR-17, NFR-6 | `cargo test -p evo-cli --test worktrees` | passed (2026-12-23) |
| FR-18 | `a_model_nobody_chose_is_told_until_one_is_saved` | passed (2026-12-23) |
| FR-19 to FR-22 | `cargo test -p evo-cli --test connectors`, with a real stdio server and a scripted HTTP one with a sign-in; a real model with a public server | passed (2026-12-23) |
| FR-23, FR-24 | `a_terminal_gets_a_look_and_nothing_else_does`, `ui::tests`, `markdown::tests`; real sessions looked at in a Windows console | passed on Windows (2026-12-23) |
| FR-25, FR-26 | `a_question_about_a_file_shows_what_changes`, `a_model_is_picked_by_a_part_of_its_name` | passed (2026-12-23) |
| FR-27, FR-28 | `pane::tests`, `editor::tests`; a real chat driven by keys and looked at in a Windows console | passed on Windows (2026-12-23) |
| FR-29 | `theme::tests::the_colours_are_the_apps` reads the app's own files | passed (2026-12-23) |
| FR-30 | by hand: a server that never answers `tools/list`, `evo mcp list` ended after 65 s | passed (2026-12-23) |
| FR-31, FR-32, FR-34 | `cargo test -p evo-cli --test session` | passed (2026-12-23) |
| FR-33 | `pane::tests::tab_tells_a_working_agent`; a real chat | passed (2026-12-23) |
| FR-35 to FR-39 | `cargo test -p evo-cli --test manage` | passed (2026-12-23) |
| NFR-1 | `proof verify`, check `engine-untouched` | see `.proof` |
| NFR-2 | `control_codes_from_the_model_do_not_reach_the_terminal` | passed (2026-12-23) |
| NFR-3 | `the_engine_ends_with_evo`, `an_engine_that_ends_early_is_an_error_not_a_hang` | passed on Windows (2026-12-23) |
| NFR-5 | `text_typed_ahead_never_answers_a_question`, `every_question_ignores_what_was_typed_before_it` | passed (2026-12-23) |

## 3. Next phases

Not specified yet. ADR 0031 changes with E.
From read-only research on 2026-12-23:

| Phase | What | Where it is today |
| --- | --- | --- |
| D | Several accounts per provider, and switching | `auth.json` keeps one credential per provider: needs a storage change in the engine |
| E | The person's Chrome | the desktop shell only; needs a secured way into the running app |
