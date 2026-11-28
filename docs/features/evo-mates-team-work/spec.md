# Evo Mates team work (Train 4) — Spec

| | |
| --- | --- |
| Status | Implemented (Gate A, 2026-11-29: owner away, accepted by the product owner) |
| Area | desktop UI, desktop shell, engine (channel RPC), `evo-store` |
| Created | 2026-11-29 |
| Updated | 2026-11-29 |
| Plan | [plan.md](plan.md) |
| Tasks | [tasks.md](tasks.md) |
| Research | [research.md](research.md) |
| Related | [Evo Mates](../evo-mates/spec.md), [messaging basics](../evo-mates-messaging/spec.md), [threads, board and linked conversations](../evo-mates-threads-board/spec.md), [PO backlog](../evo-mates/po-backlog-2026-11-29.md) (Train 4, T3 – T8) |

## 1. Summary

With threads and a board in place, the person works with a team of mates
across many conversations. Four things are still hard: finding one message
again, keeping the ones that matter, seeing what a reply cost and who
changed a channel, and widening a direct chat into a team. This train adds
saved messages, search by message with filters and a jump to a date (part
**A, find and keep**: FR-1 – FR-8); cost and model on every reply and the
day's cost on the header, and membership lines in channels (part **B, who
did what**: FR-9 – FR-12); adding a mate to a conversation and the shared
photos, files and links of a conversation (part **C, bring a mate in**:
FR-13 – FR-16). Each part merges on its own.

## 2. Scope

### 2.1 Goals

