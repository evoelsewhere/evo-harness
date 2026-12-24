//! Subagents: what they do, and the reports of those that worked on in the
//! background (docs: "Wakes" in the shell's `supervisor/wakes.rs`).

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::text;

/// Turns in a row that start for reports, not for the person (the shell's
/// `MAX_AUTO_WAKES`).
pub const MAX_WAKES: usize = 5;

/// The command that makes the engine tell what its agents do.
pub fn subscribe() -> Value {
    json!({
        "type": "mesh", "v": 1, "kind": "cmd", "op": "subscribe",
        "from": "client:evo", "to": "hub", "seq": 0, "ts": 0,
        "body": { "level": "summary" },
    })
}

struct Agent {
    title: String,
    background: bool,
    running: bool,
}

#[derive(Default)]
pub struct Agents {
    known: HashMap<String, Agent>,
    /// Agents whose reports wait for the session's next turn.
    waiting: Vec<String>,
}

impl Agents {
    /// Take in one message of the engine; a line to show when an agent did
    /// something.
    pub fn observe(&mut self, message: &Value) -> Option<String> {
        if message["type"] != "mesh" || message["kind"] != "evt" {
            return None;
        }
        let body = &message["body"];
        match message["op"].as_str()? {
            "node_state" => self.state(&body["node"]),
            "node_activity" => {
                let tool = &body["tool"];
                if tool["phase"] != "running" {
                    return None;
                }
                let title = &self.known.get(body["node"].as_str()?)?.title;
                let name = tool["name"].as_str().unwrap_or("tool");
                let line = text::tool_line(name, &tool["args"]);
                Some(format!("  [{title}] {line}"))
            }
            _ => None,
        }
    }

    fn state(&mut self, node: &Value) -> Option<String> {
        let id = node["id"].as_str()?;
        if node["kind"] == "session" {
            let waiting = node["meta"]["wake"].as_array().into_iter().flatten();
            self.waiting = waiting
                .filter_map(|id| id.as_str().map(str::to_string))
                .collect();
            return None;
        }
        let running = !matches!(node["state"].as_str(), Some("settled" | "closed"));
        let background = node["meta"]["background"] == true;
        let title = text::short(node["title"].as_str().unwrap_or("agent"), 60);
        let line = format!(
            "· agent \"{title}\" ended: {}",
            text::clean(node["status"].as_str().unwrap_or("done"))
        );
        let before = self.known.get(id);
        // The engine does not announce that a foreground agent was let go
        // into the background.
        let background = background || before.is_some_and(|agent| agent.background);
        let ended = background && !running && before.is_some_and(|agent| agent.running);
        self.known.insert(
            id.to_string(),
            Agent {
                title,
                background,
                running,
            },
        );
        ended.then_some(line)
    }

    /// The session's turn ended: what still runs goes on in the background.
    pub fn turn_ended(&mut self) {
        for agent in self.known.values_mut() {
            agent.background |= agent.running;
        }
    }

    /// Whether any agent worked in the background so far.
    pub fn any_background(&self) -> bool {
        self.known.values().any(|agent| agent.background)
    }

    /// The background agents still at work.
    pub fn at_work(&self) -> usize {
        let at_work = |agent: &&Agent| agent.background && agent.running;
        self.known.values().filter(at_work).count()
    }

    /// How many reports wait to be read.
    pub fn reports(&self) -> usize {
        self.waiting.len()
    }

    /// The prompt of the turn that reads the waiting reports.
    pub fn take_wake(&mut self) -> Option<Value> {
        if self.waiting.is_empty() {
            return None;
        }
        let titles: Vec<&str> = self
            .waiting
            .iter()
            .map(|id| self.known.get(id).map_or("agent", |a| a.title.as_str()))
            .collect();
        let message = wake_text(&titles);
        self.waiting.clear();
        Some(json!({ "type": "prompt", "message": message }))
    }
}

/// The shell's text for finished background agents (`wakes::text`): the engine
/// and the app know such a turn by it.
fn wake_text(titles: &[&str]) -> String {
    let one = titles.len() == 1;
    let quoted: Vec<String> = titles
        .iter()
        .map(|title| format!("\"{}\"", title.replace('"', "'")))
        .collect();
    let (who, report, s, them) = if one {
        ("A background agent", "Its report is", "", "it")
    } else {
        ("Background agents", "Their reports are", "s", "them")
    };
    format!(
        "<background-agents-done>\n{who} finished: {}. {report} in the message{s} above. Continue the work with {them}.\n</background-agents-done>",
        quoted.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wake_text_is_still_the_shells() {
        let shell = include_str!("../../../apps/desktop/src-tauri/src/supervisor/wakes.rs");
        let one = wake_text(&["Find \"x\""]);
        assert!(shell.contains(&format!("{one:?}")), "{one:?}");
        let two = wake_text(&["One", "Two"]);
        let (start, end) = two.split_once(". Continue").unwrap();
        for part in [format!("{start:?}"), format!("{end:?}")] {
            let part = part.trim_matches('"');
            assert!(shell.contains(part), "{part}");
        }
    }

    #[test]
    fn a_foreground_agent_that_outlives_its_turn_is_in_the_background() {
        let node = |state: &str, background: bool| {
            json!({"type": "mesh", "kind": "evt", "op": "node_state", "body": {"node": {
                "id": "s_1/a_1", "kind": "agent", "title": "Look", "state": state,
                "meta": {"background": background}}}})
        };
        let mut agents = Agents::default();
        agents.observe(&node("running", false));
        assert_eq!(agents.at_work(), 0);
        agents.turn_ended();
        assert_eq!(agents.at_work(), 1);
        assert!(agents.observe(&node("settled", true)).is_some());
        assert!(agents.any_background());
    }

    #[test]
    fn a_background_agent_is_followed_to_its_report() {
        let node = |state: &str| {
            json!({"type": "mesh", "kind": "evt", "op": "node_state", "body": {"node": {
                "id": "s_1/a_1", "kind": "agent", "title": "Look", "state": state,
                "status": "done", "meta": {"background": true}}}})
        };
        let mut agents = Agents::default();
        assert_eq!(agents.observe(&node("running")), None);
        assert_eq!(agents.at_work(), 1);
        let activity = json!({"type": "mesh", "kind": "evt", "op": "node_activity", "body": {
            "node": "s_1/a_1", "tool": {"name": "read", "args": {"path": "a.txt"}, "phase": "running"}}});
        assert_eq!(
            agents.observe(&activity).as_deref(),
            Some("  [Look] read a.txt")
        );
        assert!(agents.observe(&node("settled")).unwrap().contains("done"));
        assert_eq!(agents.observe(&node("settled")), None);
        assert_eq!(agents.at_work(), 0);
        assert!(agents.take_wake().is_none());
        agents.observe(
            &json!({"type": "mesh", "kind": "evt", "op": "node_state", "body": {"node": {
            "id": "s_1", "kind": "session", "state": "idle", "meta": {"wake": ["s_1/a_1"]}}}}),
        );
        let wake = agents.take_wake().unwrap();
        assert!(wake["message"].as_str().unwrap().contains("\"Look\""));
        assert!(agents.take_wake().is_none());
    }
}
