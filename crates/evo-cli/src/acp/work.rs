//! What the subagents of a session do, for its client (spec FR-20): their tool
//! calls, and a report while they work or a hook of the turn runs, so that a
//! long silence is not taken for a hanging agent.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{Meta, SessionInfoUpdate, SessionUpdate};
use serde_json::{json, Value};

use super::translate::{self, Translator};

/// While a subagent works the client hears of it at least this often.
pub const REPORT_EVERY: Duration = Duration::from_secs(60);

struct Agent {
    /// Its address in the engine, `s_…/a_…`.
    node: String,
    kind: String,
    title: String,
    /// The tool call that started it, or that it works for now.
    call: String,
    background: bool,
    running: bool,
    translator: Translator,
}

impl Agent {
    /// Its id as the agent knows it, the last part of the address.
    fn id(&self) -> &str {
        self.node.rsplit('/').next().unwrap_or(&self.node)
    }
}

pub struct Work {
    cwd: PathBuf,
    read: fn(&Path) -> Option<String>,
    agents: Vec<Agent>,
    /// The hooks that the engine waits for, as tasks of the report.
    hooks: Vec<Value>,
    /// When any of them last did something.
    active: Instant,
    reported: Instant,
}

impl Work {
    pub fn new(cwd: PathBuf, read: fn(&Path) -> Option<String>) -> Self {
        let now = Instant::now();
        Self {
            cwd,
            read,
            agents: Vec::new(),
            hooks: Vec::new(),
            active: now,
            reported: now,
        }
    }

    /// What the client should be told of one message of the engine; often
    /// nothing.
    pub fn updates(&mut self, message: &Value) -> Vec<SessionUpdate> {
        if message["type"] == "hook_progress" {
            return self.hook(message);
        }
        if message["type"] != "mesh" || message["kind"] != "evt" {
            return Vec::new();
        }
        let body = &message["body"];
        match message["op"].as_str() {
            Some("node_state") => self.state(&body["node"]),
            Some("node_event") => self.event(&body["node"], &body["event"]),
            _ => Vec::new(),
        }
    }

    /// The turn of the engine ended: what still runs goes on in the background.
    pub fn turn_ended(&mut self) -> Option<SessionUpdate> {
        let mut changed = false;
        for agent in self.agents.iter_mut().filter(|agent| agent.running) {
            changed |= !std::mem::replace(&mut agent.background, true);
        }
        changed.then(|| self.report())
    }

    /// When the next report is due, if a subagent works or a hook runs.
    pub fn due(&self) -> Option<Instant> {
        let works = !self.hooks.is_empty() || self.agents.iter().any(|agent| agent.running);
        works.then(|| self.reported + REPORT_EVERY)
    }

    /// Who works now, and since when nobody did anything.
    pub fn report(&mut self) -> SessionUpdate {
        self.reported = Instant::now();
        // A hook says nothing until it ends, and the engine ends it in time.
        if !self.hooks.is_empty() {
            self.active = self.reported;
        }
        let mut tasks: Vec<Value> = self
            .agents
            .iter()
            .filter(|agent| agent.running)
            .map(|agent| {
                json!({
                    "id": agent.id(),
                    "type": agent.kind,
                    "title": agent.title,
                    "background": agent.background,
                    "parentToolCallId": agent.call,
                })
            })
            .collect();
        tasks.extend(self.hooks.iter().cloned());
        let idle = u64::try_from(self.active.elapsed().as_millis()).unwrap_or(u64::MAX);
        fact(
            "work",
            json!({ "inFlight": tasks.len(), "idleMs": idle, "tasks": tasks }),
        )
    }

