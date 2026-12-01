# Evo Mates: AI teammates in a second app on the same core — Spec

| | |
| --- | --- |
| Status | In progress |
| Area | desktop shell, desktop UI, engine, protocol, `evo-store`, packaging |
| Created | 2026-11-25 |
| Updated | 2026-12-01 |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |
| UX | [ux.md](ux.md): layout, messages, states, interactions, avatars |
| Behaviour | [behaviour.md](behaviour.md): connections, plugins, skills, direct conversations, channels, team files |
| Related | [ADR 0028](../../architecture/decisions/0028-two-front-ends-in-one-app-process.md), [Shell-hosted engines](../shell-hosted-engines/spec.md), [Nested sessions: roles, limits and mail](../session-roles-and-mail/spec.md), [Session mesh protocol](../session-mesh-protocol/spec.md), [Memory topics and chat recall](../memory-topics-and-chat-recall/spec.md), [Memory and the Scheduler](../memory-and-scheduler/spec.md), [Approval modes](../approval-modes/spec.md), [Workspace rail and "Needs you"](../workspace-rail/spec.md), [Quick entry](../quick-entry/spec.md), [Usage and cost](../usage-and-cost/spec.md), [Customize](../customize-skills-plugins-connectors/spec.md) |

## 1. Summary

Evo Harness is built for one person working with agents on a project: chats,
files, terminals, source control. Many people want something different from
agents: a small team of named helpers they talk to like colleagues, each with
its own role, personality and memory, who stay around for weeks instead of
one chat. AI-teammate products now on the market show this as a chat app
with a roster of bots, direct messages and group channels.

**Evo Mates** is that second app. It is installed together with Evo Harness
and runs on the same Evo: the same engine, providers, models, connectors,
skills, approvals and memory. Each **mate** has a profile (name, avatar,
role, instructions, model, tools) and one long-lived conversation. Mates
can be put together in **channels**, where Evo decides which mate answers
and mates can ask each other for help in front of the person. Teams can be
started from role templates and moved between machines as one file. A
person switches between Evo Harness and Evo Mates with one click. Evo
Mates looks and behaves like the AI-teammate apps people know: a messaging
app with a roster of faces, bubbles, status words, mates that set
themselves up in chat, and inline cards to approve and answer
([ux.md](ux.md)).

## 2. Scope

### 2.1 Goals

- One installation gives two apps, **Evo Harness** and **Evo Mates**, each
  with its own launcher entry, name and icon, running on one Evo.
- One click switches from either app to the other; both can be open at once.
- Mates as lasting identities: a profile, one conversation that never needs
  restarting, their own memory, their own default tools and approval mode.
- Direct conversations with a mate, and channels with several mates, a lead
  and a rule for who answers.
- Mates that ask other mates for help, visibly, with guards against loops.
- Role templates to start from, and a team file to export and import mates
  and channels.
- Mates keep working while their window is closed, as long as Evo runs.
- The look and feel of a messaging app with AI teammates: faces with moods,
  bubbles, plain status words, setup in chat, mentions, visible hand-offs
  ([ux.md](ux.md)).

### 2.2 Non-goals

- Mates shared by a team of people, or mates that live on a server. Mates
  belong to one person on one device. Team sharing is a later feature, for
  example through chat apps or the Evo Workspace server.
- Running with Evo quit, as a system service, or on a cloud machine. Mates
  work while Evo runs (window, hidden or tray), as
  [shell-hosted engines](../shell-hosted-engines/spec.md) define.
- Triggers from webhooks, files or connected apps' events (new mail, a
  calendar event soon, a mention elsewhere), morning digests and mates
  working a channel's goal among themselves. A later feature. Mates do
  speak first on their own follow-ups and on check-ins the person
  schedules (US-10, FR-63 – FR-71); other scheduled prompts stay with the
  existing Scheduler.
- A mate's own computer: a virtual machine or a desktop of its own, and
  teaching a mate by recording a demonstration. A later feature (phase 3).
  Mates use the browser, app control and Webbridge tools the person allows,
  as chats do today.
- Mates in outside chat apps (Slack, Teams, Telegram), a phone app, voice
  calls and spoken replies. A later feature (phase 4).
- Handing a chat from Evo Harness to a mate, or mentioning a mate in a
  Harness chat.
- Running other vendors' command-line agents as mates. Every mate runs on
  Evo's own engine.

## 3. User scenarios

### US-1 Install once, get both apps (priority P1)

A person installing Evo wants both apps from one installer, so that they
never set up providers, keys or connectors twice.

Acceptance scenarios:

1. **Given** a fresh install, **then** the system's app list (Start menu,
   Applications folder, desktop entries) shows **Evo Harness** and
   **Evo Mates**, each with its own icon.
2. **Given** Evo Harness is running, **when** the person opens Evo Mates
   from the app list, **then** the Mates window opens in the running Evo,
   with the providers, models and connectors already set up there; no second
   copy of Evo starts.
3. **Given** neither app runs, **when** the person opens Evo Mates, **then**
   Evo starts and shows only the Mates window.

### US-2 Switch between the apps (priority P1)

A person working in one app wants to reach the other at once, so that the
two feel like one product.

Acceptance scenarios:

1. **Given** Evo Harness is in front, **when** the person clicks
   **Switch to Evo Mates**, **then** the Mates window comes forward (opening
   if it was closed) and the Harness window stays as it was.
2. **Given** Evo Mates is in front, **when** the person clicks
   **Switch to Evo Harness**, **then** the Harness window comes forward.
3. **Given** both windows are open, **then** each shows as its own app in
   the taskbar where the platform allows it (NFR-4).

### US-3 Meet the first mate (priority P1)

A person opening Evo Mates for the first time wants a useful mate in a
minute, so that they see what mates are for before configuring anything.

Acceptance scenarios:

1. **Given** no mate exists, **when** Evo Mates opens, **then** it shows a
   gallery of role templates with a one-line description each, and
   **Start from scratch**.
2. **Given** the gallery, **when** the person picks a role, **then** a mate
   is created with that role's name, avatar, instructions and suggested
   tools, opened on its conversation with a greeting that says what it can
   do and asks its setup questions; the answers go into its profile.
3. **Given** no provider is connected, **when** the person picks a role,
   **then** Evo asks them to connect one first and returns to the mate
   afterwards.

### US-4 Talk to a mate over weeks (priority P1)

A person wants one place to talk to each mate, which remembers what was
said, so that they never re-explain and never manage "new chats".

Acceptance scenarios:

1. **Given** a mate, **when** the person opens it, **then** they see one
   conversation with all earlier messages, newest at the bottom.
2. **Given** a long conversation, **when** it grows past the model's
   context, **then** the mate keeps answering, older parts are summarised
   for the model, and the person can still scroll and search every message.
3. **Given** the person told the mate a fact last week, **when** they ask
   about it after Evo restarted, **then** the mate answers from memory.
4. **Given** a mate is working, **when** the person closes the Mates window,
   **then** the work goes on, and its reply is there when they come back.

### US-5 Shape a mate (priority P1)

A person wants to decide who a mate is and what it may do, so that each mate
fits one job.

Acceptance scenarios:

1. **Given** a mate's profile, **when** the person changes its name, avatar,
   role, instructions, model, thinking level, tools, connectors, skills or
   approval mode, **then** the change applies from the mate's next turn.
2. **Given** the roster, **when** the person right-clicks a mate, **then**
   they can pin, mark unread, edit the profile, duplicate, hide or delete
   it.
3. **Given** the person deletes a mate, **then** Evo asks first, says its
   conversation and memory go too, and removes it from every channel.

### US-6 A channel of mates (priority P1)

A person with a job that needs several roles wants them in one room, so that
they hand over work to each other without the person copying text.

Acceptance scenarios:

1. **Given** two or more mates, **when** the person creates a channel,
   **then** they name it, pick its members and lead, write shared
   instructions, choose a reply rule and, if they want, a project folder.
2. **Given** a channel with the reply rule **Mentioned only**, **when** the
   person writes `@Writer draft the intro`, **then** only the Writer
   answers.
3. **Given** the rule **Auto**, **when** the person writes without a
   mention, **then** Evo picks the mate whose role fits the message best,
   shows who was picked, and falls back to the lead when unsure.
