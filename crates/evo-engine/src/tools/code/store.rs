//! `store(key, value)` / `load(key)`: small JSON values a program keeps for
//! later programs in the same chat (docs/features/code-mode/spec.md, FR-31;
//! pi's `codemode-store` entries).
//!
//! A run that succeeds and wrote values appends one session entry,
//! `evo.code_mode.store.v1` with `{ set: { key: json }, delete: [key] }`. A
//! program starts with the values of the entries on its branch, replayed from
//! the root, so another branch does not see them. The program never touches
//! the session: it gets a snapshot and hands back its writes, which the
//! engine saves (ADR 0025).

use serde_json::{json, Map, Value};

use evo_harness::agent_harness::AgentHarness;
use evo_harness::session::types::{BranchBounds, Entry, EntryQuery};

/// The entry's custom type.
pub const ENTRY: &str = "evo.code_mode.store.v1";

/// The values on the harness's current branch: key → the value's JSON text.
pub async fn snapshot(harness: &AgentHarness) -> Map<String, Value> {
    let query = EntryQuery {
        custom_type: Some(ENTRY.into()),
        ..Default::default()
    };
    let mut entries = harness
        .clone()
        .find_entries_on_branch(&query, &BranchBounds::default())
        .await
        .unwrap_or_default();
    // Replay from the root.
    entries.sort_by_key(|entry| entry.base().seq);
    let mut values = Map::new();
    for entry in entries {
        let Entry::Custom(custom) = entry else {
            continue;
        };
        let Some(data) = custom.data else {
            continue;
        };
        for key in data["delete"].as_array().into_iter().flatten() {
            if let Some(key) = key.as_str() {
                values.remove(key);
            }
        }
        if let Some(set) = data["set"].as_object() {
            for (key, value) in set {
                values.insert(key.clone(), Value::String(value.to_string()));
            }
        }
    }
    values
}

/// Save a successful run's writes, in order (`None` deletes), as one entry.
pub async fn save(harness: &AgentHarness, writes: &[(String, Option<String>)]) {
    if writes.is_empty() {
        return;
    }
    let mut set = Map::new();
    let mut delete: Vec<String> = Vec::new();
    for (key, value) in writes {
        match value
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        {
            Some(value) => {
                delete.retain(|k| k != key);
                set.insert(key.clone(), value);
            }
            None => {
                set.remove(key);
                if !delete.contains(key) {
                    delete.push(key.clone());
                }
            }
        }
    }
    let _ = harness
        .append_custom_entry(ENTRY, Some(json!({ "set": set, "delete": delete })))
        .await;
}
