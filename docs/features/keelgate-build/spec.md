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

1. **Given** a repository with extensions, hooks, connectors, settings, agent
   types, skills and instructions for Evo, **when** an agent works in it,
   **then** none of them is loaded, run or shown to the model.

### US-3 A new version for keelgate (priority P2)

1. **Given** a tag `keelgate-v1.2.3`, **when** it is pushed, **then** a release has
   the packages for x64 and arm64 and their checksums, and is not the latest
   release.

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
| FR-3 | A workspace is never trusted, whatever is saved: no extensions, hooks, `.mcp.json`, settings, agent types, skills, commands, prompts, `SYSTEM.md` or `AGENTS.md` from it | `a_hostile_workspace_changes_nothing` |
| FR-4 | Nothing is asked. The approval mode is always "Auto" | `nothing_is_asked_and_the_mode_cannot_be_changed` |
| FR-5 | It calls only the model and the client's MCP servers | `the_config_folder_can_be_read_only_and_nothing_is_called` |
| FR-6 | Commands run only in the shell of `EVO_SHELL_PATH`; without it they fail. The engine starts no `git` and no shell of its own: no turn checkpoints, no worktrees, no shell lines in skills | `commands_run_only_in_the_shell_that_is_set`, `a_worktree_is_refused`, `skills_come_from_the_config_folder_and_run_no_shell` |
| FR-7 | The system prompt and the tools' descriptions name nothing that is not there | `the_model_is_told_of_nothing_that_is_not_there` |
| FR-8 | Packages for Linux x64 and arm64, static, each tried in a plain `alpine` container before it is kept | `keelgate-build.yml`, `keelgate_smoke.py` |
| FR-9 | A tag `keelgate-v<version>` publishes both packages and `SHA256SUMS.txt`, never as the latest release | the first release |
| FR-10 | A session goes on in another process with the same folders, and a tool of the client may take minutes, as in `evo acp` | `a_session_goes_on_after_the_process_was_killed`, `a_tool_of_the_client_may_take_minutes` |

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
