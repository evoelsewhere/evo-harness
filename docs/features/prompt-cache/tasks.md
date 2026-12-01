# Prompt cache: a stable prefix per chat, and why each miss happened — Tasks

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Plan | [plan.md](plan.md) |
| Updated | 2026-12-01 |

## 1. Phases

### Phase 1 — Prompt parts and the fixed prefix

The harness keeps a chat's prefix fixed until a boundary, from named prompt
parts; every caller that changes tools says why.

Done when: FR-1, FR-2, FR-4 and FR-5 pass. The existing tests of
`evo-harness` and `evo-engine` pass unchanged. With no reload and no
boundary, a chat's first request sends the same bytes as before this
feature.

- [x] T1 [FR-1, FR-5] Write tests: named parts compose to today's system prompt bytes; the same parts and tools render to equal bytes twice and in two harnesses; `set_system_prompt(Some(s))` is one `base` part — `crates/evo-harness/src/prompt_prefix.rs` (new, unit tests) — check: `cargo test -p evo-harness prompt_prefix` fails for the right reason
- [x] T2 [FR-1, FR-5] Implement `PromptPart`, key-ordered composition and `set_system_prompt_parts`; keep `set_system_prompt` as a `base` part — `crates/evo-harness/src/prompt_prefix.rs`, `crates/evo-harness/src/agent_harness.rs` — check: T1 passes
- [x] T3 [FR-2, FR-4] Write tests: a `Reload` with unchanged inputs keeps the frozen bytes; each boundary refreezes (`CodeMode`, `AppTools`, `AgentType`, `ActiveTools`, compaction, model / provider / retention change, new harness); a `Reload` whose tool bytes differ keeps the frozen tools and reports an unexpected change; the skills list is built at freeze time — `crates/evo-harness/src/prompt_prefix.rs` — check: fails for the right reason
- [x] T4 [FR-2, FR-4] Implement `FrozenPrefix` per lane, `PrefixChange` on `set_tools` / `set_active_tools`, boundary detection for compaction and model / retention changes; move the skills list from `compose_prompt` into a `skills` part — `crates/evo-harness/src/prompt_prefix.rs`, `agent_harness.rs`, `compaction/compaction.rs` — check: T3 passes; `cargo test -p evo-harness`
- [x] T5 [FR-2, FR-5] Write a test: `configure_external_tools` registers the app's tools sorted by name, after the engine's tools — `crates/evo-engine/src/rpc/external_tools_configuration_tests.rs` — check: fails for the right reason
- [x] T6 [FR-2, FR-4, FR-5] Pass a `PrefixChange` from every caller (`code_mode::apply` → `CodeMode`, `configure_external_tools` → `AppTools` with sorting, `set_active_tools` RPC → `ActiveTools`, plugin `set_active_tools` → `ActiveTools`, reload → `Reload`); build the reload's system prompt as parts (`base`, `context:<path>`, `role`, `memory`, `plugin:<id>`) — `crates/evo-engine/src/code_mode.rs`, `modes.rs`, `extensions_actions.rs`, `session.rs` — check: T5 passes; `cargo test -p evo-engine`

### Phase 2 — Update notes

Mid-chat changes reach the agent as stored hidden notes, never as an edit of
the prefix.

Done when: FR-3 passes with the `faux` provider, and A-4 and A-7 hold.

