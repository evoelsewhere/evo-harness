# Microsoft 365 built into Evo — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Updated | 2026-12-01 |
| ADD sections | [5.1 Crate layers](../../architecture/README.md#51-crate-layers), [7. Data view](../../architecture/README.md#7-data-view), [9. Cross-cutting concepts](../../architecture/README.md#9-cross-cutting-concepts) |
| ADRs | [0030 Built-in connectors run in the shell](../../architecture/decisions/0030-built-in-connectors-run-in-the-shell.md) |

## 1. Context and constraints

What exists:

- **The connector pool** (`crates/evo-mcp/src/pool.rs`) lives in the
  shell. `AppServer { name, config, defaults }` (`set_app_servers`) is how
  Composio's session, official servers and Zapier join it: key
  `app:<name>`, tools `mcp__<name>__<tool>`, permissions saved under
  `appServers.<name>` in `mcp.json`, defaults `allow` for `readOnlyHint`
  tools and `ask` otherwise.
- **The connector provider** (`apps/desktop/src-tauri/src/agent_tools/mcp.rs`)
  offers pool tools to chats (switches, read-only chats, tool search) and
  runs them; `run_tool` already hands the `connected_apps` server to
  `connected_apps::run::call`, and a mate's calls pass `mate_gate`
  (evo-mates FR-41, FR-42). `connected_apps::run::offered_to` filters
  `app:` servers by a project's `connectedApps: false` and a mate's Apps
  (`gate::Apps::allows_server`, which maps `app:<name>` to the mate entry
  `app:<name>`). `connected_apps::run::decide` gives the approval plan for
  read and sending calls (sending: Allow once / Deny, never always).
- **Browse apps** (`connected_apps/catalog.rs::merge`, UI
  `features/connected-apps/apps-parts.tsx`) puts official cards first;
  `official-parts.tsx` holds `OfficialBadge` and the official service
  page; logos come from Composio's logo host by slug (connected-apps A-6);
  `microsoft_365` has one there.
- **OAuth pieces** (`plugin_auth/oauth.rs`): PKCE, the loopback
  `Return`, exchange and renewal — the pattern `evo-customize` follows; the
  crate cannot link the shell, so it has its own small copy with the
  localhost return Entra needs.
- **Sealed secrets** (`crates/evo-vault`): `Vault::new(keys, dir, name)`
  seals a JSON map with a 32-byte key kept in the keychain (service
  `evo.plugins`, account = name).
- **Files a tool may touch**: `connected_apps::files::{check, Places}` and
  `run::places(ctx, mate)` (the chat's folder, attached pastes, a mate's
  folder; never Evo's data).
- The Teams plugin example (branch `teams-plugin-v1`) proved the client,
  the Graph calls for Teams and the tenant's errors (AADSTS codes) on FPT.

External constraints:

- **Client** `14d82eec-204b-4c2f-b7e8-296a70dab67e` ("Microsoft Graph
  Command Line Tools", public, no secret), authority
  `https://login.microsoftonline.com/organizations` (spec 6.2). Its
  registered redirect is `http://localhost` (any port, no path), so the
  crate redirects to `http://localhost:<port>` and listens on both
  `127.0.0.1` and `[::1]` (Windows resolves `localhost` to either).
- **Scopes in the token**: asking for `openid profile offline_access
  User.Read` returns a Graph access token whose `scp` lists every
  delegated permission the tenant consented for this client (51 on FPT,
  decoded 2026-11-29). Evo reads `scp` on every new access token.
- **Windows Credential Manager** caps one secret at 2,560 bytes; Entra
  tokens are larger, so tokens go in an `evo-vault` sealed file (ADR 0030).
- **Graph limits**: throttling answers 429/503 with `Retry-After`;
  `@odata.nextLink` pages; simple upload up to 4 MB, larger via an upload
  session; Teams message and mail bodies are HTML.
- **Corporate TLS**: `reqwest` 0.13's default TLS verifies with the
  platform's certificate store, so the office proxy's re-signed
  certificates are trusted (NFR-4); to be confirmed on the office network.

## 2. Architecture check

| Rule | Result | Notes |
| --- | --- | --- |
| The engine owns agent logic; the shell relays and provides native features | ok | Tools are app-side connector tools, like connected apps; the engine sees them through the existing external tools. |
| Layers point down; library crates stay free of engine/desktop concerns | ok | `evo-mcp` gains a generic local app server (a fixed tool list); nothing about Microsoft. The new leaf crate `evo-customize` knows nothing of Tauri, chats or mates: the shell passes a folder and a cancel token (ADR 0030). |
| Protocol changes update `evo-protocol`, the engine and the desktop together | n/a | No protocol change; Tauri commands only. |
| Models come from models.dev; no hardcoded model facts | n/a | |
| Real engine in the app; settings and credentials reload live | ok | Connecting and disconnecting update the pool at once; no restart. |
| Untrusted input stays untrusted; permissions, sandbox and project trust stay in the path | ok | Calls pass the provider's switches, Customize permissions, mates' grants and the approval panel; Graph content is returned as tool output (NFR-3); downloads go to the chat's folder only. A new trust surface (the shell calls a service with the person's sign-in) is ADR 0030. |
| Desktop UI structure and `DESIGN.md` | ok | New parts stay in `features/connected-apps/`; the mark reuses the badge shape. |

## 3. Design

### 3.1 Overview

```text
Browse apps ──Connect──▶ shell → evo-customize sign_in ──browser──▶ login.microsoftonline.com
                               │  (PKCE, http://localhost:<port>)
                               ▼
                         evo-customize::microsoft365 (sealed vault) + app_settings (name, scopes, state)
                               │
                               ▼
              Pool::set_app_servers([... , AppServer "microsoft365" (local, fixed tools)])
                               │  tools mcp__microsoft365__* listed, permissions kept
engine ──tool call──▶ agent_tools::mcp::run_tool ──server == app:microsoft365──▶
        shell gate: scope check → Tenant not supported | approval ──▶ evo-customize Service::call ──▶ graph.microsoft.com
```

The pool only lists the tools and keeps their permissions. All Microsoft
365 logic is native Rust in the `evo-customize` crate (owner's request,
2026-11-30): sign-in, tokens, the app and tool tables, Graph. The shell
keeps only what needs the app: commands, settings, and the gate, which
checks the granted permissions first, then the person's permission and
approval, then hands the call to the crate with the chat's folder.

### 3.2 Components

| Layer | Path | Responsibility | Requirements |
| --- | --- | --- | --- |
| crate | `crates/evo-mcp/src/pool.rs` | `AppServer.tools: Option<Vec<Value>>`: a local app server with a fixed tool list, connected without a process, its permissions kept like other app servers; `call` refuses it ("handled by the app"); `AppServer.ask_by_default`: tools that are Ask until the person chooses (was `ask_always`, never Allow, until 2026-12-01) | FR-7, FR-8 |
| crate | `crates/evo-customize/src/lib.rs` | the built-in connectors, one submodule each (`microsoft365`); native Rust, links `evo-vault`, `reqwest`, `tokio`, no Evo crate above it, runs no process | ADR 0030 |
| crate | `crates/evo-customize/src/microsoft365/mod.rs` | the service: state (`Disconnected`, `SigningIn`, `Connected{account, scopes}`, `SignInAgain`), sign-in and Disconnect, renewal one at a time, the sealed vault, `status()`, `tools()` and `call(tool, args, CallCtx)` | FR-2 – FR-4, FR-10, FR-11 |
| crate | `microsoft365/auth.rs` | PKCE, the authorize URL, the localhost return on both loopbacks, code exchange and renewal, `scp` and account claims from the tokens, AADSTS codes to sentences | FR-2, FR-3, FR-11, FR-13, NFR-1 |
| crate | `microsoft365/apps.rs` | the app table: each app's read and write permissions and the state an app has for a scope list (Available, Read only, Tenant not supported + missing permission) | FR-4, FR-5, FR-6 |
| crate | `microsoft365/tools.rs`, `microsoft365/tools/<app>.rs` | the tool table (3.3): name, app, read or write, permissions any-of, schema, `readOnlyHint`; one file per app group with its requests and result shapes | FR-5, FR-7 |
| crate | `microsoft365/graph.rs` | Graph requests: base `https://graph.microsoft.com/v1.0`, path segments percent-encoded, `nextLink` accepted only on that host, `Retry-After` waited once (≤ 30 s), errors mapped (3.6), HTML to plain text, downloads into `CallCtx.folder` and uploads | FR-9, FR-12, FR-13, NFR-2, NFR-5 |
| crate | `microsoft365/fake.rs` (tests) | a fake token endpoint and Graph on `127.0.0.1` | — |
| shell | `apps/desktop/src-tauri/src/microsoft365.rs` | glue only: holds the service, Tauri commands and the `microsoft365-changed` event, `app_settings.microsoft365`, the local app server for `sync_pool`, and the gate of a call (not connected / sign in again / Tenant not supported → mate's grants or the person's approval, writes Allow once / Deny for mates too → upload paths checked with `places` → `Service::call` with the chat's folder) | FR-1, FR-4, FR-6 – FR-10 |
| shell | `agent_tools/mcp.rs` | `run_tool` hands `app:microsoft365` to `microsoft365::run::call` | FR-7, FR-8 |
| shell | `connected_apps/catalog.rs`, `connected_apps/app.rs` | the built-in card first in Browse (`builtin: "microsoft365"`, `keywords`, `logoSlug: "microsoft_365"`); `sync_pool` adds the local app server when connected | FR-1, FR-8 |
| shell | `connected_apps/run.rs` | `places` made public for the gate | FR-9 |
| UI | `src/lib/connected-apps.ts` | `Toolkit.builtin`, `keywords`, `logoSlug`; `m365Api` (status, connect, cancel, disconnect); mate entry name `microsoft365` | FR-1, FR-4 |
| UI | `features/connected-apps/microsoft365-parts.tsx` | `EvoOfficialBadge`; the Microsoft 365 page (account, apps with states, Reconnect, Disconnect, Sign in again, errors with Details) | FR-1, FR-4, FR-10, FR-11 |
| UI | `features/connected-apps/apps-parts.tsx` | search by `keywords`; the built-in card opens its page; logo by `logoSlug` | FR-1 |
| UI | `features/customize/connectors-section.tsx` | Microsoft 365 under Apps; every tool offers Allow / Ask / Block, write tools start on Ask | FR-7, FR-8 |
| UI | `features/connected-apps/mate-apps.tsx` | Microsoft 365 among a mate's Apps when connected | FR-8 |
| docs | `apps/desktop/README.md` | UI map: the card, the page | — |

### 3.3 Interfaces

**`evo-mcp`**

```rust
pub struct AppServer {
    pub name: String,
    pub config: ServerConfig,          // ignored for a local server
    pub defaults: BTreeMap<String, Permission>,
    /// A local server: these tools (MCP tool objects), no process or address;
    /// calls through the pool are refused, the app runs them.
    pub tools: Option<Vec<Value>>,
    /// Tools that are Ask until the person chooses another permission.
    pub ask_by_default: Vec<String>,
}
```

**Tauri commands** (shell → UI), all returning or emitting `M365Status`:

```ts
type M365App = { id: string; name: string; read: "available" | "tenant"; write: "available" | "tenant" | "none"; missing: string[] };
type M365Status = {
  state: "disconnected" | "signing_in" | "connected" | "sign_in_again" | "failed";
  account?: { name: string; email: string; tenant: string };
  apps: M365App[];
  error?: { message: string; details?: string };
};
// m365_status(): M365Status            m365_connect(): M365Status (resolves when the sign-in ends)
// m365_cancel(): void                  m365_disconnect(): M365Status
// event "microsoft365-changed": M365Status
```

**Catalog card** (added to `Toolkit`): `builtin?: "microsoft365"`,
`keywords?: string[]` (`teams, outlook, mail, calendar, onedrive,
sharepoint, excel, word, powerpoint, onenote, planner, to do, office`),
`logoSlug?: string`.

**Tools** (server `microsoft365`; W = write, asks every time). Each lists
the permissions any of which allows it; a `.All` form and a `ReadWrite`
form allow the matching read.

| App | Tool | Graph | Permissions |
| --- | --- | --- | --- |
| People | `me` | `GET /me` | User.Read |
| | `find_people` | `GET /me/people?$search=` | People.Read |
| | `get_user` | `GET /users/{id}` | User.ReadBasic.All, User.Read.All |
| | `my_groups` | `GET /me/memberOf` | GroupMember.Read.All, Group.Read.All, Directory.Read.All |
| Teams chats | `list_chats` | `GET /me/chats?$expand=members` | Chat.ReadBasic, Chat.Read |
| | `read_chat` | `GET /chats/{id}/messages` | Chat.Read |
| | `search_messages` | `POST /search/query` (chatMessage) | Chat.Read, ChannelMessage.Read.All |
| | `send_chat_message` W | `POST /chats/{id}/messages` | ChatMessage.Send, Chat.ReadWrite |
| Teams channels | `list_teams` | `GET /me/joinedTeams` | Team.ReadBasic.All |
| | `list_channels` | `GET /teams/{id}/channels` | Channel.ReadBasic.All |
| | `read_channel` | `GET /teams/{t}/channels/{c}/messages` | ChannelMessage.Read.All |
| | `read_replies` | `GET …/messages/{m}/replies` | ChannelMessage.Read.All |
| | `post_channel_message` W | `POST /teams/{t}/channels/{c}/messages` | ChannelMessage.Send |
| | `reply_channel_message` W | `POST …/messages/{m}/replies` | ChannelMessage.Send |
| Meetings | `list_meetings` | `GET /me/calendarView` (online meetings) | Calendars.Read, OnlineMeetings.Read |
| | `list_transcripts` | `GET /me/onlineMeetings/{id}/transcripts` (meeting found by join link) | OnlineMeetingTranscript.Read.All + OnlineMeetings.Read |
| | `read_transcript` | `GET …/transcripts/{id}/content?$format=text/vtt` | OnlineMeetingTranscript.Read.All |
| OneDrive / SharePoint | `list_files` | `GET /me/drive/root/children`, `/drives/{d}/items/{i}/children` | Files.Read (own drive); Files.Read.All, Sites.Read.All (others) |
| | `search_files` | `GET /me/drive/root/search(q=)`, `/drives/{d}/root/search(q=)` | as above |
| | `download_file` | `GET …/items/{i}/content` → chat's folder | as above |
| | `upload_file` W | `PUT …:/{name}:/content`, upload session > 4 MB | Files.ReadWrite (own); Files.ReadWrite.All, Sites.ReadWrite.All |
| | `create_folder` W | `POST …/children` | as upload |
| SharePoint | `find_sites` | `GET /sites?search=` | Sites.Read.All |
| | `site_libraries` | `GET /sites/{id}/drives` | Sites.Read.All |
| Excel | `excel_sheets`, `excel_tables` | `GET …/workbook/worksheets`, `…/tables` | Files.Read(.All), Sites.Read.All |
| | `excel_read_range` | `GET …/worksheets/{s}/range(address=)` | as above |
| | `excel_write_range` W | `PATCH …/range(address=)` | Files.ReadWrite(.All), Sites.ReadWrite.All |
| | `excel_add_rows` W | `POST …/tables/{t}/rows` | as above |
| Outlook Mail | `list_mail`, `search_mail` | `GET /me/mailFolders/{f}/messages`, `/me/messages?$search=` | Mail.ReadBasic, Mail.Read |
| | `read_mail` | `GET /me/messages/{id}` (body as text) | Mail.Read |
| | `download_attachment` | `GET /me/messages/{id}/attachments/{a}/$value` → chat's folder | Mail.Read |
| | `draft_mail` W | `POST /me/messages` | Mail.ReadWrite |
| | `reply_mail` W | `POST /me/messages/{id}/reply` | Mail.Send |
| | `send_mail` W | `POST /me/sendMail` | Mail.Send |
| Outlook Calendar | `list_events` | `GET /me/calendarView` | Calendars.Read |
| | `free_busy` | `POST /me/calendar/getSchedule` | Calendars.Read |
| | `create_event` W, `update_event` W | `POST /me/events`, `PATCH /me/events/{id}` | Calendars.ReadWrite |
| | `respond_event` W | `POST /me/events/{id}/{accept\|decline\|tentativelyAccept}` | Calendars.ReadWrite |
| To Do | `todo_lists`, `todo_tasks` | `GET /me/todo/lists`, `…/tasks` | Tasks.Read |
| | `todo_create_task` W, `todo_update_task` W | `POST`, `PATCH …/tasks` | Tasks.ReadWrite |
| Planner | `planner_plans`, `planner_tasks` | `GET /me/planner/plans`, `/planner/plans/{id}/tasks` | Tasks.Read |
| | `planner_create_task` W, `planner_update_task` W | `POST /planner/tasks`, `PATCH /planner/tasks/{id}` (with `If-Match`) | Tasks.ReadWrite |
| OneNote | `onenote_notebooks`, `onenote_sections`, `onenote_pages` | `GET /me/onenote/…` | Notes.Read |
| | `onenote_read_page` | `GET /me/onenote/pages/{id}/content` (as text) | Notes.Read |
| | `onenote_create_page` W | `POST /me/onenote/sections/{id}/pages` | Notes.Create, Notes.ReadWrite |
| Presence | `my_presence` | `GET /me/presence` | Presence.Read |
| | `presence_of` | `POST /communications/getPresencesByUserId` | Presence.Read.All |

Every list tool takes `page_size` (default 25, at most 50) and `next`
(the `nextLink` from a previous page). Write tools' descriptions say they
ask the person every time.

### 3.4 Data and storage

- Vault `builtin:microsoft365` (`evo-vault`, dir `~/.evo/agent/builtin/`):
  `{refresh_token, access_token, expires_at}`. The access token is also
  held in memory; the vault is rewritten on each renewal (the renewal
  token rotates).
- `app_settings` key `microsoft365`: `{name, email, tenant, scopes: [..],
  state: "connected" | "sign_in_again"}`. No secret.
- Pool: `appServers.microsoft365.toolPermissions` in `mcp.json`, as for
  other app servers.
- No migration.

### 3.5 Behaviour

**Sign-in** (FR-2, FR-3): `m365_connect` → bind the return on a free port
of `127.0.0.1` and `[::1]` → open
`…/organizations/oauth2/v2.0/authorize?client_id=…&response_type=code&redirect_uri=http://localhost:<port>&scope=openid profile offline_access User.Read&code_challenge=…&state=…&prompt=select_account`
in the default browser → wait (5 min, cancellable) → exchange at
`…/organizations/oauth2/v2.0/token` → read `name`, `preferred_username`,
`tid` from the ID token and `scp` from the access token → seal → settings →
`sync_pool` → event. A sign-in while connected replaces the old one
(FR-10, A-7 of connected apps).

**A call** (FR-6 – FR-9):

```text
run_tool(app:microsoft365, tool) → shell microsoft365::call
  ├─ not connected → "Microsoft 365 is not connected…"            (FR-10)
  ├─ sign_in_again → "Microsoft 365 needs signing in again…"       (FR-11)
  ├─ scope check fails → "Tenant not supported: …"                 (FR-6)
  ├─ approval: read → permission (Allow / Ask / Block; a mate's grants);
  │            write → Allow once / Deny, in Harness and for mates (Sending taken as "ask")   (FR-7)
  ├─ files: upload path checked with places(); download path = chat's folder   (FR-9)
  ├─ token: renew when due (one renewal at a time; refused → sign_in_again)   (FR-11)
  └─ Graph → shaped result (short fields, text bodies, next)        (FR-12, FR-13)
```

**Renewal**: a mutex in the service; the first caller renews, others wait
and reuse. A new access token's `scp` updates the settings and the apps'
states (an administrator's change shows without signing in again).

**Disconnect**: forget the vault and settings, remove the app server,
emit; Microsoft's public client has no revocation endpoint for this flow,
so the person is told Microsoft keeps the sign-in until it expires.

### 3.6 Errors and edge cases

| Case | The agent / the person sees |
| --- | --- |
| Browser not finished in 5 min, or Cancel | "The sign-in was not finished." Card stays Not connected. |
| AADSTS50020, 9002331 (personal account) | "Use a work or school account." |
| AADSTS65001, 65002, 90094, 90095 (consent) | "Your organisation has not allowed this sign-in." + code under Details |
| AADSTS53000 – 53005, 530003 (Conditional Access) | "A Conditional Access policy blocks this sign-in (…)." |
| AADSTS7000218, 50105 (client disabled, not assigned) | "Your organisation disabled this sign-in app." |
| Token lacks the tool's permission | Tenant not supported: `<app> <action> needs <permission>, which your organisation has not granted. Only your administrator can change this.` |
| Graph 403 `Authorization_RequestDenied` / `AccessDenied` | the same Tenant not supported answer |
| Graph 404 `MailboxNotEnabledForRESTAPI`, no Teams licence | "Your account has no Outlook mailbox." / "…no Teams." |
| 401 after a renewal | Sign in again |
| 429 / 503 | wait `Retry-After` once (≤ 30 s), then "Microsoft is busy; try again shortly." |
| Network down | "Microsoft 365 cannot be reached." |
| Download over 100 MB | "Too large to download (n MB); open it in Microsoft 365: <webUrl>." |
| Upload path outside the chat's places | `files::check`'s refusal |
| `next` not on `graph.microsoft.com` | refused as an invalid page link (NFR-2) |
| Call cancelled by the engine | the request is dropped; nothing is reported |

### 3.7 Security and trust

- Tokens: sealed vault only; never in logs, settings, tool results, the
  transcript or the UI (NFR-1). Errors are built from Graph's `code` and
  `message`, never the request headers.
- Hosts: `login.microsoftonline.com` and `graph.microsoft.com` only; IDs
  go into paths percent-encoded; `nextLink` and upload-session URLs are
  checked against Graph's hosts (NFR-2, NFR-5).
- The sign-in carries the tenant's pre-granted permissions (51 on FPT,
  spec A-6); each tool calls only its row's endpoints (NFR-5), there are no
  delete or directory-write tools (spec A-4), and write tools always ask
  (FR-7). The pool refuses Allow for write tools of this server (the
  Customize menu hides it, `set_permission` rejects it).
- Message, mail, file and name content is untrusted data (NFR-3): bodies
  are plain text, remote images dropped.
- Downloads go only into the chat's (or mate's) folder; uploads only from
  `places` (FR-9).

### 3.8 Configuration

No setting. The client and authority are constants in
`evo-customize`'s `microsoft365/auth.rs` (spec non-goal). The connection state lives in
`app_settings` (3.4) and applies at once.

## 4. Alternatives considered

| Option | Why not |
| --- | --- |
| Microsoft's Agent 365 MCP servers | Frontier tenants only, an Entra app and an administrator's grant (spec 6.2). |
| Ship the Teams plugin (Python) as built-in | Needs uv and Python at first run and a separate sign-in store; native Rust is faster and starts nothing. |
| All the code in the shell (`src-tauri/src/microsoft365/`) | The first plan; the owner asked for a crate, `evo-customize`, with one submodule per built-in connector: testable on its own with `cargo test`, reusable by the engine. |
| A stdio MCP server or loopback HTTP server | See ADR 0030. |
| Asking for each app's scopes at sign-in | A tenant that blocks one scope would fail the whole sign-in (AADSTS65001); reading `scp` shows what is granted with no consent page (FR-3). |
| Keychain-only tokens | Windows caps one secret at 2,560 bytes. |

## 5. As-built notes

- 2026-11-30 — Phase 1: `AppServer` gained `tools` (a local server) and
  `ask_always`; the pool's snapshot shows `kind: "local"` and each tool's
  `askAlways`.
- 2026-12-01 — FR-7 changed (owner): `ask_always` became `ask_by_default`
  (`askByDefault` in the snapshot). `set_permission(.., Allow)` is accepted
  and kept; in the person's chats a write tool follows its permission and
  its card offers Always allow; a mate's call still asks whatever the
  permission (`mate_gate`, `sends_for_person`).
- 2026-11-30 — Phase 2: `evo-customize` holds `microsoft365::{auth, apps,
  Service, VaultStore}`; the sign-in's return, PKCE and token requests are
  the crate's own (it cannot link the shell's `plugin_auth`). A build other
  than the release one keeps its own profile setting
  (`microsoft365@<identifier>`) and vault folder (`builtin@<identifier>`),
  as connected apps do for keychain accounts, because debug builds share
  `evo.db`. The shell sets Microsoft 365 up before connected apps, whose
  start hands the pool every app server. The local server's tool list is
  empty until T8. The auth tests (T4) were written with the code (T5), not
  before it.
- 2026-11-30 — Phase 3: 56 tools in `evo-customize`'s `tools/` (one file
  per app group, each with its fake-Graph tests; 44 crate tests). A tool's
  permissions are groups: every group needed, any permission of a group
  will do (`list_transcripts` and `search_messages` need two). Without a
  join link, `list_transcripts` lists the person's own meetings' transcripts
  (`getAllTranscripts`), so it works without OnlineMeetings.Read. An upload
  session's address may be on Graph's hosts or an `https` `*.sharepoint.com`
  / `*.sharepoint.cn` host, where Microsoft puts them (plan 3.7 said Graph's
  hosts only); it gets no token. `run_tool` checks Microsoft 365 calls
  (`microsoft365::precheck`: connected, granted, upload path in the chat's
  places) before anyone is asked; a write asks "Send on your behalf?" with
  Allow once / Deny, and `mate_gate` takes `always_asks` so a mate's
  Sending setting cannot let a write through. The card lists every argument
  and the text last, exactly; it names the chat by id, not by its topic
  (T14). A mate's Apps entry for it is `microsoft365` (`gate::Apps`). The
  gate's shell tests cover its pure parts (the card, upload places, a
  mate's Apps and a project's switch, the ask-always list); the asking
  itself is checked by hand in T26.
