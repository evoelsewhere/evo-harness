# Evo in other apps (ACP) — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-12-26 |
| ADRs | [0031 A thin command line client of the engine](../../architecture/decisions/0031-a-thin-command-line-client-of-the-engine.md) |

## 1. Context and constraints

- `evo` already starts an engine, connectors and backup models
  (`crates/evo-cli/src/engine.rs`, `connectors.rs`, `fallback.rs`). `evo acp` is
  another front of these, beside the chat.
- `turn.rs` draws for a terminal and prints the reply on standard output, so its
  loop is not reused; `Engine`, `Connectors`, `Backups` and `Agents` are.
- Dependency: `agent-client-protocol` 5.10 with only `stdio` (Apache-2.0, Rust
  1.88; ours is 1.89). Its version 1 types are stable. Pinned to `~5.10`: the
  crate had several major versions this year.

## 2. Architecture check

| Rule | Result | Notes |
| --- | --- | --- |
| The engine owns agent logic | ok | messages are translated, nothing decided |
| Layers point down | ok | all in `evo-cli` |
| Protocol changes go together | n/a | the engine's protocol stays |
| Permissions, sandbox and trust stay in the path | ok | FR-6, spec A1 |

## 3. Design

### 3.1 Overview

```text
editor ──ACP v1, stdio──▶ evo acp ──JSONL──▶ engine of session 1
                             └──────JSONL──▶ engine of session 2
```

One task per session owns its `Engine`. The server only finds the session and
passes the request on, so a long turn never blocks another session or a cancel.

### 3.2 Components

Under `crates/evo-cli/src/acp/`. The first three neither know the connection nor
the engine: they can be written and tested apart from each other.

| File | Responsibility | Requirements |
| --- | --- | --- |
| `translate.rs` | an engine message to session updates | FR-4 |
| `permission.rs` | an engine question to a permission request, and the outcome back | FR-6 |
| `content.rs` | the blocks of a prompt to the engine's `message` and `images` | FR-3 |
| `mod.rs` | connection, `initialize`, sign-in, table of sessions | FR-1, FR-2, FR-8, NFR-1, NFR-3 |
| `session.rs` | a session's task: turn, cancel, options, backups, background agents | FR-3, FR-5, FR-7, FR-10 |
| `work.rs` | what subagents do, retries | FR-20, FR-21 |
| `history.rs` | earlier sessions as updates | FR-11, FR-13 |

`connectors.rs` gains the client's servers, `cli.rs` the command. The client's
servers go in a second `Pool`, on a file in a temporary folder: `set_app_servers`
keeps their addresses and keys in memory, but writes their tool lists and
permissions to the pool's file, and that must not be the person's `mcp.json`.

### 3.3 Interfaces

`Value` is an engine message; the other types are `agent_client_protocol::v1::schema`.

```rust
// translate.rs — remembers a call's arguments until its result
pub struct Translator { /* cwd, read, open calls */ }
impl Translator {
    /// `read` gives a file's text, for what a `write` replaces.
    pub fn new(cwd: PathBuf, read: fn(&Path) -> Option<String>) -> Self;
    pub fn updates(&mut self, message: &Value) -> Vec<SessionUpdate>;
    /// An open call as a question names it. A connector's question has no call
    /// id: the open call with the same tool and arguments is meant.
    pub fn call(&self, id: Option<&str>, tool: &str, args: &Value) -> Option<ToolCallUpdate>;
}

// permission.rs
pub fn request(session: &SessionId, call: ToolCallUpdate, question: &Value) -> Option<RequestPermissionRequest>;
/// The `ui_dialog_response`; anything but a listed choice is a refusal.
pub fn reply(question: &Value, outcome: Option<&RequestPermissionOutcome>) -> Value;

// content.rs
pub struct Prompt { pub message: String, pub images: Vec<Value> }
pub fn prompt(blocks: &[ContentBlock], cwd: &Path) -> Result<Prompt, String>;

// session.rs
pub enum Ask {
    Prompt(Prompt, CancellationToken, oneshot::Sender<Result<StopReason, String>>),
    SetOption { id: String, value: String, done: oneshot::Sender<Result<Vec<SessionConfigOption>, String>> },
    Close(oneshot::Sender<()>),
}
/// `turn` is the token of the running turn; without one a cancel does nothing.
pub struct Session { pub asks: mpsc::Sender<Ask>, pub turn: Mutex<Option<CancellationToken>> }
```