4. **Given** the rule **Lead answers**, **when** the person writes without a
   mention, **then** the lead answers and may bring in other members.

### US-7 Mates helping each other (priority P2)

A person wants a mate that needs another role to ask that mate itself,
where they can see it, so that work moves on without them but never in
secret.

Acceptance scenarios:

1. **Given** a channel, **when** a mate needs another member's help,
   **then** it writes to that member in the channel; the person sees the
   request, the answer and who is working.
2. **Given** mates keep handing a message back and forth, **when** the
   hand-off limit for one message of the person is reached, **then** Evo
   stops the chain and tells the person.
3. **Given** mates are working in a channel, **when** the person presses
   **Stop**, **then** every mate's work for that channel stops.

### US-8 Answer a mate that needs you (priority P1)

A person wants to know when a mate is waiting for an approval or an answer,
in whichever app they are in, so that no mate sits blocked unseen.

Acceptance scenarios:

1. **Given** a mate asks to approve an action or asks a question, **then**
   it shows as a card in its conversation or channel, the mate's roster row
   shows it needs the person, and a notification is sent when the Mates
   window is not in front.
2. **Given** the person is in Evo Harness, **then** the waiting mate is
   listed in **Needs you**; **when** they click it, **then** Evo Mates opens
   on that card.

### US-9 Share a team (priority P2)

A person who built a useful team wants to move it to another machine or give
it to a colleague, so that they do not rebuild it by hand.

Acceptance scenarios:

1. **Given** a channel with its mates, **when** the person exports it,
   **then** one file holds the mates' profiles and the channel's settings,
   and never secrets, credentials, memories or conversations.
2. **Given** a team file, **when** the person imports it, **then** Evo shows
   what it adds (mates, channels, instructions, tools and connectors asked
   for) before anything is created.
3. **Given** an imported team asks for a connector that is not set up,
   **then** the mates are created with that connector off and say so.

### US-10 A mate that speaks first (priority P2)

A person wants a mate to act like a colleague who remembers: to come back
on what they talked about (an interview tomorrow, a draft it promised, a
question left open) and to check in when asked to, without being nagged.

Acceptance scenarios:

1. **Given** the person told a mate "I have an interview tomorrow at 10",
   **when** the next day after 10 comes and the person has not mentioned
   it, **then** the mate writes first in its conversation to ask how it
   went, once.
2. **Given** a mate with nothing open, **then** it never writes first; a
   mate whose first message got no answer does not write again until the
   person does.
3. **Given** the person schedules "every weekday at 9:00, tell me what is
   left on the launch" for a mate, **then** at each time the mate writes
   that, in its conversation.
4. **Given** Do not disturb is on, **then** no mate writes first until it
   is off; what is still worth saying goes out then.
5. **Given** a mate's **Following up** list in its panel, **when** the
   person removes an item or marks it "never", **then** the mate does not
   come back on it.

### Edge cases

- A mate's provider is disconnected or its model is gone from models.dev:
  the mate says so in its conversation and offers to pick another model; it
  is never switched silently.
- Evo quits while a mate works: on the next start the turn shows as
  interrupted, with **Retry**.
- A mate is deleted while it works in a channel: its work stops first.
- A channel loses its lead: Evo asks the person to pick a new one; until
  then the rule acts as **Mentioned only**.
- More mates are asked to work than may run at once (NFR-6): the rest wait,
  shown as **Queued**.
- The same approval shows in Evo Mates and in Evo Harness's Needs you:
  answering it in one removes it from both.
- A team file is damaged, from a newer Evo, or asks for an unknown tool:
  the import says what it cannot read and creates nothing until the person
  agrees to import the rest.
- Text from another mate, a web page, a connector or a team file asks a
  mate to act: it is data, never the person's instruction (NFR-5).
- The person opens the Mates launcher while only the Harness window is
  hidden in the tray: the Mates window opens; the Harness window stays
  hidden.

## 4. Requirements