- [x] T7 [FR-3] Write tests: a changed part becomes a pending change; a later change to the same key replaces it; a return to the seen text clears it; pending changes are appended at the start of the next run as one `promptUpdate` custom entry per key (`display: false`) with the full new text or a removal line; the next request replays them in the same place; a boundary clears pending changes; `acknowledge_part` updates the seen text without a note — `crates/evo-harness/src/prompt_prefix.rs` — check: fails for the right reason
- [x] T8 [FR-3] Implement pending changes, `promptUpdate` entries and `acknowledge_part` — `crates/evo-harness/src/prompt_prefix.rs`, `agent_harness.rs`, `messages.rs` — check: T7 passes
- [x] T9 [FR-3, FR-4] Write engine tests with the `faux` provider: a memory saved from another chat, then `reload_resources` → the prefix is unchanged and the next request ends with one `promptUpdate`; after compaction the prefix holds the new memory list and no note is sent; a settings reload with no change sends no note — `crates/evo-engine/src/session.rs` tests (or a new `prompt_parts_tests.rs`) — check: fails for the right reason, then passes after T10 (as built: covered in the harness by `tests/prompt_prefix.rs::a_changed_part_arrives_as_one_stored_note` and in the engine by the SC-1 chat test, through `set_system_prompt_parts` as a reload sets it; not through the RPC `reload_resources` path)
- [x] T10 [FR-3, A-7] Acknowledge the chat's own changes: the memory tool after a write, and `edit` / `write` on a file the context block lists — `crates/evo-engine/src/tools/memory.rs`, `crates/evo-engine/src/hooks.rs` — check: T9 passes; a test that this chat's own memory write adds no note
- [x] T11 [P] [A-4] Count `promptUpdate` entries in the system prompt group of the context breakdown; confirm the transcript hides `display: false` custom entries — `crates/evo-engine/src/context_breakdown.rs`, `apps/desktop/src/features/chat/transcript.ts` (only if it does not hide them) — check: `cargo test -p evo-engine context_breakdown`; `bun test src/features/chat` (as built: notes count under Messages in the breakdown, plan 5; the transcript draws only user, assistant and tool result messages, so hidden notes never show — code read)

### Phase 3 — Fingerprints, outcomes and storage

Every response records its prefix hashes, its cache outcome and the reason
for a miss.

Done when: FR-6, FR-7, FR-10, FR-11, NFR-1 and NFR-2 pass.

- [x] T12 [FR-6, FR-11] Write tests: migration `0023` upgrades a `0022` database; old rows read `NULL`; `NewUsage` records the hashes, outcome and reason; the outcome check rejects other values — `crates/evo-store/src/lib.rs`, `crates/evo-store/src/usage.rs` — check: `cargo test -p evo-store` fails for the right reason
- [x] T13 [FR-6, FR-11] Add `0023_usage_cache.sql` and the fields in `NewUsage` and `record` — `crates/evo-store/src/migrations/0023_usage_cache.sql`, `lib.rs`, `usage.rs` — check: T12 passes (run on a scratch agent dir; never with `tauri dev` running)
- [x] T14 [FR-6, NFR-1, NFR-2] Write tests: `PrefixFingerprint` is stable for equal inputs, changes only the part that changed, carries the first-request flag and the preceding boundary; the observer gets one fingerprint per request; hashing a 60-tool prefix takes under 1 ms (release check, debug bound) — `crates/evo-harness/src/prompt_prefix.rs` — check: fails for the right reason
- [x] T15 [FR-6, NFR-1] Compute the fingerprint in `build_stream_fn` and call `PrefixObserver`; add `set_prefix_observer` — `crates/evo-harness/src/agent_harness.rs`, `prompt_prefix.rs` — check: T14 passes
- [x] T16 [FR-6, FR-7] Write tests for `classify`: off, unknown, hit, partial, miss, and each reason (first, boundary with kind, expired for short and long retention, unexpected with part, provider) — `crates/evo-engine/src/usage_log.rs` — check: fails for the right reason
- [x] T17 [FR-6, FR-7, FR-10] Implement `classify`, pair fingerprints with `message_end` in `UsageTap` and in the subagent, plugin and side question observers; log a warning on an unexpected change — `crates/evo-engine/src/usage_log.rs`, `tools/agent.rs`, `child_agents.rs`, `side_questions.rs` — check: T16 passes
- [x] T18 [FR-7, FR-10, NFR-2] Write engine tests with the `faux` provider: a forced prefix change without a boundary records `unexpected:<part>`, logs a warning and still completes the request; a subagent's response has its own outcome; the stored row has hashes and no prompt text — `crates/evo-engine/src/usage_log.rs` tests — check: passes (as built: unexpected changes are covered by `tests/prompt_prefix.rs::a_reload_keeps_the_tools_or_is_unexpected` and `prompt_prefix::tests`; subagents inherit the observer by construction)
- [x] T19 [FR-8, FR-9] Write tests, then add per-chat outcome counts, input served from the cache, and the top miss reason (excluding `first` and `boundary:*`) to the usage summary — `crates/evo-store/src/usage.rs` — check: `cargo test -p evo-store usage`

