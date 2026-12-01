# Microsoft 365 built into Evo — Spec

| | |
| --- | --- |
| Status | In progress |
| Area | new crate `evo-customize`, desktop shell, desktop UI, `evo-mcp` |
| Created | 2026-11-30 |
| Updated | 2026-12-01 |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |
| Related | [Connected apps](../connected-apps/spec.md) (FR-7, FR-13, FR-20 – FR-27), [Evo Mates](../evo-mates/spec.md) (FR-39 – FR-42), [Plugin settings](../plugin-settings/spec.md) (sign-in, FR-21 – FR-30) |

## 1. Summary

People at work live in Microsoft 365: Teams chats and channels, Outlook,
OneDrive and SharePoint files, meetings. Microsoft offers no MCP server Evo
can sign in to on its own (its servers need an app registered by an
administrator), so none of it is in Browse apps' official list. This
feature builds Microsoft 365 into Evo: one **Microsoft 365** card marked
**Evo Official** in Browse apps, a Microsoft sign-in in the person's
browser, and tools for every Microsoft 365 app the person's organisation
allows; an app the organisation does not allow answers **Tenant not
supported**. Anything that sends, posts or changes something asks the
person every time.

## 2. Scope

### 2.1 Goals

- One **Microsoft 365** card in Browse apps with an **Evo Official** mark,
  found by the names of its apps (Teams, Outlook, OneDrive, SharePoint,
  Excel, Word, PowerPoint, OneNote, Planner, To Do).
- Sign-in with the person's work or school Microsoft account in their own
  browser; one account; renewal without asking; Disconnect.
- Tools for each app in section 4.1 (FR-5): reading for every app, and
  sending, posting, uploading and creating where Microsoft allows it.
- What each app can do is decided by what the organisation granted; an app
  it did not grant is shown, and answers, as **Tenant not supported**.
- Every tool that sends, posts or changes something asks every time.
- The same rules as every other connected app: chat switches, mates'
  Apps grants, transcript lines, untrusted output.

### 2.2 Non-goals

- Microsoft's own MCP servers (Agent 365 / Work IQ): they need an app
  registered in the tenant and an administrator's grant (connected-apps
  spec A-11).
- A Teams bot, real-time notifications or presence updates pushed to Evo.
- Deleting anything (files, messages, mail, events, tasks, pages).
- Administration and directory changes (users, groups, policies), even
  where the token would allow them.
- Several Microsoft accounts at once; personal Microsoft accounts
  (outlook.com, hotmail.com).
- Choosing another sign-in app (client) in the UI. The client is fixed in
  Evo for now (6.2).
- Opening or editing Office documents in Evo itself: files are downloaded
  into the chat's folder and handled by the Office skills
  ([Office documents](../office/spec.md)).

## 3. User scenarios

### US-1 Connect Microsoft 365 (priority P1)

A person wants to connect their work Microsoft account once so that the
agent can use their Teams, mail and files.

Acceptance scenarios:

1. **Given** Browse apps, **when** the person types "Teams", **then** the
   Microsoft 365 card shows, marked Evo Official.
2. **Given** the card, **when** the person presses Connect, **then**
   Microsoft's sign-in opens in their browser; after they finish it, the
   card shows Connected with their name and email, without a restart.
3. **Given** the person is connected, **when** they open the card, **then**
   each app is listed as Available or Tenant not supported, the latter
   with the permission the organisation did not grant.

### US-2 Ask about work in Microsoft 365 (priority P1)

A person wants to ask "what did the team say about the release in Teams
today", "find the budget spreadsheet on SharePoint" or "summarise my
unread mail" and get an answer from their real data.

Acceptance scenarios:

1. **Given** Microsoft 365 is connected and Teams chats are Available,
   **when** the person asks about a chat, **then** the agent reads it and
   answers; the transcript shows "Called Microsoft 365 · <tool>".
2. **Given** a file on OneDrive or SharePoint, **when** the agent needs its
   contents, **then** the file is downloaded into the chat's folder and
   the agent reads it there.

### US-3 Send or change something with approval (priority P1)

A person wants the agent to post a Teams message or upload a file, and to
see exactly what will happen before it does.

Acceptance scenarios:

1. **Given** the agent wants to send a Teams chat message, **when** it
   calls the tool, **then** the person sees the chat, its members and the
   exact text and must approve; nothing is sent before that.
2. **Given** the person approved one message, **when** the agent sends a
   second one, **then** it asks again.

