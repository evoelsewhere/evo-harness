# Command line — Coverage

What evo-harness can do, and where `evo` has it. Compared with the engine's
commands (`crates/evo-engine/src/rpc/protocol.rs`) and the app's features on
2026-12-23, v4.20.2.

## In `evo`

| Feature | Where |
| --- | --- |
| Tools, system prompt, sandbox, saved compaction and code mode settings | the engine itself |
| Tasks, chat, queue, message to a running turn | `evo run`, `evo`, Enter, Tab |
| Approvals, questions, taking back "Allow for this chat" | asked; `/approval`, a new session starts without |
| Models, thinking, speed modes | `/model`, `/thinking`, `/speed`, `evo models` |
| Backup models when usage is used up (only `evo` has this) | `--fallback`, `evo models --save-fallback` |
| Editors and other apps, over the Agent Client Protocol (only `evo` has this) | `evo acp` |
| Pictures | `@shot.png`, `run --image` |
| Sessions: list, show, resume, copy, delete, go back | `evo sessions`, `--resume`, `--fork`, `/new`, `/resume`, `/rewind` |
| Checkpoints | `/undo`, `/redo` |
| Side questions, context breakdown, compaction | `/btw`, `/context`, `/compact` |
| Usage history, plan limits | `evo usage`, `/usage` |
| Commit messages | `evo commit` |
| Memory, instructions | `evo memory`, `evo instructions`, `--no-memory` |
| Skills, hooks, subagents | `evo skills`, `evo hooks`, `evo agents` |
| Language servers | `evo lsp` |
| Plugins and marketplaces | `evo plugins` |
| Connectors | `evo mcp` |
| Providers | `evo login`, `evo logout`, `evo providers` |
| Worktrees | `--worktree`, `evo worktrees` |

## In the engine, not in `evo`

| Feature | Why |
| --- | --- |
| Saving the settings for compaction, code mode, web search and limits | they are in the app's `evo.db`, which `evo` only reads; the saved values apply |
| Titles for sessions | the app keeps them in `evo.db`; `evo` shows the first message |
| Endpoints of one's own | added in the app; `evo` uses them (`--model <endpoint>/<model>`), `evo login <endpoint>` replaces the key, `evo logout <endpoint>` removes it |
| Custom providers in `models.json` | edit the file |

## In the app only

These run in the desktop shell, not in the engine. `evo` could have them only
through a secured way into the running app (phase E in [tasks.md](tasks.md)).

| Feature |
| --- |
| Browser, the person's Chrome, computer control, terminal panel |
| Scheduler, Evo Mates and channels, nested sessions, notifications |
| Connected apps and built-in connectors |
| Plugin pages, plugin settings and sign-ins, connectors and code of plugins |
| Office previews |

Several accounts per provider need a change to how the engine stores
credentials (phase D).
