# Prompt cache: a stable prefix per chat, and why each miss happened — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-11-30 |
| ADD sections | [5.1 Crate layers](../../architecture/README.md#51-crate-layers), [8. Interfaces](../../architecture/README.md#8-interfaces) |
| ADRs | [0014 Agent tools by layer](../../architecture/decisions/0014-agent-tools-by-layer.md) |

## 1. Context and constraints

What exists today:

- **System prompt.** The engine builds one string in
  `session.rs::reload_extension_resources` (around line 2346):
  - the base rules (`default_system_prompt_with_tool_prompts`);
  - the context block from project instruction files;
  - appended texts: the session role (`session_roles::prompt_block`) and
    the memory list (`memory::prompt_block`, which lists every memory).

  It hands this string to the harness with `set_system_prompt`. The
  harness adds the skills list on **every request**
  (`AgentHarness::compose_prompt`, `agent_harness.rs:3997`), filtered by
  the active tools.
- **What reloads it.** `reload_resources` runs `reload_extension_resources`
  (`modes.rs:3723`), which rebuilds the system prompt, the resources and
  the tools (`session.rs:2380`, `2425`). These RPC commands call it:
  - settings changes;
  - memory edits from the app (`undo_memory_change`, `reset_memory` and
    others in `modes.rs:1500–1820`);
  - plugin and skill changes.

  So any of them can change the prefix mid-chat.
- **Who changes the tool list.** Every caller of `set_tools` /
  `set_active_tools`:
  - `code_mode::apply` (`code_mode.rs:68`);
  - `configure_external_tools` (`modes.rs:4078`): the app's and
    connectors' tools, in the order the app sends them;
  - the reload (`session.rs:2425`);
  - `set_active_tools` from RPC (`modes.rs:4216`) and from plugins
    (`extensions_actions.rs:879`).

  A run cannot change tools while it is active (`modes.rs:4049`).
- **Requests.** `AgentHarness` builds an `AgentContext` (system prompt,
  messages, tools) per run (`agent_harness.rs:4806`). Each request passes
  through the harness stream function (`build_stream_fn`,
  `agent_harness.rs:3765`), which sees the final `Context` and `Model`.
- **Cache placement.** The Anthropic builder puts `cache_control` on the
  last immediate tool (`build_params.rs:1151`) and on the system prompt
  and the last message. OpenAI Responses sends `prompt_cache_key` equal to
  the session id. The retention comes from `CacheRetention`
  (`None | Short | Long`).
- **Hidden messages.** `messages::create_custom_message(type, content,
  display, …)` stores a custom entry in the session. Every custom entry is
  sent to the model as a user message, whatever `display` says
  (`messages.rs:517`), and `display: false` hides it from the transcript.
- **Usage history.**
  - `usage_log.rs` writes one `usage_events` row per response from
    `AgentEvent`s through `UsageTap` (chat) and from the observers of
    subagents, plugin runs and side questions.
  - The rows have input, output, cache read, cache write and cost
    (migration `0008`). The newest migration is `0022_saved`.
  - The desktop reads them through the shell (`src-tauri/src/db.rs::usage_summary`).
  - The Usage page analysis (`features/usage/analysis.ts`) already
    computes a cache hit share per model and a cold cache observation.
- **Benchmark.** `scripts/bench/code-mode/run.ts` reads `agent_settled`.
  Its `turn` already carries `input`, `output`, `cacheRead`, `cacheWrite`
  and `costUsd` (`modes.rs:2637`), so no protocol change is needed. The
  script sums `input + cacheRead` and runs each task once.

Constraints:

- **Testing on a real DB.** The debug app applies new migrations to the
  real `~/.evo` database. Test the migration on a scratch agent dir, with
  `tauri dev` stopped.
- **No prompt text in the database.** Fingerprints are hashes only
  (NFR-2).

## 2. Architecture check

| Rule | Result | Notes |
| --- | --- | --- |
| The engine owns agent logic; the shell relays and provides native features | ok | The fixed prefix, boundaries, update notes and miss reasons live in `evo-harness` and `evo-engine`. The shell only reads the new columns for the Usage page. |
| Layers point down; library crates stay free of engine/desktop concerns | ok | `evo-harness` gains a generic idea of named prompt parts, prefix boundaries and a prefix observer, and knows nothing of memory or plugins. `evo-ai` is unchanged. `evo-store` gains columns. |
| Protocol changes update `evo-protocol`, the engine and the desktop together | ok | No protocol change: the Usage page reads the database through the shell, and `agent_settled` already has the benchmark's fields. |
| Models come from models.dev; no hardcoded model facts | ok | "Caches" is decided per model from its models.dev cache prices, plus whether the provider reported cached tokens. No model list. |
| Real engine in the app; settings and credentials reload live | ok | Reloads still apply live. They now update the parts the agent is told about instead of rewriting the prefix (FR-3, FR-4). |
| Untrusted input stays untrusted; permissions, sandbox and project trust stay in the path | ok | Update notes carry content that is already in the prompt today (memory list, project instructions, skills), from the same trusted sources and under the same project-trust checks. Hashes only in the database. |
| A schema change adds a migration and keeps old databases upgradable | ok | New migration `0023`: nullable columns, so old rows read as unknown (FR-11). |
| New crate, process, protocol plane, persistent store, dependency direction or trust boundary → ADR | n/a | None of these. The change stays inside existing crates and the existing `usage_events` table. |
| Desktop UI structure and `DESIGN.md` | ok | The Usage page adds a column, a figure and an observation with existing components and the usage store. |

## 3. Design

### 3.1 Overview

```text
engine (session.rs)                      evo-harness                         provider
 reload / memory / skills ──parts──► PromptPrefix (per lane)
 set_tools(…, PrefixChange::X) ────►  frozen: parts + tools bytes
                                       │  boundary? → refreeze
                                       │  else      → diff parts → pending notes
                                       ▼
                         run: append pending notes as hidden custom entries
                         build Context(system = frozen parts, tools = frozen)
                                       │
                         stream fn ──► PrefixObserver.on_request(fingerprint) ──► request
                                       │                                         │
usage_log.rs ◄────────── fingerprint ──┘          message_end(usage) ◄───────────┘
  classify(outcome, reason) → usage_events row (+ engine log warning on unexpected)
```

### 3.2 Prompt parts (FR-1, FR-3, FR-4)

`evo-harness` gets a `PromptPart { key: String, text: String }` list
next to the plain system prompt. The engine stops joining its pieces and
passes them as parts, with stable keys:

- `base`: the base rules, with the tool lines already built from the
  active tools.
- `context:<path>`: one part per project instruction file.
- `role`: the session role block.
- `memory`: the memory list.
- `plugin:<id>`: a plugin's prompt text.
- `skills`: the skills list. It moves from per-request composition into a
  part that the harness builds when the prefix is frozen. It still depends
  on the active tools, which is fine because a tool change is a boundary.

`set_system_prompt(Some(string))` stays as a single `base` part, so other
callers (tests, plugin AI) are unchanged. `compose_system_prompt` joins
parts in key order exactly as today, so the first freeze gives today's
bytes.

### 3.3 The fixed prefix and boundaries (FR-1, FR-2, FR-4, FR-5)

- **What the harness keeps.** Per lane, a `FrozenPrefix`: the parts as
  sent, the rendered system prompt, the tool list as sent, the model id
  and the retention. It is built lazily on the first request after a
  boundary.
- **Tool changes carry a reason.** `set_tools` and `set_active_tools`
  take a `PrefixChange` reason:
  - `CodeMode`, `AppTools`, `AgentType`, `ActiveTools` are boundaries;
  - `Reload` is not.

  A boundary drops the frozen prefix. A `Reload` keeps it. If the tool
  bytes a `Reload` produces differ from the frozen ones, that is a bug, so
  it is recorded as an unexpected change (FR-7) and the frozen tools
  still win.
- **Other boundaries the harness detects itself:**
  - compaction (the harness compacts);
  - a model, provider or retention change at the start of a request
    (compared with the frozen one);
  - a new harness (engine start).
- **Stable tool order.** The app's and connectors' tools are sorted by
  name in `configure_external_tools` before `set_tools` (A-2). The
  engine's tools keep the fixed order of `tools::register_all`.

### 3.4 Update notes (FR-3, A-4, A-7)

- **Pending changes.** When parts change between boundaries, the harness
  diffs them by key against what the agent last saw: the frozen text, or
  the text of a note already sent. Each key that differs becomes a pending
  change. A later change to the same key replaces its pending change, and
  a part that returns to what the agent saw clears it.
- **Sending notes.** At the start of the next run, each pending change is
  appended as a hidden custom entry `promptUpdate` (`display: false`)
  holding the part's new text in full, or a line saying it was removed.
  The entry is stored in the session, so later requests replay it in the
  same place and the message cache holds.
- **At a boundary,** the new freeze takes the current parts and pending
  changes are cleared. Notes sent earlier stay where they are in the
  history until compaction summarises them.
- **Own changes (A-7).** When the change comes from this chat's own tool
  call, the engine calls `harness.acknowledge_part(key, text)`. That
  covers the memory tool writing a memory, and `edit` / `write` on a file
  the context block lists. It updates "what the agent saw" without a
  note.
- **Context breakdown.** `context_breakdown.rs` counts `promptUpdate`
  entries under the system prompt group.

### 3.5 Fingerprints and outcomes (FR-6, FR-7, FR-10, NFR-1, NFR-2)

- **Fingerprint.** In `build_stream_fn`, before the provider call, the
  harness computes a `PrefixFingerprint` of the parts below. Each is a
  SHA-256 cut to 16 hex characters, using the `sha2` crate both crates
  already depend on; hashing about 50 KB takes well under 1 ms (NFR-1).
  The parts are:
  - the tools as serialized for the request;
  - the system prompt;
  - `provider/model` plus the retention.

  It adds two counts: the boundary that came before this request (if any)
  and whether this is the session's first request. It hands this to an
  optional `PrefixObserver` that the engine sets on the harness, like the
  emitter.
- **Pairing with usage.** `usage_log` keeps the last fingerprint per
  harness and pairs it with the next `message_end`'s usage. Requests on
  one lane are sequential, so pairing by order is safe. Subagents and
  plugin runs have their own harness and observer, and side questions do
  the same through their observer (FR-10).
- **Classification** (pure function, `usage_log::classify`):
  - **caching off:** retention is `None`.
  - **unknown:** the model has no models.dev cache prices and the response
    reports no cache read or write (A-3).
  - **hit:** cache read ≥ 90% of the previous request's whole prompt
    (input + cache read + cache write) on this lane.
  - **partial:** some cache read, but below that.
  - **miss:** no cache read.
- **Reason for a miss or partial**, first match wins:
  1. first request of the session;
  2. boundary (with its kind);
  3. expired: the time since the previous request is longer than the
     retention (5 min short, 1 h long);
  4. unexpected change: a fingerprint part differs with no boundary in
     between, naming the part;
  5. provider miss.
- **Unexpected change.** The engine logs
  `warn!(chat, part, "prompt prefix changed without a boundary")`. The
  request is never blocked.

### 3.6 Storage (FR-6, FR-11)

Migration `0023_usage_cache.sql` adds nullable columns to `usage_events`:

- `prefix_tools`, `prefix_system`, `prefix_model`: `TEXT`, the hashes;
- `cache_outcome`: `TEXT CHECK (… IN ('hit','partial','miss','off','unknown'))`;
- `cache_reason`: `TEXT`, such as `first`, `boundary:compaction`,
  `expired`, `unexpected:tools` or `provider`.

`NewUsage` and `record` gain the fields. Old rows keep `NULL`, which reads
as unknown. The summary query adds per-chat counts per outcome and the top
miss reason, excluding `first` and `boundary:*`.

### 3.7 Usage page (FR-8, FR-9)

- **Shell.** `db.rs::usage_summary` passes the new per-chat cache figures
  through.
- **Store and analysis.** `usage-store.ts` and `analysis.ts` show:
  - the cache hit rate overall and per chat, next to the existing per-model
    `cacheHit`;
  - "unknown" where every row is `unknown` or `NULL`.
- **Observation (FR-9).** A new observation, "Chat X missed the cache:
  mostly <reason>", appears when, on a caching model, the chat's hit rate
  in the period is under 50% and it has at least three misses whose reason
  is neither `first` nor `boundary:*`.
- **UI map.** `apps/desktop/README.md` is updated.

### 3.8 Benchmark (FR-12)

`scripts/bench/code-mode/run.ts` changes:

- it reads `cacheWrite` too;
- it adds `--runs <n>` (default 3);
- it reports per arm and per task the charged cost (`costUsd`), the cache
  hit rate (cache read / (input + cache read + cache write)), turns and
  tasks solved;
- its pass line follows the new code mode SC-1: cost on ≤ cost off, turns
  at least 10% lower, solved on ≥ solved off.

Its README's "Targets" section is updated to match.

### 3.9 Tests (US-3, SC-3)

- **Golden tests in `evo-harness`:**
  - the same parts and tools render to equal bytes twice, and in two
    harnesses;
  - a `Reload` with unchanged inputs keeps the bytes;
  - each boundary refreezes.
- **Engine tests with the `faux` provider:**
  - memory saved from elsewhere, then a reload: the prefix is unchanged
    and the next request ends with one `promptUpdate`;
  - after compaction the prefix has the change;
  - one test per outcome and reason;
  - a forced unexpected change logs and records but still sends.
- **Order test:** the app's tools sorted.
- **Store:** migration test from `0022`.
- **SC-1:** a scripted 30-request chat on the `faux` provider that reports
  cache reads, plus one run on a real caching provider (owner-started,
  since it costs tokens).

## 4. Alternatives considered

| Option | Why not |
| --- | --- |
| Keep rebuilding the system prompt on reload and only measure | Rejected by the owner (spec 6.2): measurement alone leaves the misses in place. |
| Freeze only the memory block | Project instructions, skills and plugin text change the prefix the same way; one mechanism covers all parts. |
| Put update notes in the system prompt's tail | Any edit of the system prompt changes the prefix that comes before the whole history, which is the miss this feature removes. |
| Send update notes without storing them | The next request would not carry the same note in the same place, so the message cache would miss one request later. Stored hidden entries replay exactly. |
| Detect boundaries by diffing the tool list only, with no reason on `set_tools` | A reload that renders tools differently would look like a legitimate change, so FR-7 could never catch it. |
| Store prompt text to explain misses | Breaks NFR-2. Hashes per part are enough to name what changed. |
| A new `AgentEvent` for the fingerprint | Events go to every emitter and to the desktop; an observer on the harness keeps it engine-internal with no protocol change. |

## 5. As-built notes

- 2026-12-01 — Built in one pass (T1–T25); T23 and T26 are checks in the
  running app and on a real provider.
  - **Parts keep today's bytes by construction (3.2).** The engine still
    composes the prompt string as before and passes the parts beside it
    (`set_system_prompt_parts(prompt, parts)`); the harness freezes the
    string and diffs only the parts. Parts are in composition order, not
    key order. Appended texts are keyed `append:<n>`, `append:file`,
    `instructions:<n>`, `role` and `memory`; project files `context:<path>`.
  - **Tools that change on a reload (3.3).** A reload whose tools differ is
    recorded as `unexpected:tools` and the prefix is rebuilt with the new
    tools, instead of sending the frozen tools: a frozen schema without its
    tool would not be callable. A boundary is marked only when the offered
    schemas really change, so a `set_tools` that repeats the same list
    keeps the prefix.
  - **Notes go in before the prompt (3.4).** `promptUpdate` entries are
    appended at the start of a run, after the queued context messages and
    before the person's prompt, then replayed in place. A session switch
    (`set_session`) clears every lane's fixed prefix: another conversation
    starts afresh.
  - **Own changes (A-7).** `prompt_cache::OwnChanges` (an emitter around
    the usage tap) notes successful `edit` / `write` calls; the memory tool
    flags its own saves; the next reload acknowledges those parts.
  - **Pairing (3.5).** The harness wraps the run's emitter in a
    `PrefixEmitter` that hands each finished response to the observer with
    the request the stream function recorded, before the usage tap sees it.
    The engine's `prompt_cache::Classifier` leaves the result in a bounded
    map keyed by the response; `usage_log` takes it when it writes the row.
    Children inherit the observer. Whether a model caches comes from its
    models.dev cache prices (`PrefixRequest::caches`) or from cached tokens
    in the response.
  - **Context breakdown (A-4).** Update notes are conversation messages, so
    the breakdown counts them under Messages, not the system prompt group.
  - **History from before the upgrade (FR-8).** Rows written before migration
    0023 have no outcome. The hit rate counts them when they read or wrote the
    cache, by their token share, and leaves them out otherwise, like `off`
    rows. Without this, a range spanning the upgrade showed the rate of its
    few new rows only (found in the running app, T23).
  - **SC-1 test.** `prompt_cache_tests.rs` drives 30 requests through a
    real harness on a provider that bills the prefix two requests share as
    cache reads.