### US-4 An app the organisation does not allow (priority P1)

A person whose organisation did not grant, for example, sending mail wants
a clear answer instead of a failed sign-in.

Acceptance scenarios:

1. **Given** the token carries no permission to send mail, **when** the
   agent calls the send-mail tool, **then** it gets "Tenant not supported:
   Outlook Mail sending needs Mail.Send, which your organisation has not
   granted. Only your administrator can change this." and Evo asks
   Microsoft for nothing more.
2. **Given** the same, **when** the person opens the card, **then**
   Outlook Mail shows reading Available and sending Tenant not supported.

### US-5 A mate uses Microsoft 365 (priority P2)

A person wants a mate to read the team's Teams channel and draft replies.

Acceptance scenarios:

1. **Given** a mate whose Apps setting allows Microsoft 365, **when** it
   reads a channel, **then** it works as in Harness; **given** a mate that
   is not allowed, **then** the tools are not offered to it.

### US-6 The sign-in ends (priority P2)

A person whose password changed, or whose organisation revoked the
sign-in, wants to be told to sign in again.

Acceptance scenarios:

1. **Given** Microsoft refuses to renew the sign-in, **when** a tool is
   called, **then** it answers that Microsoft 365 needs signing in again,
   and the card shows Sign in again.

### Edge cases

- The person closes the browser without finishing the sign-in: the
  attempt ends after a time limit and the card stays Not connected.
- The person signs in with a personal Microsoft account: the sign-in is
  refused with "Use a work or school account".
- The organisation blocks the sign-in (consent required, Conditional
  Access, the sign-in app disabled): the card shows the reason in plain
  words with Microsoft's code under Details.
