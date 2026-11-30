# 0030. Built-in connectors run in the shell and are listed through the pool as local app servers

| | |
| --- | --- |
| Status | Accepted |
| Date | 2026-11-30 |
| ADD sections | [5.1 Crate layers](../README.md#51-crate-layers), [7. Data view](../README.md#7-data-view), [9. Cross-cutting concepts](../README.md#9-cross-cutting-concepts) |
| Related | [Microsoft 365 spec](../../features/microsoft-365/spec.md), [Connected apps spec](../../features/connected-apps/spec.md) |

## Context

Every connector today is somebody else's MCP server: a local process from
`mcp.json` or a plugin, or a remote address (official servers, Zapier,
Composio's session). The pool in `evo-mcp` lists their tools, keeps their
Allow / Ask / Block, and the shell's connector provider
(`agent_tools/mcp.rs`) offers them to chats and mates, checks the chat's
switches, a mate's Apps and asks. Connected apps already step in between:
the provider hands calls of the `connected_apps` server to the shell's own
gate (`connected_apps/run.rs`) before anything reaches Composio.

Microsoft 365 has no MCP server Evo can sign in to. Its API (Microsoft
Graph) is plain HTTPS, so Evo must provide the tools itself. Those tools need
what only the shell has: the chat's folder (files are downloaded there), the
approval panel, the keychain and the person's sign-in. They must also follow
every connector rule (switches, Customize permissions, mates' Apps, tool
search) without a second copy of that logic.

## Decision

A **built-in connector** is a set of tools Evo implements in the shell, shown
everywhere as one connector.

1. **The pool lists it as a local app server.** `evo-mcp`'s `AppServer`
   gains an optional fixed tool list; such a server has no process or
   address, is always "connected" while the shell sets it, keeps permissions
   under `appServers.<name>` like other app servers, and refuses calls made
   through the pool ("handled by the app"). `evo-mcp` learns nothing about
   any service.
2. **Its code is a native Rust crate, `evo-customize`,** one submodule per
   built-in connector (`microsoft365`): sign-in, tokens, its tool table and
   the service's API. It links `evo-vault`, `reqwest` and `tokio`, nothing
   above them; it knows nothing of Tauri, chats or mates and runs no
   process.
3. **The shell gates its calls.** The connector provider hands every call
   of a built-in server to the shell's glue for that connector (as it does
   for `connected_apps`), which checks the person's permission and the
   mate's grants, asks, checks files, and then calls the crate with the
   chat's folder and a cancel token.
4. **Its sign-in is the crate's.** Tokens are sealed with `evo-vault`
   (a key in the system keychain, the sealed file in Evo's data folder),
   because Windows caps one keychain secret at 2,560 bytes and service
   tokens are larger; the module renews them; non-secret state (the
   account's name, the granted permissions) is in `app_settings`.
5. **Plug and play.** The shell and the UI know only `evo-customize`'s
   interface (`BuiltIn`: card, status, connect, cancel, disconnect, tools,
   write tools, local file argument, check, call, describe) and its
   registry (`cards()`, `all(host)`). A connector's page is drawn from its
   status alone (an account, a list of items with their state, an error).
   Adding one is a module of the crate plus its line in the registry: no
   shell or UI code.
6. The first built-in connector is Microsoft 365 (`app:microsoft365`).

## Consequences

- Built-in tools get switches, permissions, mates' grants, transcript lines
  and tool search from the existing code; only the call itself is new.
- The shell now makes requests to a service on the agent's behalf with the
  person's sign-in; each built-in connector must name its hosts and never
  follow a link outside them.
- A call through `Pool::call` (for example from a path that skips the
  connector provider) fails instead of running unchecked; every caller of
  connector tools must go through the provider.
- A new built-in connector is a module of `evo-customize` and its line in
  the registry, nothing else; it needs a feature spec but no further ADR
  unless it adds a process or a store. Its page can show only what the
  generic status carries.
- The engine could link `evo-customize` later; today only the shell does.

## Alternatives considered

| Option | Why not |
| --- | --- |
| A stdio MCP server in a new engine mode (`evo-engine --mode microsoft365`) | Uses the pool unchanged, but the server cannot know the chat's folder or ask the person; the shell would still intercept every call, and the sign-in would be renewed in two processes. |
| A loopback HTTP MCP server in the shell | A new listening port and secret for no gain: the shell is both ends. |
| All the code in the shell | Not testable without the shell's test harness, not reusable, and the owner asked for a crate. |
| Plain shell agent tools outside the pool | Would need a second copy of switches, Customize permissions, mates' grants and tool search. |
| An in-process rmcp server joined to the pool | Works, but adds the server half of rmcp to the shell for a tool list the shell already has; calls would still be intercepted. |
