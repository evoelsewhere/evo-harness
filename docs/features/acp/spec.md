# Evo in other apps (ACP) — Spec

| | |
| --- | --- |
| Status | In progress |
| Updated | 2026-12-26 |
| Area | `evo-cli`, `evo-tools`, `evo-engine` |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |

## 1. Summary

`evo acp` speaks the [Agent Client Protocol](https://agentclientprotocol.com)
version 1 on standard input and output. An editor or app that knows the
protocol (Zed, JetBrains, Neovim, VS Code extensions, chat bridges) starts it
and has Evo as its agent, with the engine's own tools, prompt and rules.

## 2. Scope

### 2.1 Goals

- A person uses Evo in their editor with one line of configuration.
- The same engine: no tool, prompt or permission rule of its own.
- Slice 1 (US-1 to US-3) ships by itself; slice 2 (US-4, US-5) follows.

### 2.2 Non-goals

- Evo running other agents over ACP.
- Containers: no image, and `evo` starts none.
- Protocol version 2 (a preview) and unstable features.
- A network transport; the protocol has only standard input and output.
- The client's file and terminal methods: the engine works on the disk itself,
  and version 2 removes them.

## 3. User scenarios

### US-1 A task in the editor (P1)

1. Given a provider is connected, when a person sends a message in the editor,
   then the reply, the thinking and each tool call appear as they happen, and an
   edit appears as a diff.
2. When the person stops the reply, then the turn ends as cancelled and the
   session can go on.

### US-2 The person decides (P1)

1. Given the mode "Ask", when the agent wants to edit or run something, then the
   editor asks, and nothing happens before the answer.
2. When the person picks another mode or model in the editor, then the next step
   uses it.

### US-3 First use (P1)

1. Given no provider is connected, when the editor starts a session, then it is
   told to sign in, and can open `evo`'s own login in a terminal.

### US-4 Go on later (P2)

1. When a person opens an earlier session, then its messages are shown and the
   agent remembers them.

### US-5 Install from the registry (P2)

1. When a person picks Evo in their editor's list of agents, then it is
   installed and works without configuration.

### US-6 An app runs Evo in a sandbox (P1)

1. Given the app was killed in the middle of a turn, when it opens the session
   again with the same folders, then the agent remembers what was said.
2. When a person writes while the agent works, then the agent reads it in that
   turn; when the turn has just ended, the app is told to send it as a prompt.
3. Given the app names a shell, then no command of the agent, its subagents or
   its skills runs in another one.
4. Given a configuration folder that cannot be written, then a session works.
5. While subagents work or the provider is tried again, the app hears of it and
   does not take the silence for a hang.

### Edge cases

- The editor closes or crashes: no engine is left running.
- Two sessions at the same time, in different folders.
- A second message while a turn runs in the same session.
- A message that arrives while the turn ends, or is overtaken by a stop.
- A session that an earlier process still holds for a moment.
- A stop while the editor shows a permission question.
- A message with a picture, a linked file, or a pasted file of the editor.

## 4. Requirements

### 4.1 Functional

| ID | Requirement | Scenario |
| --- | --- | --- |
| FR-1 | `evo acp` answers `initialize` with version 1, its capabilities, and `agentInfo` with the version `evo --version` says | US-1 |
| FR-2 | `session/new` starts an engine in `cwd`, which must be an absolute path to a folder. Sessions run side by side. The options `--model`, `--thinking`, `--approval`, `--fallback`, `--no-mcp` and the like are the defaults of every session | US-1 |
| FR-3 | `session/prompt` takes text, linked files, embedded text and pictures. It answers when the turn and the background agents it started are done | US-1.1 |
| FR-4 | Text, thinking, tool calls with kind, place and result, edits as diffs, and the task list are sent as they happen | US-1.1 |
| FR-5 | `session/cancel` ends the turn and any open question; the answer is `cancelled`, not an error | US-1.2 |
| FR-6 | What the engine asks becomes `session/request_permission` with the engine's own choices. No answer, an error or a stop means no | US-2.1 |
| FR-7 | Approval mode, model and thinking level can be changed during a session. The mode starts as "Ask" | US-2.2 |
| FR-8 | Without a usable model `session/new` answers that signing in is needed. `evo acp --login` is `evo login`, offered as a terminal sign-in | US-3 |
| FR-9 | A session has the person's connectors and the servers the client sends (stdio and HTTP). The client's are used for that session only and saved nowhere | US-1 |
| FR-10 | When a model's usage is used up, a backup model goes on as with `evo run`, and the client is told of the new model | US-1 |
| FR-11 | `session/load`, `resume`, `list`, `close` and `delete` work on the sessions `evo sessions` lists | US-4 |
| FR-12 | Skills are offered as slash commands | US-1 |
| FR-13 | `session/resume` opens an earlier session by its whole id, in its own folder, with the servers the client sends, also after its process was killed. It replays nothing; `session/load` sends the messages first. An unknown id, another folder or a session that is open is an error, and nothing is created | US-4, US-6.1 |
| FR-14 | `_session/steering` hands a message to the turn that runs. The answer is `injected`, `promptRequired` (no turn runs; nothing was kept) or `failed` (the engine refused it; nothing was kept). An injected message is read exactly once: in that turn, or, when the turn is stopped or fails first, with the next prompt. It never starts a turn. `initialize` says so in `_meta.steering.supported` | US-6.2 |
| FR-15 | With `EVO_SHELL_PATH` set, every command of the agent, its subagents and its skills runs as `<shell> -c <command>`. When it is not the absolute path of a file, commands fail. A build can require it (`evo_tools::require_shell_path`) | US-6.3 |
| FR-16 | A session starts, works and is opened again with a read-only `EVO_CODING_AGENT_DIR` when `EVO_CODING_AGENT_SESSION_DIR` can be written | US-6.4 |
| FR-17 | Each tool call says its tool in `_meta.evo.toolName`, a connector's as `mcp__<server>__<tool>`; a command that ended with another code than 0 has `exitCode`, a loaded skill `skill` with name and path | US-1, US-6 |
| FR-18 | A failed turn keeps the provider's text in the error's message, and its HTTP status in `data.evo.httpStatus` | US-6 |
| FR-19 | A connector's call may take 15 minutes, not the engine's one; a stop still ends it at once | US-6 |
| FR-20 | The client hears of subagents: `_meta.evo.work` of a `session_info_update` says how many work, on which calls and since when none did anything, at each change and once a minute. Their tool calls come as the agent's do, with `_meta.evo.parentToolCallId` and an id of their own; not their words nor their task list. A hook that the turn waits for is reported as work too | US-6.5 |
| FR-21 | Each new try after a failure of the provider is told in `_meta.evo.retry` of a `session_info_update`: which one, of how many, after how long, and the error with its HTTP status | US-6.5 |
| FR-22 | A turn whose last reply was cut at the output limit ends with `max_tokens`, one that the provider or the model refused with `refusal` | US-1 |
| FR-23 | A call through the search pair of very many connector tools is shown as the tool that was meant, with its arguments. The tools of the servers named in `_meta.evo.directMcpServers` of the request that opens the session are always offered themselves | US-6 |
| FR-24 | One `models.json` can have providers with different APIs (`anthropic-messages`, `openai-responses`, `openai-completions`); a session works with each | US-6 |
| FR-25 | A picture that `read` or a connector returns, also as an embedded resource, reaches a model whose `input` in `models.json` has `image`, with each API. Another model gets a short text in its place | US-6 |
| FR-26 | A call that a program of `run_code` made has `_meta.evo.parentToolCallId`, the call of `run_code`, and `<that id>/…` as its own id; one of a subagent's program has both with the subagent's prefix (FR-20). The [keelgate build](../keelgate-build/spec.md) sends them; `evo` shows only `run_code` | US-6 |

### 4.2 Non-functional

| ID | Requirement |
| --- | --- |
| NFR-1 | Standard output has only protocol messages. Anything else goes to standard error |
| NFR-2 | Slice 1 changes no existing crate. FR-15 and FR-16 change `evo-tools` and `evo-engine`; without the variable, and with a folder that can be written, the app and `evo` work as before |
| NFR-3 | When the client closes the input or ends, every engine and connector ends |
| NFR-4 | No key or token is in any message |

## 5. Success criteria

- A real editor runs a coding task with a real model: ask, edit as a diff, stop,
  switch model.
- `evo tools` and an ACP session report the same tools, except `ask_user` (A2).
- The registry's own check of agents passes.

## 6. Clarifications

### 6.1 Open

None.

### 6.2 Resolved

- 2026-12-24 — Evo inside other apps, not other agents inside Evo; no
  containers.
- 2026-12-25 — The user wants Evo as the agent of keelgate, which runs it in a
  sandbox and needs FR-13 to FR-25.

### 6.3 Assumptions

- A1 The client started `evo` for the person, so the servers it sends are
  trusted like its command line. A project's own `.mcp.json` still needs the
  person's approval, as in the app.
- A2 `ask_user` is left out: the agent asks in its reply. Clients seldom have
  the protocol's forms yet.
- A3 A message that a stop overtook is kept for the next prompt instead of
  dropped: the person sees it in their chat, so the agent should know it.
- A4 Hooks and `!command` keys in the configuration keep their own shell: they
  are the host's configuration, not commands of the agent.

## 7. History

- 2026-12-24 — Drafted.
- 2026-12-25 — FR-13 to FR-25: what an app that runs Evo in a sandbox needs.
- 2026-12-26 — FR-26: the calls of a program.
