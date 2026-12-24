# Command line — Spec

| | |
| --- | --- |
| Status | In progress |
| Area | new crate `evo-cli` |
| Created | 2026-12-23 |
| Updated | 2026-12-23 |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |
| Related | [approval modes](../approval-modes/spec.md), [ADR 0031](../../architecture/decisions/0031-a-thin-command-line-client-of-the-engine.md) |

## 1. Summary

`evo` lets a person, a script or another agent use Evo from a terminal, with
the app closed. It runs the same engine as the desktop app, so the tools, the
system prompt, skills, memory, permissions and models are the engine's own.

## 2. Scope

### 2.1 Goals

- Chat in a terminal, and run one task from a script.
- See and resume the sessions started from the command line.
- See which models, providers and tools Evo has, and what is wrong when it
  does not work.
- Connect and disconnect model providers without the app.
- See the agents, skills and hooks Evo has here, and what subagents do.
- Work in a Git worktree, then review and apply or discard its changes.
- Use the person's connectors (MCP servers), and manage them without the app.
- Output a program can read, for every command except the chat.

### 2.2 Non-goals

- Browser, computer control, the Scheduler and Evo Mates: they run in the
  desktop shell, not in the engine. So do the connectors of plugins, the
  built-in ones and Connected apps: `evo` has those of `mcp.json` and of the
  project's `.mcp.json`.
- A full-screen terminal UI.
- Controlling an open desktop app, or opening the app's chats.
- Several accounts for one provider: `auth.json` keeps one credential each.

## 3. User scenarios

### US-1 Run one task (priority P1)

A person or script wants one task done and its result on standard output.

1. **Given** a connected model, **when** `evo run "…"` ends, **then** the last
   reply is on standard output, progress is on standard error and the exit
   code is 0.
2. **Given** no terminal and no `--approval`, **when** the agent wants to
   write a file, **then** the write is refused, the file is not made and the
   exit code is 3.
3. **Given** `--approval auto`, **when** the agent writes a file, **then** the
   file is made without a question.

### US-2 Chat (priority P1)

1. **Given** a terminal, **when** `evo` starts and a message is typed, **then**
   the reply shows as it is written and the prompt comes back.
2. **Given** the agent wants to run a command, **then** the person sees what it
   is and allows or denies it.

### US-3 Resume (priority P2)

1. **Given** an earlier session, **when** `evo run --resume <id> "…"` runs,
   **then** the model sees the earlier messages.

### US-4 Inspect (priority P2)

1. **Given** any state, **when** `evo doctor` runs, **then** each check says
   ok, warn or fail and what to do.

### US-5 Connect a provider (priority P1)

1. **Given** a provider with a sign-in, **when** `evo login codex` runs,
   **then** the page opens in the browser, `evo` waits for it and names the
   account.
2. **Given** a provider with an API key, **when** `evo login deepseek` runs,
   **then** the key is typed without being shown, checked by listing the
   models, and saved where the app keeps it.
3. **Given** a script, **when** it pipes the key to `--key-stdin`, **then** the
   key is in no argument and no output.

### US-6 Subagents (priority P2)

1. **Given** the agent starts a background agent, **when** its own turn ends,
   **then** `evo run` waits, lets it read the report and prints the last reply.

### US-7 Worktree (priority P2)

1. **Given** a repository, **when** `evo run --worktree "…"` changes files,
   **then** the person's folder is unchanged until `evo worktrees apply`.

### US-8 Connectors (priority P1)

1. **Given** a connector in the app, **when** `evo run "…"` starts, **then**
   the agent has its tools, with the permissions saved in the app.
2. **Given** a tool that asks and nobody to ask, **when** the agent calls it,
   **then** the server is not called and the exit code is 3.
3. **Given** a project with an `.mcp.json`, **when** nobody approved its
   servers, **then** none is started and `evo` says how to approve them.
4. **Given** a connector with a sign-in, **when** `evo mcp login <name>` runs,
   **then** the page opens and the connector connects afterwards.

### US-9 A terminal that is pleasant to read (priority P2)

