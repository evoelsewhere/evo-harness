-- 0022: saved messages (docs/features/evo-mates-team-work/spec.md, FR-1 – FR-3).
--
-- One row per message the person saved for later, in any mate's
-- conversation or channel: the message's key in the window (`line`: a
-- bubble key or a channel entry id), the thread's root line when it is in a
-- thread, an excerpt, its author (`you` or a mate's id), when it was said
-- and when it was saved. A row goes with its conversation.
--
-- Downgrade (docs/features/evo-mates-team-work/downgrade-0022.py): drop the
-- table, remove version 22 from schema_migrations and set user_version back
-- to 21.
CREATE TABLE saved_items (
    id       TEXT PRIMARY KEY NOT NULL,
    chat_id  TEXT NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
    line     TEXT NOT NULL,
    thread   TEXT,
    excerpt  TEXT NOT NULL DEFAULT '',
    author   TEXT NOT NULL,
    said_ms  INTEGER NOT NULL,
    saved_ms INTEGER NOT NULL,
    UNIQUE (chat_id, line)
) STRICT;

CREATE INDEX saved_items_saved ON saved_items (saved_ms);