    /// `hook_progress`: `id` tells hooks apart that run at the same time, and
    /// `agentId` whose they are when it is not the session's agent.
    fn hook(&mut self, message: &Value) -> Vec<SessionUpdate> {
        let event = message["event"].as_str().unwrap_or_default();
        let id = message["id"].as_str().unwrap_or(event);
        let id = json!(format!("hook:{id}"));
        let before = self.hooks.len();
        self.hooks.retain(|hook| hook["id"] != id);
        if message["active"] == true {
            let mut hook = json!({ "id": id, "type": "hook", "title": event, "background": false });
            let of = message["agentId"].as_str();
            if let Some(agent) = self.agents.iter().find(|agent| Some(agent.id()) == of) {
                hook["parentToolCallId"] = json!(agent.call);
            }
            self.hooks.push(hook);
        }
        match self.hooks.len() == before {
            true => Vec::new(),
            false => vec![self.report()],
        }
    }

    fn state(&mut self, node: &Value) -> Vec<SessionUpdate> {
        let (Some(id), "agent") = (node["id"].as_str(), node["kind"].as_str().unwrap_or("")) else {
            return Vec::new();
        };
        let word = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let meta = &node["meta"];
        let running = !matches!(node["state"].as_str(), Some("settled" | "closed"));
        self.active = Instant::now();
        let at = self.agents.iter().position(|agent| agent.node == id);
        let before = at.is_some_and(|at| self.agents[at].running);
        let agent = match at {
            Some(at) => &mut self.agents[at],
            None => {
                // In a worktree of its own its paths are meant from there.
                let cwd = meta["worktree"]["path"].as_str().map(PathBuf::from);
                let cwd = cwd.unwrap_or_else(|| self.cwd.clone());
                self.agents.push(Agent {
                    node: id.to_string(),
                    kind: word(&meta["agentType"]),
                    title: word(&node["title"]),
                    call: String::new(),
                    background: false,
                    running: false,
                    translator: Translator::new(cwd, self.read),
                });
                self.agents.last_mut().expect("just added")
            }
        };
        agent.running = running;
        if let Some(call) = meta["callId"].as_str() {
            agent.call = call.to_string();
        }
        if running && !before {
            agent.background = meta["background"] == true;
        }
        match running == before {
            true => Vec::new(),
            false => vec![self.report()],
        }
    }

    fn event(&mut self, node: &Value, event: &Value) -> Vec<SessionUpdate> {
        let Some(agent) = self.agents.iter_mut().find(|agent| agent.node == *node) else {
            return Vec::new();
        };
        self.active = Instant::now();
        if let Some(mut retry) = retry(event) {
            retry["parentToolCallId"] = json!(agent.call);
            return vec![fact("retry", retry)];
        }
        // Its words are in its report, and its task list is not the agent's.
        if event["type"] == "message_update" {
            return Vec::new();
        }
        let (id, call) = (agent.id().to_string(), agent.call.clone());
        let updates = agent.translator.updates(event).into_iter();
        updates
            .filter_map(|update| translate::of_agent(update, &id, &call))
            .collect()
    }
}

/// A fact about the session that the protocol has no field for.
pub fn fact(key: &str, value: Value) -> SessionUpdate {
    let meta = Meta::from_iter([("evo".to_string(), json!({ key: value }))]);
    SessionUpdate::SessionInfoUpdate(SessionInfoUpdate::new().meta(meta))
}