### 3.4 What becomes what

| Engine | ACP |
| --- | --- |
| `message_update` `text_delta` / `thinking_delta` | `agent_message_chunk` / `agent_thought_chunk` |
| `tool_execution_start` | `tool_call`, pending: the engine sends it before it asks |
| the call was allowed, or its first output | `tool_call_update` (in progress) |
| `tool_execution_end` | `tool_call_update` (completed or failed) |
| tools `read` · `edit`, `write` · `bash`, `powershell` · `web_search`, `web_fetch` · others | kinds read · edit with a diff · execute · fetch · other |
| `update_todos` | `plan` |
| `ui_dialog_request` of kind `confirm`; a connector that asks | `session/request_permission` |
| `agent_settled` completed · aborted · failed | `end_turn` · `cancelled` · an error with its text |

Permission kinds: "Allow" is `allow_once`, "for this chat" and "Always allow"
are `allow_always`, everything else is `reject_once`. The option's id is its
index, because the engine takes an index.

### 3.5 Behaviour

- A turn waits on the engine, the cancel and the answers to open questions at
  once. A question is asked in a task of its own: several can be open.
- Each turn has a token of its own, so a late cancel cannot hit the next turn.
  Cancel comes before anything else that is ready: open questions are refused
  and later answers to them ignored, `abort` is sent, and the turn still waits
  for `agent_settled`. From then on the answer is `cancelled`, also when the
  engine reports an error or had completed and only background agents worked. No
  backup model takes over, and no report is read.
- A second prompt while a turn runs is refused with an error; a message for the
  turn goes through `_session/steering`.
- A question can come before its `tool_execution_start`; `Engine::late_call`
  handles that, so the client knows the call first.
- After `agent_settled` with background agents at work, the turn goes on like
  `evo run`, and only then answers.
- Mode, model and thinking are config options. The mode is also sent as session
  modes, for older clients. A change of the mode uses `set_approval_mode`.

**Opening a session again** (FR-13). `Server::open` serves `new`, `resume` and
`load`. An earlier session is looked up by its whole id before an engine starts,
because `--session-id` makes a session that is not there. Its folder must be the
client's `cwd`. The engine of a killed `evo` ends up to half a second after it
and holds the session's lock until then, so `earlier` waits for the lock, ten
seconds at most. `load` feeds the messages through a new `Translator`.

**A message during a turn** (FR-14). Only the session's task knows whether a turn
runs, so it alone decides.

| When it comes | What happens |
| --- | --- |
| no turn, or it is being stopped | `promptRequired` |
| the engine has a run | `queue_message` as `steer`; `injected` once the engine has it |
| between runs, while agents work in the background | `injected`; run at once |

The engine's queue also takes a message when its run has just ended, and nobody
would read it before the next prompt. So after each run `take_back` waits for
open answers and cancels every entry (`cancel_queued` tells whether it was read);
an `abort` tells how many it gave back. What was unread runs as a prompt of its
own before the client gets its answer. After a stop or an error it goes into the
queue for the next prompt (`nextTurn`), which survives the process.

**The shell** (FR-15). `OsExecutionEnv` asks `chosen_shell` for every command, so
no place that builds an environment can miss it; the shell lines of skills ask it
too. `require_shell_path` is a switch of the process without a way back.

**A read-only configuration** (FR-16). The engine's lease on the folder keeps the
app from changing resources under it. Where the folder cannot be written, an
existing lease is joined through a read-only handle, and none is created.

