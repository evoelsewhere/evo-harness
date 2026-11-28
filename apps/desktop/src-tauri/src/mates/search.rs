//! Search by message (docs/features/evo-mates-team-work/spec.md, FR-4,
//! FR-5): the window reads the search box into a [`LineQuery`] (names
//! already turned into ids); this reads the mates' and channels'
//! transcripts and returns the newest matching messages, each with the key
//! the window opens it at (FR-8).
//!
//! A mate's conversation gives the person's messages (`<entry>:prompt`) and
//! the mate's reply to each (`<prompt entry>:reply:0`, all its words of that
//! turn); heartbeat and greeting prompts, tool output and our markup are
//! left out. A channel gives its `message` and `share` lines (the entry's
//! id), in threads too.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::db::Db;

/// The most messages one search returns.
pub const LIMIT: usize = 50;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LineQuery {
    pub words: Vec<String>,
    pub phrases: Vec<String>,
    pub from: Vec<String>,
    #[serde(rename = "in")]
    pub within: Vec<String>,
    pub has_file: bool,
    pub has_link: bool,
    pub before_ms: Option<i64>,
    pub after_ms: Option<i64>,
}

/// One message found.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineHit {
    pub chat_id: String,
    /// `mate` or `channel`.
    pub kind: String,
    /// The key the window opens it at.
    pub line: String,
    pub thread: Option<String>,
    /// `you` or a mate's id.
    pub author: String,
    pub snippet: String,
    pub at: i64,
}

/// A message read out of a transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    pub line: String,
    pub thread: Option<String>,
    pub author: String,
    pub text: String,
    pub at: i64,
    pub has_file: bool,
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// The entries of the main lane, oldest first (as `messages_after` walks them).
fn main_chain(state: &Value) -> Vec<&Value> {
    let Some(entries) = state.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let by_id: std::collections::HashMap<&str, &Value> = entries.iter().filter_map(|e| Some((str_of(e, "id")?, e))).collect();
    let mut chain = Vec::new();
    let mut next = state.pointer("/lanes/main").and_then(Value::as_str);
    while let Some(id) = next {
        if chain.len() >= entries.len() {
            break;
        }
        let Some(entry) = by_id.get(id) else { break };
        chain.push(*entry);
        next = str_of(entry, "parentId");
    }
    chain.reverse();
    chain
}

/// A message's text blocks, and whether it carries a picture.
fn content_text(content: &Value) -> (String, bool) {
    match content {
        Value::String(text) => (text.clone(), false),
        Value::Array(blocks) => {
            let mut text = String::new();
            let mut picture = false;
            for block in blocks {
                match str_of(block, "type") {
                    Some("text") => {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(str_of(block, "text").unwrap_or_default());
                    }
                    Some("image") => picture = true,
                    _ => {}
                }
            }
            (text, picture)
        }
        _ => (String::new(), false),
    }
}

/// Remove a block `<tag …>…</tag>` wherever it is.
fn drop_block(text: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = text.to_string();
    while let Some(start) = out.find(&open) {
        let Some(end) = out[start..].find(&close) else { break };
        out.replace_range(start..start + end + close.len(), "");
    }
    out
}

/// The person's words without our markup: quotes and notes go, the tags of
/// forwards, shares and answers go and their words stay.
pub fn plain_prompt(text: &str) -> String {
    let text = drop_block(&drop_block(text, "evo-mates-reply"), "evo-mates-note");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let is_ours = tail.starts_with("<evo-mates") || tail.starts_with("</evo-mates");
        match (is_ours, tail.find('>')) {
            (true, Some(end)) => rest = &tail[end + 1..],
            _ => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// A prompt the person did not type (FR-64 heartbeats, FR-34 greetings).
fn is_hidden_prompt(text: &str) -> bool {
    let start = text.trim_start();
    start.starts_with("<evo-mates-heartbeat") || start.starts_with("<evo-mates-greet")
}

/// Whether the person's message names files (`@path` lines).
fn names_files(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line.len() > 1 && line.starts_with('@') && (line.contains('/') || line.contains('\\') || line.contains('.'))
    })
}

