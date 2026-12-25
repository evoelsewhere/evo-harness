# Endpoints of one's own — Spec

| | |
| --- | --- |
| Status | Implemented |
| Area | desktop UI · engine · `evo-runtime` · `evo-ai` · `evo-cli` |
| Created | 2026-12-25 |
| Updated | 2026-12-26 |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |
| Related | [Application database and provider settings](../app-database/spec.md), [Command line](../command-line/spec.md) |

## 1. Summary

A person can use a model server or gateway that Evo's list of providers does
not have: they give its address, its API, a key if it needs one, extra
headers and its models in **Settings → Providers**, test it, and choose its
models in any chat. Until now the app could only change the address of a
provider it already knew; anything else meant editing `models.json` by hand.

## 2. Scope

### 2.1 Goals

- Add, change, test and remove several endpoints without editing a file.
- Three APIs: Chat Completions (what "OpenAI-compatible" servers have),
  Responses and Anthropic Messages.
- Models found from the endpoint or typed, with their limits, picture input
  and reasoning.
- The models work wherever a model is chosen, also in `evo`.
- What a person wrote in `models.json` keeps working and is never changed.

### 2.2 Non-goals

- Adding or changing an endpoint in `evo`: it uses and removes them, and can
  replace a key; the form is in the app.
- Prices, thinking levels, request quirks (`compat`) and a header or address
  per model: `models.json` has them.
- Editing the entries of `models.json` in the app.
- Endpoints for decision models or images.

## 3. User scenarios

### US-1 Use the model server on my network (priority P1)

A person runs a model server and wants to chat with its models.

Acceptance scenarios:

1. **Given** the address of a server without a key, **when** they choose
   **Find models**, pick two and add the endpoint, **then** both can be
   chosen in the open chat without a restart.
2. **Given** a server that lists no models, **when** they type a model's id,
   **then** the endpoint works the same.

### US-2 Use the company's gateway (priority P1)

A gateway wants a key and a header with the team's name.

Acceptance scenarios:

1. **Given** the key and the header, **when** they choose **Test**, **then**
   they see that a model answered, or the server's own reason why not.
2. **Given** the saved endpoint, **when** they open it again, **then** they
   see that a key and the header are there, and neither value.

### US-3 Keep what I wrote by hand (priority P2)

1. **Given** an entry in `models.json`, **when** endpoints are added and
   removed in the app, **then** the file is the same, byte for byte, and its
   entry is shown as written by hand.

### Edge cases

- A pasted request address (`…/v1/chat/completions`) becomes the base address.
- Two endpoints with one name get different ids.
- A model whose limits are not known gets careful ones.
- A server that repeats the key in its error does not make Evo show it.

## 4. Requirements

### 4.1 Functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| FR-1 | **Settings → Providers → Your endpoints** adds, changes and removes several endpoints, each with a name, an address, one API, an optional key, extra headers and at least one model. What cannot work is refused with the reason. | Given a form with a missing or impossible value, then nothing is saved and the message names it. |
| FR-2 | A model has an id and, each optional, a context window, an output limit, picture input and reasoning. Without limits Evo assumes 128,000 and 8,192 tokens, as for every model no database describes. | Given typed limits, then the chat uses them. |
| FR-3 | An endpoint without a key is asked without a credential, over each API. | Given a server that wants none, then no `Authorization` or `x-api-key` is sent and the chat works. |
| FR-4 | The key and the header values are secrets: kept with Evo's other keys, never sent back to the app, never in an error or a log. A change keeps the ones it does not name. They are sent exactly as typed: `$` and `!` have no meaning. | Given a saved endpoint, then no answer of the engine and no file but the key store holds a value. |
| FR-5 | The models can be chosen like any other: in every picker, as the default and as a fallback, in open chats at once, and in `evo` as `<endpoint>/<model>`. | Given a saved endpoint, then `evo models` lists its models and `evo run --model` uses one. |
| FR-6 | `models.json` is read and never written. Its entries for providers Evo does not know are shown read-only, without a value that may be secret. | Given such an entry, then it works, is shown, and the file does not change. |
| FR-7 | **Find models** lists what the endpoint says it has, with the facts it states, to pick from; **Test** sends one short message to the first model the way a chat would. Both use the form as it is and save nothing. | Given an unsaved form, then both answer, and closing it leaves nothing behind. |
| FR-8 | The id of an endpoint comes from its name when it is added and never changes. It is not one that already means something: a provider Evo or models.dev knows, an entry of `models.json`, an installed package or a kept key. If a later version of Evo brings a provider with that id, the person's endpoint keeps it. | Given the name "DeepSeek", then the id is `deepseek-2`. |

### 4.2 Non-functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| NFR-1 | A slow endpoint does not hold up the engine: finding models and testing run beside a chat and end within 15 and 60 seconds. | Code review of the engine's loop. |
| NFR-2 | The page works by keyboard and in light and dark, in the look of the other providers. | Looked at in both. |

## 5. Success criteria

- SC-1 A person with a running model server chats with it within a minute,
  without opening a file.
- SC-2 Nobody loses an entry they wrote in `models.json`.

## 6. Clarifications

### 6.1 Open

n/a — none.

### 6.2 Resolved

- 2026-12-25 — Q: What must the form cover? → A: name, address, one of the
  three APIs, a key that may be empty, extra headers, and models found or
  typed with context window, output limit, picture input and reasoning (now
  FR-1, FR-2, FR-7).
- 2026-12-25 — Q: May the app change entries written by hand? → A: they must
  survive (now FR-6).
- 2026-12-25 — Q: Are header values secret? → A: yes, like keys (now FR-4).

### 6.3 Assumptions

- A-1 The endpoints are kept in `evo.db` and `auth.json`, not in
  `models.json` — because the app would otherwise have to rewrite a file with
  a person's comments in it, and put keys in it (plan, section 4).
- A-2 `evo logout <endpoint>` removes the endpoint — because it forgets
  everything saved for a provider today.
- A-3 The key and headers of a changed address are kept — because a known
  provider's are, and a typing mistake in an address is common.

## 7. History

- 2026-12-25 — Written and built.
