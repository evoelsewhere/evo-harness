# Evo in other apps (ACP) — Tasks

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Plan | [plan.md](plan.md) |
| Updated | 2026-12-26 |

Tasks with [P] are done by OpenCode agents at the same time, one file each.

## 1. Phases

### Phase 1 — Skeleton

Done when: it compiles, and `proof start` froze the checklist.

- [x] T1 [FR-1, FR-2] Dependency, `evo acp`, the modules with the signatures of plan 3.3 — `crates/evo-cli/src/acp/mod.rs`, `cli.rs`, `Cargo.toml`
- [x] T2 Checklist: all checks from before, unit and end-to-end tests of ACP, no other crate changed — `.proof/contract.toml`

### Phase 2 — Parts, at the same time

Done when: each part's unit tests pass.

- [x] T3 [P] [FR-4] Engine messages to updates — `crates/evo-cli/src/acp/translate.rs` — check: a test per row of plan 3.4; diffs of an edit, a new file and an overwritten one, with absolute paths; two connector calls of the same tool
- [x] T4 [P] [FR-6] Questions and outcomes — `crates/evo-cli/src/acp/permission.rs` — check: every choice of the engine, cancelled, unknown id, no answer
- [x] T5 [P] [FR-3] Prompt blocks — `crates/evo-cli/src/acp/content.rs` — check: text, link, embedded text, picture, too large a picture
- [x] T6 [P] [US-1 to US-3] A test client on the scripted model, and tests that fail for now — `crates/evo-cli/tests/acp.rs`

### Phase 3 — Slice 1 works

Done when: T6's tests pass, `proof verify` says Verified, and a real editor did
the task of the success criteria.

- [x] T7 [FR-2, FR-3, FR-5, NFR-1, NFR-3] Sessions, turns, cancel, end — `crates/evo-cli/src/acp/session.rs`, `mod.rs` — check: two sessions at once; a cancel while idle, during a question, with an answer at the same moment, and while only background agents work; no process left after the input closes, also with a server that does not end; each line of the output is a protocol message
- [x] T8 [FR-7, FR-10] Options and backup models — `crates/evo-cli/src/acp/session.rs`
- [x] T9 [FR-8] Sign-in — `crates/evo-cli/src/acp/mod.rs`, `cli.rs` — check: without a model the client gets `auth_required`
- [x] T10 [FR-9] The client's servers — `crates/evo-cli/src/connectors.rs` — check: with `echo_server`; `mcp.json` is unchanged
- [x] T11 Review by two OpenCode agents; a failing test for each real finding, then the fix
- [x] T12 How to set it up in Zed, JetBrains, Neovim and VS Code; ADR 0032 — `crates/evo-cli/README.md`, `docs/architecture/decisions/`

### Phase 4 — Slice 2

Done when: the registry's check passes on a released `evo`.

- [x] T13 [P] [FR-11] A session's messages as updates — `crates/evo-cli/src/acp/history.rs`
- [ ] T14 [P] [FR-12] Skills as commands — `crates/evo-cli/src/acp/commands.rs`
- [ ] T15 [FR-11, FR-12] Connect commands (`history.rs` is, with T18); list and delete without printing — `crates/evo-cli/src/acp/mod.rs`, `session.rs`, `info.rs`
- [ ] T16 [US-5] Entry and icon for the ACP registry, once a release has `evo acp`

### Phase 5 — Evo in a sandbox

Done when: the new tests of `tests/acp.rs` pass on Linux and macOS.

- [x] T17 [FR-13 to FR-19] Tests that fail for now — `crates/evo-cli/tests/acp.rs`, `tests/support/mod.rs`
- [x] T18 [FR-13] Resume and load — `crates/evo-cli/src/acp/mod.rs`, `history.rs`, `info.rs`
- [x] T19 [FR-14] Messages during a turn — `crates/evo-cli/src/acp/session.rs`, `mod.rs` — check: at 60 moments around the end of a turn; while only agents work; overtaken by a stop
- [x] T20 [FR-15] The shell — `crates/evo-tools/src/os_env.rs`, `crates/evo-engine/src/skill_runtime.rs` — check: `crates/evo-tools/tests/shell_path.rs`
- [x] T21 [FR-16] A folder that cannot be written — `crates/evo-engine/src/resource_management.rs`
- [x] T22 [FR-17, FR-18] Facts of calls and errors — `crates/evo-cli/src/acp/translate.rs`, `mod.rs`
- [x] T23 [FR-19] Slow connectors — `crates/evo-cli/src/acp/session.rs`, `connectors.rs` — check: `cargo test -p evo-cli --test acp slow -- --ignored`, over a minute
- [x] T24 [FR-20, FR-21] Subagents and retries — `crates/evo-cli/src/acp/work.rs`, `translate.rs`, `session.rs`
- [x] T25 [FR-22] Why a turn ended — `crates/evo-cli/src/acp/session.rs`
- [x] T26 [FR-23] Very many tools — `crates/evo-cli/src/connectors.rs`, `acp/translate.rs`, `acp/mod.rs`
- [x] T27 [FR-24] A test of three APIs in one configuration — `crates/evo-cli/tests/acp.rs`, `tests/support/mod.rs`
- [x] T28 [FR-25] Pictures of tools — `crates/evo-ai/src/providers/openai_completions.rs`, `crates/evo-cli/src/connectors.rs`
- [x] T29 [FR-20] Hooks that the turn waits for, from the engine's `hook_progress` — `crates/evo-cli/src/acp/work.rs`
- [x] T30 [FR-26] The calls of a program — `crates/evo-cli/src/acp/translate.rs`

## 2. Verification

| Requirement | Test or check | Result |
| --- | --- | --- |
| FR-1 to FR-10, NFR-1, NFR-3 | `cargo test -p evo-cli --test acp` | 19 passed, Windows, 2026-12-24 |
| FR-11 (list, delete), FR-12 | `cargo test -p evo-cli --test acp`, slice 2 | not run |
| FR-13 to FR-18 | `cargo test -p evo-cli --test acp` | 30 passed, Linux, 2026-12-25; macOS not run yet |
| FR-20 to FR-25 | `cargo test -p evo-cli --test acp` and `acp::work` | 36 passed, Linux, 2026-12-26; FR-24 also passed before the change |
| FR-19 | `cargo test -p evo-cli --test acp slow -- --ignored` | passed, Linux, 2026-12-26; without the change it fails after 60 s |
| FR-26 | `cargo test … --test keelgate program` ([keelgate build](../keelgate-build/tasks.md#2-verification)) | see there |
| FR-15 | `cargo test -p evo-tools --test shell_path` | passed, Linux and macOS, 2026-12-25 |
| FR-16 | `cargo test -p evo-engine --lib resource_management` | passed, Linux, 2026-12-25 |
| FR-4, FR-6, FR-3 | `cargo test -p evo-cli acp::` | 68 passed, Windows, 2026-12-24 |
| NFR-2 | `proof verify`, check `engine-untouched` | not run |
| Success criteria | a script as the client, with `mimo-v2.6-flash` and `-pro`: ask, edit as a diff, stop, switch model | passed, 2026-12-24 |
| Success criteria | by hand in an editor, with a real model | not run |
