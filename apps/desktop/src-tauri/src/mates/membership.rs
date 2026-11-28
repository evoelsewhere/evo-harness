//! Membership lines in channels (docs/features/evo-mates-team-work/spec.md,
//! FR-11, FR-12): when the person changes a channel's members, lead, reply
//! rule or name, or pauses or resumes a member, the channel shows a line.
//! The lines are `notice` entries posted through the channel's engine
//! (`channel_post_notice`), started when it has none; mates never read them
//! (their members come from the channel's role).

use evo_store::channels::Channel;
use serde_json::json;
use tauri::{AppHandle, Manager};

use crate::db::Db;

/// One line: its notice, its words and the mate it is about.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub notice: &'static str,
    pub text: String,
    pub author: Option<String>,
}

/// The reply rule in words.
pub fn rule_words(rule: &str) -> &'static str {
    match rule {
        "lead" => "Replies: the lead answers",
        "everyone" => "Replies: every mate answers",
        "mentioned" => "Replies: only mates you @mention",
        _ => "Replies: Evo picks who answers",
    }
}

/// What changed between `before` and `after`, in the spec's order (FR-11).
pub fn membership_lines(before: &Channel, after: &Channel, name_of: &dyn Fn(&str) -> String) -> Vec<Line> {
    let ids = |c: &Channel| c.members.iter().map(|m| m.mate_id.clone()).collect::<Vec<_>>();
    let (was, now) = (ids(before), ids(after));
    let mut lines = Vec::new();
    for id in now.iter().filter(|id| !was.contains(id)) {
        lines.push(Line { notice: "member_joined", text: format!("{} joined", name_of(id)), author: Some(id.clone()) });
    }
    for id in was.iter().filter(|id| !now.contains(id)) {
        lines.push(Line { notice: "member_left", text: format!("{} left", name_of(id)), author: Some(id.clone()) });
    }
    if before.lead_mate_id != after.lead_mate_id {
        lines.push(match &after.lead_mate_id {
            Some(lead) => Line { notice: "lead_changed", text: format!("{} is now the lead", name_of(lead)), author: Some(lead.clone()) },
            None => Line { notice: "lead_changed", text: "No lead now".into(), author: None },
        });
    }
    if before.reply_rule != after.reply_rule {
        lines.push(Line { notice: "rule_changed", text: rule_words(&after.reply_rule).into(), author: None });
    }
    if before.name != after.name {
        lines.push(Line { notice: "renamed", text: format!("Renamed to #{}", after.name), author: None });
    }
    lines
}

/// Post `lines` in the channel whose root chat is `chat`, starting its
/// engine when it has none; a failure is logged, never the save's (FR-12).
pub async fn post(app: &AppHandle, chat: &str, lines: &[Line]) {
    use crate::supervisor::{AppHost, EngineSupervisor, EnsureRequest, Host, Reason};
    if lines.is_empty() {
        return;
    }
    let host = AppHost(app.clone());
    let running = app.state::<crate::engine::EngineState>().running().await.iter().any(|c| c == chat);
    if !running {
        let request = EnsureRequest { chat: chat.to_string(), cwd: None, options: None, restore: true, restart: false, reason: Reason::Mail };
        if let Err(error) = app.state::<EngineSupervisor>().ensure(&host, request).await {
            warn(app, chat, &format!("membership lines: {error}"));
            return;
        }
    }
    for line in lines {
        let params = json!({ "notice": line.notice, "text": line.text, "author": line.author });
        if let Err(error) = host.request(chat, "channel_post_notice", params).await {
            warn(app, chat, &format!("membership line: {error}"));
        }
    }
}

fn warn(app: &AppHandle, chat: &str, text: &str) {
    app.state::<Db>().log(evo_store::logs::NewLog::new("warn", "mates", text.to_string()).chat(Some(chat)));
}

/// A mate was paused or resumed: a line in every channel it is in (FR-11).
pub async fn mate_paused(app: &AppHandle, mate: &str, name: &str, paused: bool) {
    let channels = app.state::<Db>().with(|conn| evo_store::channels::list_channels(conn)).unwrap_or_default();
    let line = Line {
        notice: if paused { "member_paused" } else { "member_resumed" },
        text: if paused { format!("{name} is paused") } else { format!("{name} resumed") },
        author: Some(mate.to_string()),
    };
    for channel in channels.iter().filter(|c| c.members.iter().any(|m| m.mate_id == mate)) {
        post(app, &channel.chat_id, std::slice::from_ref(&line)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evo_store::channels::Member;

    fn channel(name: &str, rule: &str, lead: Option<&str>, members: &[&str]) -> Channel {
        Channel {
            id: "c".into(),
            name: name.into(),
            instructions: String::new(),
            reply_rule: rule.into(),
            lead_mate_id: lead.map(str::to_string),
            folder: None,
            chat_id: "chat-c".into(),
            pinned: false,
            hidden: false,
            position: 0,
            members: members.iter().map(|m| Member { mate_id: (*m).into(), seat_chat_id: None, position: 0 }).collect(),
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn each_change_is_one_line_in_order() {
        let name_of = |id: &str| match id {
            "a" => "Analyst".to_string(),
            "p" => "Planner".to_string(),
            "w" => "Writer".to_string(),
            other => other.to_string(),
        };
        let before = channel("launch", "auto", None, &["w", "p"]);
        let after = channel("launch-v2", "lead", Some("p"), &["p", "a"]);
        let lines = membership_lines(&before, &after, &name_of);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["Analyst joined", "Writer left", "Planner is now the lead", "Replies: the lead answers", "Renamed to #launch-v2"]);
        assert_eq!(lines[0].author.as_deref(), Some("a"));
        assert_eq!(lines[3].notice, "rule_changed");
        let unlead = membership_lines(&after, &channel("launch-v2", "lead", None, &["p", "a"]), &name_of);
        assert_eq!(unlead, [Line { notice: "lead_changed", text: "No lead now".into(), author: None }]);
        assert!(membership_lines(&before, &before, &name_of).is_empty());
    }
}
