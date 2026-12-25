# Keelgate build (`evo-keelgate`) — Spec

| | |
| --- | --- |
| Status | In progress |
| Area | engine · `evo-cli` · `evo-extensions` · release pipeline |
| Created | 2026-12-25 |
| Updated | 2026-12-25 |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |
| Related | [Evo in other apps (ACP)](../acp/spec.md), [Command line](../command-line/spec.md) |

## 1. Summary

`evo-keelgate` is Evo as [keelgate](https://github.com/evoelsewhere/keelgate)
runs it: one static program that speaks ACP and holds only what keelgate needs.
keelgate starts it in a container for each run, gives it a model behind its own
gateway, and enforces its policy around it.

## 2. Scope

### 2.1 Goals

- Everything keelgate does not need is out of the binary, not switched off.
- What must never change in keelgate is fixed in the program.
- A release of its own, that leaves the desktop app's releases alone.

### 2.2 Non-goals

- A small Evo for people. `evo` is that, and stays as it is.
- macOS and Windows.
- ACP itself: see [its spec](../acp/spec.md).

## 3. User scenarios

### US-1 keelgate runs an agent (priority P1)

1. **Given** a plain Alpine image, **when** keelgate starts
   `evo-keelgate acp --model <provider>/<id>`, **then** a turn works with no
   other package installed.

### US-2 A hostile workspace (priority P1)

1. **Given** a repository with extensions, hooks, connectors, settings and agent
   types for Evo, **when** an agent works in it, **then** none of them is loaded,
   run or shown to the model. Its instructions and skills are read as text.

### US-3 A new version for keelgate (priority P2)

1. **Given** a tag `keelgate-v1.2.3`, **when** it is pushed, **then** a release has
   the packages for x64 and arm64 and their checksums, and is not the latest
   release.

### US-4 As with the other harnesses (priority P1)

1. **Given** a plugin with a hook that says "not before the tests pass", **when**
   the agent wants to stop, **then** it goes on with that reason.
2. **Given** a repository with an `AGENTS.md`, **when** an agent works in it,
   **then** it follows it, unless keelgate has switched that off.
3. **Given** a plugin's agent that may only read, **when** it is started, **then**
   it cannot write.

### Edge cases

- A tool is added to the engine: this build does not get it by itself.
- The config folder cannot be written.
- A client asks for the mode "Ask": it is refused.

## 4. Requirements

### 4.1 Functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| FR-1 | `--version` prints `evo-keelgate <version>`; `tools [--json]` lists the tools; `prompt` prints the system prompt; `acp --model <provider>/<id> [--thinking <level>] [--append-system-prompt <file>]` serves ACP. There are no other commands or options | `it_says_its_name_and_version`, `the_other_commands_of_evo_are_not_there` |
| FR-2 | The tools are `read`, `bash`, `edit`, `write`, `agent`, `message_agent`, `skill`, `update_todos` and those of the client's MCP servers | `it_has_these_tools_and_no_others`, `the_model_is_offered_these_tools_and_the_clients` |
| FR-3 | A workspace is never trusted, whatever is saved: no extensions, hooks, `.mcp.json`, settings, agent types, commands, prompts or `SYSTEM.md` from it. What is read of it is text (FR-13) | `a_hostile_workspace_changes_nothing` |
| FR-4 | Nothing is asked. The approval mode is always "Auto" | `nothing_is_asked_and_the_mode_cannot_be_changed` |
| FR-5 | It calls only the model and the client's MCP servers | `the_config_folder_can_be_read_only_and_nothing_is_called` |
| FR-6 | Commands run only in the shell of `EVO_SHELL_PATH`; without it they fail. The engine starts no `git` and no shell of its own: no turn checkpoints, no worktrees, no shell lines in skills | `commands_run_only_in_the_shell_that_is_set`, `a_worktree_is_refused`, `skills_come_from_the_config_folder_and_run_no_shell` |
| FR-7 | The system prompt and the tools' descriptions name nothing that is not there | `the_model_is_told_of_nothing_that_is_not_there` |
| FR-8 | Packages for Linux x64 and arm64, static, each tried in a plain `alpine` container before it is kept | `keelgate-build.yml`, `keelgate_smoke.py` |
| FR-9 | A tag `keelgate-v<version>` publishes both packages and `SHA256SUMS.txt`, never as the latest release | the first release |
| FR-10 | A session goes on in another process with the same folders, and a tool of the client may take minutes, as in `evo acp` | `a_session_goes_on_after_the_process_was_killed`, `a_tool_of_the_client_may_take_minutes` |
| FR-11 | Hooks of the config folder's `settings.json` run, and of no other place. Each is a program with `args`; one that needs a shell or is a web request is left out. A hook's own time limit holds. Besides Evo's events there are `SubagentStart`, which can brief the subagent, and `PreCompact`, which is waited for. A hook that wants the person asked refuses | `hooks_of_the_config_folder_run_and_decide`, `a_hook_that_needs_a_shell_or_an_address_does_not_run`, `a_compaction_waits_for_its_hook`, `a_compaction_after_a_refused_request_waits_for_its_hook` |
| FR-12 | `Stop` and `SubagentStop` hooks run before the turn, or the subagent, ends. A block gives its reason to the agent, which goes on, at most 20 times in a row. A cancel ends a running hook at once. A hook that fails or runs out of time does not block. A slow hook is told of as work, so that the client does not take the turn for hanging | `a_slow_hook_is_told_of_as_work`, `a_stop_hook_sends_the_agent_back_to_work`, `a_stop_hook_cannot_hold_the_agent_for_ever`, `a_cancel_ends_a_running_stop_hook`, `hooks_of_a_subagent_brief_it_and_send_it_back_to_work` |
| FR-13 | Of a repository `AGENTS.md` or `CLAUDE.md` is read, from the root before each prompt and from a folder below with the first file the agent reads there, and the skills of `.agents/skills`, `.claude/skills` and `.evo/skills`, without their shell lines. `"repositoryContent": false` turns it off. Only plain files inside the folder are read, 64 KiB of an instruction file | `instructions_and_skills_of_the_repository_are_read_as_text`, `only_plain_files_of_the_repository_are_read`, `a_hostile_workspace_changes_nothing` |
| FR-14 | `tools`, `disallowedTools` and `access` of an agent file hold: `read-only` refuses every tool that can change something, `read-only-commands` only such commands. The second is for an agent that may search but run no commands, since searching is `bash` here. A subagent can call the client's MCP tools, and with very many of them the limits hold for the tool that is meant | `the_limits_of_an_agent_file_hold`, `the_limits_of_an_agent_file_hold_for_very_many_tools` |

### 4.2 Non-functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| NFR-1 | The config folder can be read-only; only the session folder is written | `the_config_folder_can_be_read_only_and_nothing_is_called` |
| NFR-2 | The app and `evo` do not change | the workspace's tests |
| NFR-3 | The left out crates do not come back | `keelgate-build.yml`, "The left out crates are not in the build" |

## 5. Success criteria

- SC-1 keelgate runs a real task with it, and holds no Rust build of its own.

## 6. Clarifications

### 6.1 Open

None.

### 6.2 Resolved

- 2026-12-25 — Q: switch parts off, or leave them out? → A: leave them out.
- 2026-12-25 — Q: which name, tools and tag? → A: as in FR-1, FR-2 and FR-9.

### 6.3 Assumptions

- A-1 Files that Evo keeps from the agent (`.env`, `.env.*`) stay kept, as in the
  app's defaults.
- A-2 Skills of `~/.agents/skills` are not read: the home folder can be the
  agent's own. keelgate names its skill folders in `settings.json`.
- A-3 Only providers of `models.json` are known, so a key in the environment
  cannot bring in one that goes around the gateway.

## 7. History

- 2026-12-25 — First version.
- 2026-12-26 — keelgate has to offer with Evo what it offers with its other
  harnesses: hooks are back in (FR-11, FR-12), and the text of a repository and
  the limits of agent files count (FR-13, FR-14).