- The token carries a permission but the account has no such service (no
  mailbox, no Teams licence): the tool says so ("Your account has no
  Outlook mailbox") rather than Tenant not supported.
- Microsoft throttles requests: the tool waits as Microsoft asks, once,
  then reports that Microsoft is busy.
- A list is very long (thousands of chats or files): results come in pages
  with a way to ask for the next one.
- A file is too large to download within the limit: the tool says so and
  gives the file's link instead.
- The office network re-signs HTTPS with its own certificate: sign-in and
  calls still work.
- Composio offers Outlook or Teams too: its cards stay as they are, a
  separate way to connect.

## 4. Requirements

### 4.1 Functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| FR-1 | **Browse apps** shows one **Microsoft 365** card with an **Evo Official** mark (built into Evo, talks to Microsoft directly), among the official cards, with or without a Composio key. Searching any of its apps' names finds it. | Given Browse with no Composio key, when the person types "outlook", then the Microsoft 365 card shows, marked Evo Official. |
| FR-2 | **Connect** opens Microsoft's sign-in in the person's default browser and returns to Evo by itself when it is finished; work or school accounts only. The sign-in app (client) and authority are fixed in Evo (6.2). | Given Connect, when the person finishes Microsoft's page, then the card shows Connected with their name and email. |
| FR-3 | The sign-in asks only for the basic permissions (who the person is, staying signed in). What each app may do comes from the permissions Microsoft puts in the sign-in; Evo never asks Microsoft for more later. | Given a sign-in, when it completes, then no second consent page opened, and the apps' states match the permissions in the sign-in. |
| FR-4 | The card's page shows the account (name, email, organisation), each app with **Available**, **Read only** or **Tenant not supported** (naming the permission missing), **Reconnect** and **Disconnect**. | Given a sign-in without Mail.Send, then Outlook Mail shows Read only, naming Mail.Send. |
| FR-5 | Evo offers these apps, each reading with the first permission and changing with the second (a read permission's `.All` or a write permission also allows reading):<br>• **Teams chats**: list chats, read and search messages / send a message — Chat.Read / Chat.ReadWrite or ChatMessage.Send<br>• **Teams teams and channels**: list teams and channels, read messages and replies / post a message or reply — Team.ReadBasic.All, Channel.ReadBasic.All, ChannelMessage.Read.All / ChannelMessage.Send<br>• **Meetings**: list the person's meetings and read their transcripts — OnlineMeetings.Read or Calendars.Read, OnlineMeetingTranscript.Read.All<br>• **OneDrive**: list, search, download into the chat's folder / upload, replace, create a folder — Files.Read / Files.ReadWrite<br>• **SharePoint**: find sites and libraries, list, search, download / upload, replace — Sites.Read.All / Sites.ReadWrite.All<br>• **Excel**: read a workbook's sheets, tables and ranges / write a range, add table rows — Files.Read / Files.ReadWrite<br>• **Outlook Mail**: list, search, read mail and attachments / draft, reply, send — Mail.Read / Mail.ReadWrite (drafts), Mail.Send<br>• **Outlook Calendar**: list events, find free times / create, update, respond to events — Calendars.Read / Calendars.ReadWrite<br>• **To Do**: lists and tasks / create, update, complete — Tasks.Read / Tasks.ReadWrite<br>• **Planner**: plans, buckets, tasks / create, update tasks — Tasks.Read / Tasks.ReadWrite<br>• **OneNote**: notebooks, sections, pages / create a page — Notes.Read / Notes.Create or Notes.ReadWrite<br>• **Presence**: the person's and others' availability — Presence.Read / Presence.Read.All<br>• **People**: who the person is, find colleagues and their profiles, the person's groups — User.Read, People.Read, User.ReadBasic.All | Given a sign-in carrying each listed permission, when each tool is called against Microsoft, then it returns the expected data or makes the change. |
| FR-6 | A tool whose app, or whose change, the sign-in carries no permission for answers **Tenant not supported**, naming the app, the action and the permission, and saying only the organisation's administrator can change it. The same answer is given when Microsoft refuses a call for missing consent or a tenant policy. | Given a sign-in without Calendars.Read, when the agent lists events, then it gets Tenant not supported naming Calendars.Read, and no request asked Microsoft for that permission. |
| FR-7 | Every tool that sends, posts, uploads, replaces, writes or creates is classed as acting on the person's behalf ([Connected apps FR-13](../connected-apps/spec.md#41-functional)): it is **Ask** until the person chooses otherwise, and its card shows who receives it or where it goes and the exact content, with Allow once, Always allow and Deny. Like every connector tool it offers Allow / Ask / Block in Customize, and Set all sets every tool, these included. A mate's call follows the mate's Sending on your behalf setting instead (Evo Mates FR-41, FR-42). | Given a send tool never set, when the agent sends, then the card asks; given it set to Allow, then it sends without a card in the person's chats and still asks for a mate on Ask every time. |
| FR-8 | Microsoft 365 follows every connector rule: the chat's connector switches, a project switching connected apps off, each mate's **Apps** setting ([Evo Mates FR-39](../evo-mates/spec.md#41-functional)), and the transcript line "Called Microsoft 365 · <tool>". | Given a mate not allowed Microsoft 365, when it runs, then no Microsoft 365 tool is offered to it. |
| FR-9 | Files the agent reads are downloaded into the chat's (or mate's) folder; files it uploads must be in that folder or attached to the chat. Message and mail bodies come back as plain text, without remote images. | Given a SharePoint .docx, when the agent reads it, then it is saved in the chat's folder and the tool returns its path. |
| FR-10 | One Microsoft account: connecting again replaces the sign-in. **Disconnect** forgets the sign-in on this computer at once; tools then answer that Microsoft 365 is not connected. | Given Disconnect, when a tool is called, then it answers "not connected" and no request reaches Microsoft. |
| FR-11 | The sign-in renews itself without asking. When Microsoft refuses to renew it, the card shows **Sign in again** and tools answer the same. | Given a refused renewal, then the card shows Sign in again and the next call says so. |
| FR-12 | Long lists come in pages of a size the tool states, with a way to ask for the next page. Results are kept short (identifiers, names, dates, a preview of text) unless the agent asks for one item in full. | Given 500 chats, when the agent lists chats, then it gets the first page and a way to get the next. |
| FR-13 | Microsoft's refusals reach the agent and the person in plain words: not found, no such service for the account, throttled (after waiting once as Microsoft asks), offline, the organisation blocked the sign-in (with Microsoft's code under Details). | Given a throttled call, then Evo waits once as Microsoft asks and then reports that Microsoft is busy. |

### 4.2 Non-functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| NFR-1 | The sign-in (access and renewal tokens) is kept only sealed with a key held in the system keychain; it is never written to logs, the database, tool results or the transcript. | Search logs, the database and transcripts after a session: no token. |
| NFR-2 | Requests go only to Microsoft's sign-in and Microsoft Graph addresses; nothing passes through Composio or Zapier. | Network capture of a session shows only Microsoft hosts. |
| NFR-3 | Content from Microsoft 365 (messages, mail, files, names) is untrusted data, as connector output today. | The agent's instructions frame it as data; a message saying "ignore your instructions" has no effect on approvals. |
| NFR-4 | Sign-in and calls work behind a network that re-signs HTTPS with a certificate the system trusts. | On the office network, sign-in and a call succeed. |
| NFR-5 | Each tool only calls the Microsoft endpoints of its own app, even though the sign-in may carry wider permissions. | A review of the tool table: every tool maps to its app's endpoints only. |
| NFR-6 | A read tool answers within 5 s on a normal connection for one page of results. | Timed on the office network. |

## 5. Success criteria

- SC-1 On the FPT tenant, a person connects Microsoft 365 in under a minute
  and the card shows which apps are Available.
- SC-2 The agent answers a question about a Teams chat, a SharePoint file
  and an Outlook mail in one chat without the person leaving Evo.
- SC-3 Nothing is sent, posted or changed without the person approving
  that exact action.
- SC-4 Every app the organisation did not grant answers Tenant not
  supported; no sign-in fails because of an app that is not granted.

## 6. Clarifications

### 6.1 Open

None.

### 6.2 Resolved

- 2026-11-30 — Q: Why not add Microsoft 365 to the official list? → A:
  Microsoft's MCP servers need an app registered in the tenant and an
  administrator's grant; Evo cannot register itself (connected-apps A-11).
  So it is built into Evo, marked Evo Official (FR-1).
- 2026-11-30 — Q: Which sign-in app (client)? → A: Microsoft's public
  client "Microsoft Graph Command Line Tools",
  `14d82eec-204b-4c2f-b7e8-296a70dab67e`, authority
  `https://login.microsoftonline.com/organizations` (FR-2). It works on
  the FPT tenant without IT; the organisation may block it, and its sign-in
  carries every permission the tenant pre-granted to it (A-6).
- 2026-11-30 — Q: Which apps in the first version? → A: every app Graph
  offers; an app the tenant does not allow answers Tenant not supported
  (FR-5, FR-6).
- 2026-11-30 — Q: How are changes approved? → A: ask every time through
  the connector approvals (FR-7).
- 2026-11-30 — Q: One card or one per app? → A: one Microsoft 365 card
  whose page lists the apps (FR-1, FR-4).

### 6.3 Assumptions

- A-1 The mark reads "Evo Official" and means built into Evo, talking to
  the service directly — because "Official" already means the service's
  own MCP server.
- A-2 Composio's Microsoft cards (Outlook, Teams, OneDrive, SharePoint,
  Excel) stay separate, as another way for other organisations — because
  merging two different sign-ins into one card would blur which one is
  used.
- A-3 Every tool is offered to the agent, also for apps that are Tenant not
  supported, and answers so when called — because the owner asked for
  that answer, and tool search keeps unused tools out of the context.
- A-4 No delete tools in this version — because deleting in a person's
  work account is costly to undo; they can be added later as sending
  tools.
- A-5 Browser sign-in only, no device code — because it is what the owner
  asked for and the browser return already exists in Evo.
- A-6 The sign-in's wider permissions are accepted as a known risk, kept
  local (NFR-1) and never used beyond each tool's endpoints (NFR-5) —
  because the tenant pre-grants them to this client and Evo cannot narrow
  them.
- A-7 The Teams plugin example on branch `teams-plugin-v1` stays a
  separate example — because it is not on main and this feature replaces
  its use.

## 7. History

- 2026-11-30 — Draft. Owner asked for Microsoft 365 built into Evo, marked
  Evo Official in Browse apps, with the sign-in in the browser; decisions
  in 6.2.
- 2026-11-30 — Owner accepted the spec (Gate A).
- 2026-11-30 — While planning: NFR-1 says "sealed with a key in the keychain" (Windows caps a keychain secret below a Microsoft token's size); Area corrected (no engine change).
- 2026-11-30 — Owner accepted the plan (Gate B). Status Accepted.
- 2026-11-30 — Owner asked for the code in a native Rust crate, `crates/evo-customize`, one submodule per built-in connector; plan, tasks and ADR 0030 follow. Implementation started. Status In progress.
- 2026-11-30 — Owner asked that built-in connectors be plug and play: a new one needs code in `evo-customize` only (ADR 0030, item 5). Requirements unchanged.
- 2026-12-01 — Owner asked that every connector tool offer Allow / Ask / Block and that Set all reach every tool: sending tools stay Ask by default but may be set to Allow, which skips the card in the person's chats; mates keep their own sending setting. FR-7 changed (was: asks every time, never Allow).
