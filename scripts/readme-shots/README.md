# README screenshots

## Real-app screenshots (the repository README)

The screenshots in the repository README are the real app at work, not
sample data: `harness-{light,dark}.png`, `mates-channel-{light,dark}.png`,
`mates-{today,checkin,working,retro}-light.png` and
`connected-apps-light.png` in `docs/assets/readme/`. They were taken from a
debug build running beside the installed app, on a scratch data folder with
no personal chats, with a real model:

1. Build a copy with its own identifier (`TAURI_CONFIG='{"identifier":"com.evoelsewhere.evo.e2e"}' cargo build`
   in `apps/desktop/src-tauri`, after `bun run engine:sidecar`), start
   `bun run dev` in `apps/desktop`, and run
   `src-tauri/target/debug/evo-desktop.exe` with
   `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333` and
   `EVO_CODING_AGENT_DIR` set to the scratch folder.
2. Evo Harness: a small TypeScript project (`pulse`, an uptime checker) and a
   real request ("add a retry with exponential backoff to checkSite … add
   tests and run them"), then `check.ts` opened in Files.
3. Evo Mates: the built-in **Launch room** and **Personal office** teams, a
   real launch request in the Launch room, and a morning-brief request to
   the Assistant.
4. Each window captured over the DevTools protocol
   (`Page.captureScreenshot` with a 1680×1000 or 1440×920 viewport at 2x).
   The window's see-through backdrop is filled with `#f7f7f7` (light) or
   `#141414` (dark), the colours the window shows.

Then `render_banner.py` builds `banner-{light,dark}.png` from `banner.html`.
Delete the scratch folder and `%APPDATA%\com.evoelsewhere.evo.e2e`
afterwards, and rebuild without the identifier override.

## Sample-data screenshots

The scripts below render the UI with sample data for design work (Evo Mates
UI v2 views at many widths). The sample data lives only here. The desktop
app always talks to a real `evo-engine`; these scripts load its UI in a
separate Chromium with a fake Tauri IPC instead of opening the app.

| File | What it does |
| --- | --- |
| `mock-tauri.js` | Fake Tauri IPC and engine: two workspaces, a few chats, and one chat replayed from canned messages (grep, read, edit with a diff, `cargo test`); for Evo Mates, five mates with Evo's own faces, a Launch room channel (a request, who answers it, hand-offs, replies and a retro card) and a mate's chat with a "Learned" line. |
| `mock-fs.js` | A small fake repository for the Files tool: `crates/evo-web/src/fetch.rs` with its committed version for the git gutter. |
| `capture_app.py` | Opens the UI, unfolds the turn, opens `fetch.rs` and saves `app-light.png` / `app-dark.png`; then opens `mates.html` on the Launch room and saves `mates-light.png` / `mates-dark.png` (sample data; the README now uses real-app screenshots). |
| `mock-mates-v2.js` | Loaded after `mock-tauri.js` by `mates_v2_shots.py`: every state Evo Mates UI v2 shows — a mate working, one waiting on an approval, unread rows, a paused mate, a three-day conversation with steps, a reply quote and a long message, files, Today's data and gallery roles. |
| `mates_v2_shots.py` | Screenshots of Evo Mates UI v2 views (`--views today,mate,profile,channel,members,switcher,shortcuts,find,files,gallery,waiting`) at the widths and themes given, with `--scan` listing any box that scrolls sideways ([evo-mates-ui-v2](../../docs/features/evo-mates-ui-v2/tasks.md) T26). |
| `render_banner.py` | Renders `docs/assets/readme/banner.html` to `banner-light.png` / `banner-dark.png`. |

## Requirements

- Python 3.12+ with [Playwright](https://playwright.dev/python/) and its
  Chromium (`python -m playwright install chromium`)
- The desktop app's Vite dev server: `bun run dev` in `apps/desktop`
  (port 1420)
- Internet access for Geist from Google Fonts in the banner

## Run

```sh
python scripts/readme-shots/render_banner.py
```

`capture_app.py` prints any IPC command the fake answered with `null`. When the
UI starts calling a new command and the capture looks wrong, add a handler for
it in `mock-tauri.js` (or `mock-fs.js` for files and git).

To change what the chat shows, edit `MESSAGES` in `mock-tauri.js`; the edited
file's contents are in `mock-fs.js`. The channel is `CHANNEL_ENTRIES` (the
entries its coordinator writes), the mates `MATES` and `CHANNELS`. To change the banner text or layout, edit
`banner.html` and run `render_banner.py` only.
