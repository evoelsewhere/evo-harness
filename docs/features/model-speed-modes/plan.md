# Model speed modes — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-12-06 |
| ADD sections | [Crate layers](../../architecture/README.md) |
| ADRs | none |

## 1. Context and constraints

- models.dev lists modes per model under `experimental.modes.<name>`:
  `provider.body` (fields merged into the request body), optional
  `provider.headers`, and optional `cost` (the same rate fields as the
  model's). Observed today (2026-12-06): `fast`
  (`service_tier: priority`; Anthropic `speed: fast`, sometimes with an
  `anthropic-beta` header), `flex` (`service_tier: flex`), `priority`,
  `ultrafast` (on Bedrock nested in `additionalModelRequestFields`) and
  `pro` (`reasoning: {mode: pro}`, no price).
- `crates/evo-runtime/src/models_dev.rs` parses models.dev into `DevModel`;
  `crates/evo-runtime/src/provider_catalog.rs` `build_model` turns it into
  an `evo_ai::Model`. `Model` already carries `sampling_params` (extra body
  fields) and `headers`; the Responses, Completions, Gemini and Bedrock
  adapters insert `sampling_params` as top-level keys (a shallow insert,
  which would replace a whole `reasoning` object), and the Anthropic
  adapter does not apply them at all.
- A chat's model is set with the `set_model` RPC
  (`crates/evo-engine/src/modes.rs` `rpc_set_model`) and persisted as a
  `model_change` session entry (`crates/evo-harness/src/session/types.rs`
  `ModelChangeEntry {provider, model_id}`); the desktop lists models from
  `model_descriptor` (`crates/evo-engine/src/rpc/protocol.rs`) and picks
  one in `apps/desktop/src/components/ai-elements/model-selector.tsx`.
- Cost is computed from `model.cost` (`evo-ai`
  `providers/anthropic/cost.rs` `calculate_cost`, used by every adapter).

## 2. Architecture check

| Rule | Result | Notes |
| --- | --- | --- |
| The engine owns agent logic; the shell relays and provides native features | ok | The engine applies the mode; the UI only offers the choice. |
| Layers point down; library crates stay free of engine/desktop concerns | ok | `evo-ai` learns a generic "mode" (body, headers, rates); no provider names. |
| Protocol changes update `evo-protocol`, the engine and the desktop together | ok | `set_model` gains an optional `mode`; model descriptors gain `modes` and `mode`. |
| Models come from models.dev; no hardcoded model facts | ok | Modes come only from models.dev (NFR-1). |
| Real engine in the app; settings and credentials reload live | ok | No restart: a mode is part of the chat's model. |
| Untrusted input stays untrusted; permissions, sandbox and project trust stay in the path | n/a | Only request fields from models.dev, as `sampling_params` already are. |
| Desktop UI structure and `DESIGN.md` | ok | The speed choice reuses the thinking-level control's pattern in the model picker. |

## 3. Design

### 3.1 Overview

A mode is a variant of a model: choosing *Fast* sets the chat's model to
the same model with the mode applied — its body fields deep-merged into
`sampling_params`, its headers into `headers`, its rates (when given)
replacing `cost`, and `mode` set to its name. Because the chat's model
already flows to every request, to pricing and to the session file, no
new per-chat state is needed beyond recording the mode in `model_change`.

```
models.dev modes ─▶ DevModel.modes ─▶ Model.modes (offered)
desktop picker ── set_model {modelId, provider, mode} ─▶ engine
engine: catalog model.with_mode(mode) ─▶ lane.set_model ─▶ requests + cost
                                       └▶ model_change {…, mode} (restore)
```

### 3.2 Components

| Layer | Path | Responsibility | Requirements |
| --- | --- | --- | --- |
| crate | `crates/evo-runtime/src/models_dev.rs` | Parse `experimental.modes` into `DevModel.modes` (name, body, headers, rates). | FR-1 |
| crate | `crates/evo-runtime/src/provider_catalog.rs` | Copy modes onto the built `Model`. | FR-1 |
| crate | `crates/evo-ai/src/model.rs` | `ModelMode {name, body, headers, cost}`; `Model.modes`, `Model.mode`; `Model::with_mode(name)`; a deep merge of request fields. | FR-3, FR-4 |
| crate | `crates/evo-ai/src/providers/*` | Deep-merge `sampling_params` (all adapters, Anthropic included) instead of a top-level insert. | FR-3 |
| harness | `crates/evo-harness/src/session/types.rs` + restore | `ModelChangeEntry.mode` (optional); a restored chat re-applies it. | FR-2 |
| engine | `crates/evo-engine/src/modes.rs`, `rpc/protocol.rs` | `set_model` takes `mode`; descriptors carry `modes` (name + whether priced) and the chat's `mode`; a mode the new model lacks is dropped. | FR-2, FR-5 |
| protocol | `apps/desktop/src/engine/protocol.ts` | `ModelDescriptor.modes`, `.mode`. | FR-2 |
| desktop UI | `apps/desktop/src/stores/engine-store.ts`, `components/ai-elements/model-selector.tsx`, `features/mates/model-picker.tsx` | Speed choice beside the thinking level, only when the model has modes; new chats start at Standard. | FR-2 |

### 3.3 Interfaces

```jsonc
// set_model request (mode optional; absent or null = Standard)
{"type": "set_model", "provider": "openai", "modelId": "gpt-6.2-sol", "mode": "fast"}

// model descriptor additions
{"modes": [{"name": "fast", "priced": true}, {"name": "flex", "priced": true}],
 "mode": "fast"}
```

```rust
pub struct ModelMode {
    pub name: String,
    pub body: serde_json::Map<String, Value>,
    pub headers: BTreeMap<String, String>,
    pub cost: Option<ModelCost>,
}
impl Model { pub fn with_mode(&self, name: &str) -> Option<Model>; }
```

An older desktop sends no `mode`: chats stay at Standard. An older engine
ignores `mode`, and its descriptors have no `modes`, so the picker shows no
speed choice.

### 3.4 Data and storage

`model_change` entries gain an optional `mode` (absent in older session
files = Standard). No database change. The mode is not saved as a default
for new chats (spec 6.2).

### 3.5 Behaviour

- Choosing a speed sends `set_model` with the current model and the mode;
  choosing *Standard* sends it with no mode.
- Switching model (FR-5): the desktop sends the new model with no mode, so
  the choice resets; the engine also drops a mode the model does not list.
- Pricing (FR-4): `with_mode` replaces `cost` with the mode's rates when
  given; otherwise the standard rates stay.

### 3.6 Errors and edge cases

- The provider refuses the mode: the request fails with the provider's
  error as any other request; the chat keeps the mode (spec edge case).
- A mode name not listed for the model in `set_model`: refused with
  "unknown mode".
- A session restored after models.dev dropped the mode: the model is
  restored at Standard.

### 3.7 Security and trust

The merged fields and headers come from models.dev, the same source as
`sampling_params` today; `authorization` and `x-api-key` headers from a
mode are ignored so a mode can never replace credentials.

### 3.8 Configuration

None: the choice is per chat and starts at Standard.

## 4. Alternatives considered

| Option | Why not |
| --- | --- |
| A new per-chat "speed" state in the agent and harness, applied in every adapter | Touches the agent loop, the harness trait and every adapter for what is a variant of the model; the model already carries request fields, headers and rates. |
| Per-provider code mapping "fast" to `service_tier` / `speed` | Hardcodes provider facts that models.dev already states (NFR-1). |

## 5. As-built notes

- The chat's mode is not written to the session (`model_change` was not
  touched): the engine writes no `model_change` entries, and a chat's model
  and thinking level live in the engine's lane while it runs and in the
  desktop's pick before its engine starts. The mode lives in the same
  places (`ChatRuntime.pick.mode`, the lane model's `mode`), so it lasts
  exactly as long as the thinking level does; a reopened chat starts at
  Standard. `get_state` reports it as `mode`.
- `set_model`'s answer carries the applied `mode`; a mode the model does
  not list is refused with `unknown mode "<name>" for model <id>`.
