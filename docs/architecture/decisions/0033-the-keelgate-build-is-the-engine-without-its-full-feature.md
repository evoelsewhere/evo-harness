# 0033. The keelgate build is the engine without its `full` feature

| | |
| --- | --- |
| Status | Accepted |
| Date | 2026-12-25 |
| ADD sections | [5.1 Crate layers](../README.md#51-crate-layers) |
| Related | [0031](0031-a-thin-command-line-client-of-the-engine.md), [0032](0032-evo-is-an-acp-agent-in-the-command-line-client.md), [keelgate build](../../features/keelgate-build/spec.md) |

## Context

keelgate runs coding agents in containers, over ACP, for people and in folders
it does not trust. `evo` can do that, but carries everything the desktop app
needs: Office, web, language servers, plugins, sign-ins, a terminal chat.
Switched off, each of these is still there to be switched on, or to be reached
by a file in a workspace. keelgate wants them out of the binary.

The engine is one crate. Its session, tools and command loop call most of these
parts directly.

## Decision

`evo-engine` and `evo-cli` get a cargo feature `full`, on by default, that holds
what only the app and `evo` use. A second binary of `evo-cli`, `evo-keelgate`,
is built without it.

- Crates that belong to a left out part are optional dependencies of `full`.
- Where kept code calls a left out part, `evo-engine/src/absent.rs` has a module
  of the same name with nothing behind it. So callers have no `cfg` of their own.
- What is fixed in this build is code, not a setting:
  `evo-engine/src/keelgate.rs` has the tools and the start options.
- `evo-keelgate` has its own crate root, `evo-cli/src/keelgate.rs`. It takes the
  ACP server, the engine process and the connectors from the same files as `evo`,
  and small modules of `src/keelgate/` instead of the terminal, the saved
  settings and the sign-ins.
- It does not compile together with `full`: a wrong command line must not make a
  binary of that name with everything in it.

## Consequences

- The app and `evo` are built as before; no command of theirs changes.
- Workspace members name the features of `evo-engine` and `evo-extensions`
  themselves, because the workspace turns the defaults off.
- Whoever adds a tool, a crate or an RPC command to the engine decides whether
  keelgate gets it. The default is no: tools of this build are a list of their
  own, and `keelgate-build.yml` fails when kept code calls a part that is gone.
- `cargo test --workspace` does not see this build; its workflow does.
- Dead code is allowed in the engine without `full`: the linker removes what only
  the full engine reaches. What still is in the binary is listed in the
  [plan](../../features/keelgate-build/plan.md#34-what-is-left-in).

## Alternatives considered

| Option | Why not |
| --- | --- |
| A thin crate with only the ACP server | the weight and the risk are in the engine, which it would link whole |
| A second, small engine crate | two agents to keep equal; needs the engine split up first |
| `evo` with everything switched off by arguments | nothing leaves the binary, and an argument can be forgotten |
| One feature for each part | many combinations that nobody builds or tests |
