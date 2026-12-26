# Code mode: the agent runs many tool calls from one piece of code — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-12-01 |
| ADD sections | [5.1 Crate layers](../../architecture/README.md#51-crate-layers), [8. Interfaces](../../architecture/README.md#8-interfaces), [9. Cross-cutting concepts](../../architecture/README.md#9-cross-cutting-concepts) |
| ADRs | [0025 Model-written code runs in an embedded interpreter](../../architecture/decisions/0025-model-written-code-runs-in-an-embedded-interpreter.md), [0010 The engine enforces the approval mode](../../architecture/decisions/0010-engine-enforces-approval-mode.md), [0014 Agent tools by layer](../../architecture/decisions/0014-agent-tools-by-layer.md) |

## 1. Context and constraints

What exists today:

- **Tool program capability**: `crates/evo-agent/src/tool_program.rs`.
  - While a tool executes, it can `list`, `start`, `poll`, `read_result`
    and `release_result` other tools in its effective tool set, through
    `ToolProgram::handle` (JSON).
  - Limits: 8 active calls (per invocation and per invocation tree), 16
    retained requests, 128 starts per invocation,
    1 MiB frames, a 16-level ancestor chain with no recursion, and a
    per-call `timeoutMs` (default 30 s, maximum 120 s).
  - Each nested call goes through `agent_loop::run_one_tool_call`, which
    runs the whole `before_tool_call` / `after_tool_call` chain.
  - `nested_parent()` tells a hook that the current call is nested, and
    which root tool started it (`root_name`).
  - Today only native plugins use it, through ABI action 30
    (`crates/evo-extensions/src/actions.rs`).
- **Journal of nested calls**: `crates/evo-harness/src/tool_program_journal.rs`
  stores nested calls in the session as custom entries
  (`evo.tool_program.child_begin.v1` / `child_phase.v1`).
- **Approval gate**: `crates/evo-engine/src/approval.rs` (ADR 0010).
  - It is the last link of `before_tool_call`.
  - Prompts go through the UI dialog mailbox with an `options` list. The
    panel (`apps/desktop/src/features/chat/approval-panel.tsx`) draws any
    options and maps Esc to the first rejecting option.
- **Hooks**: `crates/evo-hooks/src/run.rs` parses hook output into
  `Outcome`. `crates/evo-engine/src/hooks.rs` applies it. `PostToolUse`
  can only add feedback and context today; it cannot replace output.
- **Experimental gate**: `crates/evo-engine/src/experimental.rs` reads
  `EVO_EXPERIMENTAL` once per process, so it cannot change live.
- **Engine tools**: `crates/evo-engine/src/tools/` with one table of facts
  (`tools/info.rs`) and `register_all` (ADR 0014).

External constraint: QuickJS through `rquickjs` (ADR 0025). Its MSRV must
be at most the workspace's 1.89, and it must build on the three CI
platforms (task T20).

What exists for the pi-parity requirements (FR-23 – FR-34, 2026-12-01).
The reference is pi's source
(`github.com/earendil-works/pi`: `packages/codemode/src/{source,declarations}.ts`,
`packages/coding-agent/src/extensions/codemode/{tool,execute}.ts`,
`extensions/tool-search/tool.ts`, `packages/ai/src/api/*`).

- `AgentToolResult` already has `usage` and `added_tool_names`
  (`crates/evo-agent/src/types.rs:42`). These are the fields pi uses for
  model costs and for `tool_search`.
- The agent loop declares every tool of the context
  (`crates/evo-agent/src/agent_loop.rs:705`). The tool program resolves
  calls in the same list (`tool_program.rs:396`).
- The tool program refuses a catalog over 1 MiB or 4096 tools
  (`tool_program.rs:363-367`). With many connectors, `run_code`'s catalog
  call (`tools/code/mod.rs:205`) can fail and leave an empty catalog.
- The shell builds connector definitions (`apps/desktop/src-tauri/src/agent_tools/mcp.rs:292`).
  - Past 40 tools or 60,000 characters it swaps them for
    `mcp_search_tools` / `mcp_call_tool` (`should_defer`, line 240).
  - `ChatTool` knows the server, the tool's own name and `readOnlyHint`.
  - The pool keeps each server's `instructions` (`crates/evo-mcp/src/pool.rs:1010`).
  - `shape_result` keeps `structuredContent` (mcp.rs:510).
- The engine takes the app's tools in `configure_external_tools`
  (`crates/evo-engine/src/modes.rs:4053`). It does not rebuild `run_code`
  (finding 1 of the comparison). `register_all` builds the declarations
  before `defaultTools` filters the tools (`tools/mod.rs:242`,
  `session.rs:2978`).
- The shell tool keeps the whole output in a file (`full_output_path`,
  `crates/evo-tools/src/shell_output.rs:50`).
- The harness appends custom entries (`AgentHarness::append_custom_entry`)
  and finds them along the branch (`session/session.rs:529`,
  `find_entries_on_branch`).
- `evo-ai` has pi's image API registry with OpenRouter images
  (`crates/evo-ai/src/images.rs`), and nothing calls it yet. It has no
  classifier API, and needs none (spec 6.2). `models_dev::DevModel` has no output modalities.

## 2. Architecture check

| Rule | Result | Notes |
| --- | --- | --- |
| The engine owns agent logic; the shell relays and provides native features | ok | `run_code`, the interpreter and every nested dispatch live in the engine. The shell only carries the setting. The webview only draws. |
| Layers point down; library crates stay free of engine/desktop concerns | ok | `evo-agent` gains only generic tool program knobs (timeout limit, stop, state). `evo-hooks` gains one output field. JavaScript stays in `evo-engine`. |
| Protocol changes update `evo-protocol`, the engine and the desktop together | ok | `set_code_mode` and `--code-mode` change together with the shell and the store (Phase 3). The approval payload gains an optional `origin` field that older UIs ignore. |
| Models come from models.dev; no hardcoded model facts | ok | `run_code` is offered when the model supports tool calls (FR-19). No model list. |
| Real engine in the app; settings and credentials reload live | ok | The code mode setting reaches running engines live (FR-2), like the approval mode. |
| Untrusted input stays untrusted; permissions, sandbox and project trust stay in the path | ok | Deviation covered by ADR 0025 (a new trust boundary). Every effect is a tool call through the same chain (FR-10). Project settings cannot enable code mode (FR-1). |
| Desktop UI structure and `DESIGN.md` | ok | The **Code** row and the Experimental group use existing components and store selectors. |
| Pi parity (FR-23 – FR-34) | ok | Each part below is checked against the same rules. |
| ↳ Layers | ok | `evo-agent` gains a generic "declared to the model" flag on tools, and nothing about JavaScript or connectors. Connector exposure is decided in the shell and carried in the tool definition; the engine applies it. `evo-ai` is used as it is, through its images API. |
| ↳ ADR 0025 | ok | `models.*` are code-only engine tools reached through the bridge, not new host bindings. `store` / `load` take a snapshot in and give writes out; the engine saves them. `text` / `image` only collect output. Temporary files are written by the engine after the run, never by the program. |
| ↳ Models from models.dev | ok | Image models come from models.dev output modalities. There are no classifier models (spec 6.2). |
| ↳ ADD and ADR | ok | No new crate, process, protocol plane or persistent store: the store lives in session entries and temporary files are caches. No ADR is needed. The ADD's trust section gains one line: programs can call models through tools. |

## 3. Design

### 3.1 Overview

```text
model ──run_code{code}──► engine: CodeTool (Sequential)
                            │ worker thread: QuickJS context (no std, no modules)
                            │   tools.x(args) / $`…` / read() …
                            ▼
                     host bridge (async) ──► ToolProgram::start_native
                                                │
                                   run_one_tool_call (nested)
                                   before_tool_call chain:
                                   read-only guard → self-kill → PreToolUse
                                   → plugin handlers → approval gate → checkpoints
                                                │
                                          tool executes
                                                │
                                   after_tool_call: PostToolUse (+updatedToolOutput)
                                                ▼
                     promise resolves in QuickJS ◄── result text / error
                            │
                            ▼
                  result: last value + console + toolsUsed + error
```

The work comes in four phases. **Phase 1** refactors the existing pieces
`run_code` depends on: hook output replacement for every tool, approval
prompts that know about calls from code, and tool program knobs for a
trusted host. **Phase 2** adds the interpreter and the tool. **Phase 3**
adds the setting and the protocol. **Phase 4** adds the desktop
transcript and the benchmark.

### 3.2 Components

| Layer | Path | Responsibility | Requirements |
| --- | --- | --- | --- |
| crate | `crates/evo-hooks/src/run.rs` | Parse `hookSpecificOutput.updatedToolOutput` into `Outcome::updated_output`, for `PostToolUse` only. | FR-21, FR-17 |
| engine | `crates/evo-engine/src/hooks.rs` | Apply `updated_output` in `after_tool_call`. A string replaces the text blocks and keeps the images. An object goes to the tool's registered output view (`register_output_view`). Anything else is ignored. | FR-21, FR-17 |
| crate | `crates/evo-agent/src/tool_program.rs` | Trusted-host knobs: `set_timeout_limit_ms` (only native code can raise the 120 s cap), `stop` with a reason plus `stopped()` (the person's **Stop code**), `is_active()`. | FR-11, FR-13, FR-14 |
| engine | `crates/evo-engine/src/approval.rs` | For a call whose `nested_parent().root_name` is `run_code`: `origin: "code"` in the payload and the options Allow · Allow <kind> for this chat · Stop code · Deny this call. **Stop code** stops the parent program and blocks the call. | FR-10, FR-11, FR-20 |
| desktop UI | `apps/desktop/src/features/chat/approval-panel.tsx` | Show **From code** for `approval.origin === "code"`. | FR-11 |
| engine | `crates/evo-engine/src/tools/code/` (`mod.rs`, `runtime.rs`, `bridge.rs`, `prelude.js`, `declarations.rs`) | `run_code`: the schema, a QuickJS context per call on a blocking worker, limits, the bridge to `ToolProgram`, the `$` / `read` / `edit` … prelude, the result shape, the output view for hooks, and declarations generated from tool schemas. | FR-3–FR-9, FR-12–FR-14, FR-17, FR-18, NFR-1–NFR-4 |
| engine | `crates/evo-engine/src/tools/info.rs`, `tools/mod.rs` | A table row for `run_code` (class `command`, not safe for read-only agents to skip checks: each call is checked on its own). Register it when code mode is on and the model supports tool calls. | FR-3, FR-19, FR-20 |
| engine | `crates/evo-engine/src/code_mode.rs` | Live state `CodeMode` (on/off), set by `--code-mode` and `set_code_mode`. Read when building the next request's tool list. | FR-1, FR-2, FR-3 |
| engine | `crates/evo-engine/src/rpc/protocol.rs`, `modes.rs`, `args.rs` | `--code-mode`, `set_code_mode {enabled}`, and `codeMode` in `get_state`. | FR-1, FR-2 |
| engine | `crates/evo-engine/src/child_agents.rs`, `session_roles.rs` | Children inherit code mode. An agent type with an explicit tool list without `run_code` does not get it. | FR-20 |
| desktop shell | `apps/desktop/src-tauri/src/engine.rs` | Read `experimental.codeMode` from the app database, pass `--code-mode` and broadcast `set_code_mode` on change. | FR-1, FR-2 |
| desktop UI | `apps/desktop/src/features/settings/` (Experimental group), `stores/ui-store.ts`, `stores/engine-store.ts` | The **Code mode** switch, the setting and the broadcast. | FR-1, FR-2 |
| desktop UI | `apps/desktop/src/features/chat/transcript.ts` and a `code-run` tool card | The **Code** row: description, status, duration, number of calls, the code, and the nested calls as their usual cards, from the journal entries. | FR-15, FR-16 |
| tests | `crates/evo-engine/tests/code_mode*.rs`, `scripts/bench/code-mode/` | The FR-10 check matrix, limits, faux-provider runs, and the SC-1 benchmark. | FR-10, SC-1 |
| crate | `crates/evo-agent/src/agent_tool.rs`, `agent_loop.rs` | `AgentTool::declared() -> bool` (default true). A request declares only declared tools. A model-issued call to an undeclared tool fails with "<name> can only be called from run_code". Nested calls see every tool. | FR-23, FR-24 |
| crate | `crates/evo-agent/src/tool_program.rs` | `list` pages without the 1 MiB whole-catalog bound for native hosts (`list_native`), so a large connector set still gives a catalog. | FR-26 |
| engine | `crates/evo-engine/src/code_mode.rs` | State: on/off, style (`on` / `only`), declaration budget. `shape(tools)` sets each tool's declared flag (exposure, style) and appends the FR-24 note. It rebuilds `run_code` from the listed tools. It runs on `set_code_mode`, on `configure_external_tools`, on reload and after `defaultTools`. | FR-23 – FR-25 |
| engine | `crates/evo-engine/src/tools/code/source.rs` (new) | Parse `// @options:` with pi's messages. The line becomes an empty line. | FR-30 |
| engine | `crates/evo-engine/src/tools/code/declarations.rs` | Pi's layout: intro, globals, `Nested tools:`, sections, namespaces, the budget, identifiers, return shapes. `ALL_TOOLS` / section text for `describeTool`. | FR-25, FR-27 |
| engine | `crates/evo-engine/src/tools/code/search.rs` (new) | BM25 ranker as pi's `tool-search/tool.ts`: k1 1.2, b 0.75, name weight 3, namespace weight 0.5, the whole-name bonus, stop words and simple stems. | FR-26, FR-33 |
| engine | `crates/evo-engine/src/tools/code/bridge.rs` | Structured replies: shell objects (head and tail of up to 1 MiB from `full_output_path`), `read` image blocks, connector `CallToolResult`. A failure resolves when the tool returned its object. Nested `usage` is summed for the result. | FR-27, FR-32 |
| engine | `crates/evo-engine/src/tools/code/prelude.js` | Pi's globals (`text`, `image`, `exit`, `store`, `load`, `ALL_TOOLS`, `searchTools`, `describeTool`, `describeNamespace`, `models`) with pi's limits and messages. The FR-6 shortcuts are built on the new shapes. | FR-26 – FR-28, FR-31, FR-32 |
| engine | `crates/evo-engine/src/tools/code/runtime.rs` | `__evo_out(kind, payload)` replaces `__evo_log`, with host-side output limits. `exit()` support, store snapshot in and writes out, per-run time from `@options`. | FR-28, FR-30, FR-31 |
| engine | `crates/evo-engine/src/tools/code/output.rs` (new) | The result text of FR-28 / FR-29, temporary files in `<temp>/evo-code/`, image saving, bounded `details`. | FR-28, FR-29 |
| engine | `crates/evo-engine/src/tools/code/store.rs` (new) | Read the branch's `evo.code_mode.store.v1` entries into a snapshot, and append `{set, delete}` after a successful run. | FR-31 |
| engine | `crates/evo-engine/src/tools/models.rs` (new) | Code-only tools `model_list` and `model_generate_images`, at most 4 at once per program, with usage on their results. | FR-32 |
| engine | `crates/evo-engine/src/tools/tool_search.rs` (new) | `tool_search`: BM25 over On search tools. It returns `added_tool_names` and pi's result text. | FR-33 |
| engine | `crates/evo-engine/src/session.rs` | The connectors section of the system prompt (FR-33). A change after the first request is appended as a message, as the prompt-cache spec allows. | FR-33 |
| engine | `crates/evo-engine/src/modes.rs`, `rpc/protocol.rs`, `args.rs` | `configure_external_tools` reads each definition's `exposure` and `namespace` and calls `code_mode::shape`. Arguments `--code-mode-style`, `--code-inline-budget`, and `set_code_mode {enabled, style?, inlineBudget?}`. | FR-23 – FR-25 |
| crate | `crates/evo-runtime/src/models_dev.rs` | `DevModel::output_image`, read from `modalities.output`. | FR-32 |
| crate | `crates/evo-tools/src/tools/bash.rs`, `powershell.rs` | `details.exitCode` and `details.wallTimeSeconds` on every result. | FR-27 |
| desktop shell | `apps/desktop/src-tauri/src/agent_tools/mcp.rs`, connector settings | Each definition carries `exposure` and `namespace {name, description, instructions}`, plus `structuredContent` in the result details. With code mode on, no `mcp_search_tools` swap for Code / On search tools. | FR-23, FR-26, FR-27, FR-34 |
| desktop UI | `apps/desktop/src/features/customize/connectors-section.tsx` | Exposure per connector and per tool: Direct, From code, On search, Hidden. | FR-23 |
| desktop UI | `apps/desktop/src/features/settings/sections/experimental-settings.tsx` | **Code mode style** and **Declaration budget**. | FR-24, FR-25 |
| desktop UI | `apps/desktop/src/components/ai-elements/code-run.tsx`, `code-run-model.ts` | Text items, images and the console block. Older runs render as before. | FR-28 |

### 3.3 Interfaces

**Hook output (FR-21).** `PostToolUse` hook JSON:

```json
{ "hookSpecificOutput": { "hookEventName": "PostToolUse",
  "updatedToolOutput": "[hidden]" } }
```

Rust:

```rust
// evo-hooks
pub struct Outcome { /* … */ pub updated_output: Option<Value> }
// evo-engine hooks.rs — a tool with a structured response registers a view.
pub struct OutputView {
    pub view: fn(&AgentToolResult) -> Option<Value>,   // what the hook sees as tool_response
    pub apply: fn(&AgentToolResult, &Value) -> Option<AgentToolResult>, // None = malformed, ignored
}
pub fn register_output_view(tool: &'static str, view: OutputView);
```

For a tool without a view, `tool_response` stays the text, as today.

**Tool program knobs (FR-11, FR-13, FR-14).**

```rust
impl ToolProgram {
    /// Raise the per-call `timeoutMs` cap. Native callers only; plugins keep 120 s.
    pub fn set_timeout_limit_ms(&self, max: u64);
    /// End the program: no new starts, active children cancelled, `stopped()` returns the reason.
    pub fn stop(&self, reason: &str);
    pub fn stopped(&self) -> Option<String>;
}
```

**Approval payload (FR-11).** The `ui` object gains `approval.origin`:

```json
{ "kind": "confirm", "title": "Run a command?", "description": "npm test",
  "approval": { "kind": "command", "tool": "bash", "origin": "code" },
  "options": [ { "title": "Allow" },
               { "title": "Allow commands for this chat", "permission": "allow-chat" },
               { "title": "Stop code", "permission": "reject-stop" },
               { "title": "Deny this call", "permission": "reject" } ] }
```

Esc picks the first rejecting option, which is **Stop code**. Older UIs
ignore `origin` and still draw the four options.

**`run_code` (FR-4, FR-8).**

```json
{ "name": "run_code",
  "parameters": { "type": "object", "required": ["code"],
    "properties": { "code": { "type": "string" },
                    "description": { "type": "string" } } } }
```

Result: one text block with the last value, then `--- console ---` with the
printed lines, then `--- error ---` if the program failed. `details` holds
`{code, result, stdout, stderr, toolsUsed, error?, calls}`, which is also
the hook view (FR-17).

**JavaScript prelude (FR-5, FR-6).** `tools.<name>(args)`, `tools.list()`,
`tools.describe(name)`, `` $`…` `` (`.text()`, `.json()`, `.lines()`,
`.nothrow()`), `read`, `write`, `edit`, `grep`, `glob`, `console.log`,
`console.error`.

**Protocol (FR-1, FR-2).** Argument `--code-mode` (off when absent).
Command `{"type":"set_code_mode","id":n,"enabled":true}` returns
`{"ok":true}`. `get_state` gains `codeMode: bool`. An older engine answers
an unknown command, and the store logs it once (as for `set_approval_mode`).

**Pi parity (FR-23 – FR-34).**

```rust
// evo-agent
pub trait AgentTool { /* … */ fn declared(&self) -> bool { true } }
// evo-engine code_mode.rs
pub enum Style { On, Only }
pub enum Exposure { Direct, Code, OnSearch, Hidden }
pub struct Settings { pub on: bool, pub style: Style, pub inline_budget: usize /* 3000 */ }
/// Declared flags, the FR-24 notes and a fresh run_code, from the registry.
pub fn shape(tools: Vec<HarnessTool>, exposure: &HashMap<String, Exposure>,
             namespaces: &[Namespace], settings: &Settings) -> (Vec<HarnessTool>, Vec<String> /* active */);
```

Connector definition, from the shell to `configure_external_tools`.
Older engines ignore the new fields.

```json
{ "name": "mcp__github__create_issue", "description": "…", "inputSchema": {},
  "exposure": "code",
  "namespace": { "name": "mcp__github", "description": "GitHub", "instructions": "…" } }
```

The connector result keeps `structuredContent` in
`details.structuredContent`. The bridge gives it to the program as
`{content, structuredContent, isError}`.

Command: `{"type":"set_code_mode","enabled":true,"style":"only","inlineBudget":3000}`.
Missing fields keep their values. `get_state` gains `codeModeStyle` and
`codeInlineBudget`.

Store entry: `customType: "evo.code_mode.store.v1"`, `data: {"set": {"k":
<json>}, "delete": ["k2"]}`.

Model tools. They are code-only and never declared. The prelude builds
`models.*` on them.

- `model_list {type, provider?, available?}` gives `ModelInfo[]`.
- `model_generate_images {provider, id, context, options?}` gives
  `ImagesResult`.

The result text format, the truncation text, the `@options` errors and the
store errors are pi's strings (spec FR-28 – FR-31). The tests compare them
verbatim.

### 3.4 Data and storage

- App setting `experimental.codeMode` (bool, default false) in the app
  database's settings table. No migration: settings are key/value.
- Nested calls are already journaled. `run_code`'s own result `details`
  goes in the transcript like any tool result.
- Interpreter state lives only for one call (FR-1 of ADR 0025, spec 2.2).
- Stored values (FR-31) are session entries of type
  `evo.code_mode.store.v1`, appended only after a successful run, and
  replayed from the root along the current branch.
- App settings `experimental.codeModeStyle` (`on` / `only`),
  `experimental.codeInlineBudget` (number) and the connectors'
  `exposure` (per connector and per tool, next to the connector
  permissions). No migration: settings are key/value.
- Temporary files: `<system temp>/evo-code/<run id>-output.txt` and
  `<run id>-<n>.<ext>` for images. Files older than seven days are removed
  when a code run starts.

### 3.5 Behaviour

1. The model calls `run_code`. The tool is Sequential, which the tool
   program requires.
2. The tool gets `tool_program::current()`, raises the timeout cap, and
   starts a QuickJS runtime on a blocking worker. The runtime has a 64 MB
   memory limit and an interrupt handler that checks the deadline and
   cancellation.
3. Each binding call sends `(name, args)` to the async side. A semaphore of
   8 bounds concurrency (the tool program's active limit). The async side calls `start`, waits, reads and
   releases the result, then resolves or rejects the JS promise.
4. Nested calls run the normal chain. The approval gate sees
   `root_name == "run_code"` and asks with the code options. **Deny this
   call** blocks only that call. **Stop code** calls `program.stop()`, so
   the next binding call and the interpreter see `stopped()`.
5. The deadline clock pauses while a prompt for one of its calls is open.
   The gate reports "waiting" through the tool program's progress.
6. At the end, the last value is serialised, the output is cut to the
   usual limit, and `details` is filled.

### 3.6 Errors and edge cases

| Case | What happens |
| --- | --- |
| Syntax error | Compiled before anything runs. The error and its line come back, with `toolsUsed: []`. |
| Throw halfway | The error and its line, with the list of finished calls. Their effects stay. |
| Time, memory or call limit | The interrupt or memory limit stops the program, or the end of its process does. The error names the limit (FR-13). |
| Stop turn | The cancellation token interrupts QuickJS and cancels children (FR-14). |
| Excluded tool | The bridge refuses it before `start`: "<name> cannot be called from code" (FR-12). |
| Engine exit mid-run | The tool result is lost like any in-flight call. The UI shows the row as interrupted from the journal. |
| Large output | Cut to the usual tool output limit, with a note. |

### 3.7 Security and trust

- The program's input is model output, which can be shaped by untrusted
  tool output. It is never trusted.
- The interpreter has no std, no modules, no `eval` of host strings, and no
  host functions except the bridge (ADR 0025). It runs in a process of its own,
  which has no keys and which the engine can always end (ADR 0034).
- A program gets a file with a command's whole output only when the engine made that
  file (`evo_tools::full_output`).
- What a hook hid is nowhere in what a program gets. What a hook says goes to the
  agent with the program's result, not into the program's data.
- Every effect is a tool call through the whole chain: guards, hooks,
  plugin handlers, the approval gate (with real arguments), checkpoints,
  the sandbox for shell commands, and connector permissions in the shell.
- **Stop code** and **Deny this call** come only from the person's answer
  in the UI dialog.
- `set_timeout_limit_ms` and `stop` are native-only. The plugin JSON
  surface cannot reach them.
- The setting is person-level. Project `.evo/settings.json` has no key for
  it (FR-1).
- Exposure only changes what the model is told. Every call from code
  still passes the connector permission (Allow / Ask / Block) and the
  approval gate. A Hidden tool is never registered.
- Model calls from code are tools, so the approval mode governs them.
  They are classed `command`: they send data to a provider and cost
  money. Their requests use the person's credentials from `evo-runtime`,
  which the program never sees.
- The store holds what a program chose to keep. It is session data like
  the transcript, and is never shared between chats.
- Temporary files are written by the engine, with names it chooses, in
  its own folder. The program never names a path.

### 3.8 Configuration

| Key | Type | Default | Where | Applies |
| --- | --- | --- | --- | --- |
| `experimental.codeMode` | bool | false | app database settings | live (`set_code_mode`), from the next model request |
| `--code-mode` | flag | absent | engine argument | at start |

UI: **Settings → Experimental → Code mode**.

| Key | Type | Default | Where | Applies |
| --- | --- | --- | --- | --- |
| `experimental.codeModeStyle` | `on` / `only` | `on` | app database | live, next request |
| `experimental.codeInlineBudget` | number (tokens) | 3000 | app database | live, next request |
| connector `exposure` (server and tool) | `direct` / `code` / `deferred` / `hidden` | `code` | app database, Customize → Connectors | next `configure_external_tools` |
| `--code-mode-style`, `--code-inline-budget` | engine arguments | `on`, 3000 | engine start | at start |

## 4. Alternatives considered

| Option | Why not |
| --- | --- |
| `updatedToolOutput` only for `run_code` | Owner's answer to Q4: the hook path is refactored once for all tools. |
| One prompt per program, showing the code | Owner's answer: one prompt per call, with real arguments. |
| Keep the 120 s nested timeout | `npm test` and builds would fail from code (FR-13). The cap stays for plugins. |
| Stop code via the result's `terminate` flag | It would also end the turn, because `terminate` merges into the outer result. A separate `stop` ends only the program. |
| Deno subprocess, V8, Boa | See ADR 0025. |
| `models.*` and `store` as host functions, as pi does | ADR 0025 allows no host binding other than a tool call. Model calls as code-only tools keep approvals and hooks on them. |
| List connector namespaces in the `run_code` description | Connecting a server would change the prompt prefix. Pi lists them in the system prompt and appends changes; so does this plan. |
| Keep the desktop's `mcp_search_tools` when code mode is on | It hides tools behind one direct tool that programs would also have to go through. Code exposure reaches them straight from code (FR-34). |
| Pi's worker pool, 256 MB and no default timeout | The owner kept Evo's limits (spec 6.2). |

## 5. As-built notes

- 2026-12-01 — Phases 6 – 10 (pi parity; T51 – T69). Classifier models
  were dropped by the owner (spec 6.2), and the `pi-decision` / System One
  rows of this plan with them.
  - **Shapes (FR-27).** The bridge builds each structured value from the
    call's text and `details`. The shell tools are unchanged, so a direct
    call reads exactly as before.
    - The exit status comes from the status line `bash` / `powershell`
      write (`Command exited with code N`, `PowerShell exited with code N`).
    - The whole output comes from `full_output_path`, or from the path in
      the tool's `Full output:` notice when the engine made that file.
    - Connector values come from `details.externalToolResult`, which the
      engine already kept for every app tool.
    - A non-zero exit and a connector `isError` resolve (`reply.resolves`);
      a timeout, an abort or a refusal still reject.
    - Found on the way: on PowerShell `.nothrow().exitCode` was `null`,
      since the prelude only knew bash's status line. The object API reads
      both.
  - **Exposure (FR-23, FR-24).** `evo-agent` gains two default trait
    methods, `AgentTool::declared` and `view_of`. The request and the
    prompt-prefix comparison (`offered_tools`) take declared tools only.
    - `code_mode::shape` rebuilds `View`s from the originals, so a note is
      never added twice. `declared()` reads code mode's state on every
      request, so a style change or a `tool_search` load needs no rebuild
      of the views.
    - `View::prepare_arguments` refuses a direct call to an undeclared tool
      (no `nested_parent`) before any hook or prompt.
    - `register_all` no longer adds `run_code`. `shape` adds it, along with
      `tool_search` (when On-search tools exist) and the two model tools,
      after every selection: start, reload, `configure_external_tools` and
      `set_code_mode`.
    - The system prompt's tool lines list declared tools only.
  - **Protocol.** `configure_external_tools` takes `ExternalToolEntry`, a
    definition plus `exposure` and `namespace`. `split_external` takes those
    apart before `ExternalToolDefinition`, which refuses unknown fields, is
    read. This plan's note that older engines ignore the fields was wrong:
    they refuse them. The shell and the engine ship together, so it does
    not matter.
  - **Declarations (FR-25).** Pi's layout, with these differences:
    - Evo's tools carry no prompt guidelines at this layer, so sections
      have none.
    - In the `on` style nothing is listed, because every tool a program
      can call is declared with its note. The description is then only the
      intro and the globals. This is pi's text plus Evo's shortcuts and
      example: about 2.4 KB (measured), plus one line on each declared tool (about 1.3 KB for the built-in tools), against 7.5 KB of description and declarations before.
    - The 1,700-character bound became 3,200.
  - **Discovery (FR-26).** `searchTools` runs BM25 in the prelude (no host
    function), and `tool_search` uses the same ranking in Rust; the tests of
    each use the same fixtures. `ToolProgram::catalog()` gives a native
    host the whole catalog, which the 1 MiB `list` bound could cut off with
    many connectors.
  - **Connectors notice (FR-33).** A `codeModeConnectors` custom message
    (display off) appended to the conversation when its text changes. The
    custom role reaches the model as a user message.
  - **Store (FR-31).** Writes travel as output kind 5. The engine saves
    them when the run neither failed nor was stopped (`exit()` counts as
    success). The chat's harness comes from `code_mode::set_host`, set when
    the session is built, so a subagent uses its chat's store.
  - **Models (FR-32).**
    - `ImagesOptions` gains `aspect_ratio` / `size`, sent as OpenRouter's
      `image_config`. OpenRouter is the only image API in `evo-ai`'s
      registry, so image models are OpenRouter's models.dev models that
      output images.
    - The key is the one a chat request would use
      (`provider_settings::request_key`).
    - Usage reaches `run_code` through the tool program's existing
      accounting.
  - **Shell.** No `structuredContent` change was needed (see Shapes). With
    code mode on, `definitions_for` sends every connector tool with its
    exposure and namespace instead of swapping in the search pair.
    - Code mode's three settings go to engines together in one
      `set_code_mode`. A change also reconfigures every engine's app tools.
    - `connectors.exposure` changes reconfigure them too.
  - **Benchmark.** `tasks-c.ts` is a tracker connector of 100 tools that
    the runner answers over `external_tool_request`. In the off arm the
    engine gets them all as direct tools, without the desktop's connector
    search. A one-word probe per arm reports the fixed prompt per request.

- 2026-12-01 — Phase 5 (output, limits, `@options`; T46 – T50).
  - `source.rs` parses the options line with pi's messages. A `1.0`-style
    number counts as an integer, as in JavaScript.
  - The runtime keeps its two host functions. `__evo_log(kind, text)` gains
    kinds 3 (`text`) and 4 (`image`, as `{data, mimeType}` JSON), and
    `__evo_exit()` is added; neither is an effect (ADR 0025). The host
    counts characters and items itself, so a program cannot get past the
    limits by replacing the prelude's functions.
  - `exit()` and the output limit set a halt that the interrupt handler
    honours. A program that catches the error still stops. After `exit()`
    the run succeeds with what it output so far.
  - `Limit::Output` is new; `details.limit` reads `output`.
  - A time limit or a stop gives no line in the error. QuickJS reports
    where the function began, not where the loop was.
  - The time message gives milliseconds when the limit is not whole
    seconds ("300 ms limit").
  - `output.rs` follows pi's `execute.ts` for the header, text headers,
    console block, `Script error:` with the calls made, and truncation.
    - The call statuses are `ok`, `error` and `cancelled`. The error head is
      the message and `    at code.js:<line>`, since the outcome keeps a
      line, not a stack.
    - Errors from `image()` use Evo's wording; pi's is not documented.
    - Sizes use pi's `formatSize` (`2B`, `1.5KB`). The helper in
      `evo_tools::truncate` writes `(1.5)KB`.
  - Each content part is its own block, as in pi. Images that tool calls
    returned are still attached after the output (FR-8); Phase 6 makes
    them values instead.
  - `details` keeps `result`, `stdout` and `stderr` up to 64 Ki characters
    each, and up to 256 `text()` items in 64 Ki characters. It also keeps
    `texts`, `imageLines`, `wallSeconds`, `maxOutputTokens`, `outputPath`
    and `stopped`. A hook's changed copy is rendered again from these
    fields.
  - Until Phase 6 rewrites the description, the `run_code` description
    names `text`, `image`, `exit` and `@options` in one line. Its
    1,700-character bound holds.
  - The Code row splits a run's text into Result, images, Console and
    Error (`codeRunOutput`). Text from earlier runs shows whole, as before.

- 2026-12-01 — FR-13: no call cap. `runtime::Limits::max_calls` is an
  `Option` (`None` by default; tests still set a cap), and the tool program
  capability gains `set_start_limit`, which `run_code` raises to no limit.
  The start budget is shared by a program's invocation tree, so a plugin
  tool called from code shares it; JSON callers (plugins) keep 128.
- 2026-11-22 — Phase 1 (refactors) implemented first, at the owner's
  request, before the interpreter (T1–T9).
  - The hook output path is split into pure functions
    (`replaced_output`, `post_tool_result`, `tool_response`) so it is
    tested without running hook processes.
  - The approval gate takes the origin lookup as a parameter (`gate`);
    `before_tool_call` passes `origin`, which reads
    `tool_program::nested_parent()`. Unit tests use a fixed `Origin::Code`.
    Stopping the real program from a prompt is covered by the T28 matrix.
  - The stop answer's reason reads "The user stopped the code at this
    <kind>." to match the gate's existing "The user declined this <kind>."
  - Concurrency is 8, not 16: that is the tool program's existing active
    limit (spec FR-7 updated).
- 2026-11-22 — Phase 2 (interpreter and `run_code`, T20–T29).
  - `rquickjs` 0.14 with only `std`. `Context::full` has no `require`,
    `process`, `fetch`, timers or module loader. Programs run with
    `eval_promise` (top-level await), whose completion is `{ value }`.
  - The interpreter runs on `spawn_blocking`; the bridge is a Tokio task.
    Tool calls cross on an unbounded channel. Replies come back on a
    `std::sync::mpsc` channel the worker waits on in 20 ms ticks, so time and
    cancellation are checked even while no JavaScript runs.
  - `ToolProgram` gained `wait(id)` (a `Notify`, no polling),
    `hold_clock()` / `paused()` (the approval gate holds the clock of the
    program it asks for) and `cancellation()`.
  - A nested call's own timeout is 24 h. The interpreter's limit, which
    leaves out prompt time, ends every call with the program. With the
    program's 10 minutes as the call timeout, a call waiting at a prompt was
    cancelled.
  - `ToolError` carries the call site's frames, taken while the call is
    still synchronous. QuickJS keeps no frames across `await`, so an uncaught
    tool error would otherwise have no line.
  - Once the person picks Stop code, the result's error is their reason,
    even when the program caught the refused call and failed later.
  - The `run_code` row is `read` and safe for read-only agents (each call is
    checked on its own). `NOT_FROM_CODE` and `NOT_FROM_CODE_PREFIXES` in the
    tool table list what programs may not call.
  - Shell results merge output and errors, so `.nothrow()` gives
    `{exitCode, output, ok}` (spec FR-6 updated). `grep` / `glob` need the
    `grep` / `find` tools, which chats do not register by default.
  - Children need no change (T29): a subagent's tools are the parent's
    active tools filtered by its agent type, wrapped by its guard.
  - The engine registers `run_code` only in Phase 3 (setting and protocol).
    Until then it is built in tests only.
- 2026-11-22 — Phase 3 (setting and protocol, T30–T33).
  - `code_mode.rs` keeps the state in an `AtomicBool`; `register_all`
    appends `run_code` (declaring the tools built before it) when it is on,
    and `set_code_mode` calls `code_mode::apply`, which adds or removes the
    tool in the harness registry and the active set (`set_tools`), so the
    next request follows. `settings.json#defaultTools` does not filter it:
    code mode is its own switch.
  - The wire contract for the command lives in
    `crates/evo-engine/src/rpc/protocol.rs` (as for `set_approval_mode`), not
    in `evo-protocol`.
  - The shell passes `--code-mode` to every chat engine it starts, nested
    sessions and scheduled task chats included (they are chats; the shell
    cannot tell a scheduled one apart there). The supervisor sends
    `set_code_mode` to set-up engines and keeps it as pending for one still
    starting, like the approval mode. The plugin-AI and memory-index engines
    never get it.
  - The Experimental page reads and saves `experimental.codeMode` itself
    (like Computer Apps); `ui-store.ts` only gains the section id and
    `engine-store.ts` is unchanged.
- 2026-11-22 — Phase 4 (transcript and benchmark, T40–T42).
  - The Code row reads its calls from the `run_code` result, not from the
    tool program journal: the journal's live events carry identities and
    phases only, and arguments and results sit in chunked bodies behind
    three more RPC commands. The bridge keeps a bounded copy of each call
    instead (string arguments cut at 1,000 characters, output at 4,000,
    details up to 8 KB, at most 256 KB per program; past that only names and
    outcomes), so the row comes back with the transcript after a restart.
  - While a program runs, the row lists each call's latest phase from the
    tool's progress updates (`details.toolProgram`), kept by the transcript
    reducer as `details.live`.
  - `code-run-model.ts` turns each call into an ordinary `ToolPart`, so
    `Tool` draws it as its usual card (terminal, diff, file). `Tool` returns
    `CodeRun` for `run_code`.
  - The benchmark is `scripts/bench/code-mode/` (bun): a generated sample
    project and 12 tasks with checks, run against the real engine in RPC
    mode. Its run is the owner's call, since it spends real tokens.
- 2026-11-22 — Benchmark rounds (tasks.md SC-1).
  - The tool description is short (about 1,600 characters) with one-line
    signatures (`tools.read({path, offset?, limit?})`) instead of typed
    declarations, which added about 5,500 tokens to every request. A prompt
    rule makes `run_code` the default for work that needs more than one call.
  - The system prompt is built at session start and on reload; turning code
    mode on live adds the tool at once and its prompt rule at the next
    reload.
  - A program may `return` at the top level: on a "return not in a
    function" syntax error it runs again as the body of an async function on
    the same lines.
  - `files(dir, ext?)` lists files with `find` (bash) or `Get-ChildItem`
    (PowerShell), so programs do not depend on `rg`.
  - `EditCheck` (`tools/lsp.rs`) skips the diagnostics wait for calls from
    code (FR-22): 40 edits had taken 420 s.
  - `scripts/bench/code-mode/tasks-b.ts` adds set B, multi-step tasks;
    set A sits near the two-turn floor with code mode off.
- 2026-11-22 — `read(path)` reads the whole file (FR-6). The read tool cuts a
  file at one page and ends the text with a "Use offset=N to continue"
  notice; its `details.truncation` carries the same fact, but the prelude
  returned only the text, so a program could save a cut file. The prelude
  now reads page by page (offset from the notice), joins the pages without
  the notices, and rejects with a `ToolError` for a line over the page
  limit or a file over 64 pages. A call with `offset` or `limit` is one call,
  as the tool answers. `.nothrow()` reports `truncated` from the same
  `details`. Each page is one call (FR-13).
- 2026-11-23 — Typed declarations (FR-18, T44). `declarations.rs` turns
  each callable tool's JSON Schema into a method of one
  `declare const tools: { ... }` block in the `run_code` description, in a
  `ts` fence after the prose. Mapping: `string` / `number` (and `integer`) /
  `boolean` / `null`; `enum` and `const` as literal unions; `type` lists,
  `anyOf` and `oneOf` as unions, `allOf` as an intersection; arrays as `T[]`
  and `items` / `prefixItems` lists as tuples; objects as type literals with
  `?` on fields not in `required` and `[key: string]: T` for
  `additionalProperties`; `$ref` to `#/$defs/…` or `#/definitions/…` resolved
  against the tool's schema; `nullable` adds `| null`; anything else, and
  nesting past six levels, is `unknown`. A tool with no fields takes `()`,
  one with only optional fields `args?`. Doc comments carry only the first
  sentence of each description (at most 160 characters), since the direct
  tools already carry the full text; an object whose fields have no docs
  stays on one line. The previous attempt with full descriptions cost about
  5,500 tokens per request. With first sentences, the engine's 16 callable
  built-in tools take 5,944 bytes (about 1,500 tokens; the one-line
  signatures took 752 bytes); `declarations::tests` holds them to 8,000
  bytes. Connector tools add their own share. Not yet measured with the
  SC-1 benchmark (it spends real tokens; the owner starts it).
