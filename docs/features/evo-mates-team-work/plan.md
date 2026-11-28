# Evo Mates team work (Train 4) — Plan

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Tasks | [tasks.md](tasks.md) |
| Status | Implemented (Gate B, 2026-11-29: owner away, accepted by the product owner) |
| Updated | 2026-11-29 |

## 1. Context and constraints

- Mates' conversations and channels are chats in `evo-store`; their
  transcripts are JSON state files read with `transcripts::read_state`
  (entries with `parentId`, `lanes.main`; channel lines are `custom`
  entries of type `channel`). The roster's search uses `chat_search` (one
  body per chat, refreshed by `chats::refresh_search`).
- The window builds a mate's bubbles from turns (`thread-rows.ts`: keys
  `<prompt entry>:prompt`, `<prompt entry>:reply:N`, `:first:N` for
  heartbeats) and a channel's rows from entries (`channel-rows.ts`: the
  entry id). `openAppLink("message/<chat>/<key>")` opens and flashes one.
- Channel lines that are not deliveries go through RPCs the shell calls on
  the channel's root engine (`channel_post_line`, `channel_post_share`),
  starting it when needed (`board.rs`, `post_line_started`).
- Usage rows (`usage.rs`) carry the chat id; Today's team cost comes from
  `matesApi.today()`.
- Next migration: 0022. Rules: bun only in `apps/desktop`; never
  `tauri dev`; tests on a scratch agent dir; migrations never edited once
  applied; "Evo" in UI and docs.

## 2. Architecture check

| Rule | How this plan keeps it |
| --- | --- |
| Engine owns agent logic | The engine only gains `channel_post_notice` (post a notice entry, like `channel_post_line`). Search, saved items, line cost and shared media are reading and storage: shell and window. |
| Protocol changes together | `channel_post_notice` is added to `rpc/protocol.rs`'s list and called only by the shell. |
| Store owns the schema | `saved_items` in migration 0022 with `saved.rs` functions and tests; downgrade script beside the spec. |
| Window stays pure where it can | Query parsing, shared media, membership diffs, date jumps and the cost label are pure functions with `bun test`. |

## 3. Design

### 3.1 Saved items (FR-1 – FR-3)

```sql
CREATE TABLE saved_items (
    id       TEXT PRIMARY KEY NOT NULL,
    chat_id  TEXT NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
    line     TEXT NOT NULL,          -- bubble key or channel entry id
    thread   TEXT,                   -- the thread's root line, if any
    excerpt  TEXT NOT NULL DEFAULT '',
    author   TEXT NOT NULL,          -- 'you' or a mate id
    said_ms  INTEGER NOT NULL,
    saved_ms INTEGER NOT NULL,
    UNIQUE (chat_id, line)
) STRICT;
CREATE INDEX saved_items_saved ON saved_items (saved_ms);
```

`evo_store::saved`: `save` (upsert, keeps the first `saved_ms`), `remove`,
`list` (newest saved first), `keys_of(chat)`. Shell (`mates/saved.rs`):
`saved_list`, `saved_add`, `saved_remove`, each emitting `mates://saved`.
Window: `saved-store.ts` (list, a set of keys per chat, `toggle`), the ⋯
item in `thread.tsx` and `channel-lines.tsx`, a bookmark mark next to the
time, `saved-page.tsx` and a sidebar row next to Threads (`roster.tsx`).

### 3.2 Search by message (FR-4 – FR-6, FR-8)

- `search-query.ts` (window) parses the box into a `LineQuery` (`words`,
  `phrases`, `from` and `in` as ids, `hasFile`, `hasLink`, `beforeMs`,
  `afterMs`) and errors, with the window's mates and channels and its local
  time; the shell takes that structure (one grammar, no second parser).
