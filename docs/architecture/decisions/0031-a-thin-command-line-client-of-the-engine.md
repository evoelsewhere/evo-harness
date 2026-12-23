# 0031. The command line is a thin client of the engine's protocol

| | |
| --- | --- |
| Status | Proposed |
| Date | 2026-12-23 |
| ADD sections | [3. Architectural drivers](../README.md#3-architectural-drivers) |
| Related | [0001](0001-desktop-app-is-the-only-front-end.md), [0003](0003-engine-runs-as-a-child-process-per-chat.md), [command line](../../features/command-line/spec.md) |

## Context

[ADR 0001](0001-desktop-app-is-the-only-front-end.md) dropped the CLI because
two front ends doubled the work and CLI concerns leaked into the library
crates. It left open a thin protocol client, for when there is a need. There is
one now: scripts and other agents have to use Evo without the app.

## Decision

`crates/evo-cli` builds `evo`, a client of the engine's JSONL protocol. It
carries the engine: it starts itself again as the engine process.

- It holds no tools, prompts, model facts or permission rules.
- The engine and library crates get no code for it.
- A desktop feature does not need a counterpart in `evo`.

The desktop app stays the main front end; the rest of ADR 0001 stands.

## Consequences

- What the engine gains, `evo` has, without work.
- Sign-ins and keys go through the engine's own commands, into the store the
  app uses. `evo` holds no credentials.
- What the shell does for a session has to be done here as well: a turn for the
  reports of background agents, managed worktrees.
- What lives in the shell (browser, computer control, Scheduler, Evo Mates,
  connectors of plugins and built-in ones) is not in `evo`. The person's own
  connectors are: `evo` runs `evo-mcp`'s pool as the shell does, on the same
  files.
- `evo` must pass the saved settings that the shell passes. A new engine start
  argument for a setting has to be added in both places.

## Alternatives considered

| Option | Why not |
| --- | --- |
| Bring back the engine's print and interactive modes | the leak ADR 0001 ended |
| A CLI that controls the open app | needs a new, secured way into the app; can follow |
