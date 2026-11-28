//! What a reply cost (docs/features/evo-mates-team-work/spec.md, FR-9,
//! FR-10). A channel line is written by the coordinator, but the turn that
//! wrote it ran in the member's seat chat, whose transcript keeps each
//! assistant message's model and cost: `mates_line_meta` finds that turn.
//! `mates_cost_today` is a mate's or a channel's cost since midnight.

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::db::Db;

/// How long before a line its turn may have ended, and after.
const BEFORE_MS: i64 = 120_000;
const AFTER_MS: i64 = 5_000;

/// One piece of a seat's work between two messages it was given.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnMeta {
    pub model: Option<String>,
    pub cost_usd: f64,
    pub duration_ms: i64,
    /// When its last assistant message was written.
    #[serde(skip)]
    pub end_ms: i64,
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// The main lane's entries, oldest first.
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

/// A seat's work, split at each message it was given (a delivery or a mail
/// read mid-turn starts a new piece, as the report splits into lines).
pub fn pieces(state: &Value) -> Vec<TurnMeta> {
    let mut out: Vec<TurnMeta> = Vec::new();
    let mut start: Option<i64> = None;
    let mut open: Option<TurnMeta> = None;
    for entry in main_chain(state) {
        if str_of(entry, "type") != Some("message") {
            continue;
        }
        let Some(message) = entry.get("message") else { continue };
        let at = entry.get("timestamp").and_then(Value::as_i64).unwrap_or(0);
        match str_of(message, "role") {
            Some("user") => {
                out.extend(open.take());
                start = Some(at);
            }
            Some("assistant") => {
                let piece = open.get_or_insert_with(TurnMeta::default);
                piece.cost_usd += message.pointer("/usage/cost/total").and_then(Value::as_f64).unwrap_or(0.0);
                if let Some(model) = str_of(message, "model") {
                    piece.model = Some(model.to_string());
                }
                piece.end_ms = at;
                piece.duration_ms = start.map_or(0, |s| (at - s).max(0));
            }
            _ => {}
        }
    }
    out.extend(open);
    out
}

/// The piece that wrote a line at `at`: the one that ended nearest to it,
/// at most 2 minutes before and 5 seconds after (FR-9).
pub fn piece_at(pieces: &[TurnMeta], at: i64) -> Option<TurnMeta> {
    pieces
        .iter()
        .filter(|p| p.end_ms >= at - BEFORE_MS && p.end_ms <= at + AFTER_MS)
        .min_by_key(|p| (p.end_ms - at).abs())
        .cloned()
}

/// A member's line in a channel: its seat turn's model, cost and time.
#[tauri::command]
pub async fn mates_line_meta(app: AppHandle, channel: String, mate: String, at: i64) -> Result<Option<TurnMeta>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Db>();
        let Some(found) = db.with(|conn| evo_store::channels::get_channel(conn, &channel))? else {
            return Ok(None);
        };
        let Some(seat) = found.members.iter().find(|m| m.mate_id == mate).and_then(|m| m.seat_chat_id.clone()) else {
            return Ok(None);
        };
        let Ok(path) = evo_store::transcripts::path_in(&db.transcripts, &seat) else {
            return Ok(None);
        };
        let Some(text) = evo_store::transcripts::read_state(&path, &seat).ok().flatten() else {
            return Ok(None);
        };
        let state: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        Ok(piece_at(&pieces(&state), at))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Today's cost (since local midnight) of a mate (all its chats, as Today
/// counts it) or a channel (its root and its members' seats) (FR-10).
#[tauri::command]
pub fn mates_cost_today(app: AppHandle, place: String) -> Result<f64, String> {
    let db = app.state::<Db>();
    let since = super::today::window(&chrono::Local::now()).0;
    if let Some(channel) = db.with(|conn| evo_store::channels::get_channel(conn, &place))? {
        let chats = std::iter::once(channel.chat_id.clone()).chain(channel.members.iter().filter_map(|m| m.seat_chat_id.clone()));
        let mut total = 0.0;
        for chat in chats {
            let query = evo_store::usage::UsageQuery { from_ms: Some(since), chat_id: Some(chat), ..Default::default() };
            total += db.with(|conn| evo_store::usage::summary(conn, &query))?.totals.cost_usd;
        }
        return Ok(total);
    }
    Ok(super::today::mates_since(&db, since)?.into_iter().find(|m| m.mate_id == place).map_or(0.0, |m| m.cost_usd))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(id: &str, parent: Option<&str>, at: i64, message: Value) -> Value {
        json!({ "type": "message", "id": id, "parentId": parent, "timestamp": at, "message": message })
    }

    fn reply(cost: f64, model: &str) -> Value {
        json!({ "role": "assistant", "model": model, "content": [], "usage": { "cost": { "total": cost } } })
    }

    #[test]
    fn a_line_gets_the_piece_of_work_that_wrote_it() {
        let state = json!({
            "lanes": { "main": "e6" },
            "entries": [
                entry("e1", None, 1_000, json!({ "role": "user", "content": "delivery" })),
                entry("e2", Some("e1"), 4_000, reply(0.001, "m-a")),
                entry("e3", Some("e2"), 9_000, reply(0.003, "m-b")),
                entry("e4", Some("e3"), 10_000, json!({ "role": "user", "content": "mail" })),
                entry("e5", Some("e4"), 12_000, reply(0.002, "m-b")),
                entry("e6", Some("e5"), 500_000, json!({ "role": "user", "content": "next" })),
            ]
        });
        let all = pieces(&state);
        assert_eq!(all.len(), 2);
        assert!((all[0].cost_usd - 0.004).abs() < 1e-9);
        assert_eq!(all[0].model.as_deref(), Some("m-b"));
        assert_eq!(all[0].duration_ms, 8_000);
        assert_eq!(all[1].end_ms, 12_000);
        assert_eq!(piece_at(&all, 9_500).map(|p| p.end_ms), Some(9_000));
        assert_eq!(piece_at(&all, 12_300).map(|p| p.end_ms), Some(12_000));
        assert_eq!(piece_at(&all, 400_000), None, "too long after");
        assert_eq!(piece_at(&all, 2_000), None, "no piece ended near");
    }
}