1. **Given** a terminal, **when** the agent answers in Markdown, **then**
   headings, lists, code and tables look like that, and a moving line says what
   the agent does and for how long.
2. **Given** a question about an edit, **when** it is shown, **then** the
   person sees the lines that would change before they answer.
3. **Given** a pipe, `--json` or `NO_COLOR`, **when** `evo` runs, **then** the
   output is the same plain text as before.

### US-10 Work with the keyboard (priority P2)

1. **Given** a chat in a terminal, **when** the person types, **then** they
   write in a box that stays at the bottom, with several lines, earlier
   messages, `/` for commands and skills, and `@` for files.
2. **Given** a turn that runs, **when** the person sends a message, **then** it
   waits, is shown as queued, and can be taken back; Esc stops the turn.
3. **Given** an approval, **when** it is shown, **then** arrows or a number
   choose, Esc denies, and keys pressed before it appeared do nothing.
4. **Given** the Evo app's design, **when** `evo` shows colours, **then** they
   are the app's, dark or light.

### US-11 Manage what the agent knows and has (priority P2)

1. **Given** a memory saved with `evo memory add`, **when** a task runs here,
   **then** the agent has it; `--no-memory` leaves it out.
2. **Given** a plugin that asks for permissions, **when** it is turned on,
   **then** `evo` refuses until the person approved them.
3. **Given** something that cannot be undone and nobody to ask, **then** `evo`
   refuses it without `--force`.

### US-12 Take back and look around in a chat (priority P2)

1. **Given** a turn that changed files, **when** the person says `/undo` and
   agrees, **then** the files are as before the turn; `/redo` reverses it.
2. **Given** a longer chat, **when** the person picks a message in `/rewind`,
   **then** the model no longer knows that message and what followed.
3. **Given** a running turn, **when** the person writes and presses Tab,
   **then** the agent reads it before its next step.

### US-13 Go on when a model's usage is used up (priority P2)

1. **Given** backup models and a task whose model runs out of usage, also in the
   middle, **when** the provider refuses, **then** the next backup finishes the
   task without repeating the steps already done, and `evo` tells the switch.
2. **Given** no backup, **when** the provider refuses, **then** `evo` tells how
   to go on with another model.

### Edge cases

- A connector that does not start, is slow, or ends in the middle of a call.
- A connector with hundreds of tools, or a result too large for the engine.

- The provider refuses the key: it is saved, and the exit code is 1.
- A key in an environment variable stays in use after `evo logout`.
- A worktree with no changes; a worktree of a project the person distrusts.

- The task is empty, or comes from a pipe.
- An id matches no session, or several.
- The engine ends in the middle of a turn.
- The model or a tool returns terminal control characters.
- The person typed ahead before an approval question appeared.
- `evo` runs inside a tool call of another `evo`.

## 4. Requirements

