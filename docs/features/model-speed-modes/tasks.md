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

- [x] T6 [FR-2, FR-5] Test then change: `set_model {mode}` applies `with_mode`, refuses an unknown mode, drops a mode the new model lacks — `crates/evo-engine/src/modes.rs` — check: `cargo test -p evo-engine set_model_mode`
- [x] T7 [FR-2] ~~`ModelChangeEntry.mode` written and re-applied on restore~~ The chat's mode lives where its thinking level does: the engine's lane model while it runs, and the desktop's deferred pick before it starts (see plan, as-built) — `apps/desktop/src/stores/engine-store.ts` — check: manual check in the running app
- [x] T8 [FR-2] Descriptors carry `modes` and `mode` — `crates/evo-engine/src/rpc/protocol.rs` — check: descriptor test

### Phase 3 — The picker

Done when: the speed choice shows only for models with modes and new chats
start at Standard.

- [x] T9 [FR-2] `ModelDescriptor.modes`/`.mode`, store action `setMode` — `apps/desktop/src/engine/protocol.ts`, `stores/engine-store.ts` — check: `bun run typecheck`
- [x] T10 [FR-2, FR-5] Speed choice in the model picker and the Mates picker — `components/ai-elements/model-selector.tsx`, `features/mates/model-picker.tsx`; UI map in `apps/desktop/README.md` — check: manual check in the running app

## 2. Verification

| Requirement | Test or check | Result |
| --- | --- | --- |
| FR-1 | T1 | passed (2026-12-06) |
| FR-2 | T6, T8; manual check in the running app (Speed submenu with Standard / Fast on Claude Opus 5.5) | passed (2026-12-06) |
| FR-3 | T3, T5 (`with_mode`, `a_mode_merges_into_the_request_without_dropping_fields`, `model_request_fields_reach_the_messages_body`) | passed (2026-12-06) |
| FR-4 | T3 | passed (2026-12-06) |
| FR-5 | T6; manual check: switching to Claude Opus 4.8 reset the mode to Standard | passed (2026-12-06) |
| NFR-1 | review: modes are read from models.dev only | passed (2026-12-06) |
