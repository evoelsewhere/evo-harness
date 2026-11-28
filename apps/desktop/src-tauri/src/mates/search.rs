//! Search by message (docs/features/evo-mates-team-work/spec.md, FR-4,
//! FR-5): the window reads the search box into a [`LineQuery`] (names
//! already turned into ids); this reads the mates' and channels'
//! transcripts and returns the newest matching messages, each with the key
//! the window opens it at (FR-8).
//!
//! A mate's conversation gives the person's messages (`<entry>:prompt`) and
//! the mate's reply to each (`<prompt entry>:reply:0`, all its words of that
//! turn); heartbeat and greeting prompts, silent replies, tool output and
//! our markup are left out. A channel gives its `message` and `share` lines
//! (the entry's id), in threads too.
//!
//! Words match in Rust on a folded text (Unicode lower case, accents off, so
//! `da gui` finds "Đã gửi"); each chat's messages are read once and kept
//! until its transcript changes (NFR-1); a newer search stops an older one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::db::Db;

/// The most messages one search returns.
pub const LIMIT: usize = 50;

/// Blocks the app adds to a prompt the person typed (a context hook's,
/// where a mate's recent-work brief rides); the window's
/// `lib/injected-blocks.ts` has the same list (a test below reads it).
pub const INJECTED_BLOCKS: [&str; 1] = ["hook-context"];
/// The start of the note on a browser tab the person included.
const TAB_NOTE_START: &str = "[The person included a tab of their own browser: ";

/// `text` without what the app added: injected blocks, a tab's note, and a
/// skill the engine expanded from `/name args` (shown as typed again).
pub fn strip_injected(text: &str) -> String {
    let mut out = text.to_string();
    for tag in INJECTED_BLOCKS {
        out = drop_block(&out, tag);
    }
    if let Some(at) = out.rfind(&format!("\n\n{TAB_NOTE_START}")) {
        if out.trim_end().ends_with("read it with the browser tools.]") {
            out.truncate(at);
        }
    }
    if let Some(rest) = out.strip_prefix("<skill name=\"") {
        if let (Some(name_end), Some(body_end)) = (rest.find('"'), rest.find("\n</skill>")) {
            let args = rest[body_end + "\n</skill>".len()..].trim();
            out = format!("/{}{}", &rest[..name_end], if args.is_empty() { String::new() } else { format!(" {args}") });
        }
    }
    out.trim_end().to_string()
}

/// Prompts the person did not type; the window's `hidden-prompts.ts` has the
/// same list (a test below reads it).
pub const HIDDEN_PROMPTS: [&str; 2] = ["<evo-mates-heartbeat", "<evo-mates-hello>"];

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
    /// `text` folded for matching.
    pub folded: String,
}

impl Unit {
    fn new(line: String, thread: Option<String>, author: String, text: String, at: i64, has_file: bool) -> Self {
        let folded = fold(&text);
        Unit { line, thread, author, text, at, has_file, folded }
    }
}

/// `text` for matching: Unicode lower case with Latin accents taken off
/// (Vietnamese included: `Đã gửi` → `da gui`).
pub fn fold(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(unaccent).collect()
}

fn unaccent(c: char) -> char {
    const GROUPS: [(&str, char); 7] = [
        ("àáạảãâầấậẩẫăằắặẳẵäåāą", 'a'),
        ("èéẹẻẽêềếệểễëēęě", 'e'),
        ("ìíịỉĩïîī", 'i'),
        ("òóọỏõôồốộổỗơờớợởỡöøō", 'o'),
        ("ùúụủũưừứựửữüûū", 'u'),
        ("ỳýỵỷỹÿ", 'y'),
        ("đ", 'd'),
    ];
    if c.is_ascii() {
        return c;
    }
    GROUPS.iter().find(|(set, _)| set.contains(c)).map_or(c, |(_, base)| *base)
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// The entries of the main lane, oldest first (as `messages_after` walks them).
fn main_chain(state: &Value) -> Vec<&Value> {
    let Some(entries) = state.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let by_id: HashMap<&str, &Value> = entries.iter().filter_map(|e| Some((str_of(e, "id")?, e))).collect();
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
    let text = drop_block(&drop_block(&strip_injected(text), "evo-mates-reply"), "evo-mates-note");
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
pub fn is_hidden_prompt(text: &str) -> bool {
    let start = text.trim_start();
    HIDDEN_PROMPTS.iter().any(|tag| start.starts_with(tag))
}

/// A reply that says nothing (`NOTHING_TO_SAY`, FR-66).
pub fn is_silent(text: &str) -> bool {
    text.trim().trim_matches(|c| matches!(c, '.' | '`' | '*')).eq_ignore_ascii_case("NOTHING_TO_SAY")
}

/// Whether a `@ref` names a file: a folder in it, or one word with an
/// extension (`attachments.ts`, `looksLikePath`).
fn looks_like_path(reference: &str) -> bool {
    reference.contains('/') || reference.contains('\\') || (!reference.contains(char::is_whitespace) && reference.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && (1..=8).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())))
}

