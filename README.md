<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/banner-dark.png">
    <img src="docs/assets/readme/banner-light.png" width="900" alt="Evo: AI agents that do the work, AI teammates that never log off. Evo Harness shows a chat where the agent added retries to a project and ran its tests, next to the changed file; over it, Evo Mates shows a Launch room channel where a team of mates splits the launch work." />
  </picture>

  <h3>AI agents that do the work. AI teammates that never log off.</h3>

  **Evo** is an open-source desktop app with two faces on one engine.
  **Evo Harness** gives your agents a real workbench: files, terminal, browser,
  git, your desktop apps and Office documents. **Evo Mates** gives you a team of
  always-on AI teammates who talk to you like colleagues, work together in
  channels and follow up on their own. Both connect to the apps you already
  work in, run on your machine, and use any model you bring.

  [![License: Apache 2.0](https://img.shields.io/badge/License-Apache%202.0-2563EB.svg)](LICENSE)
  [![Release](https://img.shields.io/github/v/release/evoelsewhere/evo-harness?color=0072F5&label=Release)](https://github.com/evoelsewhere/evo-harness/releases)
  [![Windows · macOS · Linux](https://img.shields.io/badge/Windows%20·%20macOS%20·%20Linux-desktop-171717)](#download)
  [![Rust 1.89+](https://img.shields.io/badge/Rust-1.89+-000000?logo=rust&logoColor=white)](Cargo.toml)
  [![Tauri v2](https://img.shields.io/badge/Tauri-v2-FFC131?logo=tauri&logoColor=white)](apps/desktop/)

  **[Download](#download)** · **[Evo Harness](#evo-harness-agents-that-do-real-work)** ·
  **[Evo Mates](#evo-mates-your-team-of-always-on-ai-teammates)** ·
  **[Connected apps](#connect-every-app-to-work)** · **[Website](https://evoelsewhere.asia/)** ·
  **[Docs](#documentation)**
</div>

<br>

> Every screenshot on this page is the real app at work: a real model, real
> tool calls and real files on a sample project. Nothing is mocked.

## Two apps, one Evo

One install gives you both apps. They share the same engine, models,
connected apps, skills, memory and approvals, and you switch between them
with one click.

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>⌨️ Evo Harness</h3>
      <p>For hands-on work with agents. Each chat is an agent that reads,
      edits and runs things in your project, with the files, terminal,
      browser and git beside it.</p>
      <ul>
        <li>Code, files, terminal, browser and git in one window</li>
        <li>Drives your desktop apps and Office files</li>
        <li>Subagents, nested sessions and worktrees</li>
        <li>Plugins with their own screens and AI</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>💬 Evo Mates <sup>Preview</sup></h3>
      <p>For work you hand off. Mates are named AI teammates with a face, a
      role, a memory and their own apps, in a messaging app you already know
      how to use.</p>
      <ul>
        <li>Direct messages and team channels</li>
        <li>A lead who splits the work and hands it off, in plain sight</li>
        <li>Always on: agendas, check-ins and follow-ups</li>
        <li>Ready-made teams: launch, content, sales, personal</li>
      </ul>
    </td>
  </tr>
</table>

## Evo Harness: agents that do real work

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/harness-dark.png">
  <img src="docs/assets/readme/harness-light.png" alt="Evo Harness: a chat in the pulse project. The agent planned the change, ran five code steps, added configurable retries with exponential backoff to check.ts, ran bun test with 32 passing, and reports 5 changed files with Revert this turn, the model, time, tokens, cache hits and cost. On the right, check.ts is open in Files with its changed lines marked in the git gutter." />
</picture>

<sub>A real turn: asked to make a flaky uptime check retry with backoff, the
agent read the code, changed five files, wrote tests, ran them (32 passed)
and reported what it changed, what it cost and what it could not check.</sub>

- **Every chat is its own engine.** A crashing chat, tool or plugin never takes
  the window down. Chats are saved as they run and resume after a crash.
- **The whole workbench beside the chat.** Files with a code editor and git
  gutter, Source control, every shell on your machine, a browser the agent
  drives, memory and a side chat.
- **Any model.** Hosted, cloud or local providers, with models, limits, prices
  and thinking options from [models.dev](https://models.dev), never hard-coded.
- **You stay in control.** Ask every time, Approve edits or Approve for me;
  a checkpoint per turn with **Revert this turn**; the tokens, cache hits and
  cost of every reply.

<details>
<summary><b>Browser, desktop apps and Office</b></summary>
<br>

- **[Browser](docs/features/agent-browser/spec.md).** The agent gets its own
  browser inside the app. Each page floats over the chat as a live card with
  a virtual cursor, and you can click and type in it yourself, for example to
  sign in. Navigate, read, click, type, upload, mock requests, read the
  console and network, save a PDF, up to 20 steps in one batch. Clicks on a
  new site ask first.
- **[Computer App Control](docs/features/computer-app-control/spec.md)**
  (preview, Windows). Ask for work in a desktop app you already use. Its window
  moves off screen while the agent works in it, shown live in a card. Evo never
  touches your mouse, keyboard or clipboard, and every action asks first by
  default.
- **[Office documents](docs/features/office/spec.md).** Word, PowerPoint and
  Excel open natively in Files. Decks and workbooks fill in live while the agent
  builds them; select an area of a slide or a range of cells and say what
  should change; every version is kept.

</details>

<details>
<summary><b>Customize, plugins and Creator Mode</b></summary>
<br>

- **[Skills and slash commands](docs/features/customize-skills-plugins-connectors/spec.md)**
  in the open Agent Skills (`SKILL.md`) format, **hooks** on session, prompt
  and tool events, **subagents** of your own, and **instructions** per person
  or per project. A project's skills, hooks and servers run only after you
  trust the folder.
- **[Plugins](docs/features/plugin-ui/spec.md)** bring their own pages,
  panels, chat cards, backend, accounts and
  [AI](docs/features/plugin-ai/spec.md), each limited to what you approved in
  its consent dialog. Install one from GitHub, any git URL or a folder.
- **Creator Mode.** Ask in a chat for the plugin you want; the bundled
  `evo-creator` skill builds it with you and you see each edit at once.

</details>

## Evo Mates: your team of always-on AI teammates

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/mates-channel-dark.png">
  <img src="docs/assets/readme/mates-channel-light.png" alt="Evo Mates: the Launch room channel with Planner, Writer and Analyst. The person asked for a launch plan, an announcement and the numbers to watch; the Planner handed the post to the Writer and the metrics to the Analyst, and the team answered in the channel." />
</picture>

<sub>A real channel: one request in the Launch room. The Planner asked
what it needed, handed the post to the Writer and the numbers to the Analyst,
and each hand-off shows as a line you can open. The team then delivered one
launch brief as a file.</sub>

- **Teammates, not tabs.** Each mate has a name, a face with moods, a role, a
  model, its own memory and one conversation that never needs restarting.
  Describe the mate you need in a sentence, or pick a role.
- **Channels with a lead.** Put mates in a channel and either a lead or Evo
  decides who answers. Mates ask each other for help in front of you, and
  every hand-off shows as a line you can open.
- **Always on.** Mates keep working while their window is closed. Each keeps
  an agenda of what it promised and what you mentioned, follows up when it is
  due, and runs check-ins such as a weekday **Morning brief**. **Today**
  gathers what needs you, what is new and what is coming up.
- **Better with every job.** When a team finishes, it writes a retro: what
  went well, what went wrong, and one lesson per mate that goes into that
  mate's learned skills, with **Undo** if you disagree.
- **Real work, safely.** Mates use connected apps, browse and work in desktop
  apps within the apps and tools you grant each one; anything that sends,
  posts or spends asks you, inline, with an approval card.
- **Messaging you know.** Threads and a board per channel, reactions,
  replies, mentions, pins, saved messages, search, shared files and the cost
  and model of every reply.

<table>
  <tr>
    <td width="50%"><img src="docs/assets/readme/mates-today-light.png" alt="Today in Evo Mates: Good morning, with Needs you, Unread, Working now and Spent today; the team of six mates; a morning brief coming up at 09:00; and each mate's replies and cost today."></td>
    <td width="50%"><img src="docs/assets/readme/mates-checkin-light.png" alt="A direct conversation with the Assistant mate: asked for a weekday morning brief, it set up a check-in, which shows under Following up in its panel next to its model, approvals, apps and today's cost."></td>
  </tr>
  <tr>
    <td align="center"><sub><b>Today.</b> What needs you, what is new, what is coming up and what your team did.</sub></td>
    <td align="center"><sub><b>Always on.</b> One message and the Assistant runs a weekday morning brief.</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/assets/readme/mates-working-light.png" alt="The Launch room while the team works: the Writer posts the blog post, the Show HN and the X post and hands them to the Planner, while the Planner and the Analyst are typing."></td>
    <td width="50%"><img src="docs/assets/readme/mates-retro-light.png" alt="The end of the job: the Planner shares pulse-launch-brief.md, and a Retro card lists what went well, what went wrong and one lesson per mate, each saved in that mate's learned skills with an Undo."></td>
  </tr>
  <tr>
    <td align="center"><sub><b>Teamwork in plain sight.</b> The Writer delivers while two mates keep going.</sub></td>
    <td align="center"><sub><b>Mates learn.</b> Every job ends with a retro, and each lesson becomes a skill.</sub></td>
  </tr>
</table>

Start from a gallery of roles or a ready-made team (**Launch room**,
**Content studio**, **Sales desk**, **Personal office**), or just describe
the mate you need. Move a team between machines as one file.
[Spec](docs/features/evo-mates/spec.md) · [UX](docs/features/evo-mates/ux.md)

## Connect every app to work

<img src="docs/assets/readme/connected-apps-light.png" alt="Customize, Connectors, Browse apps: Microsoft 365 marked Evo Official with 56 tools, then official servers for GitHub, Notion, Linear, Atlassian, Sentry, Stripe, GitLab, Cloudflare, Netlify, Supabase, Airtable, PostHog, monday.com, ClickUp, Todoist, Miro, Intercom and more, filtered by category." />

One **Connected apps** page in both apps. Connect a service once and every
chat, and every mate you allow, can use it.

| Way to connect | What you get |
| --- | --- |
| **Microsoft 365** <sup>Evo Official</sup> | Built in. Sign in with your work account for Teams, Outlook, OneDrive, SharePoint, Excel, Word, PowerPoint, OneNote, Planner and To Do, as far as your organisation allows. |
| **Official MCP servers** | GitHub, Notion, Linear, Atlassian, Sentry, Stripe, Supabase and 20+ more, straight to the service with its own sign-in. Free, with no one in between. |
| **2,000+ apps** | Gmail, Google Calendar and Drive, Slack, HubSpot and the rest of the Composio catalogue, with your own Composio key. Several accounts per service, each with a label. |
| **Zapier** | The actions you enabled in Zapier, on your own Zapier plan. |
| **Any MCP server** | Your own servers over stdio, streamable HTTP or SSE, with OAuth sign-in. |

Every tool is set to **Allow**, **Ask** or **Block**, and anything that sends,
posts or changes something asks first. Evo never sees a service's password.
[Connected apps](docs/features/connected-apps/spec.md) ·
[Microsoft 365](docs/features/microsoft-365/spec.md)

## Everything else you get

| | |
| --- | --- |
| 🧩 **[Subagents and nested sessions](docs/features/subagents-and-nested-sessions/spec.md)** | Hand work to a child agent with a fresh context, in the background or in its own git worktree that you review and apply. |
| ⚡ **[Code mode](docs/features/code-mode/spec.md)** | The agent writes one short program that calls many tools in parallel, every call checked like a direct one. |
| 🧠 **[Memory and Scheduler](docs/features/memory-and-scheduler/spec.md)** | Memories by topic across chats, chat recall, incognito chats, and prompts that run on a schedule. |
| 🔍 **[Code intelligence](docs/features/code-intelligence/spec.md)** | Language servers for 21 languages, installed on demand: errors with each edit, definitions and references. |
| 🌿 **[Source control](docs/features/source-control/spec.md)** | Diffs, stage or discard by hunk, a drafted commit message, and a checkpoint for every turn. |
| 💸 **[Usage and cost](docs/features/usage-and-cost/spec.md)** | Tokens, cache hits and cost per reply, model, chat and mate, with a price check against other models. |
| 🔔 **[Notifications](docs/features/notifications/spec.md)** | Smart notices for approvals, questions and finished work, with Do not disturb and quiet hours. |
| 🌐 **[Web search and fetch](docs/features/web-search-and-fetch/spec.md)** | Search that works with any model and needs no key; pages read as Markdown. |

The full list, with the status of each feature, is in the
[feature catalogue](docs/features/README.md).

## Private by design

- **Runs on your machine.** The engine, your chats, mates, memory and usage
  live on your computer. Nothing is sent anywhere except to the model
  providers and services you connect.
- **Your keys, your models.** Credentials stay in an owner-only file and the
  system keychain, never in the app database. Plugins and mates never see a
  key or token.
- **Guard rails everywhere.** Approval modes, a sandbox, project trust,
  per-site browser approvals, per-mate app grants and a daily spending limit
  for mates.

## Download

Download the latest release from
[GitHub Releases](https://github.com/evoelsewhere/evo-harness/releases):
Windows, macOS (Intel and Apple Silicon) and Linux. One installer gives you
Evo Harness and Evo Mates. On Linux, install through the package manager:

```sh
sudo apt install ./Evo*_amd64.deb
```

The release also has `evo`, the same agent in your terminal, as an archive per
system (`evo-cli_*`). Unpack it, put `evo` in a folder on your `PATH`, and run
`evo doctor`. It uses the providers you connected in the app; `evo login`
connects one without it. The app does not update it. On macOS, if the system
refuses to open it: `xattr -d com.apple.quarantine evo`. See
[crates/evo-cli](crates/evo-cli/README.md).

Editors and other apps that speak the Agent Client Protocol, such as Zed and
JetBrains IDEs, can use Evo as their agent with `evo acp`: see
[In an editor](crates/evo-cli/README.md#in-an-editor).

On first launch of the app, connect a model provider in **Settings → Providers**, then
open a folder and start a chat, or open Evo Mates and meet your first mate.

## Run from source

You need Rust (pinned in `rust-toolchain.toml`, MSRV 1.89),
[Bun](https://bun.sh/), the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your
system and, on Windows, [NASM](https://www.nasm.us/) for a clean build.

```sh
git clone https://github.com/evoelsewhere/evo-harness.git
cd evo-harness/apps/desktop
bun install
bun run dev:app      # builds evo-engine, stages it as the sidecar, runs the app
```

Use bun only in `apps/desktop`. `bun run build:app` builds installers for the
current platform. The engine and library crates build and test from the
repository root with `cargo build --workspace` and `cargo test --workspace`.

## Documentation

- [Documentation index](docs/README.md)
- [Architecture (ADD) and decisions (ADRs)](docs/architecture/README.md)
- [Feature catalogue: specs, plans and tasks (Spec-Driven Development)](docs/features/README.md)
- [Desktop UI map and source layout](apps/desktop/README.md)
- [Visual design language](DESIGN.md)
- [Contributor and agent guide](AGENTS.md)

<details>
<summary><b>Architecture at a glance</b></summary>
<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/architecture-dark.png">
  <img src="docs/assets/readme/architecture.png" width="960" alt="Evo architecture: the React UI talks to the Tauri shell over IPC; the shell starts one evo-engine process per chat and relays JSONL to it, and hosts the shared connector pool; the engine works on project folders, saves sessions to local state, calls model providers over HTTPS and reads model data from models.dev." />
</picture>

The engine owns agent behaviour: the agent loop, tools, sessions, compaction,
skills, hooks, memory, model selection and credentials. The shell owns native
features (windows, terminals, files, browser webviews, the MCP connection
pool, plugins, mates) and relays the protocol. Plugins' model calls run in one
more engine process (`evo-engine --mode plugin-ai`) that the shell gates.

```text
crates/         Rust workspace: engine, protocol, agent loop, tools, providers
apps/desktop/   Tauri 2 shell (src-tauri/) and React 19 UI (src/) for both apps
examples/       sample plugins (views; settings, accounts and AI)
scripts/        Office runtime build, README images
docs/           architecture (ADD, ADRs) and feature spec / plan / tasks
```

The crates are released together and depend only on the layers below them:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/crate-layers-dark.png">
  <img src="docs/assets/readme/crate-layers.png" width="960" alt="Evo crate layers, top to bottom: App (evo-engine, apps/desktop/src-tauri); Protocol (evo-protocol, evo-mesh); Runtime (evo-harness, evo-durable, evo-runtime, evo-extensions, evo-plugin-sdk); Agent (evo-agent, evo-tools, evo-worktrees); LLM (evo-ai); Leaf services with no internal dependencies (evo-store, evo-mcp, evo-plugins, evo-hooks, evo-lsp, evo-web, evo-office, evo-telemetry)." />
</picture>

</details>

## Contributing

Issues and pull requests are welcome. Keep changes focused and include the
smallest relevant test run. [AGENTS.md](AGENTS.md) lists the checks for each
layer and the design-document workflow. Report vulnerabilities privately
through GitHub Security Advisories.

## License

Evo is released under the [Apache License 2.0](LICENSE). Parts of the
`evo-*` crates are derived from MIT-licensed upstream work; see
[NOTICE](NOTICE).
