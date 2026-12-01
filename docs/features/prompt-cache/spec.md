# Prompt cache: a stable prefix per chat, and why each miss happened — Spec

| | |
| --- | --- |
| Status | In progress |
| Area | engine, crates `evo-harness` and `evo-store`, desktop UI, benchmark scripts |
| Created | 2026-11-30 |
| Updated | 2026-12-01 |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |
| Related | [Usage and cost history](../usage-and-cost/spec.md), [Code mode](../code-mode/spec.md), [Memory and the Scheduler](../memory-and-scheduler/spec.md), [Agent tools by layer](../agent-tools-layers/spec.md) |

## 1. Summary

Every model request starts with the same long beginning: the tools the
agent may call and the system prompt. Providers that cache prompts charge
much less for that beginning when it is byte for byte the same as in the
request before. Today it can change in the middle of a chat. A settings or
credential change reloads the chat and rebuilds the system prompt with the
latest memory list, skills and project instructions, so one changed line
makes the whole chat (its history included) a cache miss. And when a miss
happens, nobody can tell why: the usage history records cached tokens, not
the reason they were missing. This feature fixes the beginning of each chat
until a clear boundary, sends mid-chat changes as a note at the end
instead, records the reason for every miss, shows it on the Usage page and
makes the code mode benchmark measure cost as it is charged.

## 2. Scope

### 2.1 Goals

- A chat's prompt prefix (tools, system prompt, model) stays byte for byte
  the same from one request to the next until a boundary from a short,
  fixed list.
- Changes that arrive mid-chat (memory, skills, project instructions,
  plugin prompt text) reach the agent as an update note at the end of the
  conversation, not as an edit of the prefix.
- Each model response records a fingerprint of its prefix and whether the
  cache was used, and if not, why.
- The Usage page shows how much input came from the cache and the main
  reason a chat missed it.
- Tests in CI and a check while the engine runs catch any change that
  breaks the contract.
- The code mode benchmark measures charged cost and cache use.

### 2.2 Non-goals

- Loading tools on demand (deferred tools and tool search): a later feature
  that builds on this contract.
- Keeping large tool results outside the conversation (result handles) and
  typed tool results: later features.
- Changing where cache breakpoints are placed or which retention is used.
- Keeping the cache warm across an engine or app restart.
- Spend limits or alerts (usage-and-cost non-goal, unchanged).

## 3. User scenarios

### US-1 A long chat keeps its cache (priority P1)

A person works in one chat for an hour. Meanwhile they change a setting,
the agent saves two memories and a skill is installed. They want each
request to reuse the cached prefix so the chat does not get more expensive
for reasons they cannot see.

Acceptance scenarios:

1. **Given** a chat on a provider that caches prompts, **when** the person
   changes a setting that does not change the chat's tools or model,
   **then** the next request has the same prefix as the one before and is
   served from the cache.
2. **Given** the same chat, **when** a memory is saved from another chat or
   a skill is installed, **then** the prefix stays the same and the next
   request ends with an update note that tells the agent what changed.
3. **Given** pending update notes, **when** the chat is compacted, **then**
   the new prefix includes the changes and the notes are no longer sent.

### US-2 See why the cache was missed (priority P1)

A person sees on the Usage page that a chat cost more than expected. They
want to know how much of its input came from the cache and why the rest
did not.

Acceptance scenarios:

1. **Given** chats with cache misses, **when** the person opens the Usage
   page, **then** they see the share of input served from the cache
   overall, per model and per chat.
2. **Given** a chat whose misses come mostly from one reason (for example
   the cache expired between requests), **when** the person opens the
   Usage page, **then** an observation names that chat and the reason.
3. **Given** a provider that does not report cached tokens, **when** the
   person opens the Usage page, **then** its cache use shows as unknown,
   not as zero.

### US-3 Developers cannot break the prefix by accident (priority P1)

A contributor adds a tool or a block to the system prompt. They want a
failing test, not a silent rise in cost, when their change makes the prefix
unstable.

Acceptance scenarios:

1. **Given** a change that renders the tools or the system prompt
   differently from one build to the next of the same chat (unstable
   order, a timestamp, a random id), **when** CI runs, **then** a test
   fails and names the part that changed.
2. **Given** a running engine, **when** a chat's prefix changes without a
   boundary, **then** the response is recorded with the reason "unexpected
   change" naming the part (tools, system prompt or model) and the engine
   log has a warning. The request is still sent.

