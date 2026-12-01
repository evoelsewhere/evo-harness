# Microsoft 365 built into Evo — Tasks

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Plan | [plan.md](plan.md) |
| Updated | 2026-12-01 |

All Microsoft 365 logic is native Rust in `crates/evo-customize`
(`src/microsoft365/`), tested with `cargo test -p evo-customize`; the
shell's glue (`apps/desktop/src-tauri/src/microsoft365.rs`) with
`bun run test:shell microsoft365` from `apps/desktop`; `evo-mcp` with
`cargo test -p evo-mcp`. Graph and the token endpoint are faked on
`127.0.0.1` (`evo-customize`'s `microsoft365/fake.rs`); no test reaches
Microsoft.

## 1. Phases

### Phase 1 — A local app server in the pool

Done when: the pool lists a code-supplied server with a fixed tool list,
keeps its permissions, refuses its calls, and never lets its write tools be
set to Allow.

- [x] T1 [FR-8] Failing tests: a local `AppServer` (`tools: Some(..)`) shows as connected with its tools under `app:<name>`, keeps `toolPermissions` in `appServers.<name>`, starts no process, and `call` / `call_server` answer "handled by the app"; servers with `tools: None` behave as before — `crates/evo-mcp/src/pool.rs` — check: `cargo test -p evo-mcp local_app_server` fails for the right reason
- [x] T2 [FR-8] Implement the local app server: `AppServer.tools`, no connect for it, snapshot and tool list from the given tools; update every `AppServer { .. }` constructor — `crates/evo-mcp/src/pool.rs`, `apps/desktop/src-tauri/src/connected_apps/{mod,providers}.rs` — check: T1 passes, `cargo test -p evo-mcp`, `bun run test:shell connected_apps`
- [x] T3 [FR-7] Failing test then `AppServer.ask_always: Vec<String>`: those tools default to Ask and `set_permission(.., Allow)` is refused for them — `crates/evo-mcp/src/pool.rs` — check: `cargo test -p evo-mcp ask_always_tools_never_allow`

### Phase 2 — Sign-in and state

Done when: against the fake token endpoint, the person signs in, the apps'
states follow the token's permissions, renewal happens once for many
callers, a refused renewal asks to sign in again, Disconnect forgets
everything, and the pool gets or loses the server at once.

- [x] T4 [FR-2, FR-3, FR-11, FR-13, NFR-1] Create `crates/evo-customize` (lib, `microsoft365` module) and failing tests: `scp` and account claims read from tokens; AADSTS codes to sentences (3.6); the return answers `http://localhost:<port>` on both `127.0.0.1` and `[::1]`; the authorize URL asks only `openid profile offline_access User.Read` with PKCE; two callers renewing at once make one request; a refused renewal gives `SignInAgain` — `crates/evo-customize/{Cargo.toml,src/lib.rs,src/microsoft365/{auth,fake}.rs}` — check: `cargo test -p evo-customize microsoft365::auth` fails for the right reason
- [x] T5 [FR-2, FR-3, FR-11, NFR-1, NFR-4] Implement `auth.rs` (PKCE, localhost return, exchange, renewal), sealed vault `builtin:microsoft365` in `~/.evo/agent/builtin/`, renewal under a mutex, tokens never in errors — `crates/evo-customize/src/microsoft365/{auth,mod}.rs` — check: T4 passes
- [x] T6 [FR-4, FR-5, FR-6] Failing tests then `apps.rs`: the 13 apps with read and write permissions; a scope list gives Available / Read only / Tenant not supported with the missing permissions; `.All` and `ReadWrite` forms allow reading — `crates/evo-customize/src/microsoft365/apps.rs` — check: `cargo test -p evo-customize apps_follow_the_granted_permissions`
- [x] T7 [FR-1, FR-4, FR-10, FR-11] Failing tests then the service: `Disconnected → SigningIn → Connected → SignInAgain`, connect again replaces, Disconnect clears the vault (crate); `app_settings.microsoft365` holds no secret, `sync_pool` adds or removes the local server, Tauri commands `m365_status`, `m365_connect`, `m365_cancel`, `m365_disconnect` and the `microsoft365-changed` event (shell) — `crates/evo-customize/src/microsoft365/mod.rs`, `apps/desktop/src-tauri/src/{microsoft365.rs,connected_apps/app.rs,lib.rs}`, `apps/desktop/src-tauri/Cargo.toml` — check: `cargo test -p evo-customize disconnect_forgets_the_sign_in a_refused_renewal_asks_to_sign_in_again`, `bun run test:shell settings_hold_no_token`

### Phase 3 — Calls

Done when: every tool in plan 3.3 runs against the fake Graph, refuses with
Tenant not supported when its permission is missing (without a request),
and every write asks Allow once / Deny each time, for chats and mates.

- [x] T8 [FR-5, FR-7, NFR-5] Failing tests then `tools.rs`: the table of plan 3.3 (name, app, read or write, permissions, schema with `page_size` / `next` on lists); write tools carry no `readOnlyHint` and are listed in `ask_always`; names unique; each tool's path templates only `graph.microsoft.com/v1.0` — `crates/evo-customize/src/microsoft365/tools.rs` — check: `cargo test -p evo-customize the_tool_table_is_complete`
- [x] T9 [FR-12, FR-13, NFR-2, NFR-3] Failing tests for `graph.rs`: ids percent-encoded in paths; `next` refused off `graph.microsoft.com`; 429 waits `Retry-After` once then "Microsoft is busy"; 403 consent → Tenant not supported; 404 mailbox → "no Outlook mailbox"; 401 → one renewal then Sign in again; HTML bodies to plain text without images; upload session over 4 MB; download over 100 MB → link — `crates/evo-customize/src/microsoft365/graph.rs` — check: `cargo test -p evo-customize microsoft365::graph` fails for the right reason
- [x] T10 [FR-9, FR-12, FR-13, NFR-2, NFR-3] Implement `graph.rs` — `crates/evo-customize/src/microsoft365/graph.rs` — check: T9 passes
- [x] T11 [FR-6 – FR-10] Failing tests for the shell's gate: not connected / sign in again answers; missing permission → Tenant not supported and no request; a read follows its permission; a write asks Allow once / Deny every time, also for a mate whose Sending is "allow"; a mate without Microsoft 365 in Apps gets no tool; a project with `connectedApps: false` gets none; downloads land in the chat's folder; an upload outside `places` is refused — `apps/desktop/src-tauri/src/microsoft365.rs` — check: `bun run test:shell microsoft365` fails for the right reason
- [x] T12 [FR-6 – FR-10] Implement the gate, hand `app:microsoft365` to it from `run_tool`, make `connected_apps::run::places` public — `apps/desktop/src-tauri/src/{microsoft365.rs,agent_tools/mcp.rs,connected_apps/run.rs}` — check: T11 passes
- [x] T13 [P] [FR-5] People and Presence tools with fake-Graph tests — `crates/evo-customize/src/microsoft365/tools/{people,presence}.rs` — check: `cargo test -p evo-customize microsoft365::tools::people`, `…::presence`
- [x] T14 [P] [FR-5] Teams chats and channels tools, send and post with the card naming the chat or channel and the exact text — `crates/evo-customize/src/microsoft365/tools/teams.rs` — check: `cargo test -p evo-customize microsoft365::tools::teams`
- [x] T15 [P] [FR-5] Meetings and transcripts — `crates/evo-customize/src/microsoft365/tools/meetings.rs` — check: `cargo test -p evo-customize microsoft365::tools::meetings`
- [x] T16 [P] [FR-5, FR-9] OneDrive, SharePoint and Excel tools — `crates/evo-customize/src/microsoft365/tools/{files,excel}.rs` — check: `cargo test -p evo-customize microsoft365::tools::files`, `…::excel`
- [x] T17 [P] [FR-5] Outlook Mail and Calendar tools — `crates/evo-customize/src/microsoft365/tools/{mail,calendar}.rs` — check: `cargo test -p evo-customize microsoft365::tools::mail`, `…::calendar`
- [x] T18 [P] [FR-5] To Do, Planner and OneNote tools — `crates/evo-customize/src/microsoft365/tools/{todo,planner,onenote}.rs` — check: `cargo test -p evo-customize microsoft365::tools::todo`, `…::planner`, `…::onenote`

### Phase 4 — Browse, the page, Customize and mates

Done when: in the app, the Microsoft 365 card shows first with Evo
Official, its page shows the account and the apps' states, Customize lists
it with write tools on Ask only, and a mate can be given it.

- [x] T19 [FR-1] Failing test then the built-in card first in `merge`, with `builtin`, `keywords`, `logoSlug`, with or without a Composio key — `connected_apps/catalog.rs` — check: `bun run test:shell microsoft365_card_comes_first`
- [x] T20 [P] [FR-1, FR-4, FR-10, FR-11, FR-13] `Toolkit` fields and `m365Api`; `EvoOfficialBadge`; the Microsoft 365 page (account, apps with states and missing permissions, Reconnect, Disconnect, Sign in again, errors with Details) — `apps/desktop/src/lib/connected-apps.ts`, `features/connected-apps/microsoft365-parts.tsx` — check: `bun run typecheck`, manual
- [x] T21 [P] [FR-1] Browse: search by `keywords`, logo by `logoSlug`, the card opens its page — `features/connected-apps/apps-parts.tsx` — check: manual ("outlook" finds the card)
- [x] T22 [P] [FR-7, FR-8] Customize → Connectors lists Microsoft 365 under Apps; write tools offer Ask and Block only — `features/customize/connectors-section.tsx` — check: manual
- [x] T23 [P] [FR-8] Mate Apps lists Microsoft 365 when connected (`microsoft365`) — `features/connected-apps/mate-apps.tsx` — check: manual
- [x] T24 [FR-1, FR-4] UI map — `apps/desktop/README.md` — check: review

### Phase 5 — On the real tenant

Done when: every verification row below is `passed`.

- [x] T25 [FR-2, FR-3, FR-4, NFR-4, SC-1] Sign in on the FPT tenant on the office network: the localhost return is accepted, the apps' states match the token — manual
- [x] T26 [FR-5 – FR-9, FR-12, NFR-6, SC-2, SC-3] In one chat: read a Teams chat, a SharePoint file and an Outlook mail; send one Teams message to Notes to self with approval, then a second (asked again); time a read page — manual
- [x] T27 [FR-6, SC-4] Call a tool of an app the tenant did not grant (for example `send_mail`): Tenant not supported, no consent page — manual
- [ ] T28 [NFR-1, NFR-2] After T25 – T27: no token in logs, `evo.db`, `mcp.json`, transcripts; network capture shows only Microsoft hosts — manual
- [ ] T29 Status `Implemented` when every row passes and the plan's as-built notes match the code — `spec.md`, `plan.md`, `docs/features/README.md` — check: review

Phase 4 as built is generic (plan 5, 2026-11-30): T20's `m365Api` and page
are `builtinApi` and `BuiltinHeader` in `builtin-parts.tsx`, T7's commands
are `builtin_*` in `src-tauri/src/builtins.rs`.

### Phase 6 — Allow for sending tools (2026-12-01)

Done when: every connector tool offers Allow / Ask / Block, Set all reaches every tool, and a write tool on Allow runs without a card in the person's chats while mates still ask.

- [x] T30 [FR-7] Failing tests, then: `AppServer.ask_by_default` (Allow accepted and kept), the person's built-in write calls follow their permission with Always allow, connected apps' `decide` lets a Harness chat's sending tool follow its permission; Customize shows all three options and Set all sets every tool — `crates/evo-mcp/src/pool.rs`, `apps/desktop/src-tauri/src/{builtins.rs,agent_tools/mcp.rs,connected_apps/{run.rs,mod.rs,providers.rs}}`, `apps/desktop/src/{lib/mcp.ts,features/customize/connectors-section.tsx}` — check: `cargo test -p evo-mcp ask_by_default`; `bun run test:shell`; `bun run typecheck`

## 2. Verification

| Requirement | Test or check | Result |
| --- | --- | --- |
| FR-1 | `microsoft365_card_comes_first`; manual: "outlook" finds the card, marked Evo Official, without a Composio key | passed (2026-11-30): `microsoft365_card_comes_first`; the live test copy's Browse shows the card first, Evo Official, "Connected directly" |
| FR-2 | `cargo test -p evo-customize microsoft365::auth`; T25 | passed (2026-11-30): auth tests; live sign-in on the FPT tenant with the `http://localhost` return |
| FR-3 | `microsoft365::auth` (only basic scopes asked); T25 (no second consent page) | passed (2026-11-30): auth tests; live: no consent page, 51 permissions read from the token |
| FR-4 | `apps_follow_the_granted_permissions`; manual page check | passed (2026-11-30): live page: account, 8 of 13 apps allowed, Read only and Tenant not supported with the permission named |
| FR-5 | `the_tool_table_is_complete`; `microsoft365::tools::*`; T26 | passed (2026-11-30): 56 tools against the fake Graph; live: Teams chats, OneDrive search and download, mail list, a Teams send |
| FR-6 | `apps_follow_the_granted_permissions`; `microsoft365::run`; T27 | passed (2026-11-30): live `list_events` and `send_mail` answer Tenant not supported, no request |
| FR-7 | `ask_by_default_tools_ask_until_allowed`; `builtin_write_follows_permission_for_the_person`; `microsoft365::run` (mates still ask); T26, T30 | passed (2026-12-01): `ask_by_default_tools_ask_until_allowed`, `builtin_write_follows_permission_for_the_person`, connected apps `a_send_tool_asks_under_ask_every_time` (Harness chat on Allow runs); `bun run test:shell` 904 passed; `bun run typecheck`. Not seen in the running app yet. Before: passed (2026-11-30) with `ask_always_tools_never_allow` (no Allow) |
| FR-8 | `local_app_server`; `microsoft365::run` (mate Apps, project switch); manual Customize and mate Apps | passed (2026-11-30) by tests (`local_app_server`, built-in mate and project checks); a mate's Apps not checked by hand |
| FR-9 | `microsoft365::run` (downloads in the chat's folder, uploads from places); `microsoft365::tools::files` | passed (2026-11-30): live download landed in the chat's folder; upload places by test |
| FR-10 | `disconnect_forgets_the_sign_in` | passed (2026-11-30): `disconnect_forgets_the_sign_in` |
| FR-11 | `a_refused_renewal_asks_to_sign_in_again`; `microsoft365::auth` (one renewal) | passed (2026-11-30): `a_refused_renewal_asks_to_sign_in_again`, `two_callers_renew_once` |
| FR-12 | `microsoft365::graph` (paging, `next` host); list tools' tests | passed (2026-11-30): Graph paging tests; live lists paged |
| FR-13 | `microsoft365::graph` (errors, throttling); `microsoft365::auth` (AADSTS) | passed (2026-11-30): Graph and auth error tests; live Tenant not supported wording |
| NFR-1 | `settings_hold_no_token`; T28 | passed (2026-11-30): `settings_hold_no_token`; live scan of the test copy's files, database and logs: no Microsoft token; tokens sealed (5.9 KB vault) |
| NFR-2 | `microsoft365::graph` (`next` host check); T28 network capture | partly (2026-11-30): `page_links_only_from_graph`, upload host test; network capture not run |
| NFR-3 | `microsoft365::graph` (bodies as plain text); review of tool descriptions | passed (2026-11-30): plain-text tests; live messages and mail came back as text |
| NFR-4 | T25 on the office network | passed (2026-11-30): live sign-in and calls on the office network |
| NFR-5 | `the_tool_table_is_complete` (paths only on Graph v1.0, one app per tool) | passed (2026-11-30): `the_tool_table_is_complete`, per-app path tests |
| NFR-6 | T26 timing | passed (2026-11-30), roughly: a live turn of four reads took 21 s including the model; single calls not timed |
