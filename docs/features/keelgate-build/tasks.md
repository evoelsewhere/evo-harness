# Keelgate build (`evo-keelgate`) — Tasks

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Plan | [plan.md](plan.md) |
| Updated | 2026-12-26 |

## 1. Phases

### Phase 1 — The program

Done when: its tests pass in CI.

- [x] T1 [FR-1 to FR-7, NFR-1] Tests of the program — `crates/evo-cli/tests/keelgate.rs`
- [x] T2 [FR-2 to FR-6, NFR-3] Features, the fixed profile, the empty modules — `crates/evo-engine/`, `crates/evo-extensions/`
- [x] T3 [FR-1] The program — `crates/evo-cli/src/keelgate.rs`, `src/keelgate/`

### Phase 2 — Packages

Done when: both packages work in `alpine`.

- [x] T4 [FR-8, NFR-3] Workflow and its check in a container — `.github/workflows/keelgate-build.yml`, `.github/scripts/keelgate_smoke.py`

### Phase 3 — With the ACP changes

Done when: the first release is out.

- [x] T5 [FR-4] After the ACP changes for keelgate: offer no other mode, and no sign-in — `crates/evo-cli/src/acp/`
- [x] T6 [FR-6, FR-10] Commands fail without `EVO_SHELL_PATH`; sessions go on; slow tools — `crates/evo-cli/src/keelgate.rs`, `crates/evo-cli/tests/keelgate.rs`
- [x] T7 [FR-9] The first release, `keelgate-v0.1.0`

### Phase 4 — As the other harnesses in keelgate

Done when: its tests pass in CI.

- [x] T8 [FR-11, FR-12] Hooks — `crates/evo-hooks/`, `crates/evo-engine/src/hooks/`, `modes/prompt.rs`, `tools/agent.rs`, `crates/evo-harness/`
- [x] T9 [FR-13] The text of a repository — `crates/evo-engine/src/repository.rs`, `session/`
- [x] T10 [FR-14] The limits of an agent file — `crates/evo-engine/src/agents.rs`, `tools/agent.rs`

### Phase 5 — Code mode

Done when: its tests pass in CI and a release has it.

- [x] T11 [FR-15] Code mode in this build, always on — `crates/evo-engine/src/code_mode.rs`, `absent.rs`, `keelgate.rs`, `tools/code/`
- [x] T12 [FR-16, FR-17] The interpreter in a process of its own — `crates/evo-engine/src/tools/code/process.rs`, `runtime.rs`
- [x] T13 [FR-17] What a program gets of a result — `crates/evo-engine/src/tools/code/bridge.rs`
- [x] T14 [FR-18] The calls of a program for the client — `crates/evo-engine/src/nested_calls.rs`, `crates/evo-cli/src/acp/translate.rs`
- [x] T15 [FR-8, NFR-3] The workflow and its container check — `.github/`
- [ ] T16 [FR-9] A release with it

## 2. Verification

| Requirement | Test or check | Result |
| --- | --- | --- |
| FR-1 to FR-7, FR-10 to FR-14, NFR-1 | `cargo test … --test keelgate` | 26 passed, Linux x64 in CI and Intel macOS, 2026-12-26 |
| FR-3, that the workspace of the test is hostile | the same files with `evo` 4.21.1: the hooks ran, the library was opened, and the model was told of the skill, the agent type, `SYSTEM.md` and `AGENTS.md` | by hand, macOS, 2026-12-25 |
| FR-8, NFR-3 | `keelgate-build.yml`: both packages, each with a turn in `alpine:3.22` | passed, 2026-12-26 |
| FR-9 | the release `keelgate-v0.1.0`: both packages and the sums, which match; the latest release is still the app's | passed, 2026-12-26 |
| NFR-2 | `cargo test --workspace` with the default features | 3618 passed, 14 ignored, Linux, 2026-12-26 |
| HTTPS and DNS from the static program | a turn against `https://example.com` in `alpine:3.22`: its HTTP answer came back | by hand, x64, 2026-12-26 |
| SC-1 | a real task in keelgate | not run |
| FR-2 to FR-7, FR-10 to FR-18, NFR-1, with code mode | `cargo test … --bin evo-keelgate --test keelgate` | 95 and 35 passed, Intel macOS; 35 passed, Linux x64 (Debian, glibc, as another user than root), 2026-12-26. On Linux `a_cancel_ends_a_program_and_its_calls` also looks at the process: empty environment, its limits, the system call filter |
| FR-8, with code mode | the x64 package's program, built in `rust:1.96.0-alpine`: a program with `read`, `write` and `bash` in `alpine:3.22`, started by `keelgate-session-runner` with Landlock enforced; 300 starts of the interpreter, ten at a time, without a failure | passed by hand, 2026-12-26. arm64: the system call filter compiles; the package is not built, CI does |
| NFR-2, with code mode | the engine's tests of code mode, hooks, RPC and mesh, `evo-agent`, `evo-protocol`, `evo-extensions`, `evo-cli` (`--bin evo --test acp`), default features | passed, Intel macOS, 2026-12-26; the whole workspace not run |

## 3. Measurements

2026-12-26, against `evo` 4.21.1. The prompt is what a scripted model received in
an ACP session, as JSON.

| | `evo` | `evo` with what keelgate does not need switched off | `evo-keelgate` |
| --- | --- | --- | --- |
| program, Linux x64 | 93.6 MB (75.3 MB without its symbol tables) | the same | 37.8 MB |
| program, Linux arm64 | not released | | 31.4 MB |
| package, Linux x64 | 32.6 MB | the same | 16.5 MB |
| system prompt | 10,030 bytes | 6,374 bytes | 1,416 bytes |
| tools | 21, 21,112 bytes | 7, 9,456 bytes | 8, 9,839 bytes |

With code mode, 2026-12-26, both built the same way (`rust:1.96.0-alpine`, x64):

| | before | with `run_code` |
| --- | --- | --- |
| program | 38,106,544 bytes | 40,019,888 bytes (+1.9 MB, 5%) |
| package | 16,664,055 bytes | 17,567,717 bytes (+0.9 MB, 5%) |
| tools as the model gets them | 9,839 bytes | 12,889 bytes |
| system prompt | 1,416 bytes | about 2,000 bytes |

A small program takes less than 50 ms with the start of its process, and 1.4 MB more
at the peak of the container.

Memory of the x64 program in `alpine:3.22`, one session: 25 MB for the whole
container when idle, 48 MB at most, with two subagents or large results.
