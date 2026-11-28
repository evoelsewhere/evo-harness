//! Saved messages (docs/features/evo-mates-team-work/spec.md, FR-1 – FR-3).
//!
//! The person saves any message of a mate's conversation or a channel for
//! later. A row keeps the message's key in the window (`line`), never a copy
//! of the transcript: if the message goes, the Saved page says so. Saving
//! the same message twice is one row; a row goes with its conversation.

use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};

use crate::chats::now_ms;
use crate::DbError;

/// The longest excerpt kept, in characters.
pub const EXCERPT_MAX: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedItem {
    pub id: String,
    pub chat_id: String,
    pub line: String,
    pub thread: Option<String>,
    pub excerpt: String,
    /// `you` or a mate's id.
    pub author: String,
    pub said_ms: i64,
    pub saved_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSaved {
    pub chat_id: String,
    pub line: String,
    #[serde(default)]
    pub thread: Option<String>,
    #[serde(default)]
    pub excerpt: String,
    pub author: String,
    pub said_ms: i64,
}

const COLUMNS: &str = "id, chat_id, line, thread, excerpt, author, said_ms, saved_ms";

fn item_of(row: &Row) -> rusqlite::Result<SavedItem> {
    Ok(SavedItem {
        id: row.get(0)?,
        chat_id: row.get(1)?,
        line: row.get(2)?,
        thread: row.get(3)?,
        excerpt: row.get(4)?,
        author: row.get(5)?,
        said_ms: row.get(6)?,
        saved_ms: row.get(7)?,
    })
}

/// `text` on one line, at most [`EXCERPT_MAX`] characters.
fn excerpt(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= EXCERPT_MAX {
        return flat;
    }
    let cut: String = flat.chars().take(EXCERPT_MAX - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Save a message (FR-1, FR-2). Saving it again keeps the first save's
/// time and takes the newer excerpt.
pub fn save(conn: &Connection, item: &NewSaved) -> Result<SavedItem, DbError> {
    if item.line.trim().is_empty() {
        return Err(DbError::Invalid("a saved message needs its line".into()));
    }
    conn.execute(
        "INSERT INTO saved_items (id, chat_id, line, thread, excerpt, author, said_ms, saved_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (chat_id, line) DO UPDATE SET excerpt = excluded.excerpt, thread = excluded.thread",
        params![
            crate::chats::new_id("saved"),
            item.chat_id,
            item.line,
            item.thread,
            excerpt(&item.excerpt),
            item.author,
            item.said_ms,
            now_ms(),
        ],
    )?;
    let found = conn.query_row(
        &format!("SELECT {COLUMNS} FROM saved_items WHERE chat_id = ?1 AND line = ?2"),
        params![item.chat_id, item.line],
        item_of,
    )?;
    Ok(found)
}

/// Remove a saved message by its conversation and line. Whether one went.
pub fn remove(conn: &Connection, chat_id: &str, line: &str) -> Result<bool, DbError> {
    let gone = conn.execute(
        "DELETE FROM saved_items WHERE chat_id = ?1 AND line = ?2",
        params![chat_id, line],
    )?;
    Ok(gone > 0)
}

/// Move the saved messages of a turn that was edited or tried again to its
/// new turn: every line of `chat_id` that starts with `from` gets `to`
/// instead (review of part A, #9). A line already saved at the new key
/// stays as it is. How many moved.
pub fn rekey(conn: &Connection, chat_id: &str, from: &str, to: &str) -> Result<usize, DbError> {
    if from.is_empty() || from == to {
        return Ok(0);
    }
    let lines: Vec<(String, String)> = {
        let mut stmt = conn.prepare("SELECT id, line FROM saved_items WHERE chat_id = ?1")?;
        let rows = stmt.query_map([chat_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let mut moved = 0;
    for (id, line) in lines.into_iter().filter(|(_, line)| line.starts_with(from)) {
        let next = format!("{to}{}", &line[from.len()..]);
        moved += conn.execute(
            "UPDATE OR IGNORE saved_items SET line = ?1 WHERE id = ?2",
            params![next, id],
        )?;
    }
    Ok(moved)
}

/// Every saved message, newest saved first (FR-3).
pub fn list(conn: &Connection) -> Result<Vec<SavedItem>, DbError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM saved_items ORDER BY saved_ms DESC, id DESC"
    ))?;
    let rows = stmt.query_map([], item_of)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chats::{create_chat, NewChat};

    fn db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::open_at(&dir.path().join("evo.db")).unwrap();
        for id in ["c1", "c2"] {
            create_chat(
                &conn,
                &NewChat {
                    id: id.into(),
                    title: id.into(),
                    ..NewChat::default()
                },
            )
            .unwrap();
        }
        (dir, conn)
    }

    fn new(chat: &str, line: &str, text: &str) -> NewSaved {
        NewSaved {
            chat_id: chat.into(),
            line: line.into(),
            thread: None,
            excerpt: text.into(),
            author: "you".into(),
            said_ms: 5,
        }
    }

    #[test]
    fn saving_twice_is_one_item_newest_saved_first() {
        let (_dir, conn) = db();
        let first = save(&conn, &new("c1", "e1:prompt", "Outline")).unwrap();
        save(&conn, &new("c2", "line-9", "Ship it")).unwrap();
        let again = save(&conn, &new("c1", "e1:prompt", "Outline, v2")).unwrap();
        assert_eq!(again.id, first.id);
        assert_eq!(again.saved_ms, first.saved_ms);
        assert_eq!(again.excerpt, "Outline, v2");
        let all = list(&conn).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all[0].saved_ms >= all[1].saved_ms);
        assert!(save(&conn, &new("c1", " ", "x")).is_err());
    }

    #[test]
    fn excerpt_is_one_line_and_short() {
        let (_dir, conn) = db();
        let long = format!("a\n\nb {}", "word ".repeat(80));
        let item = save(&conn, &new("c1", "k", &long)).unwrap();
        assert!(!item.excerpt.contains('\n'));
        assert!(item.excerpt.chars().count() <= EXCERPT_MAX);
        assert!(item.excerpt.ends_with('…'));
    }

    #[test]
    fn an_edited_turn_carries_its_saved_lines() {
        let (_dir, conn) = db();
        save(&conn, &new("c1", "e1:prompt", "Q")).unwrap();
        save(&conn, &new("c1", "e1:reply:0", "A")).unwrap();
        save(&conn, &new("c1", "e10:prompt", "other")).unwrap();
        assert_eq!(rekey(&conn, "c1", "e1:", "e2:").unwrap(), 2);
        let mut lines: Vec<String> = list(&conn).unwrap().into_iter().map(|i| i.line).collect();
        lines.sort();
        assert_eq!(lines, ["e10:prompt", "e2:prompt", "e2:reply:0"]);
    }

    #[test]
    fn remove_and_go_with_the_conversation() {
        let (_dir, conn) = db();
        save(&conn, &new("c1", "a", "x")).unwrap();
        save(&conn, &new("c2", "b", "y")).unwrap();
        assert!(remove(&conn, "c1", "a").unwrap());
        assert!(!remove(&conn, "c1", "a").unwrap());
        conn.execute("DELETE FROM chats WHERE id = 'c2'", [])
            .unwrap();
        assert!(list(&conn).unwrap().is_empty());
    }
}
