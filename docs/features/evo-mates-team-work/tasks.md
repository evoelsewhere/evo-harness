# Evo Mates team work (Train 4) — Tasks

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Plan | [plan.md](plan.md) |
| Updated | 2026-11-29 |

Paths under `apps/desktop/src/` unless they start with `src-tauri/`,
`crates/` or `docs/`.

## Part A — find and keep (merge on its own)

Done when: saving, Saved, search with filters and jump to date work; tests
and shots pass.

- [x] T1 [FR-2, NFR-2] Migration 0022 `saved_items`, `crates/evo-store/src/saved.rs` with tests; `downgrade-0022.py` tested on a scratch copy
- [x] T2 [FR-1 – FR-3] Shell `saved_list` / `saved_add` / `saved_remove` and `mates://saved` — `src-tauri/src/mates/saved.rs`, `lib.rs`; window `stores/saved-store.ts`, Save for later in the hover bar and the mark in `thread.tsx`, `channel-lines.tsx`; `saved-page.tsx`, sidebar row
- [x] T3 [FR-5] Tests first: query grammar in the window (`search-query.test.ts`); the shell takes the parsed query (plan 3.2)
- [x] T4 [FR-4, FR-5] Shell `mates_search_lines`: transcript reader for mates and channels, filters, snippets, cap — `src-tauri/src/mates/search.rs` with fixture tests
- [x] T5 [FR-4, FR-6, FR-8] Message rows, hints and keyboard in `message-hits.tsx`; `jumpToMessage` fallback
- [x] T6 [FR-7] `date-jump.ts` with tests; `jump-to-date.tsx` in the find bar and on the day label (conversation, channel)
- [x] T7 [NFR-3, NFR-4] Fake IPC (saved, search lines); shots of Saved, search, hints, calendar at 1440/1000/720, light and dark, `--scan`

## Part B — who did what (merge on its own)

Done when: cost on every reply and on headers; membership lines.

- [x] T8 [FR-9] `detailsLabel` with tests (cost first, `<$0.001`); `mates_line_meta` with a fixture test; channel line ⓘ
- [x] T9 [FR-10] `mates_cost_today`; header tooltips (mate, channel)
- [x] T10 [FR-11, FR-12] Engine `channel_post_notice` with a test; shell `membership_lines` with tests, posting from `channels_update` and pause/resume
- [x] T11 [NFR-4] Shots of the line tooltip, header tooltip and membership lines

## Part C — bring a mate in (merge on its own)

Done when: Add a mate makes the channel with its context line; Shared shows
photos, files and links.

- [x] T12 [FR-13, FR-14] `channel_name`, `context_share` with tests; `channels_from_chat`; `add-mate-dialog.tsx`, menu entries
- [x] T13 [FR-15, FR-16] `shared-media.ts` with tests; `shared-view.tsx` in the profile (Shared tab) and the channel's Shared dialog
- [x] T14 [NFR-4] Shots of the dialog, the new channel and Shared in both places

## Checks