/// A mate's conversation as messages (FR-4).
pub fn units_of_mate(state: &Value, mate: &str) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    // The open turn: its prompt's key, and the reply gathered so far.
    let mut turn: Option<(String, bool)> = None;
    let mut reply: Option<Unit> = None;
    let flush = |reply: &mut Option<Unit>, units: &mut Vec<Unit>| {
        if let Some(unit) = reply.take().filter(|u| !u.text.trim().is_empty() || u.has_file) {
            units.push(unit);
        }
    };
    for entry in main_chain(state) {
        if str_of(entry, "type") != Some("message") {
            continue;
        }
        let Some(message) = entry.get("message") else { continue };
        let at = entry.get("timestamp").and_then(Value::as_i64).or_else(|| message.get("timestamp").and_then(Value::as_i64)).unwrap_or(0);
        let id = str_of(entry, "id").unwrap_or_default().to_string();
        match str_of(message, "role") {
            Some("user") => {
                flush(&mut reply, &mut units);
                let (raw, picture) = content_text(message.get("content").unwrap_or(&Value::Null));
                if is_hidden_prompt(&raw) {
                    turn = Some((id, true));
                    continue;
                }
                let text = plain_prompt(&raw);
                let has_file = picture || names_files(&text);
                turn = Some((id.clone(), false));
                if !text.is_empty() || has_file {
                    units.push(Unit { line: format!("{id}:prompt"), thread: None, author: "you".into(), text, at, has_file });
                }
            }
            Some("assistant") => {
                let Some((base, hidden)) = &turn else { continue };
                let (text, picture) = content_text(message.get("content").unwrap_or(&Value::Null));
                let unit = reply.get_or_insert_with(|| Unit {
                    line: format!("{base}:{}:0", if *hidden { "first" } else { "reply" }),
                    thread: None,
                    author: mate.to_string(),
                    text: String::new(),
                    at,
                    has_file: false,
                });
                if !text.trim().is_empty() {
                    if !unit.text.is_empty() {
                        unit.text.push('\n');
                    }
                    unit.text.push_str(text.trim());
                }
                unit.has_file |= picture;
                unit.at = unit.at.max(at);
            }
            Some("toolResult") => {
                let sent = str_of(message, "toolName") == Some("send_file") && message.get("isError").and_then(Value::as_bool) != Some(true);
                if sent {
                    if let Some(unit) = reply.as_mut() {
                        unit.has_file = true;
                    }
                }
            }
            _ => {}
        }
    }
    flush(&mut reply, &mut units);
    units
}

/// A channel's lines as messages (FR-4): the person's and mates' lines and
/// shares, in threads too.
pub fn units_of_channel(state: &Value) -> Vec<Unit> {
    let Some(entries) = state.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter(|e| str_of(e, "type") == Some("custom") && str_of(e, "customType") == Some("channel"))
        .filter_map(|e| e.get("data"))
        .filter_map(|data| {
            let kind = str_of(data, "kind")?;
            let id = str_of(data, "id")?.to_string();
            let files = data.get("files").and_then(Value::as_array).is_some_and(|f| !f.is_empty());
            let thread = str_of(data, "thread").map(str::to_string);
            let at = data.get("at").and_then(Value::as_i64).unwrap_or(0);
            let (author, text) = match kind {
                "message" => (str_of(data, "author")?, str_of(data, "text").unwrap_or_default()),
                "share" => (str_of(data, "by")?, str_of(data, "text").unwrap_or_default()),
                _ => return None,
            };
            let author = if author == "person" || author == "you" { "you" } else { author };
            let text = if author == "you" { plain_prompt(text) } else { text.to_string() };
            Some(Unit { line: id, thread, author: author.to_string(), text, at, has_file: files || names_files(text_lines(data)) })
        })
        .collect()
}

fn text_lines(data: &Value) -> &str {
    str_of(data, "text").unwrap_or_default()
}

fn has_link(text: &str) -> bool {
    text.contains("http://") || text.contains("https://")
}

/// Whether `unit` is one the query wants.
pub fn matches(unit: &Unit, query: &LineQuery) -> bool {
    if !query.from.is_empty() && !query.from.iter().any(|f| f == &unit.author) {
        return false;
    }
    if query.has_file && !unit.has_file {
        return false;
    }
    if query.has_link && !has_link(&unit.text) {
        return false;
    }
    if query.before_ms.is_some_and(|before| unit.at >= before) || query.after_ms.is_some_and(|after| unit.at < after) {
        return false;
    }
    let lower = unit.text.to_lowercase();
    query.words.iter().all(|w| lower.contains(&w.to_lowercase())) && query.phrases.iter().all(|p| lower.contains(&p.to_lowercase()))
}

/// About 140 characters of `text` on one line, around the first of `needles`.
pub fn snippet(text: &str, needles: &[String]) -> String {
    let flat: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let lower: String = flat.iter().collect::<String>().to_lowercase();
    let at = needles
        .iter()
        .filter(|n| !n.is_empty())
        .filter_map(|n| lower.find(&n.to_lowercase()))
        .min()
        .map(|byte| lower[..byte].chars().count())
        .unwrap_or(0);
    let start = at.saturating_sub(50);
    let end = (start + 140).min(flat.len());
    let mut out: String = flat[start..end].iter().collect();
    if start > 0 {
        out = format!("…{}", out.trim_start());
    }
    if end < flat.len() {
        out = format!("{}…", out.trim_end());
    }
    out
}

