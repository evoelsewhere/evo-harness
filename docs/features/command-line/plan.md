# Command line — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-12-23 |
| ADD sections | [Architectural drivers](../../architecture/README.md#3-architectural-drivers) |
| ADRs | [0031 A thin command line client of the engine](../../architecture/decisions/0031-a-thin-command-line-client-of-the-engine.md) |

## 1. Context and constraints

- `evo_engine::host::run()` is the whole engine; it reads the process's
  arguments. The client side is JSONL: `crates/evo-protocol`.
- A turn ends at `agent_settled` (`outcome`, `error`, `finalText`, `turn`), not
  at `agent_end`. The engine answers `stop` but does not exit (seen in v4.20.2);
  the shell kills its engines.
- The shell passes saved settings as start arguments
  (`apps/desktop/src-tauri/src/engine.rs`); the engine does not read them
  itself. A client that leaves them out drops the person's denied files.
- New dependencies: `clap`; `windows-sys` on Windows (already in the lock).

## 2. Architecture check

| Rule | Result | Notes |
| --- | --- | --- |
| The engine owns agent logic | ok | `evo` only sends and shows |
| Layers point down | ok | `evo-cli` is on top; nothing depends on it |
| Protocol changes go together | n/a | none |
| Models come from models.dev | ok | asked from the engine |
| Settings and credentials reload live | ok | read at each start |
| Permissions, sandbox and trust stay in the path | ok | FR-4, FR-9 |
| Desktop UI and `DESIGN.md` | n/a | |

## 3. Design

### 3.1 Overview

```text
evo (client) ──spawns itself, EVO_CLI_ENGINE=1──▶ evo (engine: evo_engine::host::run)
     ◀──────────── JSONL over stdin / stdout ────────────▶
```

One file to install, and the two halves always have the same version.

### 3.2 Components

| Layer | Path | Responsibility | Requirements |
| --- | --- | --- | --- |
| crate | `crates/evo-cli/src/main.rs` | choose engine or client; exit codes | FR-3 |
| crate | `crates/evo-cli/src/cli.rs` | arguments | FR-2, FR-6, FR-7 |
| crate | `crates/evo-cli/src/engine.rs` | start, request, events, stop; end with the client | FR-1, NFR-3 |
| crate | `crates/evo-cli/src/settings.rs` | saved settings as engine arguments, read-only | FR-9, NFR-4 |
| crate | `crates/evo-cli/src/dialog.rs` | approvals and questions as text; answers | FR-4, FR-5, NFR-5 |
| crate | `crates/evo-cli/src/turn.rs` | one turn, from prompt to `agent_settled` | FR-2, FR-10 |
| crate | `crates/evo-cli/src/chat.rs` | the interactive loop and `/` commands | FR-5 |
| crate | `crates/evo-cli/src/info.rs` | sessions, models, providers, tools, prompt, doctor | FR-6, FR-7 |
| crate | `crates/evo-cli/src/login.rs` | connect and disconnect providers | FR-11, FR-12, FR-13 |
| crate | `crates/evo-cli/src/agents.rs` | follow subagents over the mesh; the wake text | FR-15 |
| crate | `crates/evo-cli/src/worktree.rs` | managed worktrees (`evo-worktrees`) | FR-16, FR-17, NFR-6 |
| crate | `crates/evo-cli/src/text.rs` | remove control characters; short lines | NFR-2 |
| skill | `crates/evo-cli/SKILL.md` | how another agent uses `evo` | FR-8 |

### 3.3 Interfaces

- `evo run --json`: `{"ok","outcome","reply","error","sessionId","refused":[tool],"usage"}`.
- Any failed command with `--json`: `{"ok":false,"error"}`.
- `EVO_CLI_ENGINE=1` and `EVO_CLI_PARENT=<pid>` select the engine half. Both
  are removed before the engine starts, or an `evo` run by a tool would inherit
  them and act as an engine.
- `EVO_HOST_PID` and `EVO_HOST_EXE` name `evo` for the engine's self-stop guard.

### 3.4 Data and storage

Sessions: JSONL under `EVO_CODING_AGENT_SESSION_DIR`, else
`<agent dir>/sessions`; always passed as `--session-dir` so listing and writing
agree. `evo` makes the id and passes `--session-id`, which also puts the cost
on the app's Usage page. `evo.db` is opened read-only by the client.

### 3.5 Behaviour

`run`: start → prompt → events until `agent_settled` → `stop` → its answer →
up to 1 s for the last writes → kill. Approval requests are answered in the event loop. Lines are read by one
thread; lines typed before a question opens are dropped and reported.

Login: `get_providers` gives each provider's `login`, `keyLogin` and `fields`.
A sign-in is `provider_login` (a page, maybe a code), then the
`providers_changed` event. Fields go to `set_provider`, which saves them and
lists the models. No token or key comes back.

Background agents: the engine keeps a finished one's report for the session's
next turn and lists it in the session node's `meta.wake`. As the shell does,
`evo` then starts a turn with the shell's fixed text, at most 5 in a row.

Worktrees: the same folders, branches and base records as the app's, so either
can apply what the other made.

### 3.6 Errors and edge cases

The engine ends early: error with its last standard error lines, exit 1. A
rejected prompt: its error, exit 1. An id that matches several sessions: the
matches, exit 2.

### 3.7 Security and trust

Keys: hidden input, or standard input; never an argument, an error or JSON.
Pages open only when they are `http(s)`, without a shell. Unattended means
refuse. Unreadable settings stop the start. Control characters
are removed from everything the model or a tool wrote. The engine process is in
its own group, so Ctrl+C reaches only the client, and it ends when the client
does.

### 3.8 Configuration

None of its own.

### 3.9 Connectors

`evo-mcp`'s pool runs in the client, as it runs in the shell for the app, on
the app's `mcp.json` and `mcp-auth.json`. The client gives the engine the tools
with `configure_external_tools`, answers `external_tool_request` by each tool's
permission, and runs calls side by side. The search pair for many tools, its
limits and its words are a copy of the shell's `agent_tools/mcp.rs`; a test
compares the limits. Not included: connectors of plugins, the built-in ones and
Connected apps, which only the shell can run.

### 3.10 The look

`ui.rs` decides once per stream whether it takes styles. `markdown.rs` draws a
reply line by line: a line, a table or an `evo-ui` block is printed when it is
complete, and the area at the bottom shows the line that is still being written.
Text is cleaned of control codes before styles are added, never after.

### 3.11 The area at the bottom

`pane.rs` owns the last rows of the terminal. Everything printed while it is
there goes through it (`say!`, `text::print`): it erases its rows, prints the
text above and draws itself again, so the conversation is ordinary scrollback
that can be selected and searched. One thread reads the keys and moves the
activity mark. The rest of `evo` awaits `next_line`, `ask` and `stopped`.

Learned from others, no code taken:

| From | What |
| --- | --- |
| Codex CLI | finished text in the scrollback, a live area below; a question takes the place of the input box; a muted footer |
| Claude Code | Esc stops, Shift+Tab switches the approval, messages queue, Ctrl+O shows all output |
| OpenCode | how full the conversation is in the footer; Esc refuses a permission |
| Crush | Ctrl+J for a new line, for terminals without Shift+Enter; Shift+Tab for the mode |

Different on purpose: Shift+Tab never reaches `auto`, and a question ignores
keys for its first 0.4 seconds (NFR-5).

`theme.rs` copies the app's colours, and its test reads `index.css` and
`terminal-theme.ts`, so a change there fails here.

### 3.12 The rest of the engine

[coverage.md](coverage.md) lists every feature and where it is. Commands that
manage something start an engine without a session, send one or two requests and
end it, so the engine's own checks apply. Three things go around it:

- Copying and deleting sessions use the engine's session library on the folder
  of the command line's sessions only.
- `evo usage` reads `evo.db` read-only.
- `evo plugins` uses `evo-plugins`, as the app does. The app also clears a
  plugin's keys and revokes its sign-ins when it is uninstalled. `evo` cannot,
  and refuses to uninstall such a plugin.

`/new` and `/resume` end the engine and start another: one engine has one
session, and approvals "for this chat" must not go on in another.

### 3.13 Backup models

The engine ends a turn whose provider says a plan or balance is used up, and
asks again for minutes on any other "too many requests". `evo` ends that wait
after three tries when a backup is left. Then it sets the next model and sends a
short message to go on: the conversation has the request and every finished
step. `/undo` after that takes back only what the last model changed; a second
`/undo` the rest.

## 4. Alternatives considered

| Option | Why not |
| --- | --- |
| Python package generated by CLI-Anything | a second runtime and copies of shapes the Rust crates already have |
| A full-screen interface (ratatui) | takes the scrollback, selection and search away from the terminal |
| Call the engine in process, without the protocol | its host API is the process's stdin and stdout; needs engine changes |
| Start the installed `evo-engine` | versions can differ; nothing to find when the app is not installed |
| Print and interactive modes in the engine | removed on purpose; ADR 0001 |

## 5. As-built notes

- The engine's turn checkpoints find the nearest repository above the folder.
  When that is the home folder itself, they read all of it and the turn never
  settles. `evo` hides that repository from git (`GIT_CEILING_DIRECTORIES`)
  and says so. In the home folder itself this cannot help. The app has the same
  problem; the fix belongs in the engine (`crates/evo-engine/src/checkpoints.rs`).
- `login` starts its engine without `--model` and `--provider`: those may name
  the provider that is not connected yet, and the engine then refuses to start.
- With no saved default the engine takes the first model of the list
  (`pick_default_model`). For Xiaomi that is a speech model, which refuses a
  chat, and nothing in its record says so: `evo` tells instead of guessing.
- Git reports ignored files (`.env`, build output) neither as a change nor in
  the patch, so `evo` looks for them itself before a worktree is removed. The
  app does not.
- The engine does not announce that a foreground agent moved to the background
  (`mesh::set_meta`): what still runs when a turn ends counts as background.
- NFR-6 covers what the engine gates by trust: project hooks, settings and
  extensions. It loads `.evo/agents` and skills of any project, trusted or not,
  and looks up `agentDirs` by folder without `--no-approve`.
- `evo_mcp::auth::sign_in` completes a sign-in twice (`handle_callback_url` of
  rmcp 3.9 completes it already), so a sign-in that worked is reported as "Not
  in session state". `evo` then looks whether the token was saved, and
  connects. The app calls the same function; the fix belongs in `evo-mcp`.
- The client reads the protocol as JSON values instead of `evo-protocol`'s
  types: it needs a few fields, and unknown events must pass.
