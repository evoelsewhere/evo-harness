//! Add a mate to this conversation (docs/features/evo-mates-team-work/
//! spec.md, FR-13, FR-14): a direct chat stays one mate and the person
//! (evo-mates FR-50), so adding a mate makes a new channel with both, whose
//! first line is a share card "Started from your chat with Writer" carrying
//! the chat's last messages. Mates read it as information: it wakes nobody.

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::db::Db;

/// The most characters of context the share carries.
pub const CONTEXT_MAX: usize = 4_000;
/// The most messages the person may bring.
pub const LAST_MAX: usize = 30;

/// "Writer & Analyst", "Writer, Analyst & Kai"; the first name no channel
/// has ("Writer & Analyst 2").
pub fn channel_name(names: &[String], existing: &[String]) -> String {
    let base = match names {
        [] => "New channel".to_string(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} & {last}", rest.join(", ")),
    };
    super::team_file::free_name(&base, existing)
}

/// The share's words (FR-14): where it started, then the last messages,
/// oldest first, cut at a message to stay within [`CONTEXT_MAX`].
pub fn context_share(mate: &str, lines: &[(String, String)]) -> String {
    let head = format!("Started from your chat with {mate}.");
    let mut kept: Vec<String> = Vec::new();
    let mut size = head.len();
    for (who, text) in lines.iter().rev() {
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = format!("{who}: {flat}");
        if size + line.len() + 1 > CONTEXT_MAX {
            break;
        }
        size += line.len() + 1;
        kept.push(line);
    }
    kept.reverse();
    if kept.is_empty() {
        head
    } else {
        format!("{head}\n\n{}", kept.join("\n"))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FromChat {
    pub mate: String,
    pub others: Vec<String>,
    #[serde(default)]
    pub last: usize,
}

/// Make the channel, write its first line and record the share (FR-13, FR-14).
#[tauri::command]
pub async fn channels_from_chat(app: AppHandle, input: FromChat) -> Result<evo_store::channels::Channel, String> {
    let db = app.state::<Db>();
    let mates = db.with(|conn| evo_store::mates::list_mates(conn))?;
    let mate = mates.iter().find(|m| m.id == input.mate).ok_or("That mate is gone.")?.clone();
    let others: Vec<&evo_store::mates::Mate> = input.others.iter().filter(|id| **id != mate.id).filter_map(|id| mates.iter().find(|m| &m.id == id)).collect();
    if others.is_empty() {
        return Err("Pick a mate to add.".into());
    }
    let existing: Vec<String> = db.with(|conn| evo_store::channels::list_channels(conn))?.into_iter().map(|c| c.name).collect();
    let names: Vec<String> = std::iter::once(mate.name.clone()).chain(others.iter().map(|m| m.name.clone())).collect();
    let input_channel = super::channels::CreateChannel {
        name: channel_name(&names, &existing),
        instructions: String::new(),
        reply_rule: None,
        lead_mate_id: None,
        folder: None,
        members: std::iter::once(mate.id.clone()).chain(others.iter().map(|m| m.id.clone())).collect(),
    };
    let channel = super::channels::channels_create(app.clone(), input_channel).await?;

    // The last messages of the chat, the person's and the mate's words.
    let last = input.last.min(LAST_MAX);
    let lines: Vec<(String, String, String)> = if last == 0 {
        Vec::new()
    } else {
        let state: Option<Value> = evo_store::transcripts::path_in(&db.transcripts, &mate.chat_id)
            .ok()
            .and_then(|path| evo_store::transcripts::read_state(&path, &mate.chat_id).ok().flatten())
            .and_then(|text| serde_json::from_str(&text).ok());
        let units = state.map(|s| super::search::units_of_mate(&s, &mate.id)).unwrap_or_default();
        let start = units.len().saturating_sub(last);
        units[start..]
            .iter()
            .filter(|u| !u.text.trim().is_empty())
            .map(|u| (u.line.clone(), if u.author == "you" { "You".to_string() } else { mate.name.clone() }, u.text.clone()))
            .collect()
    };
    let pairs: Vec<(String, String)> = lines.iter().map(|(_, who, text)| (who.clone(), text.clone())).collect();
    let text = context_share(&mate.name, &pairs);
    let from = format!("your chat with {}", mate.name);
    let share = evo_store::links::NewShare {
        from_chat: mate.chat_id.clone(),
        from_lines: lines.iter().map(|(line, _, _)| line.clone()).collect(),
        excerpt: text.chars().take(200).collect(),
        to_chat: channel.chat_id.clone(),
        note: String::new(),
        by: "person".into(),
    };
    if let Err(error) = db.with(|conn| evo_store::links::record_share(conn, &share).map(|_| ())) {
        db.log(evo_store::logs::NewLog::new("warn", "mates", format!("from chat: {error}")).chat(Some(&channel.chat_id)));
    }
    super::links::changed(&app);
    // The channel opens at once; its first line follows once its engine runs
    // (product owner e2e: "Opening…" waited on the engine and the share).
    let (app2, chat) = (app.clone(), channel.chat_id.clone());
    tauri::async_runtime::spawn(async move { post_share(&app2, &chat, &from, &text).await });
    Ok(channel)
}

/// Post the share card, starting the channel's engine (FR-14).
async fn post_share(app: &AppHandle, chat: &str, from: &str, text: &str) {
    use crate::supervisor::{AppHost, EngineSupervisor, EnsureRequest, Host, Reason};
    let host = AppHost(app.clone());
    let running = app.state::<crate::engine::EngineState>().running().await.iter().any(|c| c == chat);
    if !running {
        let request = EnsureRequest { chat: chat.to_string(), cwd: None, options: None, restore: true, restart: false, reason: Reason::Mail };
        if app.state::<EngineSupervisor>().ensure(&host, request).await.is_err() {
            return;
        }
    }
    let params = json!({ "by": "person", "from": from, "text": text, "files": [] });
    if let Err(error) = host.request(chat, "channel_post_share", params).await {
        app.state::<Db>().log(evo_store::logs::NewLog::new("warn", "mates", format!("from chat share: {error}")).chat(Some(chat)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_join_and_stay_free() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(channel_name(&names(&["Writer", "Analyst"]), &[]), "Writer & Analyst");
        assert_eq!(channel_name(&names(&["Writer", "Analyst", "Kai"]), &[]), "Writer, Analyst & Kai");
        assert_eq!(channel_name(&names(&["Writer", "Analyst"]), &names(&["writer & analyst"])), "Writer & Analyst 2");
    }

    #[test]
    fn context_is_oldest_first_and_cut_at_a_message() {
        let lines = vec![("You".to_string(), "Draft\nthe intro".to_string()), ("Writer".to_string(), "Done.".to_string())];
        assert_eq!(context_share("Writer", &lines), "Started from your chat with Writer.\n\nYou: Draft the intro\nWriter: Done.");
        assert_eq!(context_share("Writer", &[]), "Started from your chat with Writer.");
        let long: Vec<(String, String)> = (0..40).map(|i| ("You".to_string(), format!("{i} {}", "x".repeat(200)))).collect();
        let text = context_share("Writer", &long);
        assert!(text.len() <= CONTEXT_MAX);
        assert!(text.ends_with(&"x".repeat(200)), "the newest message is kept");
        assert!(!text.contains("\nYou: 0 "), "the oldest went first");
    }
}