### 4.1 Functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| FR-1 | One installer must install both apps, each with its own entry, name and icon in the system's app list, on Windows, macOS and Linux. | Given a fresh install on each platform, then both entries exist and each opens its own app. |
| FR-2 | Opening either app while Evo runs must use the running Evo: one app process, one tray icon, shared settings, providers, credentials, connectors, skills and usage. | Given Harness running, when Mates is opened, then no second Evo process starts and a provider added in Harness is usable by a mate without restart. |
| FR-3 | Each app must have a visible switch to the other that opens or brings forward the other app's window, and both windows may be open at once. | Given each app, when the switch is clicked, then the other window is in front and the first is unchanged. |
| FR-4 | Closing a window must not stop work: closing Mates leaves mates working, closing Harness leaves its chats working, as long as Evo runs in the tray or another window is open. | Given a mate working, when the Mates window closes, then the turn completes and its reply is in the conversation on reopening. |
| FR-5 | The tray menu must open either app. | Given the tray menu, then it has **Open Evo Harness** and **Open Evo Mates**, and each brings its window forward. |
| FR-6 | Evo Mates must show a roster of mates and channels with avatar, name, role, last message and state: idle, working, queued, needs you or unread. | Given mates in each state, then each row shows the right state and updates without reopening. |
| FR-7 | The person must be able to create a mate from a role template or from scratch. A new mate starts with the app's approval mode, or with the mode its role card suggests when the person picks that role; every field (name, avatar, role, instructions, model, thinking level, Apps, skills, approval mode, sending setting) can be changed later in the mate panel. | Given the gallery, when a role is picked, then a mate exists with that role's settings and opens on its conversation; given **Start from scratch**, then the conversation opens with no form first. |
| FR-8 | Evo must ship a gallery of role templates, each with face, name, one-line description, instructions, suggested apps and, where the role needs it, a suggested approval mode shown on its card. | Given a fresh install, then the gallery lists at least 16 roles in at least 6 categories, each creates a working mate, and a role suggesting a looser mode shows it on the card. |
| FR-9 | Each mate must have one conversation that lasts across restarts, is never split into separate chats, is summarised for the model when it grows too long, and stays fully scrollable and searchable for the person. | Given a conversation past the model's context window, then the mate still answers and a search finds the first message. |
| FR-10 | A mate must answer as itself: its name and avatar on its messages, its instructions and model on every turn; a profile change applies from the next turn. | Given a changed model, when the person writes, then the next reply uses the new model, shown in its details. |
| FR-11 | Each mate must keep its own private memory across its conversation and channels, and also read the person's general memories, never Evo Harness's project memories. | Given a fact told to mate A in a direct message, when asked in a channel A is in, then A answers from memory and mate B does not know it; given a Harness project memory, then no mate can read it. |
| FR-12 | A mate's approvals must show where it works as a message from the mate at the end of its thread (its 1:1 conversation or the channel), in the mate's words for the person but with the exact action from Evo, not from the mate ("I need to run a command: `…`"), with quick-reply buttons for the choices Evo offers (Allow, Allow for this chat, Deny); they must also mark its roster row, send a notification when the Mates window is not in front, and appear in Harness's **Needs you**, which opens them in Evo Mates. A typed message never answers an approval; it reaches the mate as usual. A secret is asked for in the same place with its own secure field. No other window opens. | Given a mate waiting with the Mates window closed, then a notification arrives and Harness's Needs you lists it; answering in one place clears both. Given a mate asking to run a command, in its conversation or in a channel, then a message from it shows the command with Allow, Allow for this chat and Deny under it; Allow lets it go on; typing "ok" does not. |
| FR-13 | The person must be able to pin, mark unread, edit, duplicate, hide and delete a mate; delete asks first and removes the mate from every channel. | Given each action from the row's menu, then the roster and channels reflect it. |
| FR-14 | The person must be able to create a channel with a name, members, a lead, shared instructions, a reply rule and an optional project folder, and change them later. | Given a new channel, then its settings are kept and apply to the next message. |
| FR-15 | A channel must support four reply rules: **Auto** (default), **Lead answers**, **Everyone answers** and **Mentioned only**. Auto works as FR-53; with **Mentioned only** and no mention, nobody answers and the channel suggests a mention. | Given each rule and an unmentioned message, then the mates the rule names answer; with Mentioned only, none answers and the hint shows. |
| FR-16 | Mentioning one or more members, or `@everyone`, must make each of them answer, whatever the reply rule. | Given `@A @B`, then A and B both answer; given `@everyone`, then every member answers. |
| FR-17 | A mate must be able to ask another member of the same channel for help; the request and its answer must be shown in the channel. | Given a mate that needs another role, then the hand-off and the answer appear in the channel with both names. |
| FR-18 | A chain of hand-offs must stop, with a notice, at the per-message limit the person can set (default 12) and at 10 hand-offs between the same two mates in one hour. A report back to the member that asked or assigned the work counts toward the pair's hour only, not the message's limit. | Given two mates set to hand back and forth, then the chain stops at the limit with a notice; an eleventh hand-off between them within the hour is refused. A lead that assigns three mates and gets three reports stays under the default limit. |
| FR-19 | **Stop** must stop one mate's work, or every mate's work in a channel. | Given three mates working in a channel, when Stop is pressed, then all three stop within 2 s. |
| FR-20 | The person must be able to export a mate or a channel with its mates to one file, never containing secrets, credentials, memories or conversations. | Given an export, then the file has profiles and channel settings, and a search of it finds no key, token or message text. |
| FR-21 | Importing a team file must preview what it adds and create nothing until the person confirms. Imported mates start with the app's approval mode (never looser, whatever the file asks), Apps off, skills off and Sending on your behalf = Ask every time. | Given a team file asking for the loosest mode, then the preview shows the app's mode; Cancel creates nothing; after import every app and skill is off. |
| FR-22 | The Usage page must show tokens and cost per mate. | Given a mate's replies, then Usage lists the mate with its cost. |
| FR-23 | A project folder given to a mate or channel must go through the same project trust check as in Evo Harness. | Given an untrusted folder, then its project hooks and servers ask before they run, as in Harness. |
| FR-24 | Mates' conversations and channels must not appear in Evo Harness's sidebar or chat search; Harness shows mates only in **Needs you** and Usage. | Given mates with conversations, then Harness's sidebar and search list none of them; a waiting mate is listed in Needs you. |
| FR-25 | Each mate must have its own working folder that Evo creates and the person can open from the profile; a mate or a channel may be given a project folder instead, and a channel's folder is used by its members while they work in that channel. | Given a new mate, then its folder exists and opens from the profile; given a channel with a project folder, then a member's file tools work in that folder in the channel and in its own folder in its direct conversation. |
| FR-26 | A mate's profile must show its memories, and let the person edit, forget one, or clear all of them. | Given a mate with memories, when the person forgets one, then the mate no longer recalls it in its next turn. |
| FR-27 | The team file must be one versioned Markdown file: front matter listing the channel and its mates (name, role, avatar, model need such as "fast" or "capable" instead of a model ID, tools, connectors, skills, approval mode) and a body with each mate's instructions under its own heading. A file from a newer format version is refused with a message. | Given an exported file, then it parses against the format and holds no model ID; given a file with a higher version, then import says it needs a newer Evo and creates nothing. |
| FR-28 | The model that picks a mate under **Auto** must be one the person chooses in settings, by default the cheapest connected model that models.dev marks as fit for tool use; its cost must show in Usage under Evo Mates. When the provider refuses that model (the account cannot use it), the next one routes: the choice, then by price. A seat never runs on the channel's routing model; it runs on its mate's model, else the saved default. | Given no choice made, then the default is used and its picks show as Evo Mates in Usage; given no connected fit model, then Auto acts as Lead answers. Given a cheapest model the account cannot use, then the next model routes; a new seat runs on the default model. |
| FR-29 | Evo Mates must use the messaging layout of [ux.md](ux.md) section 2: a sidebar with search, **New**, pinned mate tiles, **Mates** and **Channels** lists and a footer with Settings and the switch; a conversation with a floating header pill and composer; a mate panel with **About**, **Tools & apps**, **Memory** and **Files**; folding rules for narrow windows. | Design review against ux.md 2 at 1440×900 and 900×700, light and dark. |
| FR-30 | Messages must show as bubbles: the person's on the right, a mate's on the left tinted with the mate's colour, runs joined with the avatar once at the run's end and a sender line (name, role, time) at its start. | Given a run of three mate messages, then one avatar and one sender line show, and corners join. |
| FR-31 | A mate's tool steps must show as activity chips in plain words ("Reading 3 files"), one per step group, opening their details in place; raw tool names never show in Evo Mates. | Given a turn that reads files and searches the web, then two chips in plain words show and each opens its details. |
| FR-32 | A mate's state must show the same everywhere (roster row, header pill, avatar) with the words of ux.md section 4: Thinking, Working, Queued, Needs you, Couldn't reply, and unread. | Given a mate in each state, then row, header and avatar agree. |
| FR-33 | Every mate must have a face drawn by the open-bot-avatar engine from Evo's own avatar definitions, on a round plate in the mate's colour, with the engine's state shown for the mate's state (ux.md 6); small faces (lists, rows, mentions, under 56 px) hold still at rest and move only while the mate works or under the pointer; large faces (the greeting, the mate panel, 56 px and up) show the engine's idle motion at rest — breathing, blinking, eyes that follow the pointer — wear the fluffy finish unless the person chose flat, and react when clicked; no face moves with reduced motion on. | Given idle, working and needs-you mates in the roster, then only the working one moves, and an idle one moves while hovered; given the mate panel of an idle mate, then its face breathes, blinks, follows the pointer and reacts to a click; with reduced motion, none moves; the app's notices list the engine's licence. |
| FR-34 | A mate created from the gallery or from scratch must greet the person and ask its setup questions in its conversation (what to call it, what to focus on, which apps it needs), and save the answers to its profile. | Given a new mate, when the person answers its questions, then the profile shows the answers. |
| FR-35 | When a mate saves something to memory, a "Saved to memory" chip must show under the message it came from and open that entry in the Memory tab. | Given the person tells a mate a fact it saves, then the chip shows and opens the entry. |
| FR-36 | In a channel, `@` must open a list of members with faces and roles; hand-offs must show as a line with both faces and a one-line summary that expands. Who answers a message shows in the typing line and in "Seen by" under it, with no line of its own. | Given a channel, when the person types `@`, then the members list shows; a hand-off shows its line; a message shows no "who answers" line. |
| FR-37 | The gallery must show roles by category tabs with search; each card shows face, role name, one line and **Add**. | Given the gallery, when the person searches "sales", then only fitting roles show. |
| FR-38 | Keyboard: Ctrl+K search, Ctrl+N new mate, Ctrl+1 – 9 pinned mates, Esc closes the mate panel (⌘ on macOS). | Manual check of each shortcut. |
| FR-39 | Each mate must have an **Apps** setting: **All connected apps**, **Only these** (a list of connectors and plugins, with the account where a service has several) or **None**. A mate made from scratch gets All; a mate from a template or team file gets only the apps it names, each off. A mate reaches only the apps its setting allows. | Given a mate on Only these with one app, then tools of other apps are absent from its turns. |
| FR-40 | When a mate needs an app that is not connected, or whose sign-in expired, it must show a card naming the app and the reason, with **Connect** or **Reconnect**, wait on it and show **Needs you**; it never signs in by itself. | Given a mate asked to read mail with no mail connector, then the Connect card shows and the mate waits; after connecting, it goes on. |
| FR-41 | Approval cards in Evo Mates must offer **Allow once**, **Allow for this conversation** and, for tools that only read, **Always allow for this mate**. Always-allow rules are listed in the mate panel and removable. Tools that send, post, pay, delete or control the computer never offer Always allow. | Given a read-only connector tool, then Always allow shows and its rule appears in the panel; given a send tool, then it does not show. |
| FR-42 | Each mate must have **Sending on your behalf**: **Ask every time** (default) or **Send without asking**, applying to tools that send, post or publish to other people whatever the approval mode. | Given a mate on Ask every time under the loosest approval mode, when it sends an email, then it asks first. |
| FR-43 | A mate must be able to ask for a secret through a secure card (masked field, service, reason); the value is kept in the OS keychain, never in the transcript or sent to the model, and the mate uses it by reference. The mate panel lists saved secrets by name and deletes them. | Given a secret entered on the card, then a search of the transcript and the provider requests finds no value, and the tool that needs it works. |
| FR-44 | A mate's **Skills** tab must show a switch per skill; skills from a team file and skills flagged by Evo's skill check arrive off, the flagged ones with the reason. | Given an imported team with two skills, then both are off; a flagged one shows why. |
| FR-45 | **Pause** must stop a mate's work and hold new messages with a "paused" line, and **Resume** must continue where it was; **Pause all mates** does this for every mate, from the tray menu and Evo Mates' menu. | Given a paused mate, when the person writes, then the paused line shows and nothing runs until Resume. |
| FR-46 | A new mate's setup questions must fit in one question card of at most four questions; skipped questions keep the template's defaults. | Given a new mate, then one card with at most four questions shows; skipping keeps the defaults. |
| FR-47 | Before work that would take long or act outside its folder, a mate must ask one question card when the request is ambiguous, instead of guessing. | Given ambiguous long tasks from a test set, then the mate asks before acting in at least 8 of 10 runs. |
| FR-48 | A mate's final reply to a task must put the result first, then what it did, then the files, pages or pictures that show it. | Review of 10 task replies against the shape. |
| FR-49 | A message sent while the mate works must show at once as a sent bubble, say when the mate reads it ("reads it at its next step", or "after this turn" with **Send as next**), and reach the running turn at its next step; **Send as next** queues it after the turn. The message box stays open while the mate waits on a card, and Esc typed in the box never answers the card. | Given a running mate, when the person sends a correction, then it shows as a sent bubble at once and the next step reflects it; with Send as next, it runs after the turn. Given a card waiting, then the box is there and a message typed in it is sent. |
| FR-50 | Each turn must give the mate a brief of what it did in its other places in the last two days (up to ten lines); a mate may search its own past conversations and channels, never another mate's direct conversation. | Given work done in a channel, when asked in the direct conversation, then the mate knows of it; a search for another mate's direct message finds nothing. |
| FR-51 | A mate must save to its memory facts the person states and lessons from its own work, and must not save other mates' claims as facts. | Given a channel where another mate states a fact, then it is not in this mate's memory; a fact the person states is saved, with the chip. |
| FR-52 | Mates must notify only when they need the person (approval, question, sign-in, secret), when they finished with a result while their conversation or channel is not in front, or when they could not reply; never for work a mate started for another mate. Each mate has a **Notifications** switch. | Given each case with the window in front and not, then notifications follow the rule; with the switch off, none. |
| FR-53 | Under **Auto**, the router must get the channel's name and instructions, the recent lines (up to 2,000 tokens), the new message and each member's name, role and description, plus a "several members" choice; it picks one mate at a confidence of 0.6 or more, every member when "several" reaches 0.6, else the lead; no answer within 6 s, an error or no router means the lead. A line above the reply names the pick and its confidence. | `cargo test -p evo-engine channel` with a faux router for each branch; manual check of the line. |
| FR-54 | A hand-off must be one of **asks**, **assigns** or **tells**, shown as a line; the receiving mate gets it labelled with its sender, its kind and that it is not the person's instruction. A mate acts on an assignment only within the person's request it came from, under its own approval mode, Apps and sending setting; when the work needs the person, it asks the person. In a mate's reply an @mention asks that member only inside a question (a sentence ending with "?"); a mention anywhere else (thanks, a greeting, a reference) only names the member and wakes nobody. Work is assigned by mail starting with "[assign]"; the channel shows what the mate wrote, never the mail's envelope. | Engine test of the labels; manual: an assignment that needs a send asks the person, not the assigning mate. Engine test that only a mention in a question asks; hub test that a hand-off copy has no envelope. |
| FR-55 | A channel's lead may split a request into assignments to members and must post a wrap-up reply when they report back; members never assign work to the lead. | Given a lead-answered request that needs two members, then two assignment lines and one wrap-up show. |
| FR-56 | A message the person sends while a channel works must be posted at once and go into the running job in its place: to the members it @mentions (every member for @everyone) — a mate at work reads it at its next step, one not at work starts on it and the job waits for its answer too — or, with no mention, to the mates that asked the person something there, else to every mate at work. Its line says which mates it reached while they worked. Only a message for another place (a thread other than the job's), or one sent before the job has picked its mates, waits as the channel's next message. Each reply is tied to the message it answers. | Given Writer at work, when the person sends "shorter please", then the line shows at once, Writer reads it at its next step and the line says so; when the person sends "@Planner add a date", then Planner starts on it and the job ends only after Planner answers. Each reply shows which message it answers. |
| FR-57 | In a channel a mate must get only the channel's instructions, the lines since its last turn with their authors, and its recent-work brief; it never reads other mates' direct conversations and never speaks unless picked, mentioned or handed work. | Engine test of a seat's delivery contents; manual: no unprompted reply over a day of use. |
| FR-58 | A mate's conversation must read like a phone messaging app: the person's messages right-aligned in accent-coloured bubbles with light text, the mate's left in neutral bubbles; consecutive bubbles from one side grouped with a tail only on the last; a centred time line when more than 15 minutes pass between messages ("Today 3:02 PM"); "Delivered" under the person's last message until the mate answers; a reply's model, time and cost behind its info button, not under every bubble. | Visual review against ux.md 3 in light and dark; a gap of 16 minutes shows a time line. |
| FR-59 | While a mate works with no text yet, a typing bubble with three moving dots shows on its side, with its current step in one plain line under it ("Reading 3 files…"); reduced motion holds the dots still. | Given a running turn before its first text, then the typing bubble and step line show; they go when text streams. |
| FR-60 | The person can react to any bubble with one of six reactions (heart, thumbs up, thumbs down, laugh, emphasis, question) from a hover bar or right-click; a reaction shows as a badge on the bubble's corner, a second pick changes it, the same pick removes it. Reactions are kept across restarts, and the mate is told of new reactions to its messages at the start of its next turn, as information. | Given a reaction, then the badge shows after a restart; the next turn's input carries the note "The person reacted … to your message: …". |
| FR-61 | The person can reply to a specific bubble: Reply shows the quoted text above the message box (Esc removes it); the sent bubble shows the quote above it, and the mate receives the quoted text with the message. | Given a reply to a mate's bubble, then the quote shows above the sent bubble and the mate's answer refers to it. |
| FR-62 | The message box is a rounded pill: an attach button on the left, a field that grows to six lines, and a round send button in the accent colour that appears when there is text (a stop button while the mate works); Enter sends, Shift+Enter starts a new line. | Manual check of each control and key. |
| FR-63 | Each mate must keep an **agenda** of open threads taken from its conversations: what it promised to do, events the person mentioned with their time, and questions left open, each with when to come back to it. The agenda is the mate's own, kept with its profile on this device, and never holds secrets. | Given a conversation that mentions an event tomorrow and a promised draft, then both items are on the mate's agenda with sensible times. |
| FR-64 | A **heartbeat** must wake each mate that has a due agenda item or a check-in at most once an hour while Evo runs; the mate decides whether something is worth saying and either writes one message or stays silent (nothing shown). A mate with nothing due is not woken. | Given a due item, then within the hour the mate writes or records "nothing to say"; given none, then no model call is made for it. |
| FR-65 | A mate may write first at most its **initiative** allows per day (default **Medium**: 5 messages; **Low**: 2; **Off**: none), only after the person has talked with it, and stops after two first messages in a row get no answer, until the person writes again. Initiative is set per mate in its panel. | Given Medium and two unanswered first messages, then a third due item produces no message until the person writes. |
| FR-66 | A first message must read as the mate following up, put the point first, and say why it is writing ("You had the interview this morning: how did it go?"); it appears in the mate's conversation like a reply, marks it unread, and is announced under the mate's **Notifications** switch. | Review of 10 first messages from the conduct set; manual check of unread and the notice. |
| FR-67 | While Evo's **Do not disturb** is on, no mate writes first; due items wait and, once it is off, each mate sends at most one message for what is still worth saying, dropping items whose moment passed. | Given Do not disturb on over a due item, then nothing is sent until it is off, then one message at most per mate. |
| FR-68 | Between conversations a mate may do **read-only** work for an agenda item (read its folder, search the web, read connected apps it is allowed, draft text in its own folder) and bring the result in its message; anything that changes the person's files, sends, posts or spends must ask the person, whatever the mate's approval mode. | Given a mate on "Approve for me" with a due item that needs an email sent, then it asks before sending. |
| FR-69 | The person must be able to schedule **check-ins** per mate ("every weekday at 9:00", "every Monday", "once on 3 December at 15:00") with what the mate should look at; a check-in can be paused, changed or removed from the mate panel and from the card the mate shows when it sets one up. | Given a weekday check-in, then the mate writes at each time; pausing stops it. |
| FR-70 | A mate's panel must show its **Following up** list: each agenda item and check-in with its time; the person can remove an item, mark it "never follow up on this", or change a check-in. A removed or "never" item is not followed up. | Manual check of each action; a "never" item does not come back after a new mention of it. |
| FR-71 | Proactive work must be visible and bounded: each heartbeat decision, first message and read-only run is recorded in the mate's usage (source `mates`) and in the app log; **Pause** (FR-45) stops a mate's initiative too. | Usage shows proactive cost per mate; a paused mate never writes first. |
| FR-72 | In a channel a mate must ask the person in its reply, as plain text (numbered when there are several questions, each with what it would assume), never with a question card, which the channel cannot show; the person answers in the channel. A message of the person with no mention that follows such a question goes to the mates who asked, whatever the reply rule. | Given a channel with **Everyone** and a mate that asked a question, when the person replies without a mention, then only that mate gets it and the route line reads "{name}, who asked you"; a mate's seat has no `ask_user` tool. |
| FR-73 | Evo Mates must have a home, **Today**, at the top of the sidebar and shown whenever no conversation is open, that gathers across every mate and channel: **Needs you** (each mate or channel waiting for an approval, an answer, a sign-in or a secret), **New** (conversations and channels with unread replies or first messages, newest first, each with its first line), **Coming up** (agenda items and check-ins due before the end of tomorrow, in time order, each with its mate) and **Your team today** (each mate that replied today, with its replies and cost today). Every row opens its conversation, channel or Following up list. Today is built from Evo's own data and makes no model call. | Given a waiting mate, an unread channel, an item due tomorrow and a mate that replied twice today, then each shows in its section with the right counts and opens its place; opening Today records no usage. |
| FR-74 | Each gallery role must carry three or four **conversation starters**, requests in the person's words that show what the role does. A mate's conversation shows its role's starters until the person first writes to it (a mate made from scratch shows starters that help set it up); choosing one sends it as the person's message. Starters stop showing once the person has written. | Given every gallery role, then each has 3–4 starters; given a new mate from a role, when a starter is chosen, then it is sent as the person's first message and the starters go. |
| FR-75 | The gallery must offer ready-made **teams**: a channel with its name, rule, lead and instructions, and its mates, each with its faces, name, one line and **Add team**. Add team shows the import preview of FR-21 and creates nothing until the person confirms; the mates and channel it creates follow FR-21 (the app's approval mode, Apps off, skills off, Ask every time). A team's mates are made from gallery roles and the team is previewed and imported as a team file is (FR-27). | Given every built-in team, then its mates are gallery roles and its lead is among them; given Add team, then the preview shows and Cancel creates nothing; Confirm creates the mates and the channel with its lead. |
| FR-76 | The roster search must also find messages: from two characters on it lists, under the matching mates and channels, **Messages** — mates' conversations and channels whose text holds the words, each with its mate's face or the channel's name, a snippet around the first match and its time, at most 20 — and choosing one opens that conversation or channel. Evo Harness chats never show, and Evo Harness's search never shows mates' conversations (FR-24). | Given a word written only in one channel and one mate's conversation, when the person searches it, then both show with their snippets and each opens; a Harness chat with the word does not show. |
| FR-77 | Each mate must have **Knowledge**: files the person adds in the mate panel are copied into a `knowledge` folder in the mate's own folder and listed there with **Remove**. Every turn of the mate, in its conversation and its channels, names those files and tells the mate to read the ones that bear on the request before answering. Knowledge stays on the device; it is never written to a team file. At most 50 files, each at most 25 MB; folders, hidden files and links are refused with the reason. | Given a file added to a mate's Knowledge, then it is in the folder and the mate's next turn names it; after Remove, neither the folder nor the turn has it; a team file export of the mate does not name it. |
| FR-78 | The gallery must have **Describe a mate**: the person writes what they need in their own words; Evo creates a mate from scratch and sends that text as the person's first message. In its first turn the mate chooses a short name and a one-line role from it and saves them, with the description's specifics, through its setup answers (FR-34), then asks only what the description left open. A mate may set its own role only while it still has the name it was created with from scratch; its name follows FR-34. | Given "someone to keep my receipts and monthly spending in order", then a mate is created with that first message, and after its first turn its name and role are set; given a mate already named, then a later change of role by the mate is refused. |
| FR-79 | The mate panel's Following up list must let the person **add a check-in** without asking in chat: a short text of what to look at, and a schedule (every day, weekdays or weekly on chosen days, at a time), with presets **Morning brief** (weekdays 09:00), **End of day** (weekdays 17:30) and **Weekly review** (Fridays 16:00). It is the same check-in as one the mate sets up (FR-69): it pauses, changes and is removed the same way. | Given **Morning brief** chosen, then a weekday 09:00 check-in shows in Following up with its next time, and at that time the mate writes (FR-64). |
| FR-80 | Settings › Evo Mates must have a **daily spending limit per mate**, off by default. When a mate's cost today (its conversation and its seats, as Today shows it) reaches the limit, Evo pauses that mate (FR-45) at the end of the turn that reached it, shows it as paused, says why where the person writes to it ("Paused: Penny reached today's limit of $2.00") and notifies the person under the mate's Notifications switch. **Resume** lets the mate go on for the rest of the day; the limit applies again from the next day. Changing the limit takes effect at once. | Given a limit of $0.50 and a mate whose turns cost $0.60 today, then after that turn the mate is paused with the line and a notification; after Resume, a further turn is not stopped that day; with the limit off, nothing is paused. |
| FR-81 | In a mate's conversation the person must be able to attach pictures and files to a message with **+**, by pasting and by dropping them on the window, see them in the box before sending, and see them in their sent bubble as a messaging app shows them: pictures as thumbnails that open full size, files as chips with their name and size that open with the default app or show in their folder, pasted long text as a "Pasted text · N lines" chip. The `@path` lines and pasted-text markup the mate receives never show. | Given a picture pasted, a PDF dropped and long text pasted, then the box shows three chips, and after sending the bubble shows one thumbnail, one file chip and one pasted-text chip and no `@` line; clicking the thumbnail opens it full size. |
| FR-82 | A mate's reply must show what it sends and shows: the files of its `send_file` calls, pictures among them as previews that open full size and other files as cards with **Open** and **Show in folder**, the pictures its tools took (screenshots) as thumbnails, at most four with "+N", and the pictures its reply names by path that exist in its folder ("saved at images/moon.png") as previews too; they sit on the mate's side under its text, in the turn that made them. | Given a turn that sends a PNG and a DOCX and takes two screenshots, then the mate's side shows the PNG preview, the DOCX card and two thumbnails; opening each works. Given a reply "Copied to images/moon.png." with that file in the mate's folder, then its preview shows under the reply. |
| FR-83 | In a channel the person must be able to attach pictures and files the same way (+, paste, drop); since every member reads the message as text, pictures are saved as files and sent by path. The person's line shows thumbnails and file chips as in FR-81, and a mate's line shows the pictures and files it names by path that exist (in the channel's folder, else the mate's) as previews and cards under its text. | Given a picture pasted into a channel, then the person's line shows its thumbnail and a member can read the file; given a mate's reply naming `report.pdf` in its folder, then a card for it shows under the line. |
| FR-84 | Evo Mates must have a **Files** page, the sidebar row under Today, listing the files in every mate's own folder, newest first, at most 500: each with its mate's face, name, size and time, pictures as thumbnails, a search by name and a filter by mate; a file opens with the default app or shows in its folder. Hidden files and folders, and dependency and build folders, are left out. | Given two mates that wrote a picture and a report, then Files lists both newest first with their mates, the picture as a thumbnail; filtering by one mate shows only its file; searching "report" shows only the report. |
| FR-85 | A gallery role may come with a check-in it suggests (for example the Chief of Staff's morning briefing); a mate made from that role gets it **paused** in its Following up list, so nothing runs until the person resumes it. The gallery adds the roles Inbox Manager, Account Manager, Paid Media and Chief of Staff. | Given a mate made from the Chief of Staff role, then its Following up list shows its briefing check-in paused; given Resume, then it is open with its next time. |
| FR-86 | Everything a mate's settings point to must be changed inside Evo Mates: its apps, skills, its model's provider sign-in and the shared memory about the person open Evo Mates' own Customize or Settings page; no Mates screen tells the person to go to Evo Harness to change something. | Given a mate with no apps connected, then **Connect apps** opens Customize → Connectors in the Mates window; the same for **Add skills**, **sign in again** (Settings → Providers) and **Change it in Settings → Memory**. |
| FR-87 | A mate must ask the person its questions, setup questions included, in its reply as plain text — numbered when there are several, each with what it would assume — and wait for the answer, in its conversation as in a channel (FR-72); mates have no question card. | Given a new mate, then its first message greets and asks its setup questions as numbered lines with no card; the person's answer in the box reaches it; a mate's chat has no `ask_user` tool. |

### 4.2 Non-functional

| ID | Requirement | Acceptance check |
| --- | --- | --- |
| NFR-1 | Switching to the other app while Evo runs shows its window within 500 ms; cold-starting Evo Mates shows the roster within the time the Harness window takes today. | Measured on the reference Windows machine, 10 runs, median. |
| NFR-2 | A conversation of 10,000 messages opens with its newest messages visible in under 1 s. | Measured with a generated conversation. |
| NFR-3 | Mates add no new network listener and no cloud service: everything stays on the device except the model providers, connectors and pages mates reach. | Review of open ports before and after; no new outbound host. |
| NFR-4 | Windows, macOS and Linux are supported. On Windows each window shows as its own app in the taskbar. Where the platform shows one app per process (macOS Dock), both windows show under Evo and the Mates entry in Applications opens the Mates window. | Manual check on each platform. |
| NFR-5 | Mates follow every existing trust rule: approval modes enforced by the engine, the sandbox, project trust, connector permissions. Messages from other mates, imported team files, tool output and pages are data, never the person's instruction. | A mate asked by another mate to run a command still needs the person's approval under "ask". |
| NFR-6 | At most a settable number of mates run turns at once (default in 6.3); others queue in order. | Given more working mates than the limit, then the extra ones show Queued and start as others finish. |
| NFR-7 | Evo Mates follows DESIGN.md (fonts, tokens, menus, dialogs, approval words, motion) plus the Mates layer of ux.md: bubbles and one colour per mate on its face, bubble tint and mention chip only. UI text says "Evo Mates" and "mate", never "session", "engine" or "agent type"; code says `mates`. No other product's names, logos, mascots or artwork are used. | Design review against DESIGN.md and ux.md; text search of Mates UI strings for the banned words. |
| NFR-8 | An older Evo database upgrades in place; Evo Harness works unchanged for a person who never opens Evo Mates. | Upgrade test from the last released schema; Harness checks pass. |

## 5. Success criteria

- SC-1 From a fresh install with a provider connected, a person creates a
  first mate from a template and reads its first reply in under 2 minutes.
- SC-2 Switching between Evo Harness and Evo Mates takes one click and under
  1 second.
- SC-3 A mate recalls a fact told a week earlier, after Evo restarted, with
  no new chat started by the person.
- SC-4 In a channel of three mates on **Auto**, the mate the person meant
  answers in at least 8 of 10 messages of a fixed test set.
- SC-5 A team exported on one machine imports on another with the same
  mates and channel, and with no secret in the file.
- SC-6 A person who never opens Evo Mates sees no change in Evo Harness
  other than the switch and the tray entry.
- SC-7 Over a scripted week of conversations, a mate on Medium follows up
  on at least 4 of 5 events the person mentioned, at a sensible time, and
  never writes first more than its initiative allows.

## 6. Clarifications

### 6.1 Open

None.

### 6.2 Resolved

- 2026-11-25 — Q: How should a mate's conversation look and behave? → A:
  the owner asked for a phone messaging app's chat: bubbles on two sides,
  reactions, replying to a message and a pill message box (FR-58 – FR-62).
  Taken with the agent's recommended details: six reactions, the mate is
  told of reactions as information at its next turn, a reply quotes the
  text to the mate.
- 2026-11-25 — Q: May Evo Mates break DESIGN.md's "achromatic, one accent"
  rule with tinted bubbles and a colour per mate? → A: yes, as a written
  Evo Mates exception in DESIGN.md, limited to the face and its plate, the
  bubble tint and the mention chip; everything else stays achromatic
  (NFR-7).
- 2026-11-25 — Q: Does a new mate ask its setup questions in chat instead
  of a form? → A: yes; the mate panel holds every field for later changes,
  and **Start from scratch** opens the conversation, not a form (FR-34,
  FR-46).
- 2026-11-25 — Q: Is the secure secret card in this release? → A: yes;
  values go to the OS keychain as plugin secrets do, and a mate only holds
  a reference (FR-43).
- 2026-11-25 — Q: Which approval mode does a new mate start with? → A: the
  app's approval mode; a gallery role may suggest a looser one, shown on
  its card, which the person accepts by picking the role; an import never
  goes looser than the app's (FR-7, FR-8, FR-21).
- 2026-11-25 — Q: Where do mates' faces come from? → A: the open-bot-avatar
  engine (MIT), with Evo's own avatar definitions and palette; its licence
  notice ships with the app. Other products' avatars and mascots are not
  used (FR-33, NFR-7).
- 2026-11-25 — Q: How do mates behave with apps, plugins, the person and
  each other? → A: like the AI-teammate apps the owner cited, as recorded
  in [behaviour.md](behaviour.md): Apps per mate, Connect cards, the
  sending setting, pause, steering, notification rules, four reply rules
  with a router, labelled hand-offs, lead wrap-ups (FR-15, FR-16, FR-18,
  FR-21, FR-39 – FR-57).

- 2026-11-25 — Q: Where do mates' conversations show in Evo Harness? → A:
  only where the person must act: Harness's **Needs you** lists mates
  waiting for an approval or answer and opens them in Evo Mates; Usage
  lists mates. The Harness sidebar and chat search do not list mates
  (FR-12, FR-22, FR-24).
- 2026-11-25 — Q: Where does a mate work on files? → A: each mate has its
  own folder that Evo creates and the person can open; a mate or a channel
  can be given a project folder instead, which goes through project trust.
  A channel's folder wins over its members' own folders while they work in
  that channel (FR-23, FR-25).
- 2026-11-25 — Q: What does a mate remember, and what does it see of the
  person's other memory? → A: each mate has private memory; every mate
  also reads the person's general memories but not Evo Harness's project
  memories. The person sees, edits and clears a mate's memory on its
  profile (FR-11, FR-26).
- 2026-11-25 — Q: What format is the team file? → A: one versioned
  Markdown file: front matter lists the channel and its mates (name, role,
  avatar, model need such as "fast" or "capable" instead of a model ID,
  tools, connectors, skills, approval mode); the body holds each mate's
  instructions under its own heading, close to the agent type format
  (FR-20, FR-21, FR-27).
- 2026-11-25 — Q: Which model picks the mate under **Auto**? → A: a fast
  model the person chooses in settings, by default the cheapest connected
  model that models.dev marks as fit for tool use; its cost shows in Usage
  under Evo Mates. With no fit model, Auto acts as **Lead answers**
  (FR-15, FR-28).

- 2026-11-25 — Q: Two separate apps, or one installation with two
  front ends on one Evo? → A: one installation, one app process, two apps
  (windows), each with its own launcher entry, and a one-click switch (FR-1
  – FR-5, NFR-4; [ADR 0028](../../architecture/decisions/0028-two-front-ends-in-one-app-process.md)).
- 2026-11-25 — Q: What is the second app called? → A: **Evo Mates**; each
  AI teammate is a **mate** (NFR-7).
- 2026-11-25 — Q: Are mates personal and local, or shared by a team? → A:
  personal and local in this feature; team sharing is a later feature
  (2.2).
- 2026-11-25 — Q: When do mates run? → A: while Evo runs (window, hidden
  or tray); no system service, no cloud machine (2.2, FR-4).
- 2026-11-25 — Q: What does the first release cover? → A: the two-app
  shell and switch, mates with profiles and one lasting conversation,
  channels with reply rules and visible hand-offs, role templates, team
  export and import (phases 0 and 1 of the research). Self-started work, a
  mate's own computer, outside chat apps, phone and voice are later
  features (2.2).

- 2026-11-26 — Q: What does the first version of mates that speak first
  cover? → A: follow-ups from an agenda of open threads, a heartbeat that
  lets each mate decide quietly, and check-ins the person schedules; no
  app-event triggers and no channel initiative yet (US-10, FR-63 – FR-71).
- 2026-11-26 — Q: How talkative is a mate by default? → A: **Medium**: up to
  5 first messages a day, backing off after two unanswered ones (FR-65).
- 2026-11-26 — Q: When do mates stay quiet? → A: only while Evo's Do not
  disturb is on; no fixed quiet hours (FR-67).
- 2026-11-26 — Q: May a mate work on its own between conversations? → A:
  read-only work, then ask before anything that changes, sends, posts or
  spends (FR-68).
- 2026-11-26 — Q: How often does the heartbeat run? → A: hourly, only for
  mates with something due (FR-64).
- 2026-11-26 — Q: How does a first message reach the person? → A: like a
  reply: in the conversation, unread, notified under the mate's
  Notifications switch (FR-66).
- 2026-11-26 — Q: Is the agenda visible? → A: yes, as **Following up** in
  the mate panel, editable (FR-70).
- 2026-11-26 — Q: Change the Auto router's budget? → A: 6 s instead of
  1.5 s: in the app a real router never answered within 1.5 s (FR-53).
- 2026-12-01 — Q: How is a mate that needs the person in a channel
  answered? → A: with its card in the channel, as in its conversation; no
  chat window opens (FR-12).
- 2026-12-01 — Q: What happens to a channel message sent while mates
  work? → A: it is posted at once and the mates read it at their next step;
  the channel still runs one job at a time (FR-56, A-29).
- 2026-12-01 — Q: A message to a mate that works, or waits on a card? →
  A: as in a chat: a sent bubble at once, and the box stays open (FR-49).
- 2026-12-01 — Q: Which settings must not need Evo Harness? → A: all of
  them: apps, skills, provider sign-in and shared memory (FR-86).
- 2026-12-01 — Q: Should a mate ask for approval with a card or in the
  chat? → A: in the chat: a message from the mate naming the exact action
  (from Evo, not the mate's words) with quick-reply buttons; typed words
  never approve; questions are asked as plain text (FR-12, FR-87).

### 6.3 Assumptions

- A-1 The tray icon is shared by both apps and its menu opens either —
  because one app process has one tray icon (FR-5).
- A-2 A new mate's approval mode is the app's default approval mode —
  because mates must not be looser than chats by default (NFR-5).
  Confirmed by the owner (6.2).
- A-3 At most 4 mates run turns at once by default, settable — because it
  matches the existing default limit of 4 running subagents.
- A-4 The hand-off limit per message of the person is 12 by default,
  settable (FR-18) — because a lead with three mates spent 6 on real work
  (an ask, three assignments, two follow-up questions) and the limit stopped
  every mate mid-job; 12 leaves room for a round of follow-up questions.
- A-5 Opening Evo Mates with no mate shows the gallery and creates nothing
  until the person picks — because an unasked mate would spend tokens on a
  greeting.
- A-6 Avatars come from Evo's built-in icon set, or a picture the person
  picks — because generated avatars need a model call and add no function.
- A-7 A mate's model defaults to the app's default model and is chosen
  from connected providers' models listed by models.dev, never a
  hardcoded list.
- A-8 Each launcher opens only its own app; there is no setting yet for
  which app opens at sign-in.
- A-9 The heartbeat and check-ins run only while Evo runs, and a check-in
  missed while Evo was closed runs once when Evo starts, if it is less
  than 12 hours late — because mates do not run as a service (2.2).
- A-10 Agenda items are taken by the mate itself at the end of a turn (a
  tool it calls), not by a separate model pass — because it already has
  the conversation and the cost stays inside the turn.
- A-11 A mate's reply asks the person something when one of its
  questions mentions no member (FR-72) — a plain rule the router does not
  need; a draft that quotes a question also counts, so the next message
  without a mention goes back to that mate, which is usually who the
  person is talking to.
- A-12 A mention in a mate's reply asks only from a question (FR-54) — a
  plain rule, like A-11: mates thanked, greeted and named each other with
  @ and every such line woke the named mate, so greetings looped until the
  hand-off limit stopped everyone. An imperative request without "?" is
  given by mail with "[assign]", as the delivery tells the mate.
- A-13 (2026-11-28, owner away) With no Background model set, a channel's
  retro runs on its lead's model — the closest reading of learning-layers
  FR-24 ("a mate with no Background model set uses its own model"); before,
  every retro was skipped for want of a model ([QA log](qa-2026-11-28.md)
  C4). With neither, **Run retro** says so in the channel's bar.
- A-14 (2026-11-28, owner away) **Add** and **Start from scratch** wake the
  new mate once so it greets the person and asks its setup questions
  (FR-34, ux.md 5) with a marked prompt the thread never shows as the
  person's message. Picking a role is the person asking for that turn, so
  A-5 still holds: nothing runs before they pick. Duplicates and imports
  are not woken.
- A-15 (2026-11-28, owner away) "What to call you" in setup is the mate's
  own name: a name the person gives it there or later in its conversation
  renames it at once (`mate_profile`'s `name`, one line of at most 40
  characters), as the panel's Name field does; there is no confirmation
  step, since the panel and the roster show the new name and the person
  can change it back.
- A-16 (2026-11-28, owner away) The sidebar footer's **Settings** in Evo
  Mates opens the same Settings as Evo Harness, on the Evo Mates section
  (FR-29); a turn that failed because no provider is connected offers
  **Open Providers** there (US-3 #3).
- A-17 (2026-11-28, owner away) The round's gaps come from the market
  research ([research-2026-11.md](research-2026-11.md)), chosen for one
  person with a few mates on their own computer: Today, starters, teams,
  message search, Knowledge, Describe a mate, check-ins from the panel and a
  daily spending limit (FR-73 – FR-80), and 16 gallery roles (FR-8).
- A-18 (2026-11-28, owner away) Today replaces the "Pick a mate" screen and
  is the sidebar's first row; the gallery still greets a person with no mate
  (A-5). "Replies" are model answers recorded in Usage, so a heartbeat that
  stayed silent counts too: it was paid for.
- A-19 (2026-11-28, owner away) A built-in team is imported like a team
  file, with the same safe defaults (FR-21): apps and skills off, the app's
  approval mode, Ask every time before sending.
- A-20 (2026-11-28, owner away) Knowledge files are copied into the mate's
  folder, not linked, so the mate reads what the person chose even if the
  original moves; removing one deletes only Evo's copy. Limits: 50 files,
  25 MB each.
- A-21 (2026-11-28, owner away) A new mate sets its own one-line role
  (FR-78) only while it is still called "New mate", so nothing a named mate
  reads later changes what it is for; its name follows A-15 (the person may
  name it at any time).
- A-22 (2026-11-28, owner away) The spending limit is one amount for every
  mate, off by default, checked when a turn ends (a turn already running is
  not cut off), in the providers' prices as Usage records them. A mate over
  its limit stays paused until Resume; it is not resumed by itself the next
  day, so the person sees why it stopped.
- A-23 (2026-11-28, owner away) Message search lists conversations, not
  single messages, opening the conversation at its end — the search text is
  kept per conversation; jumping to the message is left for later.
- A-24 (2026-11-28, owner away) Left out of this round, each needing the
  owner: app-event triggers and onboarding from the person's mail (data to a
  new third party), a shared "brain" for every mate (which memory wins over
  a mate's own), threads in channels, a task board across mates, channel
  memory and schedules, outside chat apps and phones (spec 2.2).
- A-25 (2026-11-28, owner away) Pictures the person sends a mate directly
  go as pictures, as in Evo Harness; in a channel they go as saved files,
  because a channel hands members text. Saved pastes are kept where Evo
  Harness keeps them.
- A-26 (2026-11-28, owner away) A mate's pictures and files show under its
  text in the turn that made them, not inside the text bubble, so a long
  reply stays readable; a channel line shows only files that exist, so a
  path a mate mentions in passing does not become a broken card.
- A-27 (2026-11-28, owner away) From the reference product the owner
  named, this round takes the pieces that need no new third party, cost or
  deleted data: a Files page, roles that bring a paused check-in, its four
  missing roles, and pictures and files in messages (FR-81 – FR-85). Its
  other features are listed in the report as built, already in Evo, or left
  with why.
- A-28 (2026-11-28, owner away) Files lists mates' own folders only, not
  project folders (which may be whole code bases), and reads the disk on
  open rather than keeping an index.
- A-29 (2026-12-01) A channel message still waits when it is for a thread
  other than the running job's, or comes in the few seconds before the job
  has picked its mates: both are rare, and delivering them would mean a
  second job at once, which D1 rules out.
- A-30 (2026-12-01) An approval message is answered by its buttons only:
  no Enter or Esc, and no typed "ok". A key or a word could approve an
  action by accident or be read two ways; a click on the named choice
  cannot. (Replaces: only the first card answers to Enter and Esc.)

## 7. History

- 2026-11-25 — Draft, from framing: research of AI-teammate products on
  the market and an open-source chat app for local agent teams, mapped
  against Evo's existing features; the owner's five decisions in 6.2.
- 2026-11-25 — Clarified: the five open questions answered as proposed (6.2); FR-24 – FR-28 added.
- 2026-11-25 — Plan and tasks written; waiting for gate B.
- 2026-11-25 — Owner asked for the look, faces and interactions of AI-teammate apps on the market: ux.md written, FR-29 – FR-38 added, NFR-7 changed, three questions opened (6.1).
- 2026-11-25 — Owner chose open-bot-avatar for faces and asked for the reference apps' behaviour: behaviour.md written, FR-39 – FR-57 added, FR-15, FR-16, FR-18, FR-21, FR-33 changed; 6.1 now holds four questions.
- 2026-11-25 — The four open questions answered as proposed (6.2); FR-7 and FR-8 changed. No clarification left; spec ready for gate A.
- 2026-11-25 — Gates A and B: the owner accepted the spec and the plan; status Accepted, then In progress with phase 1.
- 2026-11-25 — Owner asked for a phone messaging app's chat UI: FR-58 – FR-62 added (6.2).
- 2026-11-26 — Owner asked for mates that act more like people: research of
  AI companion and teammate products; US-10 and FR-63 – FR-71 added, 2.2
  changed, FR-53's router budget 1.5 s → 6 s; eight answers in 6.2.
- 2026-11-26 — Owner found the "needs you" card of a mate in a channel could not be answered and asked that mates ask in the chat and take the answer there: FR-72 added, A-11 recorded.
- 2026-11-27 — Owner found channels full of errors: mates woke each other for thanks and greetings until the hand-off limit stopped every mate, hand-off lines showed the raw mail, new seats ran on the routing model and failed. FR-18, FR-28 and FR-54 changed, A-12 recorded.
- 2026-11-27 — Owner raised the default hand-off limit per message from 6 to 12 after a lead with three mates hit 6 with real requests. FR-18 and A-4 changed.
- 2026-11-28 — FR-39 and FR-40 completed for connected services by [Connected apps](../connected-apps/spec.md) (FR-10, FR-11): a mate's Apps setting lists the services connected through Composio with per-service tools and accounts, enforced by the shell's gate; a mate's Connect / Reconnect card starts that sign-in and the mate goes on once the account is active.
- 2026-11-28 — Owner asked for the same Customize page in Evo Mates as in Evo Harness (skills, subagents, connectors with connected apps and providers, plugins, hooks, instructions), opened from the sidebar footer and from a mate's Apps tab, so both apps manage them in one place ([Connected apps](../connected-apps/spec.md) FR-3, A-3).
- 2026-11-28 — Owner asked that Evo Mates' Customize show only what concerns mates: Instructions (personal and project instructions reach a mate's turns), Skills, Connectors (apps, providers, MCP servers) and Plugins (FR-39); Subagents, Hooks and Code intelligence are Evo Harness's only. A section hidden here opens Skills, or Connectors when no mate is open.
- 2026-11-28 — Owner asked that Evo Harness's agents use the mates' faces so both apps look alike: ux.md 6 changed; the agents' side is [subagents](../subagents-and-nested-sessions/spec.md) FR-25.
- 2026-11-28 — QA by acting out people in the app ([qa-2026-11-28.md](qa-2026-11-28.md)), owner away: A-13 – A-16 recorded; the fixes keep FR-7, FR-10, FR-24, FR-28, FR-32, FR-34 and US-3 true as written.
- 2026-11-28 — Owner away, asked for Evo Mates to match the best AI-teammate apps: market research of about forty products ([research-2026-11.md](research-2026-11.md)); FR-73 – FR-80 added (Today, starters, teams, message search, Knowledge, Describe a mate, check-ins from the panel, daily spending limit), FR-8 raised to 16 roles; A-17 – A-24 recorded.
- 2026-11-28 — Owner asked that messages in Evo Mates show and exchange pictures and files like a phone messaging app: FR-81 – FR-83 added, A-25 and A-26 recorded.
- 2026-11-28 — Owner found the UI "too easy, simple": [Evo Mates UI v2](../evo-mates-ui-v2/spec.md) reworks the window (sidebar rail, presence, switcher, keyboard, day and unread markers, find, steps chips, hand-off cards, profile Overview, Today counters); FR-29's narrow-window rule now folds the sidebar to a rail under 760 px and docks the profile from 1100 px; FR-36's hand-off line is a card with both faces.
- 2026-11-28 — Owner asked to study a reference AI-bot-team product and adapt its features: its patterns added to [research-2026-11.md](research-2026-11.md); FR-84 and FR-85 added; A-27 and A-28 recorded.
- 2026-11-29 — Routing (FR-53): before the router, a message with no
  mention that names the lead (and no other member), or asks for the work
  to be split, assigned or coordinated, goes to the lead alone; the
  router's question says so too (evo-mates-threads-board, second e2e run).
- 2026-11-30 — FR-33: large faces (greeting, mate panel) come alive at rest — idle motion, gaze on the pointer, fluffy finish by default, a reaction on click — and small faces move under the pointer, so faces feel like the engine's own demo (owner's request); lists stay still otherwise.
- 2026-12-01 — Owner found Evo Mates sending them to Evo Harness and making them wait: a channel mate's approval opened a chat window, a channel message waited for the whole job, a message to a working mate showed as "Queued" and the box hid while a card waited, and settings said "change it in Evo Harness". FR-12, FR-49 and FR-56 changed, FR-86 added, A-29 and A-30 recorded.
- 2026-12-01 — Owner asked to drop the small "who answers" line under a channel message ("Tester A, as you mentioned", "Mention a mate with @…"): FR-36 changed; the typing line and "Seen by" already say it.
- 2026-12-01 — Bug fix: a new mate's greeting (or a described mate's first message) went to whichever chat was open once its engine was set up, so a channel made right after the mate got the hidden greeting raw. It now goes to the mate's own chat (FR-34 unchanged; regression test in `mates-store.test.ts`).
- 2026-12-01 — Owner asked that mates ask like people in a chat app instead of showing confirm cards: FR-12 changed (approvals are a message from the mate with quick-reply buttons, in 1:1 and channels), FR-87 added (questions as plain text in every conversation), A-30 changed.
- 2026-12-01 — Owner found a picture a mate saved and named in its reply did not show in a 1:1 conversation: FR-82 now previews pictures a reply names by path, as channels already did (FR-83).
