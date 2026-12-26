# Keelgate build (`evo-keelgate`) — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-12-26 |
| ADD sections | [5.1 Crate layers](../../architecture/README.md#51-crate-layers) |
| ADRs | [0033 The keelgate build is the engine without its `full` feature](../../architecture/decisions/0033-the-keelgate-build-is-the-engine-without-its-full-feature.md), [0034 The keelgate build runs programs in a process of their own](../../architecture/decisions/0034-the-keelgate-build-runs-programs-in-a-process-of-their-own.md) |

## 1. Context and constraints

- `evo acp` starts the same program again as the engine, one process per session
  ([acp plan](../acp/plan.md)). `evo-keelgate` does the same.
- A static musl program cannot open native libraries, so extensions could not work
  there in any case.
- Code mode ([plan](../code-mode/plan.md)) runs its interpreter on a thread of the
  engine. QuickJS asks an interrupt handler whether to stop, but some of its own
  loops never do: `Array.prototype.reverse.call({ length: 2 ** 53 - 1 })` goes on
  for ever, and a thread cannot be ended from outside.

## 2. Architecture check

| Rule | Result | Notes |
| --- | --- | --- |
| The engine owns agent logic; the shell relays and provides native features | ok | the fixed profile is in the engine |
| Layers point down; library crates stay free of engine/desktop concerns | ok | `evo-extensions` gets a feature, no knowledge of keelgate |
| Protocol changes update `evo-protocol`, the engine and the desktop together | n/a | commands that are gone answer with an error |
| Models come from models.dev; no hardcoded model facts | deviation | ADR 0033: this build knows only `models.json`, which keelgate writes |
| Real engine in the app; settings and credentials reload live | n/a | |
| Untrusted input stays untrusted; permissions, sandbox and project trust stay in the path | ok | no workspace is trusted; policy is enforced around the program |
| Desktop UI structure and `DESIGN.md` | n/a | |

## 3. Design

### 3.1 Overview

```text
evo-cli
  src/main.rs      evo            feature full ──► evo-engine, full
  src/keelgate.rs  evo-keelgate   without it  ──► evo-engine: keelgate.rs + absent.rs
        └─ shared: acp/, engine.rs, connectors.rs, agents.rs, fallback.rs, images.rs, text.rs

evo-keelgate acp ──► evo-keelgate, as the engine ──► evo-keelgate, as the interpreter
                     one per session                  one per program, empty environment
```

### 3.2 Components

| Layer | Path | Responsibility | Requirements |
| --- | --- | --- | --- |
| crate | `crates/evo-extensions/src/loader.rs` | without `native` nothing is loaded, and no folder is looked at | FR-3 |
| engine | `crates/evo-engine/src/keelgate.rs` | the tools and the fixed start options | FR-2, FR-3, FR-4 |
| engine | `crates/evo-engine/src/absent.rs` | what kept code calls of the parts that are gone | FR-5, FR-6 |
| engine | `crates/evo-engine/src/hooks.rs`, `hooks/waited.rs` | hooks as programs; those that are waited for | FR-11, FR-12 |
| engine | `crates/evo-engine/src/repository.rs` | the text of a repository | FR-13 |
| engine | `crates/evo-engine/src/agents.rs`, `tools/agent.rs` | the limits of an agent file | FR-14 |
| engine | `crates/evo-engine/src/code_mode.rs`, `tools/code/` | code mode, as in `evo` but for what `cfg!(feature = "full")` leaves out; `tools/code/runtime.rs` has the limits of both builds | FR-15, FR-16 |
| engine | `crates/evo-engine/src/tools/code/process.rs` | the interpreter's process, both ends | FR-16, FR-17 |
| engine | `crates/evo-engine/src/tools/code/bridge.rs` | what a program gets of a call's result | FR-17 |
| engine | `crates/evo-engine/src/nested_calls.rs` | the calls of a program as events | FR-18 |
| crate | `crates/evo-agent/src/events.rs`, `crates/evo-protocol` | `AgentEvent::ToolProgramCall`; on the wire the three events of a tool call with `parentToolCallId`. Only this build sends them | FR-18 |
| cli | `crates/evo-cli/src/acp/translate.rs` | `_meta.evo.parentToolCallId` ([acp FR-26](../acp/spec.md)) | FR-18 |
| crate | `crates/evo-hooks` | features `shell` and `http`, both off here | FR-11 |
| crate | `crates/evo-harness/src/agent_harness/` | a callback that is awaited before a compaction | FR-11 |
| engine | `cfg!(feature = "full")` in `agents.rs`, `customize.rs`, `provider_settings.rs`, `resource_management.rs`, `skill_runtime.rs`, `session/` | no agent types or skills from the workspace or the home folder, no database, no lease file, no shell lines | FR-3, FR-6, NFR-1 |
| cli | `crates/evo-cli/src/keelgate.rs`, `src/keelgate/` | the program; requires `EVO_SHELL_PATH` before anything else | FR-1, FR-6 |
| cli | `cfg!(feature = "full")` in `crates/evo-cli/src/acp/` | one mode, no sign-in | FR-4 |
| CI | `.github/workflows/keelgate-build.yml`, `.github/scripts/keelgate_smoke.py` | tests, packages, release | FR-8, FR-9, NFR-3 |

### 3.3 Interfaces

```bash
cargo build -p evo-cli --no-default-features --features keelgate --bin evo-keelgate
cargo clippy -p evo-cli --no-default-features --features keelgate --bin evo-keelgate --test keelgate
cargo test -p evo-cli --no-default-features --features keelgate --bin evo-keelgate --test keelgate
```

| Variable | Use |
| --- | --- |
| `EVO_CODING_AGENT_DIR` | `models.json`, `settings.json`, `skills/`, `agents/`; may be read-only |
| `EVO_CODING_AGENT_SESSION_DIR` | sessions; must be writable |
| `EVO_SHELL_PATH` | the shell of every command |

A release has `evo-keelgate_<version>_linux-x64.tar.gz`, `…_linux-arm64.tar.gz`
(each `evo-keelgate`, `LICENSE`, `NOTICE`) and `evo-keelgate_<version>_SHA256SUMS.txt`.

### 3.4 What is left in

Out of the binary: Office and its skills, web search and fetch, `docs`, widgets,
the UI guide, document preview, memory and learning, language servers, the `models`
and `store` of code mode and its `tool_search`,
the loading of native extensions, plugins and marketplaces, provider
sign-ins and usage, the bundled models.dev copy and its updates, channels and
mates, plugin AI, turn checkpoints, commit messages, the terminal chat and every
other command of `evo`.

Too entangled to cut now, and not reachable:

| Part | Why it is still there | Why it is not reachable |
| --- | --- | --- |
| types of `evo-extensions` | the engine's sessions, dialogs and reloads are written with them | nothing can be loaded |
| the session mesh | subagents report through it | its tools are not registered; no hub is connected |
| `evo-worktrees` | the `agent` tool's code for worktrees | isolation is refused, and is not in the tool's parameters |
| the application database's code | the usage history is written with it | it is never opened; sessions are JSONL files |
| sign-in to MCP servers (OAuth) | part of `evo-mcp`'s connections | a server that asks for it is an error; there is no command to sign in |
| the other providers' protocols | `models.json` chooses one by `api` | only providers of `models.json` exist. Do not name Bedrock there: its sign-in can start a program that `~/.aws/config` names |

### 3.5 Behaviour

As [acp plan 3.5](../acp/plan.md#35-behaviour), with no questions, and:

- After a run that completed, the engine runs the `Stop` hooks and only then sends
  `agent_settled`. A block starts another run in the same `prompt`. So a client
  sees one long turn. A hook that runs for more than 5 seconds is told of with
  `{"type":"hook_progress","event":"Stop","id":"…","active":true}`, and with `false`
  when it ended; `agentId` names a subagent. Nothing else comes from the engine
  meanwhile.
- `SubagentStop` works the same inside the subagent's run. While a hook runs the
  subagent does not count as quiet.
- The normal engine runs both in the background, where they cannot block. That is
  documented and stays.
- The repository is looked at again before each prompt, because the agent often
  fetches it itself. What changed reaches the model as an update note
  ([prompt cache](../prompt-cache/spec.md)).

**Programs** (FR-15 to FR-18).

1. `run_code` starts this program again with nothing in the environment but
   `EVO_CODE_HALF=1`. `main` looks for that first, so it is the interpreter and
   nothing else. It reads the program and the limits as one JSON line, lowers its own
   limits, and runs it.
2. Each tool call goes to the engine as a line; the bridge starts it as any call of a
   program ([code mode plan 3.5](../code-mode/plan.md)) and sends the reply back.
3. The engine kills the process when the turn is stopped, 2 seconds after the time
   limit if it did not end by itself, or when it says something it should not. The
   kernel ends it after 35 seconds of processor time.
4. The tool program tells `nested_calls.rs` of each call's start, its execution and
   its end. These go the way of the agent's own events, so they stay in order: after
   the start of `run_code`, before its end. That way is a queue of 256 (1024 for
   subagents) that drops the oldest when the client is slow. So a call waits while
   more than 64 are unread.
5. The id of such a call is `<id of run_code>/<number>`. Numbers start again with each
   engine process; ids of the model's calls do not.

`session/load` replays the call of `run_code` with its code and its result, not the
calls of the program.

### 3.6 Errors and edge cases

- Built with `full`: a compile error.
- No `EVO_SHELL_PATH`, or not a file: each command fails and says so; nothing
  falls back to the system's shell.
- `session/set_mode` with another mode than `auto`: an error.
- An RPC command that is gone: `<command> is not in this build`.

### 3.7 Security and trust

The workspace and what the agent writes are hostile. So nothing of this program
starts another program because of a file there: `git` would follow the
repository's own settings, and shell lines of skills would run beside
`EVO_SHELL_PATH`. The client's MCP servers and the hooks of the config folder are
trusted like its command line.

The text of a repository can mislead the agent, as with every harness that reads
it. `repositoryContent` is the switch for that; what the agent can do then is
limited around this program, not in it.

What a model writes is as hostile as the workspace. Checked for `run_code`, on
2026-12-26:

| Way out | Why it is closed |
| --- | --- |
| Something in the interpreter: files, modules, processes, timers | QuickJS is built without its `std` and `os`; `import()` of anything fails; `Atomics.wait` throws. The globals are looked at in a test |
| A tool the agent does not have | the call goes to the tools that are active for this agent. `run_code`, `agent` and `message_agent` are refused on top |
| A check that only direct calls pass | a nested call runs through the same function as a direct one: hooks before and after, the read-only guards, the limits for the tool meant by `mcp_call_tool`, the denied files, the session's record |
| The bridge itself | it opens no file for a program. The program reads the file with a command's whole output with `read`, which is checked like every call |
| What a hook hid | when a hook replaced an answer, a program gets nothing of the first one, the details of the result included |
| Holding the engine | see 1 and 3.5: its own process, killed |
| Using up the container | limits on memory, processor time, calls, data that waits and output, on both ends of the pipe; a line of the process is at most 64 MiB |
| A hole in QuickJS | the process has no keys, and before it runs the program it can open no file or socket (`RLIMIT_NOFILE`), start no process and, on Linux, call nothing of the kernel but memory, time and its pipes (seccomp) |

Left open: the process shares the user and the container with the engine, so the
seccomp filter is what keeps the two apart if QuickJS is broken. It does not limit how
much a program says through its pipes beyond the limits above.

### 3.8 Configuration

`settings.json` of the config folder is read as by `evo`, except for what is fixed.

## 4. Alternatives considered

See [ADR 0033](../../architecture/decisions/0033-the-keelgate-build-is-the-engine-without-its-full-feature.md).

## 5. As-built notes

- `.evo/agents` of a workspace is read by `evo` even when the folder is not
  trusted. This build does not read it.
- A model without `contextWindow` in `models.json` is never compacted: the engine
  does not know when a conversation is full. The bundled models.dev copy does not
  help there; it is only for the providers Evo knows by itself.
- `evo` runs programs as before, on a thread of the engine. The endless loops of
  QuickJS, the file that a command can name, the results that hooks replace, and
  hook notes inside the text that `read` gives a program are there too. They are
  weaker there, since the person's commands can do as much, but they should be looked
  at for the app.
- Each call of a program is written to the session with its input and its result. The
  check of where such an entry belongs went back to the start of the session, so
  calls took longer and longer (45 ms each after 500). It stops at the last entry of
  the program's calls now (`evo-harness`, `tool_program_journal.rs`), for `evo` too.
- The interpreter's process waits until its threads run before the system call filter
  comes: a thread needs more of the kernel to start than it may have later, and glibc
  ends the process when it does not get that.
- Measurements: [tasks.md](tasks.md#3-measurements).