| Check | How | Result |
| --- | --- | --- |
| Gate A | spec accepted | Accepted by the product owner (owner away), 2026-11-29 |
| Gate B | plan and tasks accepted | Accepted by the product owner (owner away), 2026-11-29 |
| Part A store | `cargo test -p evo-store` (saved: one item per message, excerpt, cascade); `downgrade-0022.py` dry run, refusal with a `-wal`, apply, integrity on a scratch copy | passed (2026-11-29) |
| Part A shell | `bun run test:shell` 880 pass (search: a mate's conversation as prompts and replies, a channel's lines and shares, filters, markup and snippets); clippy clean on the new files | passed (2026-11-29) |
| Part A window | typecheck; `bun test` 567 pass (`search-query.test.ts`, `date-jump.test.ts`) | passed (2026-11-29) |
| Part A shots | saved, search, search-hints, jump-date, saved-line, channel, mate at 1440/1000/720, light and dark, `--scan` empty; at 720 the sidebar is a rail, so search shows there through the quick switcher only | passed (2026-11-29) |
| NFR-1 speed | `search_speed` (ignored test): 50 conversations, 10,000 messages, 3 tool calls of 2 KB each per turn; debug build: first search 1.30 s (reads and folds every transcript), next search 71 ms; the box warms the reading on focus, so a person's first search is the next one | passed for later searches (2026-11-29); the first, cold read is over 300 ms in a debug build, release not measured |
| Real app | saving, search and jump to date in the running app | not run |
| Part B window | typecheck; `bun test` 567 pass (`bubble-style.test.ts`: cost first, `<$0.001`, the day's cost; `channel-rows.test.ts`: a membership line starts its day) | passed (2026-11-29) |
| Part B shell | `bun run test:shell` 882 pass (`costs.rs`: a line gets the piece of work that wrote it; `membership.rs`: each change is one line in order); clippy clean on the changed files | passed (2026-11-29) |
| Part B engine | `cargo test -p evo-engine` 1053 passed with the 2 known failures (external transport, office creator); `a_membership_line_is_a_notice_mates_never_read`; fmt | passed (2026-11-29) |
| Part B shots | line-cost, header-cost, membership at 1440/1000/720, light and dark, `--scan` empty | passed (2026-11-29) |
| Part B real app | cost of a real seat turn on hover; lines after a real save | not run |
| Part C window | typecheck; `bun test` 570 pass (`shared-media.test.ts`: a picture sent last week is in Photos, files and links both ways, a channel's lines, shares and hand-offs) | passed (2026-11-29) |
| Part C shell | `bun run test:shell` 884 pass (`from_chat.rs`: names join and stay free, context oldest first and cut at a message); clippy clean on the new file | passed (2026-11-29) |
| Part C shots | add-mate, shared-profile, shared-links, shared-channel at 1440/1000/720, light and dark, `--scan` empty; the new channel's "Started from" card is not shot (the fake shell does not make a channel) | passed (2026-11-29) |
| Part C real app | Add a mate making the channel and its first line; Shared over a real conversation | not run |
| Review A #1 – #6 | Shell `search::tests` 6 pass, from transcript files through the whole search (channel line by word, `đã GỬI` finds "Đã gửi", greeting and `NOTHING_TO_SAY` left out, `@Writer` no file, an older search stopped), `hidden_prompts_match_the_window` reads `hidden-prompts.ts`; store `an_edited_turn_carries_its_saved_lines`; saved commands async | passed (2026-11-29) |
| Review A #7 – #10 | `loadEarlier` (all saved messages) when a hit, a saved message or a date is older than the 2,000 loaded; Enter waits for the current results; saved lines follow Edit and Try again (`saved_rekey`); deleted-for-me no results; thread lines open their thread; Tab, hint focus and exact `in:` names (`search-query.test.ts`); `hidden-prompts.test.ts` | passed (2026-11-29); `loadEarlier` and Enter not run in the real app |
| Review A minor | the NUL character in `channel-view.tsx` is `\u0000`; `downgrade-0022.py` refuses a path that is not a file | passed (2026-11-29) |
| Checks after review A | typecheck; `bun test` 572 pass; `bun run test:shell` 886 pass; clippy clean on the changed files; fmt | passed (2026-11-29) |
| E2E fix: channel calls | Every shell → engine channel call was refused as "invalid command payload" (no `Request` variant): `channel_line`, `channel_post_line`, `channel_post_share`, `channel_post_notice`, `channel_open_question`, `channel_mate_reacted`, and `set_limits` too. Variants added; `every_advertised_command_has_a_request_variant` fails CI for a listed command without one; `the_shells_channel_calls_pass_payload_validation` (the shell's payloads); `production_channel_calls_pass_the_payload_check` through the real dispatch; `cargo test -p evo-engine` 1056 passed with the 2 known failures | passed (2026-11-29); Add a mate, membership lines and reaction answers not re-run in the real app |
| E2E fix: Opening… | `channels_from_chat` returns the channel at once and posts its first line in the background | passed by review (2026-11-29); not run in the real app |
| E2E minor | Search and Saved snippets plain (`plainSnippet`, a cut `**` too); the person's face is an icon, so a hit reads "You" once; `bun test` 573 pass; `bun run test:shell` 886 pass | passed (2026-11-29) |
| E2E fix: new channel stuck on Opening | Root cause: a channel made a moment ago is not in the window's chat list, and `selectSession` skips a chat the list lacks; `createChannel` read the list first, Add a mate did not. `openChannel` now reads the list when it lacks the chat (every path: Add a mate, teams); `mates-store.test.ts` "opening a new channel" | passed (2026-11-29); real app not re-run |
| E2E fix: brief in the card | What the app adds to a prompt (`<hook-context>` with the recent-work brief, a tab's note, an expanded skill) goes wherever the person's prompt is shown or reused: one list in `lib/injected-blocks.ts` (restored chats, `parsePrompt`: quotes, forwards, shares, Saved) and `INJECTED_BLOCKS` in `search.rs` (search, snippets, the "Started from" card), a test reads the window's list; `injected-blocks.test.ts`, `injected_blocks_never_read_as_the_persons_words`; side panel bundle rebuilt; `bun test` 575 pass; `bun run test:shell` 887 pass | passed (2026-11-29) |
