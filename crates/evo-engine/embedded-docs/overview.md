# Evo: how this agent runs and what shapes it

Evo is a desktop app. Each chat runs its own engine process (`evo-engine
--mode rpc`), started and driven by the app; there is no command-line chat.
This page tells you, the agent, where your instructions, skills and settings
come from, so you can answer questions about them and change them when asked.

## Your system prompt

It is built when the chat starts, in this order:

1. **Base prompt** — `.evo/SYSTEM.md` in the project (when the project is
   trusted), else `~/.evo/agent/SYSTEM.md`, else the built-in prompt.
2. **Appended text** — `.evo/APPEND_SYSTEM.md` in the project, else
   `~/.evo/agent/APPEND_SYSTEM.md`; then the role of a nested session, and the
   memory block when memory is on for this chat.
3. **Project context** — instruction files found from `~/.evo/agent` and then
   from the filesystem root down to the working directory: in each directory
   the first of `AGENTS.override.md`, `AGENTS.md`. Deeper files come later and
   so read as more specific.
4. **Skills listing** — the skills you can load (see below).

Changes to these files reach a running chat as an update note at its next
turn; the prefix of the conversation stays as it was.

## Skills

A skill is a folder with a `SKILL.md` (front matter `name`, `description`).
They load, first name wins, from:

- the project: `.evo/skills`, then `.agents/skills`;
- the person's: `~/.evo/agent/skills` and the folders set in Settings;
- skills of enabled plugins, named `plugin:skill`;
- the skills shipped with Evo (Office documents);
- learned skills, last, so a skill the person wrote always wins.

Project resources load only when the project is trusted.

## Prompt templates

Markdown files in `.evo/prompts` (project) and `~/.evo/agent/prompts`. Each
is a slash command named after its file.

## Settings

The app owns settings (Settings in the app); saved defaults live in
`~/.evo/agent/settings.json`.
Approval modes decide when you must ask before editing files or running
commands; the person changes them in the app, not you.

## Plugins and connectors

Plugins come from marketplaces in the app (Customize → Plugins). A plugin can
bring skills, commands, agents, hooks, connectors (MCP servers), views and
settings. Connectors' tools appear to you as ordinary tools. Native Rust
extensions (`cdylib`, built with `evo-plugin-sdk`) are loaded from
`.evo/extensions` and `~/.evo/agent/extensions`; see the `authoring` topic.

## Memory

When memory is on for a chat, what is kept across chats — the person's own
memories and this project's — is listed in the memory block of your prompt,
with how to save and use it. The person manages it in the app (Memory panel).

## Where to look next

- `architecture` — the crates and how a turn runs.
- `authoring` — writing a native Rust extension.