/// A conversation to search: its chat, `mate` or `channel`, the mate whose
/// conversation it is, and its transcript.
pub struct Place {
    pub chat: String,
    pub kind: String,
    pub mate: Option<String>,
    pub state: Value,
}

/// The newest [`LIMIT`] matches across `places`.
pub fn search(places: &[Place], query: &LineQuery) -> Vec<LineHit> {
    let needles: Vec<String> = query.phrases.iter().chain(query.words.iter()).cloned().collect();
    let mut hits: Vec<LineHit> = Vec::new();
    for Place { chat, kind, mate, state } in places {
        let units = match mate {
            Some(mate) => units_of_mate(state, mate),
            None => units_of_channel(state),
        };
        for unit in units.into_iter().filter(|u| matches(u, query)) {
            hits.push(LineHit {
                chat_id: chat.clone(),
                kind: kind.clone(),
                snippet: snippet(&unit.text, &needles),
                line: unit.line,
                thread: unit.thread,
                author: unit.author,
                at: unit.at,
            });
        }
    }
    hits.sort_by_key(|hit| std::cmp::Reverse(hit.at));
    hits.truncate(LIMIT);
    hits
}

/// Chats whose searchable words hold every word and phrase (a first filter).
fn chats_with_words(conn: &evo_store::rusqlite::Connection, needles: &[String]) -> Result<HashSet<String>, evo_store::DbError> {
    let mut sql = "SELECT chat_id FROM chat_search WHERE 1 = 1".to_string();
    for i in 1..=needles.len() {
        sql.push_str(&format!(" AND body LIKE ?{i} ESCAPE '\\'"));
    }
    let mut stmt = conn.prepare(&sql)?;
    let patterns: Vec<String> = needles
        .iter()
        .map(|n| format!("%{}%", n.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")))
        .collect();
    let rows = stmt.query_map(evo_store::rusqlite::params_from_iter(patterns.iter()), |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Messages in mates' conversations and channels that match (FR-4, FR-5).
#[tauri::command]
pub async fn mates_search_lines(app: AppHandle, query: LineQuery) -> Result<Vec<LineHit>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Db>();
        let needles: Vec<String> = query.phrases.iter().chain(query.words.iter()).filter(|n| !n.trim().is_empty()).cloned().collect();
        let (mates, channels, narrowed) = db.with(|conn| {
            let mates = evo_store::mates::list_mates(conn)?;
            let channels = evo_store::channels::list_channels(conn)?;
            let narrowed = if needles.is_empty() {
                None
            } else {
                evo_store::chats::refresh_search(conn, &db.transcripts)?;
                Some(chats_with_words(conn, &needles)?)
            };
            Ok((mates, channels, narrowed))
        })?;
        let wanted = |chat: &str| (query.within.is_empty() || query.within.iter().any(|c| c == chat)) && narrowed.as_ref().is_none_or(|n| n.contains(chat));
        let mut places: Vec<Place> = Vec::new();
        let read = |chat: &str| -> Option<Value> {
            let path = evo_store::transcripts::path_in(&db.transcripts, chat).ok()?;
            let text = evo_store::transcripts::read_state(&path, chat).ok().flatten()?;
            serde_json::from_str(&text).ok()
        };
        for mate in mates.iter().filter(|m| wanted(&m.chat_id)) {
            if let Some(state) = read(&mate.chat_id) {
                places.push(Place { chat: mate.chat_id.clone(), kind: "mate".into(), mate: Some(mate.id.clone()), state });
            }
        }
        for channel in channels.iter().filter(|c| wanted(&c.chat_id)) {
            if let Some(state) = read(&channel.chat_id) {
                places.push(Place { chat: channel.chat_id.clone(), kind: "channel".into(), mate: None, state });
            }
        }
        Ok(search(&places, &query))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(id: &str, parent: Option<&str>, at: i64, message: Value) -> Value {
        json!({ "type": "message", "id": id, "parentId": parent, "timestamp": at, "message": message })
    }

    fn mate_state() -> Value {
        json!({
            "lanes": { "main": "e6" },
            "entries": [
                entry("e1", None, 10, json!({ "role": "user", "content": "<evo-mates-reply from=\"Writer\">old words</evo-mates-reply>\nDraft the budget note\n@C:/work/budget.xlsx" })),
                entry("e2", Some("e1"), 11, json!({ "role": "assistant", "content": [{ "type": "text", "text": "Sending the draft." }] })),
                entry("e3", Some("e2"), 12, json!({ "role": "toolResult", "toolName": "send_file", "isError": false, "content": [] })),
                entry("e4", Some("e3"), 13, json!({ "role": "assistant", "content": [{ "type": "text", "text": "See https://example.com/budget too." }] })),
                entry("e5", Some("e4"), 20, json!({ "role": "user", "content": "<evo-mates-heartbeat/>\nCheck in" })),
                entry("e6", Some("e5"), 21, json!({ "role": "assistant", "content": [{ "type": "text", "text": "Morning! Budget is on track." }] })),
            ]
        })
    }

    fn channel_state() -> Value {
        let custom = |data: Value| json!({ "type": "custom", "customType": "channel", "data": data });
        json!({
            "entries": [
                custom(json!({ "kind": "message", "id": "l1", "author": "person", "text": "Plan the launch", "at": 30 })),
                custom(json!({ "kind": "route", "text": "Writer answers", "at": 31 })),
                custom(json!({ "kind": "message", "id": "l2", "author": "k", "text": "Chart attached", "files": ["C:/c.png"], "thread": "l1", "at": 32 })),
                custom(json!({ "kind": "share", "id": "s1", "by": "w", "text": "Budget from my chat", "at": 33 })),
            ]
        })
    }

    #[test]
    fn a_mates_conversation_reads_as_prompts_and_replies() {
        let units = units_of_mate(&mate_state(), "w");
        assert_eq!(units.len(), 3);
        assert_eq!(units[0].line, "e1:prompt");
        assert_eq!(units[0].author, "you");
        assert!(!units[0].text.contains("old words"), "a quote is not the person's words");
        assert!(units[0].has_file);
        assert_eq!(units[1].line, "e1:reply:0");
        assert_eq!(units[1].text, "Sending the draft.\nSee https://example.com/budget too.");
        assert!(units[1].has_file, "send_file");
        assert_eq!(units[1].at, 13);
        assert_eq!(units[2].line, "e5:first:0", "a heartbeat's answer, never its prompt");
    }

    #[test]
    fn a_channel_reads_as_lines_and_shares() {
        let units = units_of_channel(&channel_state());
        let lines: Vec<&str> = units.iter().map(|u| u.line.as_str()).collect();
        assert_eq!(lines, ["l1", "l2", "s1"]);
        assert_eq!(units[0].author, "you");
        assert_eq!(units[1].thread.as_deref(), Some("l1"));
        assert!(units[1].has_file);
        assert_eq!(units[2].author, "w");
    }

    #[test]
    fn filters_narrow_and_the_newest_come_first() {
        let places = vec![
            Place { chat: "chat-w".into(), kind: "mate".into(), mate: Some("w".into()), state: mate_state() },
            Place { chat: "chat-c".into(), kind: "channel".into(), mate: None, state: channel_state() },
        ];
        let q = |f: fn(&mut LineQuery)| {
            let mut query = LineQuery::default();
            f(&mut query);
            search(&places, &query)
        };
        let from_writer_files = q(|q| {
            q.from = vec!["w".into()];
            q.has_file = true;
        });
        assert_eq!(from_writer_files.iter().map(|h| h.line.as_str()).collect::<Vec<_>>(), ["e1:reply:0"]);
        let budget = q(|q| q.words = vec!["budget".into()]);
        assert_eq!(budget.iter().map(|h| h.line.as_str()).collect::<Vec<_>>(), ["s1", "e5:first:0", "e1:reply:0", "e1:prompt"]);
        let links = q(|q| q.has_link = true);
        assert_eq!(links.len(), 1);
        let window = q(|q| {
            q.after_ms = Some(20);
            q.before_ms = Some(32);
        });
        assert_eq!(window.iter().map(|h| h.line.as_str()).collect::<Vec<_>>(), ["l1", "e5:first:0"]);
        let phrase = q(|q| q.phrases = vec!["plan the launch".into()]);
        assert_eq!(phrase[0].chat_id, "chat-c");
        assert_eq!(phrase[0].kind, "channel");
    }

    #[test]
    fn markup_goes_and_snippets_center_on_the_word() {
        assert_eq!(plain_prompt("<evo-mates-note>for the mate</evo-mates-note>\n<evo-mates-forward from=\"Kai\">\nHi a<b\n</evo-mates-forward>"), "Hi a<b");
        let long = format!("{} budget {}", "x ".repeat(100), "y ".repeat(100));
        let cut = snippet(&long, &["budget".into()]);
        assert!(cut.starts_with('…') && cut.ends_with('…') && cut.contains("budget"));
        assert!(cut.chars().count() <= 142);
        assert_eq!(snippet("short", &[]), "short");
    }
}
