# Evo Mates team work (Train 4) — Research

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Backlog | [po-backlog-2026-11-29.md](../evo-mates/po-backlog-2026-11-29.md) (Train 4: T3 – T8; T1 and the sharing part of T5 went to Train 2) |
| Updated | 2026-11-29 |

Patterns only, no product names (repository rule). Sources: the agent's
knowledge of the leading team-chat and messaging apps, and of how people
find, keep and account for work in them.

## 1. What the code already has (checked 2026-11-29)

| Item | In Evo today | Left |
| --- | --- | --- |
| Search | The roster's search box lists mates' conversations and channels whose words match, one row per conversation with a snippet (evo-mates FR-76): `mates_search` → `evo_store::mates::search_messages` over `chat_search`, one body per chat | A row per message, filters (`from:`, `in:`, `has:`, `before:`, `after:`), a jump to the message |
| Find in a conversation | Find bar with matches and arrows (ui-v2 FR-15); day dividers (`day:` rows) | Jump to a date |
| Keeping a message | Pins per conversation in the settings store (`mates.pins`, messaging FR-14), one bar per conversation | A personal list across all conversations that survives a restart |
| Opening a message | `openAppLink("message/<chat>/<line>")` opens the conversation (or the thread) and scrolls to the line (threads-board FR-17) | — (reused) |
| Cost and model | A mate's reply in its own conversation shows "model · time · cost" in the hover bar's details (`metaParts`, thread.tsx); Today shows the team's cost per mate | Lines in a channel (a seat's turn lives in the seat's chat); the day's cost on the header |
| Channel notices | The coordinator posts `notice` entries (lead assigned, member gone, pair limit, member failed); board lines go through `channel_post_line` from the shell, which starts the channel's engine when needed | Lines when the person changes members, lead, reply rule, name, or pauses a member |
| Sharing | Shares between conversations with a card and a link back (threads-board FR-16 – FR-18); `channel_post_share` posts a share card read by mates as information | A one-step "add a mate to this conversation" |
| Files | Files page (all mates' folders), the profile's Files tab (the mate's folder); `sentFilesOf`, `picturesOf`, `splitMessage` read files and pictures out of a turn | Photos, Files and Links of one conversation, mates' and the person's |

## 2. Patterns

| Pattern | How common | Taken |
| --- | --- | --- |
| **Save for later** from a message's hover bar or menu; a bookmark mark on the message; a **Saved** list across all conversations, newest first, each row opening the message in place | very common | yes |
| Saved items with reminders, statuses (in progress, done), folders | common in work chat | no (Later) |
| Search **modifiers** typed into the box: `from:`, `in:`, `has:file`, `has:link`, `before:`, `after:`, `during:`; a hint row lists them while the box is empty; a filter chip per modifier | very common | yes (no chips: the hint row and the words themselves) |
| Results as messages (face, author, place, snippet, time) rather than conversations; Enter opens the first; the match highlighted | very common | yes |
| **Jump to date** from a conversation's menu or by clicking a day divider: a calendar, then the first message of that day (or the next day with messages) | common | yes (from the find bar and the day label) |
| Per-message details on hover or "Info": delivery time, edits; in agent apps, tokens, cost and model of a reply | common in agent apps | yes: "$0.004 · model · 12 s" |
| A day's spend next to the agent's or room's name, as a tooltip, not a permanent label | common in agent apps | yes |
| **System lines** in group chats: "Ann joined", "Bo left", "Ann changed the group name to …", "Ann made Bo an admin"; centred, small, no bubble, not notifying | very common | yes |
| **Add people to a direct chat** turns it into a new group; the new group can include recent history or start empty, with a line saying where it came from | very common | yes (the last messages, as a share card) |
| **Shared media** in a chat's details: Photos (grid), Files (name, size, who, when), Links (title or domain, who, when), newest first, grouped by month | very common | yes (by day label, newest first) |

## 3. Choices made here

- **Search reads transcripts, not a new index.** A desktop with tens of
  mates has thousands of messages; reading the mates' and channels'
  transcripts in the shell on each search (with the existing `chat_search`
  body as a first filter when there are words) is fast enough (NFR-1) and
  adds no table to keep in step.
- **Saved items in the database** (migration 0022), unlike pins in settings:
  the list spans every conversation, must survive a restart and goes away
  with its conversation (`ON DELETE CASCADE`).
- **Cost of a channel line from the seat's chat.** A line in a channel is
  written by the coordinator; the turn that wrote it ran in the member's
  seat chat, whose transcript keeps each assistant message's model and
  cost. The shell finds that turn when the person hovers (no change to the
  mesh report).
- **Membership lines from the shell.** Members, lead, rule and name change
  in `channels_update`; the shell knows the before and after and posts
  `notice` lines through a new `channel_post_notice` RPC (as board lines
  do), starting the channel's engine when it has none. Mates read their
  members from the channel's role, so the lines are for the person.
- **Add a mate = a new channel**, never a change of the direct
  conversation (a mate's own conversation stays one mate and one person,
  evo-mates FR-50). The last messages come in as a share card, so mates
  read them as information and the card links back.
