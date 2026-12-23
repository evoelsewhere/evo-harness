---
name: evo-cli
description: Use the Evo agent from a shell with the `evo` command. Run a coding task with another agent and read its result, resume an Evo session, or see which models, providers and tools Evo has. For scripts and agents; not for controlling the open Evo app.
---

# evo

`evo run` gives one task to the Evo agent and prints its reply. The agent works
in the current folder with Evo's own tools, and starts without your context:
put everything it needs in the task.

```sh
evo run --json "Find why tests/login.rs fails. Do not change files."
git diff | evo run --json "Review this diff" -
evo run --json --resume <sessionId> "Now fix it" --approval auto-edits
```

## Read the result

With `--json`, standard output is exactly one JSON value:

```json
{"ok": true, "outcome": "completed", "reply": "…", "error": null, "sessionId": "…", "refused": [], "usage": {}, "worktree": null}
```

| Exit code | Meaning |
| --- | --- |
| 0 | done |
| 1 | failed: read `error` |
| 2 | wrong usage: read `error` |
| 3 | done, but the tools in `refused` were not allowed to run |
| 130 | stopped |

`ok` is true only with exit code 0. The reply is the agent's claim: check the
files or run the tests yourself.

## Permissions

Nobody can be asked in a script, so edits and commands are refused by default.
Choose the least that is enough, and only what your person allows you:

- nothing: reading and searching only
- `--approval auto-edits`: may change files, no commands
- `--approval auto`: may change files and run commands without asking

## Keep changes apart

`--worktree` (or `--worktree=name`) works in a new Git worktree from the last
commit. Your folder stays as it is; `worktree` in the result says where the
changes are.

```sh
evo run --json --approval auto-edits --worktree=fix-login "Fix the login test"
evo worktrees show fix-login
evo worktrees apply fix-login      # into this folder, uncommitted
```

Files Git ignores (`.env`, build output) are not applied: `apply` lists them and
stops; copy what is needed, then `--force`.
`evo worktrees discard <name> --force` deletes changes for good: only when your
person wants that.

## Connectors (MCP)

The agent has the tools of the connectors set up in the Evo app, and of the
project's `.mcp.json` once your person approved them. Tools that ask are
refused in a script (exit code 3) unless `--approval auto`; blocked ones never
run. `--no-mcp` leaves connectors out and starts faster.

```sh
evo mcp list
evo mcp add docs https://example.com/mcp
evo mcp add notes --env 'TOKEN=${TOKEN}' -- npx -y some-server
evo mcp permit notes add_note allow      # allow, ask or block
```

A connector runs a program with your person's rights: `add` and `approve` only
what they asked for. `evo mcp login <name>` opens a browser and is for them.

## Connect a provider

`evo login <provider>` is for your person: a browser sign-in, or a key typed
hidden. Never ask them to give you a key. A script that has one already pipes
it: `evo login <provider> --key-stdin`. `evo logout <provider>` disconnects the
Evo app too.

## Other commands

All take `--json`.

```sh
evo doctor              # is a model connected, does the engine start
evo models              # provider/model, for --model
evo models --save-fallback <a>,<b>   # take over when usage is used up; once: --fallback
evo models --default <model>   # what new sessions use, also in the Evo app
evo providers
evo agents              # kinds of subagent; also: evo skills, evo hooks
evo tools               # the agent's tools here
evo prompt              # its system prompt here
evo sessions list
evo sessions show <id>
```

Options for all: `-C <folder>`, `--model <provider/model>`, `--thinking <level>`,
`--continue` (last session of the folder), `--ephemeral` (keep no session).

```sh
evo run --image shot.png "What is wrong here?"
evo run --fork <id> "Try it another way"      # the first session stays as it is
evo memory list         # also: show, add (text on standard input), history
evo instructions        # which AGENTS.md files apply
evo lsp list            # language servers; install <id>
evo plugins list        # also: available, install, marketplaces
evo usage --days 7      # tokens and cost
evo usage --limits codex
evo commit              # prints a message for what is staged; --yes commits
```

`--tools read,grep` and `--exclude-tools` narrow what the agent has.
Memories, instructions, skills, hooks, language servers and plugins are shared
with the Evo app: change them, use `--force` or approve a plugin only when your
person wants that.

## Limits

No browser, computer control, Scheduler, Evo Mates, or connectors of plugins or
built into the app. One account per provider. Sessions of the app are not
listed.