/// The person's message split as the window splits it (`splitMessage`):
/// its words and the files attached as trailing `@path` lines. `@Writer …`
/// is a mention, never a file.
pub fn split_attachments(text: &str) -> (String, Vec<String>) {
    let mut lines: Vec<&str> = text.trim_end().lines().collect();
    let mut files = Vec::new();
    while let Some(last) = lines.last().map(|l| l.trim()) {
        let Some(reference) = last.strip_prefix('@').filter(|r| !r.is_empty() && looks_like_path(r)) else { break };
        files.insert(0, reference.to_string());
        lines.pop();
    }
    (lines.join("\n").trim().to_string(), files)
}

/// A mate's conversation as messages (FR-4).
pub fn units_of_mate(state: &Value, mate: &str) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    // The open turn: its prompt's key and whether the prompt was hidden; the
    // reply gathered so far (text, has_file, at).
    let mut turn: Option<(String, bool)> = None;
    let mut reply: Option<(String, bool, i64)> = None;
    let flush = |turn: &Option<(String, bool)>, reply: &mut Option<(String, bool, i64)>, units: &mut Vec<Unit>| {
        let (Some((base, hidden)), Some((text, has_file, at))) = (turn, reply.take()) else { return };
        if text.trim().is_empty() && !has_file {
            return;
        }
        let line = format!("{base}:{}:0", if *hidden { "first" } else { "reply" });
        units.push(Unit::new(line, None, mate.to_string(), text, at, has_file));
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
                flush(&turn, &mut reply, &mut units);
                let (raw, picture) = content_text(message.get("content").unwrap_or(&Value::Null));
                if is_hidden_prompt(&raw) {
                    turn = Some((id, true));
                    continue;
                }
                let (text, files) = split_attachments(&plain_prompt(&raw));
                let has_file = picture || !files.is_empty();
                if !text.is_empty() || has_file {
                    units.push(Unit::new(format!("{id}:prompt"), None, "you".into(), text, at, has_file));
                }
                turn = Some((id, false));
            }
            Some("assistant") => {
                if turn.is_none() {
                    continue;
                }
                let (text, picture) = content_text(message.get("content").unwrap_or(&Value::Null));
                let open = reply.get_or_insert_with(|| (String::new(), false, at));
                let words = text.trim();
                if !words.is_empty() && !is_silent(words) {
                    if !open.0.is_empty() {
                        open.0.push('\n');
                    }
                    open.0.push_str(words);
                }
                open.1 |= picture;
                open.2 = open.2.max(at);
            }
            Some("toolResult") => {
                let sent = str_of(message, "toolName") == Some("send_file") && message.get("isError").and_then(Value::as_bool) != Some(true);
                if let (true, Some(open)) = (sent, reply.as_mut()) {
                    open.1 = true;
                }
            }
            _ => {}
        }
    }
    flush(&turn, &mut reply, &mut units);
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
            let given = data.get("files").and_then(Value::as_array).is_some_and(|f| !f.is_empty());
            let thread = str_of(data, "thread").map(str::to_string);
            let at = data.get("at").and_then(Value::as_i64).unwrap_or(0);
            let raw = str_of(data, "text").unwrap_or_default();
            let author = match kind {
                "message" => str_of(data, "author")?,
                "share" => str_of(data, "by")?,
                _ => return None,
            };
            let author = if author == "person" || author == "you" { "you" } else { author };
            let (text, attached) = if author == "you" && kind == "message" { split_attachments(&plain_prompt(raw)) } else { (raw.to_string(), Vec::new()) };
            Some(Unit::new(id, thread, author.to_string(), text, at, given || !attached.is_empty()))
        })
        .collect()
}