### 4.1 Functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| FR-1 | The tools and system prompt are the engine's; `evo` has no copy | `evo tools` and `evo prompt` equal what `evo-engine` reports with the same options |
| FR-2 | `evo run` sends one task (arguments, or standard input) and ends with the reply | US-1.1 |
| FR-3 | Exit codes: 0 done, 1 failed, 2 wrong usage, 3 done but something was refused unattended, 130 stopped | one test per code |
| FR-4 | It asks before edits and commands; with no terminal, or with `--json`, it refuses them; `--approval` changes this | US-1.2, US-1.3 |
| FR-5 | `evo` alone chats: streamed replies, approvals, the agent's questions, `/help`, `/model`, `/approval`, `/thinking`, `/tools`, `/compact`, `/quit` | US-2 |
| FR-6 | `evo sessions list` and `show`; `--resume <id or its start>` and `--continue` | US-3 |
| FR-7 | `evo models`, `providers`, `tools`, `prompt`, `doctor` | US-4 |
| FR-8 | `--json` on every command but the chat prints exactly one JSON value on standard output, errors included | parses in the tests |
| FR-9 | The saved sandbox, auto-compact and code mode settings apply as in the app | a denied file stays unread |
| FR-11 | `evo login [provider]` runs the engine's sign-in in the browser, or asks for the fields the engine lists; it succeeds only when the provider is connected and answers | US-5 |
| FR-12 | A key is typed hidden or read with `--key-stdin`; it is refused as an argument and never printed | US-5.3 |
| FR-13 | `evo logout <provider>` forgets what is saved, and says when an environment variable still connects it | test |
| FR-14 | `evo agents`, `skills`, `hooks` list what the engine has here, without the values of hook headers | test |
| FR-15 | Subagents' steps show as progress; `evo run` ends only after its background agents, whose reports are read in at most 5 more turns; the chat says when one is done | US-6 |
| FR-16 | `--worktree[=name]` for the chat and `run`: a new managed worktree, removed at the end when nothing changed and nothing Git ignores was left in it, else kept and named | US-7 |
| FR-17 | `evo worktrees list`, `show`, `apply`, `discard`; changes are discarded only after a yes or `--force`; `apply` refuses without `--force` when files Git ignores would go | US-7 |
| FR-18 | `evo` tells when nobody chose the model; `evo models --default` saves one, the app's own setting | US-4 |
| FR-19 | The chat and `run` have the tools of the connected servers of the app's `mcp.json` and of the project's approved `.mcp.json`; `--no-mcp` leaves them out; one that does not connect is told and does not stop the task | US-8.1, US-8.3 |
| FR-20 | A connector tool runs by its saved permission: allow, ask, block. Ask asks the person (once, always, deny) and is refused unattended; `--approval auto` allows it; block always refuses | US-8.2 |
| FR-21 | Past 40 tools or 60 000 characters the agent gets the app's search pair instead; the tools found keep their own permissions | test |
| FR-22 | `evo mcp list`, `show`, `add`, `remove`, `enable`, `disable`, `permit`, `approve`, `deny`, `login`, `logout`, on the app's own files; values of `env` and `headers` are never printed | US-8.4 |
| FR-23 | In a terminal: colours, a moving line while the agent works, each tool with a short result, and time, tokens, cost and changed files after a turn. Plain words in a pipe, with `NO_COLOR` or `TERM=dumb`; `CLICOLOR_FORCE=1` asks for the look anyway | US-9.1, US-9.3 |
| FR-24 | Replies on a terminal are drawn from Markdown and the engine's `evo-ui` blocks; a link always shows its address | US-9.1 |
| FR-25 | A question about an edit or a new file shows its lines, at most 40, and says how many are left out | US-9.2 |
| FR-26 | The chat offers a list for `/model`, `/approval` and `/thinking` without a value, and has `/status` and `/mcp` | US-9 |
| FR-27 | In a terminal the chat has an area at the bottom: what the agent does, the input box or a question, and a footer with approval, model, how full the conversation is and the folder. Finished text stays in the terminal's own scrollback. Without a terminal, or with plain words (FR-23), lines are read as before | US-10.1 |
| FR-28 | Keys: Enter sends or queues, Shift+Enter, Ctrl+J or `\` and Enter start a new line, Up and Down recall, Esc stops, Shift+Tab switches between `ask` and `auto-edits` but never to `auto`, Ctrl+O shows all output of the last tool, `?` lists the keys | US-10.1, US-10.2, US-10.3 |
| FR-29 | The colours are the app's dark and light palettes; `/theme` saves the choice for `evo` alone in `evo-cli.json`, `EVO_THEME` overrides it | US-10.4 |
| FR-30 | A connector that connects but never lists its tools holds `evo` up for at most a minute | US-8 |
| FR-31 | `/undo` and `/redo` with a yes, on the engine's checkpoints; files changed since are left unless `force` | US-12.1 |
| FR-32 | `/rewind`, `/new`, `/resume`, `/btw`, `/context`, `/usage`, `/speed`, `/code-mode`, `/memory`, `/skills`, `/agents` | US-12.2, tests |
| FR-33 | Tab sends a message to the turn that runs; one that comes too late starts the next turn | US-12.3 |
| FR-34 | `@picture` in a message and `run --image` send pictures, made smaller to the engine's limits; a model that cannot see is told of | test |
| FR-35 | `evo memory`, `instructions`, `lsp`, `skills --on/--off`, `hooks --on/--off` change what the app's Customize page changes, through the engine | US-11.1 |
| FR-36 | `evo plugins`: marketplaces, install, update, approve, enable, disable, uninstall. A plugin with keys or sign-ins is uninstalled in the app only, which also clears those | US-11.2 |
| FR-37 | `evo usage` sums what the app and `evo` spent; `--limits` shows a provider's plan | test |
| FR-38 | `evo commit` drafts a message for what is staged and commits after a yes or `--yes` | test |
| FR-39 | `sessions delete`, `--fork`, `--no-memory`, `--tools`, `--exclude-tools`, `--append-system-prompt` | test |
| FR-40 | `--fallback` and `evo models --save-fallback` name the models that take over, in order, when a plan or balance is used up, or a model still has too many requests after three tries. Only named models are used: another provider may charge for each request | US-13.1 |
| FR-41 | `evo login` for a key: Enter alone opens the page where a person gets one | test, manual check |
| FR-42 | A release has `evo` as an archive for each system the app is built for, with its checksum. `evo --version` says the release it came with | the release workflow unpacks and starts it |
| FR-10 | Ctrl+C stops the turn; a second one ends `evo` | manual check |

### 4.2 Non-functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| NFR-1 | No change to the engine or any existing crate | the `tamper` check of the proof contract |
| NFR-2 | Text from the model and tools cannot send terminal control codes | test |
| NFR-3 | The engine never outlives `evo` | test |
| NFR-6 | A worktree of a distrusted project is not trusted either | test |
| NFR-4 | `evo` never writes the app's settings, except what the person changes with a command of its own (FR-35, FR-36), credentials with `login` and `logout`, the default model with `models --default` and connectors with `evo mcp` or an "Always allow"; unreadable settings stop it instead of being ignored | test |
| NFR-5 | A question is never answered by text typed before it was shown | test |

## 5. Success criteria

- SC-1 A script can run a task and tell done, failed and refused apart without
  reading text.
- SC-2 A tool added to the engine shows in `evo` with no change to `evo`.

## 6. Clarifications

### 6.1 Open

None.

### 6.2 Resolved

- 2026-12-23 — Q: Python or Rust? → A: Rust, on the engine's own tools, prompts
  and structures (FR-1).
- 2026-12-23 — Q: what is evo-proof for? → A: the gate while building the CLI,
  not a feature of it.

- 2026-12-23 — Q: how does login work? → A: the engine does it, as for the app:
  same flows, same store. `evo` shows the link or code and reads keys.

### 6.3 Assumptions

- A-1 The app's saved approval mode is not used: the command line asks by
  default — because a person who chose "approve for me" in the app did not
  choose it for scripts.
- A-2 Sessions go to `~/.evo/agent/sessions`, apart from the app's chats —
  because two engines must never write one transcript.

- A-4 `--approval auto` also covers connector tools that ask. In the app the
  approval mode does not, but there somebody can answer.

- A-3 In the chat `/login` only runs browser sign-ins: the chat already reads
  the terminal line by line, so a key typed there would be shown.

- A-5 `auto` in `/theme` means dark unless the terminal says otherwise
  (`COLORFGBG`). Asking the terminal for its background is not reliable on
  Windows.

## 7. History

- 2026-12-24 — Added FR-42: `evo` in releases.
- 2026-12-23 — Added US-13, FR-40 and FR-41: backup models, the key page; tests
  on Linux and macOS (`.github/workflows/cli.yml`).
- 2026-12-23 — Compared with all commands of the engine; added US-11, US-12 and
  FR-31 to FR-39. [coverage.md](coverage.md) has the result.
- 2026-12-23 — Added US-10 and FR-27 to FR-30: the input box, keys and theme.
- 2026-12-23 — Added FR-23 to FR-26: the look in a terminal.
- 2026-12-23 — Added FR-19 to FR-22: connectors.
- 2026-12-23 — Added FR-18, after a first use with real providers.
- 2026-12-23 — Added FR-11 to FR-17 and NFR-6: login, agents, worktrees.
- 2026-12-23 — Accepted and started.
