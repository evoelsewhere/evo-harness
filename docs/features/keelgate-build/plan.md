# Keelgate build (`evo-keelgate`) — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-12-25 |
| ADD sections | [5.1 Crate layers](../../architecture/README.md#51-crate-layers) |
| ADRs | [0033 The keelgate build is the engine without its `full` feature](../../architecture/decisions/0033-the-keelgate-build-is-the-engine-without-its-full-feature.md) |

## 1. Context and constraints

- `evo acp` starts the same program again as the engine, one process per session
  ([acp plan](../acp/plan.md)). `evo-keelgate` does the same.
- A static musl program cannot open native libraries, so extensions could not work
  there in any case.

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
the UI guide, document preview, memory and learning, code mode, language servers,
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
- Measurements: [tasks.md](tasks.md#3-measurements).