fn has_link(text: &str) -> bool {
    text.contains("http://") || text.contains("https://")
}

/// The words and phrases of a query, folded.
fn needles(query: &LineQuery) -> Vec<String> {
    query.phrases.iter().chain(query.words.iter()).map(|n| fold(n.trim())).filter(|n| !n.is_empty()).collect()
}

/// Whether `unit` is one the query wants (`needles` folded).
pub fn matches(unit: &Unit, query: &LineQuery, needles: &[String]) -> bool {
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
    needles.iter().all(|n| unit.folded.contains(n.as_str()))
}

/// About 140 characters of `text` on one line, around the first of `needles` (folded).
pub fn snippet(text: &str, needles: &[String]) -> String {
    let flat: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    // Folding keeps one char per char, so positions line up.
    let folded: Vec<char> = flat.iter().map(|c| c.to_lowercase().next().map_or(*c, unaccent)).collect();
    let at = needles
        .iter()
        .filter_map(|n| {
            let n: Vec<char> = n.chars().collect();
            (!n.is_empty()).then(|| folded.windows(n.len()).position(|w| w == n.as_slice())).flatten()
        })
        .min()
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

/// A conversation to search: its chat, `mate` or `channel`, and the mate
/// whose conversation it is.
#[derive(Debug, Clone)]
pub struct Place {
    pub chat: String,
    pub kind: String,
    pub mate: Option<String>,
}

/// Each chat's messages, kept until its transcript's stamp changes (NFR-1).
/// Per chat: its transcript's stamp and its messages.
type Kept = HashMap<String, (String, Arc<Vec<Unit>>)>;
static CACHE: Mutex<Option<Kept>> = Mutex::new(None);
/// The newest search: an older one stops at its next conversation.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// `place`'s messages, read from `dir` once per transcript change.
fn units_of(dir: &Path, place: &Place) -> Arc<Vec<Unit>> {
    let Ok(path) = evo_store::transcripts::path_in(dir, &place.chat) else {
        return Arc::default();
    };
    let Some(stamp) = evo_store::transcripts::stamp(&path) else {
        return Arc::default();
    };
    if let Some((kept, units)) = CACHE.lock().ok().and_then(|c| c.as_ref().and_then(|m| m.get(&place.chat).cloned())) {
        if kept == stamp {
            return units;
        }
    }
    let state: Option<Value> = evo_store::transcripts::read_state(&path, &place.chat).ok().flatten().and_then(|text| serde_json::from_str(&text).ok());
    let units = Arc::new(match (state, &place.mate) {
        (Some(state), Some(mate)) => units_of_mate(&state, mate),
        (Some(state), None) => units_of_channel(&state),
        (None, _) => Vec::new(),
    });
    if let Ok(mut cache) = CACHE.lock() {
        cache.get_or_insert_with(HashMap::new).insert(place.chat.clone(), (stamp, units.clone()));
    }
    units
}

/// The newest [`LIMIT`] matches across `places`, read from `dir`; `None`
/// when a newer search (`generation`) started meanwhile.
pub fn search_in(dir: &Path, places: &[Place], query: &LineQuery, generation: u64) -> Option<Vec<LineHit>> {
    let needles = needles(query);
    let mut hits: Vec<LineHit> = Vec::new();
    for place in places.iter().filter(|p| query.within.is_empty() || query.within.contains(&p.chat)) {
        if GENERATION.load(Ordering::SeqCst) != generation {
            return None;
        }
        for unit in units_of(dir, place).iter().filter(|u| matches(u, query, &needles)) {
            hits.push(LineHit {
                chat_id: place.chat.clone(),
                kind: place.kind.clone(),
                snippet: snippet(&unit.text, &needles),
                line: unit.line.clone(),
                thread: unit.thread.clone(),
                author: unit.author.clone(),
                at: unit.at,
            });
        }
    }
    hits.sort_by_key(|hit| std::cmp::Reverse(hit.at));
    hits.truncate(LIMIT);
    Some(hits)
}

/// Start a search: its generation, which stops every older one.
pub fn next_generation() -> u64 {
    GENERATION.fetch_add(1, Ordering::SeqCst) + 1
}

/// Every place's mates and channels, for a search.
fn places_of(app: &AppHandle) -> Result<Vec<Place>, String> {
    let (mates, channels) = app.state::<Db>().with(|conn| Ok((evo_store::mates::list_mates(conn)?, evo_store::channels::list_channels(conn)?)))?;
    Ok(mates
        .iter()
        .map(|m| Place { chat: m.chat_id.clone(), kind: "mate".into(), mate: Some(m.id.clone()) })
        .chain(channels.iter().map(|c| Place { chat: c.chat_id.clone(), kind: "channel".into(), mate: None }))
        .collect())
}

/// Read every conversation's messages ahead of a search (the box got the
/// focus), so the first search does not wait for them (NFR-1).
#[tauri::command]
pub async fn mates_search_warm(app: AppHandle) -> Result<(), String> {
    let places = places_of(&app)?;
    let dir: PathBuf = app.state::<Db>().transcripts.clone();
    tauri::async_runtime::spawn_blocking(move || {
        for place in &places {
            units_of(&dir, place);
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// Messages in mates' conversations and channels that match (FR-4, FR-5).
/// The database is held only to list mates and channels; transcripts are
/// read off the window's thread. A search a newer one replaced returns
/// nothing.
#[tauri::command]
pub async fn mates_search_lines(app: AppHandle, query: LineQuery) -> Result<Vec<LineHit>, String> {
    let generation = next_generation();
    let places = places_of(&app)?;
    let dir: PathBuf = app.state::<Db>().transcripts.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(search_in(&dir, &places, &query, generation).unwrap_or_default()))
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
            "lanes": { "main": "e8" },
            "entries": [
                entry("e1", None, 10, json!({ "role": "user", "content": "<evo-mates-reply from=\"Writer\">old words</evo-mates-reply>\nDraft the budget note\n@C:/work/budget.xlsx" })),
                entry("e2", Some("e1"), 11, json!({ "role": "assistant", "content": [{ "type": "text", "text": "Sending the draft." }] })),
                entry("e3", Some("e2"), 12, json!({ "role": "toolResult", "toolName": "send_file", "isError": false, "content": [] })),
                entry("e4", Some("e3"), 13, json!({ "role": "assistant", "content": [{ "type": "text", "text": "See https://example.com/budget too." }] })),
                entry("e5", Some("e4"), 20, json!({ "role": "user", "content": "<evo-mates-heartbeat/>\nCheck in" })),
                entry("e6", Some("e5"), 21, json!({ "role": "assistant", "content": [{ "type": "text", "text": "NOTHING_TO_SAY" }] })),
                entry("e7", Some("e6"), 30, json!({ "role": "user", "content": "<evo-mates-hello>\nGreet them\n</evo-mates-hello>" })),
                entry("e8", Some("e7"), 31, json!({ "role": "assistant", "content": [{ "type": "text", "text": "Xin chào! Đã gửi bản nháp." }] })),
            ]
        })
    }

    fn channel_state() -> Value {
        let custom = |data: Value| json!({ "type": "custom", "customType": "channel", "data": data });
        json!({
            "entries": [
                custom(json!({ "kind": "message", "id": "l1", "author": "person", "text": "Plan the launch\n@Writer can you start", "at": 30 })),
                custom(json!({ "kind": "route", "text": "Writer answers", "at": 31 })),
                custom(json!({ "kind": "message", "id": "l2", "author": "k", "text": "Chart attached", "files": ["C:/c.png"], "thread": "l1", "at": 32 })),
                custom(json!({ "kind": "share", "id": "s1", "by": "w", "text": "Budget from my chat", "at": 33 })),
            ]
        })
    }

    #[test]
    fn a_mates_conversation_reads_as_prompts_and_replies() {
        let units = units_of_mate(&mate_state(), "w");
        let lines: Vec<&str> = units.iter().map(|u| u.line.as_str()).collect();
        // Review #3, #4: no greeting prompt as "you", no silent heartbeat reply.
        assert_eq!(lines, ["e1:prompt", "e1:reply:0", "e7:first:0"]);
        assert_eq!(units[0].author, "you");
        assert!(!units[0].text.contains("old words"), "a quote is not the person's words");
        assert!(!units[0].text.contains("budget.xlsx"), "the attachment is not words");
        assert!(units[0].has_file);
        assert_eq!(units[1].text, "Sending the draft.\nSee https://example.com/budget too.");
        assert!(units[1].has_file, "send_file");
        assert_eq!(units[1].at, 13);
    }

    #[test]
    fn a_channel_reads_as_lines_and_shares() {
        let units = units_of_channel(&channel_state());
        let lines: Vec<&str> = units.iter().map(|u| u.line.as_str()).collect();
        assert_eq!(lines, ["l1", "l2", "s1"]);
        assert_eq!(units[0].author, "you");
        // Review #5: a mention is not a file.
        assert!(!units[0].has_file);
        assert_eq!(units[1].thread.as_deref(), Some("l1"));
        assert!(units[1].has_file);
        assert_eq!(units[2].author, "w");
    }

    #[test]
    fn folding_takes_case_and_accents_off() {
        assert_eq!(fold("Đã GỬI Bản Nháp"), "da gui ban nhap");
        assert_eq!(fold("Café ÉTÉ"), "cafe ete");
        let (text, files) = split_attachments("Look\n@Writer please\n@C:/a b/c.png\n@notes.md");
        assert_eq!(text, "Look\n@Writer please");
        assert_eq!(files, ["C:/a b/c.png", "notes.md"]);
    }

    fn write_transcript(dir: &Path, id: &str, state: &Value) {
        let path = evo_store::transcripts::path_in(dir, id).unwrap();
        evo_store::transcripts::prepare(&path).unwrap();
        let conn = evo_store::rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(evo_store::transcripts::SESSION_SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO sessions (id, created_at, parent_session_id, state_json) VALUES (?1, 0, NULL, ?2)
             ON CONFLICT (id) DO UPDATE SET state_json = excluded.state_json",
            evo_store::rusqlite::params![id, state.to_string()],
        )
        .unwrap();
    }

    fn places() -> Vec<Place> {
        vec![
            Place { chat: "chat-w".into(), kind: "mate".into(), mate: Some("w".into()) },
            Place { chat: "chat-c".into(), kind: "channel".into(), mate: None },
        ]
    }

    // Review #1, #2: the whole path from transcript files, words and filters.
    #[test]
    fn words_find_channel_lines_and_accents_fold() {
        let dir = tempfile::tempdir().unwrap();
        write_transcript(dir.path(), "chat-w", &mate_state());
        write_transcript(dir.path(), "chat-c", &channel_state());
        let run = |f: fn(&mut LineQuery)| {
            let mut query = LineQuery::default();
            f(&mut query);
            search_in(dir.path(), &places(), &query, next_generation()).unwrap()
        };
        let chart = run(|q| {
            q.words = vec!["chart".into()];
            q.within = vec!["chat-c".into()];
        });
        assert_eq!(chart.iter().map(|h| h.line.as_str()).collect::<Vec<_>>(), ["l2"]);
        assert_eq!(chart[0].thread.as_deref(), Some("l1"));
        let vietnamese = run(|q| q.words = vec!["đã".into(), "GỬI".into()]);
        assert_eq!(vietnamese.iter().map(|h| h.line.as_str()).collect::<Vec<_>>(), ["e7:first:0"]);
        assert!(vietnamese[0].snippet.contains("Đã gửi"));
        let budget = run(|q| q.words = vec!["budget".into()]);
        assert_eq!(budget.iter().map(|h| h.line.as_str()).collect::<Vec<_>>(), ["s1", "e1:reply:0", "e1:prompt"]);
        let files = run(|q| {
            q.from = vec!["w".into()];
            q.has_file = true;
        });
        assert_eq!(files.iter().map(|h| h.line.as_str()).collect::<Vec<_>>(), ["e1:reply:0"]);
        let window = run(|q| {
            q.after_ms = Some(20);
            q.before_ms = Some(32);
        });
        assert_eq!(window.iter().map(|h| h.line.as_str()).collect::<Vec<_>>(), ["e7:first:0", "l1"]);
        // A newer search stops this one.
        let old = next_generation();
        next_generation();
        assert!(search_in(dir.path(), &places(), &LineQuery::default(), old).is_none());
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

    // Product owner e2e: a mate's recent-work brief rode into the "Started
    // from" card; what the app added is never the person's words.
    #[test]
    fn injected_blocks_never_read_as_the_persons_words() {
        let prompt = "Please open https://example.com\n\n<hook-context>\nWhat you did elsewhere in the last two days:\n- 1m ago in the channel \"Launch room\": shipped\n</hook-context>";
        assert_eq!(plain_prompt(prompt), "Please open https://example.com");
        assert_eq!(strip_injected("<skill name=\"deploy\" location=\"x\">\nSteps\n</skill>\n\nto staging"), "/deploy to staging");
        assert_eq!(strip_injected("Look\n\n[The person included a tab of their own browser: a page; read it with the browser tools.]"), "Look");
        let state = json!({ "lanes": { "main": "e1" }, "entries": [entry("e1", None, 1, json!({ "role": "user", "content": prompt }))] });
        let units = units_of_mate(&state, "w");
        assert_eq!(units[0].text, "Please open https://example.com");
        let window = include_str!("../../../src/lib/injected-blocks.ts");
        for tag in INJECTED_BLOCKS {
            assert!(window.contains(&format!("\"{tag}\"")), "{tag} is not in injected-blocks.ts");
        }
        assert!(window.contains(TAB_NOTE_START));
    }

    // The window hides the same prompts (`hidden-prompts.ts`).
    #[test]
    fn hidden_prompts_match_the_window() {
        let window = include_str!("../../../src/features/mates/hidden-prompts.ts");
        for tag in HIDDEN_PROMPTS {
            assert!(window.contains(&format!("\"{tag}\"")), "{tag} is not in hidden-prompts.ts");
        }
        assert!(is_silent("**NOTHING_TO_SAY**") && is_silent(" nothing_to_say. ") && !is_silent("Nothing to say about it"));
    }

    // NFR-1: 10,000 messages in 50 conversations, tool-heavy turns.
    // Run: cargo test --lib -p evo-desktop search_speed -- --ignored --nocapture
    #[test]
    #[ignore]
    fn search_speed() {
        let dir = tempfile::tempdir().unwrap();
        let mut list = Vec::new();
        for c in 0..50 {
            let chat = format!("chat-{c}");
            let mut entries = Vec::new();
            let mut parent: Option<String> = None;
            for i in 0..100 {
                let base = format!("m{c}-{i}");
                let mut push = |suffix: &str, message: Value| {
                    let id = format!("{base}-{suffix}");
                    entries.push(entry(&id, parent.as_deref(), (c * 1000 + i) as i64, message));
                    parent = Some(id);
                };
                push("u", json!({ "role": "user", "content": format!("Question {i} about the budget for region {c}") }));
                for t in 0..3 {
                    push(&format!("c{t}"), json!({ "role": "assistant", "content": [{ "type": "toolCall", "id": "x", "name": "read", "arguments": { "path": "a.md" } }] }));
                    push(&format!("r{t}"), json!({ "role": "toolResult", "toolName": "read", "content": [{ "type": "text", "text": "x".repeat(2000) }] }));
                }
                push("a", json!({ "role": "assistant", "content": [{ "type": "text", "text": format!("Answer {i}: the numbers for region {c} look fine, see https://example.com/{i}") }] }));
            }
            let state = json!({ "lanes": { "main": parent }, "entries": entries });
            write_transcript(dir.path(), &chat, &state);
            list.push(Place { chat, kind: "mate".into(), mate: Some("w".into()) });
        }
        let query = LineQuery { words: vec!["region".into(), "49".into()], ..LineQuery::default() };
        let cold = std::time::Instant::now();
        let hits = search_in(dir.path(), &list, &query, next_generation()).unwrap();
        let cold = cold.elapsed();
        let warm = std::time::Instant::now();
        search_in(dir.path(), &list, &LineQuery { has_link: true, ..LineQuery::default() }, next_generation()).unwrap();
        let warm = warm.elapsed();
        println!("10,000 messages: first search {cold:?} ({} hits), next search {warm:?}", hits.len());
    }
}