- Save any message (a mate's conversation, a channel, a thread) and find it
  again on a Saved page, after a restart too.
- Search by message, narrowed with `from:`, `in:`, `has:file`, `has:link`,
  `before:` and `after:`; open a result at the message.
- Jump to a date in a conversation or channel.
- See a reply's cost and model on hover, in a mate's conversation and in a
  channel; see the day's cost on the header.
- See who joined, left, became the lead, and what changed, in the channel.
- Turn a direct chat into a channel with another mate, carrying the last
  messages as context.
- See a conversation's photos, files and links in one place.

### 2.2 Non-goals

- Reminders, statuses or folders on saved items (Later).
- A full-text index with ranking; fuzzy search; search in Evo Harness's
  chats (evo-mates FR-76 keeps them out).
- Cost on the person's own messages, or of the channel's router per line.
- The channel brief (backlog T2): not in this train.
- Changing a direct conversation into a group (it stays one mate and the
  person, evo-mates FR-50): adding a mate makes a new channel.

## 3. Users and scenarios

- **S1** — The person saved Writer's outline on Monday; on Thursday they
  open Saved, click it, and the conversation opens scrolled to the outline.
- **S2** — The person types `from:Writer has:file` and sees only Writer's
  messages that carry a file, each with where and when; Enter opens the
  first.
- **S3** — In a long channel the person picks 12 November in Jump to date
  and lands on that day's first line.
- **S4** — The person hovers Analyst's line in a channel: "$0.004 · model ·
  12 s". The channel's header tooltip says "Today $0.31".
- **S5** — The person adds Analyst to #launch: the channel shows "Analyst
  joined". They make Planner the lead: "Planner is now the lead".
- **S6** — In a chat with Writer the person chooses Add a mate, picks
  Analyst: a new channel "Writer & Analyst" opens with "Started from your
  chat with Writer" and the last ten messages as a share card.
- **S7** — The person opens Writer's profile, Shared › Photos: the picture
  they sent last week is there; Links lists the pages Writer cited.

## 4. Requirements

### Part A — find and keep

**FR-1 Save a message.** Every message bubble in a mate's conversation and
every line in a channel or thread has **Save for later** in its hover bar
(and, in a mate's conversation, its right-click menu); **Remove from saved**
once saved. A saved message shows a bookmark mark (beside the bubble in a
conversation, "Saved" under a channel line). Saving needs no other step. A
reply still being written can be saved once its turn is saved.

**FR-2 What a saved item keeps.** The conversation (its chat), the
message's key in the window (the bubble key or the channel entry id), an
excerpt (at most 200 characters, plain text), its author (`you`, or the
mate's id), when it was said and when it was saved. Saving the same message
twice is one item. Items are kept in the app database (`saved_items`,
migration 0022), survive a restart and go away with their conversation.

**FR-3 Saved page.** A **Saved** row in the sidebar (under Threads) opens a
page listing every saved item, newest saved first: the author's face and
name, the place (`#channel`, a mate's name, "Thread in #channel"), the
excerpt, when it was said. A box filters by the excerpt's words; ✕ on a row
removes it; a click opens the message (FR-8 behaviour: the conversation or
thread opens scrolled to it and the message flashes). A message no longer
there says so ("That message is not here any more"); the person removes it
from Saved. The empty page says how to save. A mate's conversation shows as
"with Rio".

**FR-4 Search by message.** The roster's search lists **messages** under the
conversations it already finds: each with the author's face, the author, the
place, a snippet with the words marked, and the time. At most 50, newest
first. Up/Down move, Enter opens the selected one at the message. Searched:
the person's and the mates' words in mates' conversations; channel and
thread lines (members', the person's, shares). Not searched: tool output,
hidden markup, heartbeat prompts, Evo Harness's chats, incognito chats.
Message results replace the earlier one-row-per-conversation hits; with a
filter in the box, only messages show (no mate or channel lists). The box
lives in the full sidebar: a window narrow enough to fold the sidebar to a
rail has the quick switcher instead (Later: filters there).

**FR-5 Filters.** Typed into the same box, any order, combined with AND:

| Filter | Keeps messages |
| --- | --- |
| `from:Writer` / `from:me` | by that mate (name, case-insensitive, a prefix of one word is enough when it names one mate) or by the person (`me`, `you`) |
| `in:Writer` / `in:#launch` | in that mate's own conversation / in that channel (and its threads) |
| `has:file` | with a file or picture: the person's attachments, a mate's `send_file`, a channel line's files, a share's files |
| `has:link` | with a web link (`http://` or `https://`) |
| `before:2026-11-20` / `after:2026-11-01` | said before that day / on or after that day (local time); also `before:today`, `after:yesterday` |

Remaining words must all appear, matched without case or accents
(`da gui` and `đã` find "Đã gửi"); a quoted phrase must appear as written,
case and accents aside. An exact mate or channel name wins over the start
of another's (`in:design` is the channel "design", not "Designer Dan"). A filter with an unknown name or value ("from:Nobody")
says so under the box ("No mate called Nobody") and returns nothing rather
than ignoring it. Filters alone (no words) list the newest matching messages.

**FR-6 Filter hints.** While the box is focused and empty, or the last word
ends in `:`, a hint row lists the filters; after `from:` or `in:` it lists
matching mates and channels; choosing one completes the word. Hints are
keyboard reachable (Tab completes the first).

**FR-7 Jump to date.** A conversation's and a channel's find bar has a
**Jump to date** button (calendar icon); the sticky day label is a button
too. It opens a month calendar (Monday first) where days with messages are
marked; picking a day scrolls to that day's first message, or the next day
that has one (saying "Nothing on 12 Nov; showing 13 Nov."). Days after the
last message are disabled. A thread panel has no day labels: not there.

**FR-8 Opening a message.** Saved items and search results open with
`message/<chat>/<key>` (threads-board FR-17): the conversation opens (or
the thread, for a thread line), scrolls the message into view and flashes
it. In a mate's conversation, a key of a turn's reply opens the reply even
when the reply's text was split differently (the turn's first reply bubble
is the fallback).

### Part B — who did what

**FR-9 Cost and model on hover, everywhere.** A mate's reply shows its
details in the hover bar's ⓘ tooltip: cost first, then model, then time —
"$0.004 · model · 12 s" — in its own conversation (reordering today's
"model · time · cost") and on a member's line in a channel or thread. A
channel line's details are its seat turn's: the shell finds the turn in the
member's seat chat that ended at or just before the line (2 minutes before
to 5 seconds after) and sums its assistant messages' cost. The seat's work
is split at every message it was given (a delivery, or a mail it read
mid-turn), as the report splits into lines, so each line has its own piece.
The details load when the ⓘ tooltip opens; when nothing is found it says
"No cost recorded for this line". Cost under $0.001 shows "<$0.001"; no
cost recorded (a local model) shows the model only.

**FR-10 The day's cost on the header.** Hovering a mate's header face and
name shows "Today $0.42" (the mate's cost today since local midnight, as
Today counts it); a
channel header's name shows "Today $0.31 in #launch" (the channel's chats:
its router and its members' seats). Updated when the tooltip opens, never
polled. No tooltip line when the cost is zero.

**FR-11 Membership lines.** When the person changes a channel, the channel
shows a centred line, never delivered to mates and never notifying:

| Change | Line |
| --- | --- |
| A mate added | "Analyst joined" |
| A mate removed | "Analyst left" |
| Lead set / changed / removed | "Planner is now the lead" / "No lead now" |
| Reply rule changed | "Replies: the lead answers" (the rule's words, RULES in channel settings) |
| Name changed | "Renamed to #launch-v2" |
| A member paused / resumed | "Writer is paused" / "Writer resumed" (in every channel the mate is in) |

Several changes in one save give one line each, in the order of the table.
The lines are `notice` entries (`notice`: `member_joined`, `member_left`,
`lead_changed`, `rule_changed`, `renamed`, `member_paused`,
`member_resumed`) with the mate's id as `author` where there is one. The
rule reads "Replies: Evo picks who answers", "Replies: the lead answers",
"Replies: every mate answers" or "Replies: only mates you @mention". Pause
all and resume all post a line for each mate whose state changed. A
membership line starts its day like a message does.

**FR-12 Lines when the channel's engine is not running.** A change while
the channel has no engine starts it (as board lines do) and posts the
lines; a failure to post is logged, never shown as an error on the save.

### Part C — bring a mate in

**FR-13 Add a mate to this conversation.** A mate's ⋯ menu (in its header
and its roster row) and the profile's Overview (beside Channels) have
**Add a mate…**. It opens a picker of the other
visible mates (search, several may be chosen) with **Bring the last 10
messages** (on by default; 0 – 30, a small stepper) and **Create channel**.
The channel is named "Writer & Analyst" (three or more: "Writer, Analyst &
Kai"; the first free name, `free_name`), members this mate and the chosen,
no lead, the default reply rule, no folder. It opens at once with the
composer focused.

**FR-14 Where it came from.** The new channel's first line is a share card
"Started from your chat with Writer" carrying the last N messages (the
person's and the mate's words, oldest first, each "You: …" / "Writer: …",
at most 4,000 characters in all, cut at a message), with a link back to the
direct chat (threads-board FR-16, FR-17). Mates read it as information: it
wakes nobody. With "Bring the last messages" off, the card says only
"Started from your chat with Writer". The direct chat's Linked list shows
the share.

**FR-15 Shared in this conversation.** The mate profile's **Files** tab
becomes **Shared**, with four parts: **Photos** (a grid of pictures the
person sent and pictures the mate sent or showed, newest first, a click
opens the preview), **Files** (files sent either way: name, size when
known, who, when; click opens; Show in folder), **Links** (web links in
either side's words: domain, the link, who, when; click opens in the
browser) and **Folder** (today's list of the mate's folder). A channel has
the same Photos, Files and Links (no Folder) in a **Shared in this channel**
dialog from its ⋯ menu, over its lines and threads: the person's
attachments, files given with shares and hand-offs, and links in lines and
shares (a file a mate's line only names is not listed). The profile's tab
keeps its id, so a saved tab still opens it. Each part says when it is
empty.

**FR-16 Counting.** Each part's tab shows its count. A picture or file sent
twice is listed twice (each time it was sent); a link said twice in one
message once.

### Non-functional

**NFR-1 Speed.** Search answers within 300 ms for 50 conversations and
10,000 messages on a typical laptop (reading the transcripts off the
window's thread); typing waits 200 ms after the last key (as today). Shared
media and Saved render 500 items without a stall (lists are windowed past
200).

**NFR-2 Data.** Migration 0022 only adds `saved_items`; a downgrade script
(`downgrade-0022.py`) takes a database back to 21, tested on a scratch
copy. Nothing new leaves the machine.

**NFR-3 Accessibility.** Every new control has a name; the calendar, hints,
results and Saved rows are keyboard reachable; membership lines are read
as status text.

**NFR-4 Looks.** Shots of every new view at 1440, 1000 and 720 px, light and
dark, with `--scan` empty (no clipped text, overlaps or overflow).

**NFR-5 Words.** "Evo" in the UI; no other product's name in code, UI or
docs.

## 5. Acceptance

| # | Given / when / then | FR |
| --- | --- | --- |
| A1 | Given a saved message, when Evo restarts and the person opens Saved and clicks it, then its conversation opens scrolled to it and it flashes | FR-1 – FR-3, FR-8 |
| A2 | Given Writer sent a file and Kai sent a file, when the person searches `from:Writer has:file`, then only Writer's messages with files are listed | FR-4, FR-5 |
| A3 | `from:Nobody` says "No mate called Nobody" and lists nothing | FR-5 |
| A4 | Jump to date on a day without messages lands on the next day with one and says so | FR-7 |
| A5 | Hovering a reply in a mate's conversation, and a member's line in a channel, shows "$… · model" | FR-9 |
| A6 | The channel header's tooltip shows today's cost for the channel | FR-10 |
| A7 | Adding Analyst to a channel shows "Analyst joined"; making Planner the lead shows "Planner is now the lead" | FR-11 |
| A8 | Add a mate from a chat with Writer opens a new channel whose first line is "Started from your chat with Writer" with the last messages | FR-13, FR-14 |
| A9 | A picture sent last week is in the profile's Shared › Photos | FR-15 |

## 6. Decisions and later

- **D1** Saved items keep a window key, not a transcript copy: if the
  message goes (unsend, a deleted thread) the item says so (FR-3).
- **D2** Search reads transcripts on each query; an index is Later if
  NFR-1 is missed on real data.
- **Later:** reminders on saved items; `during:` and `on:`; search in a
  channel's board cards; per-line cost of the router; shared media across
  all conversations on the Files page.

## History

- 2026-11-29 — Written from the backlog's Train 4 (T3 – T8) on the product
  owner's instruction; Gate A accepted by the product owner (owner away).
- 2026-11-29 — Product owner review of part A: channel lines found by
  words (the per-chat body skipped them); words fold case and accents in
  Rust; greeting prompts and silent replies never results; `has:file`
  counts attachments, never `@mentions`; each chat read once until it
  changes, a newer search stops an older one, the box warms the reading on
  focus; a hit or date older than the 2,000 loaded messages loads the rest;
  Enter waits for the current results; saved lines follow Edit and Try
  again; deleted-for-me messages are no results; a thread line opens its
  thread at once; Tab in an empty box moves on, hints take the focus.
- 2026-11-29 — Product owner e2e: the shell's channel calls (share cards,
  membership lines, board lines, reaction answers) were refused by the
  engine's payload check; they pass it now, and a test keeps every
  advertised command parseable. A new channel from a chat opens at once.
- 2026-11-29 — Built in three parts (A 14175934, B 03b30ae1, C); the
  deviations found while building are written into FR-1, FR-3, FR-4, FR-7,
  FR-9, FR-11, FR-13 and FR-15.