- 2026-11-30 — Phase 4, plug and play (owner's request: a new built-in app
  should need code in `evo-customize` only). `evo-customize` gained
  `builtin` (the `BuiltIn` interface, `Card`, a generic `Status` — state,
  account fields, items with a tone and a label, an error — `Host` with the
  keychain, sealed folder, settings and the change callback) and the
  registry (`cards()`, `all(host)`, `is_builtin`); Microsoft 365 implements
  it (`microsoft365/connector.rs`). The shell's `microsoft365.rs` became
  the generic `builtins.rs` (commands `builtin_list`, `builtin_connect`,
  `builtin_cancel`, `builtin_disconnect`; event `builtin-changed`
  `{id, status}`; a local app server per kept connector; the gate for any
  `app:<built-in id>`); the catalogue's first cards come from `cards()`;
  a mate's Apps entry is any built-in id. The UI's `microsoft365-parts.tsx`
  became `builtin-parts.tsx` (Evo Official, one page for any connector,
  views `builtin:<id>`); the store keeps `builtins`. Plan 3.2 and 3.3's
  `m365_*` commands, `microsoft365-changed` and the Microsoft-specific
  page are replaced by these. Checked by rendering the built UI with the
  README shots' fake IPC (connected, disconnected with an error; light and
  dark), not yet in the running app.
- 2026-11-30 — A generic item carries its own icon (`Item.logo_slug`, the
  logo host's slug; owner's request): Microsoft 365's apps use
  `microsoft_teams`, `one_drive`, `share_point`, `excel`, `outlook`,
  `microsoft_todo`, `microsoft_planner`, `onenote` and `microsoft_entra_id`
  (each checked on the host); an item without one shows the connector's
  logo, and Tenant not supported items are dimmed.