### US-4 Measure code mode by what it costs (priority P2)

The owner of code mode wants its benchmark to compare cost as charged,
because input read from the cache costs a fraction of fresh input.

Acceptance scenarios:

1. **Given** the code mode benchmark, **when** it runs, **then** it
   reports for each arm the charged cost, the cache hit rate, model turns
   and tasks solved, over at least three runs per task.

### Edge cases

- **First request of a chat:** recorded as a miss with the reason "first
  request", not as a problem.
- **The engine restarts mid-chat:** a boundary; the next request rebuilds
  the prefix with the latest content (A-1).
- **The agent changes memory or project instructions itself:** the tool
  result already tells it, so no update note is added for that change
  (A-7). The prefix still stays the same until a boundary.
- **Many changes before a boundary:** each change adds one short note; a
  later change to the same item replaces its earlier note.
- **A subagent or nested session:** has its own prefix and follows the same
  contract.
- **Caching turned off or a provider without caching:** recorded as such;
  nothing is shown as a miss.
- **The person switches the model and back:** each switch is a boundary;
  the cache of the earlier model may still be warm, and the record says so
  if it is.
- **A plugin changes the system prompt for one turn:** recorded as an
  unexpected change, so the effect is visible.
- **Old usage rows:** shown with cache reason unknown.

## 4. Requirements