- `mates_search_lines(query)`: the database is held only to list mates and
  channels; each chat's messages (`Unit`s with a folded text: Unicode lower
  case, Latin and Vietnamese accents off) are read off the window's thread
  once and kept until the transcript's stamp changes; a generation counter
  stops an older search; `mates_search_warm` reads them when the box gets
  the focus. As built, there is no `chat_search` pre-filter: its body skips
  channel lines (`data`) and `LIKE` folds ASCII only (review of part A,
  #1, #2). The units:
  - a mate chat: walk the main chain; a `user` message (not a heartbeat
    prompt, markup removed) is one unit keyed `<entry>:prompt`, author
    `you`; the assistant texts until the next user message are one unit
    keyed `<prompt entry>:reply:0`, author the mate; `send_file` results
    in the turn and `@path` lines / image blocks in the prompt set
    `has_file`.
  - a channel: `custom` entries of type `channel` with `kind` `message`,
    `handoff`, `share`; the entry id is the key, `author` from the entry,
    `thread` kept for opening, `files` set `has_file`.
  Each unit is filtered by author, date, has, words; the newest 50 are
  returned with a snippet around the first word (as `snippet`).
- Window: `message-hits.tsx` shows the message rows below the conversation
  hits, keyboard selection, the hint row (`search-hints.tsx`), and opens
  with `openAppLink`. `jumpToMessage` gains the fallback of FR-8: a key
  `<entry>:reply:N` not found tries the first `[data-key^="<entry>:reply"]`,
  then `<entry>:first`.

### 3.3 Jump to date (FR-7)

`date-jump.ts`: from the rows' day keys, the set of days with messages and
`targetDay(days, picked)` → the picked day or the next one, or `null` after
the last. `jump-to-date.tsx`: a popover with a month calendar (the app's
`Calendar` if present, else a small grid), days with messages marked; it
scrolls to the `day:` row's message and flashes it. Wired in `find-bar.tsx`
(a button) and the sticky day label (thread.tsx, channel-view.tsx, the
thread panel).

### 3.4 Cost and model (FR-9, FR-10)

- `metaParts` order becomes cost · model · time; `formatCost` gains
  `<$0.001`. A pure `detailsLabel(meta)` in `bubble-style.ts` (tested).
- Shell `mates_line_meta(channel, mate, at)` (`mates/costs.rs`): the
  member's seat chat; read its transcript; group assistant messages into
  pieces split at every user message (a delivery or a mail read mid-turn,
  so a piece matches one line); pick the piece whose last assistant
  message's `timestamp` is ≤ `at` + 5 s and ≥ `at` − 120 s, nearest;
  return `{ model, costUsd, durationMs }` or `null`. The window reads it
  when the tooltip opens (no "(whole turn)": a piece is one line).
- Channel lines: the ⓘ tooltip in `channel-lines.tsx` loads on open.
- Shell `mates_cost_today(place)`: a mate → today's cost over its chats
  (its chat and seats), a channel → its root and seat chats; `usage`
  summary per chat for today (local midnight). Header tooltips in
  `mate-header.tsx` and `channel-header.tsx`.

### 3.5 Membership lines (FR-11, FR-12)

- Engine: `channel_post_notice` { notice, text, author? } → the
  coordinator posts `{ kind: "notice", notice, text, author, at }` with
  `thread: null`; never a line for mates (`lines` skip notices).
- Shell (`mates/membership.rs`): `membership_lines(before, after,
  name_of)` (pure, tested) → lines in the table's order; `channels_update`
  computes them from the channel before and after the save and posts each
  with `post` (starts the engine when it has none, logs a failure).
  Pausing or resuming a mate (`mates_update`, `mates_pause_all`) posts in
  each channel the mate is in, only when its state changed.
- Window: notices already render as centred lines (no icon per kind); a
  membership line starts a day (`MEMBERSHIP` in `channel-rows.ts`).

### 3.6 Add a mate to this conversation (FR-13, FR-14)

- Shell `channels_from_chat(mate, others, last)`: create the channel (name
  from `channel_name(mates, existing)`, pure, tested), write its role, read
  the mate's transcript for the last N user/assistant units (the search
  reader of 3.2), build the share text (pure `context_share`, ≤ 4,000
  characters, cut at a message), record the share (`mate_shares`, from the
  direct chat to the channel) and post it with `channel_post_share`
  (by `you`, from `your chat with Writer`), starting the engine. Returns
  the channel.
- Window: `add-mate-dialog.tsx` (picker, stepper, Create channel; one
  `AddMateHost` per window opened with `openAddMate`), entries in the mate's
  ⋯ menu (`roster.tsx`, shared by the header and the roster row) and the
  Overview's Channels card; opens the channel.
- As built: the coordinator's `post_share` names the person's share "You"
  in the window and "The person" to mates (merged with part B).

### 3.7 Shared in this conversation (FR-15, FR-16)

- `shared-media.ts` (pure, tested): `sharedOfTurns(turns, mateName)` and
  `sharedOfEntries(entries, names)` → `{ photos, files, links }`, each item
  `{ path | url, name, who, at, key }`, newest first. Pictures: the
  person's image attachments and `@path` pictures, `picturesOf`,
  `sentFilesOf` pictures; files: the rest of `sentFilesOf` and the
  person's `@path` files; links: `https?://` in prose (not code), one per
  message.
- `shared-view.tsx`: the four parts with counts; Photos uses `Thumb` and
  the preview; Files uses `FileChip`; Links opens externally. Profile tab
  `files` → label Shared (id kept, so saved tabs still open it); channel
  ⋯ menu → `shared-dialog.tsx`.

## 4. Testing

- Store: `saved.rs` (upsert, cascade, order); migration test (0022 applies).
- Shell: `parse_query` cases, the transcript reader on a fixture state
  (mate and channel), filters, `membership_lines`, `channel_name`,
  `context_share`, `line_meta` turn pick.
- Engine: `channel_post_notice` posts a notice the coordinator does not
  deliver.
- Window: `search-query.test.ts`, `date-jump.test.ts`, `shared-media.test.ts`,
  `bubble-style.test.ts` (details label), saved toggle logic.
- Shots (fake IPC, `scripts/readme-shots`): saved page, search with
  filters and hints, jump-to-date calendar, line cost tooltip, membership
  lines, add-a-mate dialog, the new channel, Shared (Photos, Files, Links)
  in the profile and the channel; 1440/1000/720, light and dark, `--scan`.

## 5. Risks

| Risk | Answer |
| --- | --- |
| Search slow on big transcripts | `chat_search` narrows by words first; `in:` narrows the chats; results capped at 50; measured on a generated 10,000-message fixture (NFR-1) |
| A reply's key differs from the bubble the window draws (text split) | FR-8 fallback to the turn's first reply bubble |
| Line cost picks a neighbouring turn | 2-minute window, nearest ending turn; "(whole turn)" says the cost is the turn's |
| Membership lines while a job runs | Notices post like board lines (outside the job: `thread: null`); never delivered |
| Picture data URLs in old turns are large | Photos shows thumbnails lazily (`loading="lazy"`), windowed past 200 |
