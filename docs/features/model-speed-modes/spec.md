# Model speed modes — Spec

| | |
| --- | --- |
| Status | Implemented |
| Area | crate `evo-runtime` · `evo-ai` · engine · protocol · desktop UI |
| Created | 2026-12-06 |
| Updated | 2026-12-06 |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |
| Related | [Application database and provider settings](../app-database/spec.md) |

## 1. Summary

Many models can be served faster, cheaper or with more effort for a
different price: OpenAI's priority and flex tiers, Anthropic's fast mode,
the "pro" reasoning mode, and the same tiers resold by gateways. models.dev
lists these modes per model, with what to send and what each costs. Evo
lets the person pick one next to the thinking level, sends what models.dev
says, and prices the turn at that mode's rates.

## 2. Scope

### 2.1 Goals

- Offer a model's modes where models.dev lists them, and nowhere else.
- Send exactly what models.dev states for the mode, with no per-provider
  code, so new modes and providers work as models.dev adds them.
- Price a turn at the mode's rates, so usage and cost stay true.

### 2.2 Non-goals

- Modes models.dev does not list (Evo adds none of its own).
- Other request knobs some APIs offer (answer length, forcing a tool): the
  agent has no use for them.
- Choosing a mode automatically (for example "fast when the person waits").

## 3. User scenarios

### US-1 Answer faster for a price (priority P1)

A person working with a GPT or Claude model that offers a fast mode wants
answers sooner and accepts the higher price.

Acceptance scenarios:

1. **Given** a model models.dev lists a fast mode for, **when** the person
   opens the model picker, **then** a speed choice shows *Standard* and
   *Fast* next to the thinking level.
2. **Given** *Fast* chosen, **when** the next turn runs, **then** the
   request asks for that mode and the turn's cost uses the fast rates.

### US-2 Pay less for work that can wait (priority P2)

A person runs a long background job with a model that offers flex.

Acceptance scenarios:

1. **Given** *Flex* chosen, **then** requests ask for flex processing and
   the turn's cost uses the flex rates.

### US-3 No choice where there is none (priority P1)

Acceptance scenarios:

1. **Given** a model with no modes in models.dev, **then** no speed choice
   is shown and requests are unchanged.

### Edge cases

- The person switches to a model without the chosen mode: the choice
  resets to *Standard* for that model.
- A mode with no price in models.dev (for example "pro"): the turn is
  priced at the model's standard rates, and the picker says the price is
  not known.
- The provider refuses the mode (not on the person's plan): the turn fails
  with the provider's message, and the choice stays so the person can
  change it.

## 4. Requirements

### 4.1 Functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| FR-1 | A model's modes are those models.dev lists for it (`experimental.modes`): a name, the request fields and headers to add, and optional rates. Evo lists no modes of its own. | Given a models.dev model with fast and flex modes, then the model offers exactly *Fast* and *Flex*. |
| FR-2 | The model picker shows a speed choice (*Standard* plus the model's modes, named as models.dev names them) next to the thinking level, only for a model with modes. The choice is kept per chat like the thinking level, and a new chat starts at *Standard*. | Given a model with modes, then the choice shows; given one without, then it does not. |
| FR-3 | With a mode chosen, every request of the chat merges the mode's request fields into the request body and adds its headers, as models.dev states them, whatever the provider. | Given *Fast* on an OpenAI model, then the request carries `service_tier: priority`; given *Fast* on Claude, then it carries the fast field and header models.dev lists. |
| FR-4 | A turn with a mode chosen is priced at the mode's rates where models.dev gives them, else at the model's standard rates. | Given *Flex* with half-price rates, then the turn's cost is computed at those rates. |
| FR-5 | Switching to a model that lacks the chosen mode resets the choice to *Standard*. | Given *Fast* chosen, when the person switches to a model without it, then the next request carries no mode. |

### 4.2 Non-functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| NFR-1 | No mode, provider or model name appears in code: everything comes from models.dev. | Review: modes are read from the models.dev data only. |

## 5. Success criteria

- SC-1 A person can turn on a provider's fast or flex tier from the model
  picker in one click, and the turn's cost shows the tier's price.
- SC-2 A mode models.dev adds later works without an Evo release that
  names it.

## 6. Clarifications

### 6.1 Open

None.

### 6.2 Resolved

- 2026-12-06 — Q: Offer models.dev's modes, and where? → A: Yes, as a speed
  choice in the model picker beside the thinking level; answer length and
  tool forcing are left out (section 2.2).
- 2026-12-06 — Q: Does the chosen mode carry over to new chats? → A: No,
  every new chat starts at *Standard*, so a paid tier is never on by
  surprise (FR-2).
- 2026-12-06 — The owner accepted the spec (Gate A) and the plan (Gate B).

### 6.3 Assumptions

- A-1 Mode names are shown as models.dev writes them, capitalised (*Fast*,
  *Flex*, *Priority*, *Ultrafast*, *Pro*) — they are already short and
  plain.

## 7. History

- 2026-12-06 — Draft, from the provider audit's request-fields item and the
  owner's choice of a speed picker.
