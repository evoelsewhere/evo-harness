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

- [ ] T1 [FR-2, NFR-2] Migration 0022 `saved_items`, `crates/evo-store/src/saved.rs` with tests; `downgrade-0022.py` tested on a scratch copy
- [ ] T2 [FR-1 – FR-3] Shell `saved_list` / `saved_add` / `saved_remove` and `mates://saved` — `src-tauri/src/mates/saved.rs`, `lib.rs`; window `stores/saved-store.ts`, ⋯ Save for later and the mark in `thread.tsx`, `channel-lines.tsx`; `saved-page.tsx`, sidebar row
- [ ] T3 [FR-5] Tests first: query grammar in the window (`search-query.test.ts`) and the shell (`parse_query`)
- [ ] T4 [FR-4, FR-5] Shell `mates_search_lines`: transcript reader for mates and channels, filters, snippets, cap — `src-tauri/src/mates/search.rs` with fixture tests
- [ ] T5 [FR-4, FR-6, FR-8] Message rows, hints and keyboard in `message-hits.tsx`; `jumpToMessage` fallback
- [ ] T6 [FR-7] `date-jump.ts` with tests; `jump-to-date.tsx` in the find bar and on the day label (conversation, channel, thread)
- [ ] T7 [NFR-3, NFR-4] Fake IPC (saved, search lines); shots of Saved, search, hints, calendar at 1440/1000/720, light and dark, `--scan`

## Part B — who did what (merge on its own)

Done when: cost on every reply and on headers; membership lines.

- [ ] T8 [FR-9] `detailsLabel` with tests (cost first, `<$0.001`); `mates_line_meta` with a fixture test; channel line ⓘ
- [ ] T9 [FR-10] `mates_cost_today`; header tooltips (mate, channel)
- [ ] T10 [FR-11, FR-12] Engine `channel_post_notice` with a test; shell `membership_lines` with tests, posting from `channels_update` and pause/resume
- [ ] T11 [NFR-4] Shots of the line tooltip, header tooltip and membership lines

## Part C — bring a mate in (merge on its own)

Done when: Add a mate makes the channel with its context line; Shared shows
photos, files and links.

- [ ] T12 [FR-13, FR-14] `channel_name`, `context_share` with tests; `channels_from_chat`; `add-mate-dialog.tsx`, menu entries
- [ ] T13 [FR-15, FR-16] `shared-media.ts` with tests; `shared-view.tsx` in the profile (Shared tab) and the channel's Shared dialog
- [ ] T14 [NFR-4] Shots of the dialog, the new channel and Shared in both places

## Checks

| Check | How | Result |
| --- | --- | --- |
| Gate A | spec accepted | Accepted by the product owner (owner away), 2026-11-29 |
| Gate B | plan and tasks accepted | Accepted by the product owner (owner away), 2026-11-29 |