/// The provider failed and the engine tries again (spec FR-21).
pub fn retry(message: &Value) -> Option<Value> {
    if message["type"] != "retry_scheduled" {
        return None;
    }
    let error = crate::text::plain_error(message["error"].as_str().unwrap_or_default());
    let mut retry = json!({
        "attempt": message["attempt"],
        "maxRetries": message["maxRetries"],
        "delayMs": message["delayMs"],
    });
    if let Some(status) = super::http_status(&error) {
        retry["httpStatus"] = json!(status);
    }
    retry["error"] = json!(error);
    Some(retry)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(id: &str, state: &str, background: bool) -> Value {
        json!({ "type": "mesh", "kind": "evt", "op": "node_state", "body": { "node": {
            "id": id, "kind": "agent", "title": "Look", "state": state,
            "meta": { "agentType": "explore", "background": background, "callId": "c1" } } } })
    }

    fn work(update: &SessionUpdate) -> Value {
        serde_json::to_value(update).unwrap()["_meta"]["evo"]["work"].clone()
    }

    #[test]
    fn a_report_is_due_only_while_somebody_works() {
        let mut all = Work::new("/work".into(), |_| None);
        assert!(all.due().is_none());
        let started = all.updates(&state("s_1/a_1", "running", false));
        assert_eq!(work(&started[0])["inFlight"], 1);
        assert_eq!(all.due(), Some(all.reported + REPORT_EVERY));
        // The same again is no news.
        assert!(all.updates(&state("s_1/a_1", "running", false)).is_empty());
        all.updates(&state("s_1/a_2", "running", true));
        let one_left = all.updates(&state("s_1/a_1", "settled", false));
        assert_eq!(work(&one_left[0])["tasks"][0]["id"], "a_2");
        let none = all.updates(&state("s_1/a_2", "settled", true));
        assert_eq!(work(&none[0])["tasks"], json!([]));
        assert!(all.due().is_none());
    }

    #[test]
    fn the_time_without_a_sign_grows_until_the_next_one() {
        let mut all = Work::new("/work".into(), |_| None);
        all.updates(&state("s_1/a_1", "running", false));
        all.active -= Duration::from_secs(90);
        assert!(work(&all.report())["idleMs"].as_u64().unwrap() >= 90_000);
        let text = json!({ "type": "mesh", "kind": "evt", "op": "node_event", "body": {
            "node": "s_1/a_1", "event": { "type": "message_update",
                "eventType": "text_delta", "delta": "x" } } });
        assert!(all.updates(&text).is_empty());
        assert!(work(&all.report())["idleMs"].as_u64().unwrap() < 90_000);
    }

    #[test]
    fn a_hook_that_the_turn_waits_for_is_work() {
        let mut all = Work::new("/work".into(), |_| None);
        let hook =
            |active: bool| json!({ "type": "hook_progress", "event": "Stop", "active": active });
        assert!(all.updates(&hook(false)).is_empty());
        let started = work(&all.updates(&hook(true))[0]);
        assert_eq!(started["inFlight"], 1);
        let task =
            json!({ "id": "hook:Stop", "type": "hook", "title": "Stop", "background": false });
        assert_eq!(started["tasks"], json!([task]));
        assert!(all.due().is_some());
        assert!(all.updates(&hook(true)).is_empty());
        // It cannot give a sign, so its time does not count as idle.
        all.active -= Duration::from_secs(90);
        assert!(work(&all.report())["idleMs"].as_u64().unwrap() < 1_000);
        assert_eq!(work(&all.updates(&hook(false))[0])["inFlight"], 0);
        assert!(all.due().is_none());
    }

    #[test]
    fn hooks_of_several_subagents_are_told_apart() {
        let mut all = Work::new("/work".into(), |_| None);
        all.updates(&state("s_1/a_1", "running", false));
        let hook = |id: &str, active: bool| {
            json!({ "type": "hook_progress", "event": "SubagentStop", "id": id,
                "agentId": "a_1", "active": active })
        };
        all.updates(&hook("h1", true));
        let two = work(&all.updates(&hook("h2", true))[0]);
        assert_eq!(two["inFlight"], 3);
        assert_eq!(two["tasks"][1]["id"], "hook:h1");
        assert_eq!(two["tasks"][1]["title"], "SubagentStop");
        assert_eq!(two["tasks"][1]["parentToolCallId"], "c1");
        let one = work(&all.updates(&hook("h1", false))[0]);
        assert_eq!(one["tasks"][1]["id"], "hook:h2");
    }

    #[test]
    fn one_that_works_on_after_the_turn_is_in_the_background() {
        let mut all = Work::new("/work".into(), |_| None);
        assert!(all.turn_ended().is_none());
        all.updates(&state("s_1/a_1", "running", false));
        let told = all.turn_ended().unwrap();
        assert_eq!(work(&told)["tasks"][0]["background"], true);
        assert!(all.turn_ended().is_none());
    }
}