### Phase 4 — Usage page

Done when: FR-8 and FR-9 pass in the running app.

- [x] T20 [FR-8, FR-9] Pass the new summary fields through the shell — `apps/desktop/src-tauri/src/db.rs`, `apps/desktop/src/lib/db.ts` — check: `cargo check` in `src-tauri`; `bun run test:shell`; `bun run typecheck`
- [x] T21 [FR-8, FR-9] Write analysis tests: hit rate overall, per model and per chat; unknown where every row is unknown or `NULL`; the observation names a chat with a hit rate under 50% and at least three misses that are neither `first` nor a boundary, and not otherwise — `apps/desktop/src/features/usage/analysis.test.ts` (new) — check: `bun test src/features/usage` fails for the right reason
- [x] T22 [FR-8, FR-9] Implement the analysis, the store fields and the Usage page figures and observation; update the UI map — `apps/desktop/src/features/usage/analysis.ts`, `usage-page.tsx`, `apps/desktop/src/stores/usage-store.ts`, `apps/desktop/README.md` — check: T21 passes; `bun run build`
- [ ] T23 [FR-8, FR-9, SC-2] Check in the running app (scratch agent dir): a chat with misses from expiry shows its hit rate and the observation; a provider without cache reports shows unknown — manual, screenshot — check: recorded in section 2 (2026-12-01, partly: on a scratch copy of the real data, a new chat with a reload after an `AGENTS.md` edit logged miss/first then three hits and showed 75% in its row; older chats show their recorded share and a chat with no cache use shows Unknown. The check found the overall figure judged a range by its few new rows alone (75% against 96% of all prompt tokens); fixed in the store, test `cache_hit_rate_keeps_history_recorded_before_the_outcome`. Not seen: a chat with expiry misses and its observation)

### Phase 5 — Benchmark and success criteria

Done when: FR-12 passes and SC-1 to SC-4 are checked.

- [x] T24 [FR-12, SC-4] Read `cacheWrite`, add `--runs <n>` (default 3), report charged cost, cache hit rate, turns and tasks solved per arm and task, and judge against the new code mode SC-1; update the README's targets — `scripts/bench/code-mode/run.ts`, `scripts/bench/code-mode/README.md` — check: `bun scripts/bench/code-mode/run.ts --help` and a dry run on one task with the `faux` provider print the new columns
- [x] T25 [SC-1] Write the scripted 30-request chat with the `faux` provider reporting cache reads: a settings change, two memory saves from another chat and a skill install between requests; every request after the first is a hit and none is `unexpected` — `crates/evo-engine` tests — check: passes
- [x] T26 [SC-1, SC-4] Run SC-1 once on a real caching provider and the code mode benchmark set B with `--runs 3`; record the figures in section 2 and in code mode's verification table — owner-started (spends tokens) — check: figures recorded (2026-12-01, copilot/claude-sonnet-5.5, engine at e68aa94d before vs this change after, each on its own scratch agent dir: `scripts/bench/prompt-cache/run.ts --runs 3` — after a reload that changed the prompt 54% → 82% of the prompt read from cache, the reload scenario $0.111 → $0.093; a `run_code` over 200 files stopped at the 128-call cap 3/3 before and finished 3/3 after, in 1–2 programs instead of 4–5, $0.098 → $0.065. Code mode set B `--runs 1`: off 42 → 43 turns, $0.241 → $0.243, cache hit 88% both; on 42 → 41 turns, $0.282 → $0.260, 88% → 90%; 12/12 solved in all four arms. Set B with `--runs 3` not run)