### 4.1 Functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| FR-1 | A chat's prompt prefix is the tools it offers (names, descriptions, parameters and their order), its system prompt (base rules, project instructions, memory list, skills list, role and plugin text) and its model with its cache retention. Within a chat it stays byte for byte the same from one request to the next, except at a boundary (FR-2). | Two requests of one chat with no boundary between them carry the same prefix bytes (test with the `faux` provider). |
| FR-2 | The boundaries are, and are only: compaction of the chat; a change of model, provider or cache retention; a change in the set of tools the chat offers (code mode switched, the app's or connectors' tools configured, a different agent type or role); the engine starting. At a boundary the prefix is rebuilt from the latest content. | One test per boundary: the prefix is rebuilt and the record names the boundary. |
| FR-3 | Changes between boundaries to project instructions, the memory list, the skills list or plugin prompt text do not change the prefix. The next request instead ends with one update note per changed item that gives the item's new content (or says it was removed). A later change to the same item replaces its note. At the next boundary the prefix takes the changes and the notes are dropped. | A memory saved from another chat, then a reload: the prefix is unchanged and the next request ends with a note holding the new memory list. After compaction the note is gone and the prefix has the new list. |
| FR-4 | Reloading a chat (after a settings or credential change) that changes nothing in FR-1 gives the same prefix. | Reload with no change: the prefix bytes are equal. |
| FR-5 | The prefix is rendered the same way from the same inputs: the engine's tools in a fixed order, then the app's and connectors' tools sorted by name (A-2), and no timestamps, random ids or content that depends on map order. | Golden test: build the prefix twice, and in two engines, from the same inputs; the bytes are equal. |
| FR-6 | For each model response the engine records a fingerprint of each prefix part (tools, system prompt, model with retention), the cache outcome (hit, partial, miss, caching off, unknown) and, for a miss, one reason: first request; the boundary that came before it (which one); the cache expired (the time since the chat's previous request is longer than the retention); unexpected change (which part); or provider miss (same prefix, within the retention, no cached tokens). Fingerprints are hashes; no prompt text is stored. | Unit tests per outcome and reason with the `faux` provider; the stored row has hashes only. |
| FR-7 | A prefix change without a boundary is recorded as "unexpected change" naming the part, and the engine log gets a warning naming the chat and the part. The request is sent as usual. | Force a change in a test: the record and the log line appear and the request completes. |
| FR-8 | The Usage page shows the cache hit rate (share of input tokens served from the cache) overall, per model and per chat. A provider or model that reports no cached tokens shows unknown. | Checked in the running app with recorded history from two providers. |
| FR-9 | The Usage page's observations name a chat whose cache misses are high and give its main miss reason, next to the existing cold cache observation ([usage-and-cost FR-8](../usage-and-cost/spec.md)). A chat is named when, on a provider that caches and within the period shown, its cache hit rate is under 50% and it has at least three misses that are neither the first request nor a boundary. | Checked in the running app with a chat that missed on expiry; unit test of the threshold. |
| FR-10 | Records are kept for every source the usage history knows: the chat's agent, subagents, plugin runs and side questions. | A subagent's response has its own outcome and reason. |
| FR-11 | Existing databases upgrade. Rows written before this feature show cache outcome and reason as unknown. | Migration test from the previous schema. |
| FR-12 | The code mode benchmark reports for each arm the charged cost (cache reads and writes at their prices), the cache hit rate, model turns and tasks solved, over at least three runs per task, and its target ([code mode SC-1](../code-mode/spec.md)) uses them. | A benchmark run writes these figures per arm and per task. |

### 4.2 Non-functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| NFR-1 | Computing fingerprints and outcomes adds under 1 ms to a request. | Benchmark test on a prefix with 60 tools. |
| NFR-2 | No prompt text, tool description or memory content is stored in the usage history or sent anywhere; only hashes, outcomes and reasons. | Code read and a test on the stored row. |
| NFR-3 | With caching turned off, or on a provider without caching, the requests sent are the same as without this feature, apart from update notes (FR-3). | Test with retention off. |
| NFR-4 | Works the same on Windows, macOS and Linux and for every provider the engine supports; providers differ only in what they report. | CI on three platforms; per-provider outcome tests. |

## 5. Success criteria

- SC-1 In a scripted chat of 30 requests on a provider that caches, with a
  settings change, two memory saves from another chat and a skill install
  between requests, every request after the first is served from the
  cache, and no response has the reason "unexpected change".
- SC-2 For any chat, a person can tell from the Usage page what share of
  its input came from the cache and the main reason for the rest.
- SC-3 A contributor's change that makes the prefix unstable fails CI
  before it is merged.
- SC-4 The code mode benchmark reports charged cost and cache hit rate per
  arm, and code mode's target is judged on them.

## 6. Clarifications

### 6.1 Open

n/a — none open. Q1 was answered on 2026-11-30 (section 6.2).

### 6.2 Resolved

- 2026-11-30 — Q1: When does the Usage page call out a chat's cache
  misses? → A: On a provider that caches, when the chat's hit rate in the
  period shown is under 50% and it has at least three misses that are
  neither the first request nor a boundary (FR-9).
- 2026-11-30 — Q: Should a chat's system prompt stay fixed until a
  boundary, with mid-chat changes sent as a note at the end? → A: Yes,
  fixed until a boundary, changes as update notes (FR-1 to FR-4).
- 2026-11-30 — Q: How far does the cache record reach: the database and
  the Usage page, the database and the log only, or the benchmark only? →
  A: Database and Usage page (FR-6, FR-8, FR-9).
- 2026-11-30 — Q: How is the contract enforced? → A: Tests in CI and a
  record while running, which never blocks a request (FR-5, FR-7).
- 2026-11-30 — Q: Should the code mode benchmark be judged on charged cost
  and cache hit rate instead of input plus cache reads? → A: Yes, with
  turns and tasks solved kept, over at least three runs (FR-12; code mode
  SC-1).

### 6.3 Assumptions

- A-1 A fixed prefix lives with the running engine; an engine start is a
  boundary — because the cache lasts at most an hour, and keeping the
  prefix across restarts would mean storing prompt text.
- A-2 The app's and connectors' tools are sorted by name within their
  group, after the engine's tools — because their order today follows the
  order the app sends them in. The first request after the change misses
  once.
- A-3 A provider that does not report cached tokens shows unknown, not
  0% — because zero would read as a broken cache.
- A-4 Update notes are part of the conversation the agent sees but are not
  shown as messages in the transcript; the context breakdown counts them —
  because they are housekeeping, like the system prompt.
- A-5 Every usage source is recorded (FR-10) — because subagents and side
  questions pay for misses too.
- A-6 The feature lives in `docs/features/prompt-cache/` — because it is
  about the prompt prefix, not one tool.
- A-7 A change the chat made with its own tool call (it saved a memory or
  edited the project instructions) gets no update note — because the tool
  result already tells the agent.

## 7. History

- 2026-11-30 — Draft, from the code mode research: P1 measurement and the
  cache contract for the whole tool layer, four decisions taken with the
  owner (6.2).
- 2026-11-30 — Q1 answered (FR-9). The owner accepted the spec (Gate A).
  Plan drafted.
- 2026-11-30 — The owner accepted the plan (Gate B). Status Accepted;
  tasks written.
- 2026-12-01 — Implementation of T1–T25; status In progress.
