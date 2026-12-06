# Model speed modes — Tasks

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Plan | [plan.md](plan.md) |
| Updated | 2026-12-06 |

## 1. Phases

### Phase 1 — Modes on the model

Done when: a models.dev model's modes reach `Model.modes`, and
`with_mode` produces a model whose requests carry the mode and whose cost
uses its rates, in every adapter.

- [x] T1 [FR-1] Test: parsing `experimental.modes` gives name, body, headers and rates — `crates/evo-runtime/src/models_dev.rs` — check: `cargo test -p evo-runtime modes`
- [x] T2 [FR-1] Parse modes into `DevModel` and copy them in `build_model` — `models_dev.rs`, `provider_catalog.rs` — check: T1
- [x] T3 [FR-3, FR-4] Test: `Model::with_mode` deep-merges body, adds headers (never auth headers), replaces rates when given — `crates/evo-ai/src/model.rs` — check: `cargo test -p evo-ai with_mode`
- [x] T4 [FR-3, FR-4] `ModelMode`, `Model.modes`, `Model.mode`, `with_mode`, a shared deep merge — `crates/evo-ai/src/model.rs` — check: T3
- [x] T5 [FR-3] Test then change: every adapter deep-merges `sampling_params` (Anthropic applies them) — `crates/evo-ai/src/providers/*` — check: a test per adapter that a nested mode field keeps the existing object's other keys

### Phase 2 — Choosing a mode

Done when: `set_model` with a mode changes the next request and survives a
restart of the chat; switching model resets it.

- [ ] T6 [FR-2, FR-5] Test then change: `set_model {mode}` applies `with_mode`, refuses an unknown mode, drops a mode the new model lacks — `crates/evo-engine/src/modes.rs` — check: `cargo test -p evo-engine set_model_mode`
- [ ] T7 [FR-2] `ModelChangeEntry.mode` written and re-applied on restore — `crates/evo-harness/src/session/types.rs`, restore path — check: a restore test
- [ ] T8 [FR-2] Descriptors carry `modes` and `mode` — `crates/evo-engine/src/rpc/protocol.rs` — check: descriptor test

### Phase 3 — The picker

Done when: the speed choice shows only for models with modes and new chats
start at Standard.

- [ ] T9 [FR-2] `ModelDescriptor.modes`/`.mode`, store action `setMode` — `apps/desktop/src/engine/protocol.ts`, `stores/engine-store.ts` — check: `bun run typecheck`
- [ ] T10 [FR-2, FR-5] Speed choice in the model picker and the Mates picker — `components/ai-elements/model-selector.tsx`, `features/mates/model-picker.tsx`; UI map in `apps/desktop/README.md` — check: manual check in the running app

## 2. Verification

| Requirement | Test or check | Result |
| --- | --- | --- |
| FR-1 | T1 | not run |
| FR-2 | T6, T7, T8, manual check (T10) | not run |
| FR-3 | T3, T5 | not run |
| FR-4 | T3 | not run |
| FR-5 | T6, manual check (T10) | not run |
| NFR-1 | review: no mode or provider names in code | not run |