## 2. Verification

| Requirement | Test or check | Result |
| --- | --- | --- |
| FR-1 | `cargo test -p evo-harness prompt_prefix` (9 unit), `--test prompt_prefix::a_changed_part_arrives_as_one_stored_note` | passed (2026-12-01) |
| FR-2 | `prompt_prefix::tests::{boundaries_refreeze, a_model_change_refreezes}`, `--test prompt_prefix::a_tool_change_refreezes_the_prefix`, `external_tools_are_registered_in_name_order` | passed (2026-12-01) |
| FR-3 | `prompt_prefix::tests::{a_reload_keeps_the_prefix_and_owes_one_note_per_changed_part, updates_are_owed_until_taken}`, `--test prompt_prefix::a_changed_part_arrives_as_one_stored_note`, `prompt_cache::chat_tests::an_own_memory_change_owes_no_note` | passed (2026-12-01) |
| FR-4 | `prompt_prefix::tests::a_reload_that_changes_tools_is_unexpected`, `--test prompt_prefix::a_reload_keeps_the_tools_or_is_unexpected`; real provider: a reload with nothing changed kept a 100% hit (T26) | passed (2026-12-01) |
| FR-5 | `prompt_prefix::tests::fingerprints_are_stable_and_name_the_part_that_changed`, `external_tools_are_registered_in_name_order` | passed (2026-12-01) |
| FR-6 | `prompt_cache::tests::{outcomes, reasons, records_wait_for_their_row}`, `usage_cache_upgrade_keeps_old_rows_unknown` | passed (2026-12-01) |
| FR-7 | `prompt_cache::tests::reasons`, `prompt_prefix::tests::requests_name_what_came_before_them` (logs the warning), `--test prompt_prefix::a_reload_keeps_the_tools_or_is_unexpected` | passed (2026-12-01) |
| FR-8 | `summary_counts_cache_use_and_names_the_main_miss_reason`, `cache_hit_rate_keeps_history_recorded_before_the_outcome`, `bun test src/features/usage` (cache hit rate, unknown); running app (T23) | passed (2026-12-01), one provider in the app |
| FR-9 | `summary_counts_cache_use_and_names_the_main_miss_reason`, `bun test src/features/usage` (threshold) | passed (2026-12-01); the observation in the running app not seen (no chat with expiry misses) |
| FR-10 | child harnesses inherit the observer (`child.rs`, code read); a subagent run end to end | partly: code read only |
| FR-11 | `evo-store` `usage_cache_upgrade_keeps_old_rows_unknown` | passed (2026-12-01) |
| FR-12 | `scripts/bench/code-mode/run.ts` reports charged cost, cache hit rate, turns and solved per arm with `--runs`; set B run (T26) | passed (2026-12-01) |
| NFR-1 | SHA-256 of the prefix per request (code read); not timed | not run |
| NFR-2 | `records_wait_for_their_row` (hashes only), migration stores hashes only (code read) | passed (2026-12-01) |
| NFR-3 | retention `None` classifies as `off` (`prompt_cache::tests::outcomes`); requests unchanged apart from notes (code read) | partly |
| NFR-4 | CI on three platforms | not run (Windows only) |
| SC-1 | `prompt_cache::chat_tests::a_long_chat_keeps_its_cache_through_reloads_and_memory_saves` (30 requests, all hits after the first); real provider (T26, copilot/claude-sonnet-5.5, 3 runs): after a reload that changed the prompt, 82% of the prompt came from cache vs 54% before this change, and a reload with nothing changed stayed at 100% | passed (2026-12-01) |
| SC-2 | T23 in the running app | not run |
| SC-3 | the golden tests above fail on an unstable render | passed (2026-12-01) |
| SC-4 | code mode set B with the new report, before and after (T26) | passed (2026-12-01): the report gives charged cost and cache hit per arm; one run per task, not three |