**Subagents** (FR-20). The session subscribes to the engine's mesh at level `full`,
which has every event of every agent. `work.rs` keeps a `Translator` per agent,
so their calls look like the agent's own; `translate::of_agent` gives them the id
`<agent>/<call>`, because ids are unique only within one agent. A report comes
with each change; between them a timer in the session's task sends one a minute.
It says since when nothing happened, so a client can still tell a hang.

**Slow connectors** (FR-19). The engine gives a call of a connector a minute, but
the clock rests while the client says so (`external_tool_waiting`). `evo acp`
says it for the whole call and has a limit of its own (`CALL_WITHIN`).

### 3.6 Errors and edge cases

- An engine that ends by itself fails the open prompt with its last words; the
  session is gone, the others go on.
- End of input: close all sessions at once, and exit after 5 seconds whatever is
  left (`Engine::stop` and `Connectors::stop` may take longer one after the
  other). Engines end with their client by themselves (`engine::end_with`).
- Diffs: of an `edit` the replaced parts, from its arguments. Of a `write` the
  whole file, with the old text read when the call starts. The engine does not
  report the old text; when the file already has the new one, the call is shown
  without a diff rather than as a new file.
- A linked file is given as its path; the agent reads it. Links outside `cwd`
  are passed on: the engine's rules decide.

### 3.7 Security

- The mode starts as "Ask" whatever the app has saved.
- Unknown outcomes, unknown option ids and lost connections are refusals.
- A shell that is set but missing is an error, never the system's own.
- `print!`, `println!` and `text::print` are not allowed under `acp/`.

## 4. Alternatives considered

| Option | Why not |
| --- | --- |
| Our own JSON-RPC and types | more code, and the types change with the protocol |
| ACP in the engine | the engine keeps one protocol (ADR 0001, 0031) |
| Reuse `turn.rs` behind a trait | most of it is drawing; a trait would touch code that works |
| Answer `injected` only when the agent has read it | a client would wait as long as a tool runs |
| `EVO_SHELL_PATH` read where the tools are built | three places today, and the next one would be forgotten |
| Version 2 now | a preview; editors speak version 1 |

## 5. Building it with OpenCode

Claude writes the skeleton with the signatures above, and the parts that share
state (`mod.rs`, `session.rs`). OpenCode agents write the parts marked [P], each
in one file of its own, in the same checkout. None of them commits, edits
another file or changes a signature; who needs that stops and says so. Slice 2
needs changes in the shared files, so Claude connects those parts.

| Part | Model |
| --- | --- |
| `translate.rs` | `opencode-go/kimi-k3.1-pro` |
| `permission.rs`, `content.rs` | `opencode-go/deepseek-v4-pro` |
| test client and end-to-end tests | `opencode-go/glm-5.4` |
| review of the whole | `opencode-go/qwen4-max`, `opencode-go/kimi-k3.1-pro` |

Claude reads every diff, runs the tests itself, and reproduces each finding of a
review before acting on it. If OpenCode's usage runs out, the same work goes
through `evo run` with the person's Xiaomi models.

## 6. As-built notes

2026-12-24, before building: OpenCode (`kimi-k3.1-pro`) reviewed this plan. Its
findings on cancelling, shutdown, the connectors' file, call ids, diffs and
pending calls were checked against the code and are worked in above. A second
reviewer ran out of time without a result.

2026-12-24, after building: `qwen4-max` found that a refused call was shown as
running, and that `session/close` had no time limit; both are fixed. A second
review (`mimo-v2.6-pro`, through `evo run`) had six findings; none held up
against the code and the protocol.

2026-12-24, on Linux and Intel macOS: the engine refuses a run or a model change
in the moment after `agent_settled`, so `evo` sends those again. A stop that came
while the engine saved the end of a turn hung it, for the app as well; the engine
now keeps the run going while it aborts (`abort_beside` in
`crates/evo-engine/src/modes/prompt.rs`).
