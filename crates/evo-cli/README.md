# evo-cli

`evo`, the command line client of the Evo engine: a chat in the terminal, one
task from a script, sessions, and information.

Releases have it ready to run (`evo-cli_*`). From source:

```powershell
cargo install --path crates/evo-cli --locked
evo login            # or use what the Evo app is connected to
evo doctor
evo
evo run "explain this project"
```

The program is both halves: the client starts it again as the engine
(`evo_engine::host::run`) and talks to that over the JSONL protocol. Tools,
prompts, models and permission rules are the engine's
([ADR 0031](../../docs/architecture/decisions/0031-a-thin-command-line-client-of-the-engine.md)).
For what it does see the [spec](../../docs/features/command-line/spec.md); for
other agents, [SKILL.md](SKILL.md).

In a terminal the chat has an input box at the bottom: `/` lists commands and
skills, `@` finds files, `?` shows all keys. Replies are drawn from their
Markdown in the Evo app's colours; `/theme light` or `EVO_THEME=light` suits a
light terminal. `NO_COLOR=1` gives plain text read line by line; pipes and
`--json` always do.

`evo mcp` manages the connectors, in the app's own `mcp.json`. `evo memory`,
`instructions`, `skills`, `hooks`, `lsp` and `plugins` manage what else the app
and `evo` share; [coverage](../../docs/features/command-line/coverage.md) lists all
features and what only the app can do.

`evo models --save-fallback opencode-go/glm-5.4,xiaomi/mimo-v2.6-pro` names the
models that take over, in this order, when a model's usage is used up.

`evo run --worktree "…"` works in a Git worktree of its own; `evo worktrees`
reviews, applies or discards what it changed.

## In an editor

`evo acp` is an agent for editors and apps that know the
[Agent Client Protocol](https://agentclientprotocol.com). The editor starts it;
you only name it in its settings. It asks before edits and commands until you
pick another mode in the editor. Connect a provider first, with `evo login`.

Zed, in `settings.json`:

```json
{ "agent_servers": { "Evo": { "type": "custom", "command": "evo", "args": ["acp"] } } }
```

JetBrains IDEs, in `~/.jetbrains/acp.json`:

```json
{ "agent_servers": { "Evo": { "command": "evo", "args": ["acp"] } } }
```

Other clients (Neovim and VS Code have them as extensions) want the same: the
command `evo` with the argument `acp`. Give the full path when `evo` is not on
the editor's `PATH`. `--model`, `--thinking`, `--approval`, `--fallback` and
`--no-mcp` after `acp` hold for every session.

An app that starts `evo acp` itself can rely on this
([spec](../../docs/features/acp/spec.md), FR-13 to FR-18):

- `session/resume` and `session/load` open an earlier session again, also after
  `evo` was killed. The folder must be the same one.
- `_session/steering` gives the agent a message during its turn.
- `EVO_SHELL_PATH`, an absolute path: the shell of every command.
- `EVO_CODING_AGENT_DIR` can be read-only when `EVO_CODING_AGENT_SESSION_DIR`
  is a folder that can be written.
- `_meta.evo` of a tool call has the tool's name, a failed command's exit code
  and a loaded skill.

## Tests

```powershell
cargo build -p evo-engine
cargo build -p evo-mcp --example echo_server
cargo test -p evo-cli
```

They run the real `evo` against a scripted model on 127.0.0.1, with an agent
folder of their own: no provider, no cost, none of your data. `tests/parity.rs`
compares `evo` with `evo-engine`, so build that first.

`EVO_CLI_DEBUG=1` prints the engine's process id.
