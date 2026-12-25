# Endpoints of one's own — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-12-26 |
| ADD sections | [Data view](../../architecture/README.md#7-data-view) |
| ADRs | none new; [0002](../../architecture/decisions/0002-models-dev-is-the-model-database.md), [0005](../../architecture/decisions/0005-real-engine-and-live-reload.md) |

## 1. Context and constraints

- A catalog row (`evo-runtime::provider_catalog`) with the provider's saved
  state becomes a `ProviderDeclaration`; the resolver, the pickers, readiness
  and the CLI only know declarations.
- Provider settings are in `evo.db` (`provider_settings`, `provider_models`),
  keys in the owner-only `auth.json` ([app-database](../app-database/spec.md)
  FR-5, FR-12).
- `models.json` is written by hand, may have comments, and can hold keys.
- A provider that needs no key was declared so, but the request code still
  refused to send without one.

## 2. Architecture check

| Rule | Result | Notes |
| --- | --- | --- |
| The engine owns agent logic; the shell relays and provides native features | ok | the form sends a draft; the engine checks, stores and asks |
| Layers point down; library crates stay free of engine/desktop concerns | ok | `evo-runtime` only gets a constructor for a row |
| Protocol changes update `evo-protocol`, the engine and the desktop together | ok | provider commands are in the engine's command table (`rpc/protocol.rs`) and `engine/protocol.ts` |
| Models come from models.dev; no hardcoded model facts | ok | facts are the endpoint's or the person's |
| Real engine in the app; settings and credentials reload live | ok | `save_endpoint` is one of the shell's `PROVIDER_COMMANDS` |
| Untrusted input stays untrusted; permissions, sandbox and project trust stay in the path | ok | nothing from a project adds an endpoint |
| Desktop UI structure and `DESIGN.md` | ok | store actions; rules of the form in `lib/` |

## 3. Design

### 3.1 Overview

```
form ── save_endpoint ──► own_endpoints.rs ──► evo.db     name, address, API, models
                                          └──► auth.json  key, header values
evo.db + auth.json ──► CatalogProvider::own ──► ProviderDeclaration ──► pickers, chats, evo
models.json (read only) ───────────────────────► the same catalog
```

An endpoint is a catalog row made at run time, so it takes the path of every
other provider.

### 3.2 Components

| Layer | Path | Responsibility | Requirements |
| --- | --- | --- | --- |
| crate | `crates/evo-ai/src/providers/{openai_completions,openai_responses,anthropic}` | `without_auth`: send without a credential | FR-3 |
| crate | `crates/evo-runtime/src/provider/factories.rs` | use it for a provider declared without auth | FR-3 |
| crate | `crates/evo-runtime/src/provider_catalog.rs` | `CatalogProvider::own` | FR-2, FR-5 |
| crate | `crates/evo-runtime/src/config.rs` | `headers` beside a stored key | FR-4 |
| engine | `crates/evo-engine/src/own_endpoints.rs` | check, save, list, find, test | FR-1 – FR-8 |
| engine | `crates/evo-engine/src/provider_settings.rs` | manifests and rows with the endpoints in them; `write_endpoint`, `list_models` | FR-5, FR-6 |
| engine | `crates/evo-engine/src/modes.rs`, `modes/settings.rs` | the three commands | NFR-1 |
| desktop shell | `apps/desktop/src-tauri/src/supervisor/settings.rs` | every engine follows a saved endpoint | FR-5 |
| desktop UI | `apps/desktop/src/lib/endpoint-draft.ts`, `features/settings/sections/own-endpoints.tsx` | the form | FR-1, FR-7 |
| CLI | `crates/evo-cli/src/login.rs` | `evo login` and `evo logout` of an endpoint | FR-5 |

### 3.3 Interfaces

```ts
save_endpoint        { endpoint: Draft }                 → { provider: ProviderRow, reload }
find_endpoint_models { endpoint: Draft }                 → { models: Model[] }
test_endpoint        { endpoint: Draft, model?: string } → { ok: true, model, ms } | { ok: false, model, error }

Draft = { id?, name, baseUrl, api, apiKey?, headers: { name, value? }[], models: Model[] }
Model = { id, name?, contextWindow?, maxTokens?, vision?, reasoning?, efforts? }
```

An absent `apiKey` keeps the saved key and `""` removes it. A header without a
`value` keeps its saved value; one that is not listed is removed. An
endpoint's row in `get_providers` has `source: "own"` and
`endpoint: { hasKey, headers: string[], models }`; an entry of `models.json`
has `source: "models.json"`, `supported: false` and `endpoint: { models }`.
`remove_provider` removes an endpoint and answers `provider: null`;
`set_provider` with `apiKey` replaces its key. An older engine answers
"unknown command" and the form shows that.

### 3.4 Data and storage

No new table. `provider_settings`: `base_url`, and
`options_json.endpoint = { name, api }`, which marks the row as an endpoint.
`provider_models`: the whole list as `custom` rows in the person's order,
facts in `metadata_json`. `auth.json`: `{ type: "api_key", key, headers }`
under the endpoint's id; `headers` is new and optional.

### 3.5 Behaviour

Saving writes the secrets, then the database, and puts the secrets back if
that fails. The key is escaped so that the store's `$NAME` and `!command`
syntax never applies to it. The engine's runtimes are swapped as for any
provider change; the shell tells the other engines.

The endpoint's API gets the usual address: `<base>/chat/completions`,
`<base>/responses`, or the base without `/v1` for Messages, and
`<base>/models` for the list.

### 3.6 Errors and edge cases

A refused credential, a timeout, an unreachable host and a server without a
model list each have their own message; the last says to type the models. A
test's error is the server's own text.

### 3.7 Security and trust

Values go from the form to the engine and never back. Errors that may repeat
a request are cleaned of the key and header values. A malformed command is
answered without quoting it. An address with a password or a query is
refused, since addresses are shown and are not secret in `evo.db`; for entries
of `models.json` those parts are cut before they are shown.

### 3.8 Configuration

n/a — no settings keys; the endpoints themselves are in 3.4.

## 4. Alternatives considered

| Option | Why not |
| --- | --- |
| Write the endpoints to `models.json` | it is the person's file: rewriting it loses comments and unknown fields, two writers can undo each other, and secrets would be in a file that is not owner-only |
| A second file of the same form | a third place for provider settings, without the database's transactions |
| A `ProviderConfig` like those of `models.json` | such a provider cannot say that it needs no key |
| Header values in `evo.db` | it never holds a secret |

## 5. As-built notes

Looked at with a real engine and a local model server through a browser page
that stands in for the shell; the packaged app was not run.
