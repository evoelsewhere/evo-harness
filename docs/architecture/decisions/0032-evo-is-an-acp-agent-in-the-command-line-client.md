# 0032. Other apps use Evo over the Agent Client Protocol, served by `evo`

| | |
| --- | --- |
| Status | Accepted |
| Date | 2026-12-24 |
| ADD sections | [3. Architectural drivers](../README.md#3-architectural-drivers) |
| Related | [0031](0031-a-thin-command-line-client-of-the-engine.md), [Evo in other apps](../../features/acp/spec.md) |

## Context

Editors such as Zed and the JetBrains IDEs run coding agents through the Agent
Client Protocol (ACP). Evo has its own protocol between front ends and engine,
which no other app knows.

## Decision

`evo acp` serves ACP version 1 on standard input and output. It translates
between ACP and the engine's protocol, one engine process per session.

- The engine's protocol stays as it is and stays private.
- The official Rust library `agent-client-protocol` carries the connection and
  the message types, pinned to a minor version.
- The client's own file and terminal methods are not used.
- Servers a client sends are trusted like its command line, and used for that
  session only.

## Consequences

- What the engine gains, the editors have without work, as far as ACP can show
  it. What it cannot show (undo, rewind) stays in `evo` and the app.
- `Cargo.lock` gains the library and what it needs. Only `evo` uses them.
- Version 2 of the protocol, when it is final, is a change in
  `crates/evo-cli/src/acp/` alone.

## Alternatives considered

| Option | Why not |
| --- | --- |
| ACP as the engine's own protocol | too little: checkpoints, agents, settings; every front end would change |
| An extension for each editor | one program per editor to build and to keep up |
| Our own types instead of the library | we would follow the protocol's changes by hand |
