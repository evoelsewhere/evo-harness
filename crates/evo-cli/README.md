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
