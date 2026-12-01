//! The prompt cache contract (docs/features/prompt-cache/spec.md, FR-1 to
//! FR-7; plan 3.2 to 3.5).
//!
//! A lane's prompt prefix is the tools, the system prompt and the model with
//! its cache retention. Providers that cache prompts only reuse a prefix that
//! is byte for byte the one they saw before, so a lane keeps its system
//! prompt fixed ([`Frozen`]) until a boundary: a tool change with a reason
//! ([`PrefixChange`]), compaction, a model or retention change, or the
//! harness starting. Changes to the system prompt's parts between boundaries
//! become [`PartUpdate`]s that the harness stores as hidden `promptUpdate`
//! messages at the end of the conversation instead of editing the prefix.
//!
//! Each request's [`Fingerprint`] (hashes only, never prompt text, NFR-2) is
//! compared with the lane's previous one, so a change that came without a
//! boundary is named as unexpected (FR-7). A [`PrefixObserver`] gets the
//! request's [`PrefixRequest`] with the response it produced.

use std::collections::{BTreeMap, HashMap};

use evo_ai::provider::CacheRetention;
use evo_ai::types::{AssistantMessage, Tool};
use sha2::{Digest, Sha256};

/// The custom message type of an update note.
pub const UPDATE_TYPE: &str = "promptUpdate";

/// The key of the skills list part, which the harness builds itself.
pub const SKILLS_KEY: &str = "skills";

/// The key of a system prompt given as one string.
pub const BASE_KEY: &str = "base";

/// One named piece of the system prompt, such as the memory list or one
/// project instruction file. Keys are stable across reloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptPart {
    pub key: String,
    pub text: String,
}

impl PromptPart {
    pub fn new(key: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            text: text.into(),
        }
    }
}

/// Why the tool list changed. Every reason but [`PrefixChange::Reload`] is a
/// boundary (FR-2); a reload must leave the tools as they were (FR-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefixChange {
    /// Code mode was switched on or off.
    CodeMode,
    /// The app's or connectors' tools were configured.
    AppTools,
    /// A different agent type or role.
    AgentType,
    /// The active tool set changed.
    ActiveTools,
    /// Any other tool change (callers that give no reason).
    Tools,
    /// Resources were reloaded; the tools should come out the same.
    Reload,
}

impl PrefixChange {
    /// The boundary this change is, if it is one.
    pub fn boundary(self) -> Option<&'static str> {
        match self {
            PrefixChange::CodeMode => Some("code_mode"),
            PrefixChange::AppTools => Some("app_tools"),
            PrefixChange::AgentType => Some("agent_type"),
            PrefixChange::ActiveTools => Some("active_tools"),
            PrefixChange::Tools => Some("tools"),
            PrefixChange::Reload => None,
        }
    }
}

/// A short hash of `bytes`: the first 16 hex characters of SHA-256.
pub fn hash(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The hash of a tool list as it is serialized for a request.
pub fn tools_hash(tools: &[Tool]) -> String {
    hash(&serde_json::to_vec(tools).unwrap_or_default())
}

/// The model part of a prefix: provider, model and cache retention.
pub fn model_key(provider: &str, model: &str, retention: CacheRetention) -> String {
    format!("{provider}/{model}#{}", retention_name(retention))
}

fn retention_name(retention: CacheRetention) -> &'static str {
    match retention {
        CacheRetention::None => "none",
        CacheRetention::Short => "short",
        CacheRetention::Long => "long",
    }
}

/// Hashes of one request's prefix parts (FR-6).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fingerprint {
    pub tools: String,
    pub system: String,
    pub model: String,
}

impl Fingerprint {
    pub fn of(tools: &[Tool], system: Option<&str>, model: &str) -> Self {
        Self {
            tools: tools_hash(tools),
            system: hash(system.unwrap_or_default().as_bytes()),
            model: hash(model.as_bytes()),
        }
    }

    /// The first part that differs from `other`, in prefix order.
    pub fn changed_part(&self, other: &Fingerprint) -> Option<&'static str> {
        if self.tools != other.tools {
            Some("tools")
        } else if self.system != other.system {
            Some("system")
        } else if self.model != other.model {
            Some("model")
        } else {
            None
        }
    }
}

/// What the harness knows about one request when its response arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixRequest {
    pub fingerprint: Fingerprint,
    pub retention: CacheRetention,
    /// The first request this harness made on the lane.
    pub first: bool,
    /// The lane's history held earlier responses (so a first request is the
    /// harness starting on an existing chat, not a new chat).
    pub resumed: bool,
    /// The boundary that came before this request (`compaction`, `model`,
    /// `app_tools`, `engine_start`, …).
    pub boundary: Option<String>,
    /// A prefix part that changed with no boundary: `tools`, `system`.
    pub unexpected: Option<String>,
    /// When the request was sent.
    pub at_ms: i64,
    /// When the lane's previous request was sent: the cache was last used
    /// then (an idle gap past the retention means it expired).
    pub previous_at_ms: Option<i64>,
    /// The whole prompt of the lane's previous response (input, cache read
    /// and cache write): what this request could read from the cache.
    pub previous_prompt_tokens: Option<i64>,
    /// The model has models.dev cache prices: its provider caches prompts.
    pub caches: bool,
}

/// Told about every response with the request that produced it (FR-6).
pub trait PrefixObserver: Send + Sync {
    fn on_response(&self, request: &PrefixRequest, message: &AssistantMessage);
}

/// A part that changed since the agent last saw it: its new text, or `None`
/// when it was removed (FR-3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartUpdate {
    pub key: String,
    pub text: Option<String>,
}

impl PartUpdate {
    /// The note the agent reads.
    pub fn note(&self) -> String {
        let name = part_name(&self.key);
        match &self.text {
            Some(text) => format!(
                "<prompt-update part=\"{}\">\n{name} changed since the start of this conversation. \
                 This replaces the earlier version:\n\n{}\n</prompt-update>",
                self.key,
                text.trim()
            ),
            None => format!(
                "<prompt-update part=\"{}\">\n{name} was removed since the start of this \
                 conversation; disregard the earlier version.\n</prompt-update>",
                self.key
            ),
        }
    }
}

fn part_name(key: &str) -> String {
    match key {
        BASE_KEY => "The system instructions".into(),
        SKILLS_KEY => "The skills list".into(),
        "memory" => "The memory list".into(),
        "role" => "The session role".into(),
        other => match other.split_once(':') {
            Some(("context", path)) => format!("The project instructions in {path}"),
            Some(("plugin", id)) => format!("The instructions of plugin {id}"),
            _ => format!("The \"{other}\" instructions"),
        },
    }
}

/// The inputs a lane's prefix is built from at the start of a run.
#[derive(Debug, Clone, Copy)]
pub struct PrefixInputs<'a> {
    pub system: &'a str,
    pub parts: &'a [PromptPart],
    pub tools: &'a str,
    pub model: &'a str,
}

/// What a lane sends this run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved {
    pub system: String,
    pub updates: Vec<PartUpdate>,
}

#[derive(Debug, Clone)]
struct Frozen {
    system: String,
    /// What the agent has seen of each part: the frozen text, or the text of
    /// the last update note sent for it.
    seen: BTreeMap<String, String>,
    tools: String,
    model: String,
}

#[derive(Debug, Default)]
struct LanePrefix {
    frozen: Option<Frozen>,
    /// A boundary waiting for the next resolve.
    boundary: Option<String>,
    /// Reported with the next request.
    next_boundary: Option<String>,
    next_unexpected: Option<String>,
    last_sent: Option<Fingerprint>,
    last_at_ms: Option<i64>,
    last_prompt_tokens: Option<i64>,
    requests: u64,
}

/// Every lane's fixed prefix. One per harness; shared by its lanes.
#[derive(Debug, Default)]
pub struct PrefixState {
    lanes: HashMap<String, LanePrefix>,
}

fn seen_of(parts: &[PromptPart]) -> BTreeMap<String, String> {
    parts
        .iter()
        .map(|part| (part.key.clone(), part.text.clone()))
        .collect()
}

impl PrefixState {
    /// A boundary on `lane` (compaction).
    pub fn mark_boundary(&mut self, lane: &str, kind: &str) {
        self.lanes.entry(lane.to_owned()).or_default().boundary = Some(kind.to_owned());
    }

    /// A tool change on every lane (the tools are shared). A reload marks
    /// nothing: if its tools differ, the next resolve names it unexpected.
    pub fn mark_change(&mut self, change: PrefixChange) {
        if let Some(kind) = change.boundary() {
            for lane in self.lanes.values_mut() {
                if lane.frozen.is_some() {
                    lane.boundary = Some(kind.to_owned());
                }
            }
        }
    }

    /// The agent already knows `key` is now `text` (its own tool call made
    /// the change, A-7): no update note for it.
    pub fn acknowledge(&mut self, key: &str, text: &str) {
        for lane in self.lanes.values_mut() {
            if let Some(frozen) = lane.frozen.as_mut() {
                frozen.seen.insert(key.to_owned(), text.to_owned());
            }
        }
    }

    /// The system prompt `lane` sends this run, and with `take_updates` the
    /// update notes it owes the agent. Refreezes at a boundary.
    pub fn resolve(
        &mut self,
        lane: &str,
        inputs: PrefixInputs<'_>,
        take_updates: bool,
    ) -> Resolved {
        let state = self.lanes.entry(lane.to_owned()).or_default();
        let mut boundary = state.boundary.take();
        let mut unexpected = None;
        if let (None, Some(frozen)) = (&boundary, &state.frozen) {
            if frozen.model != inputs.model {
                boundary = Some("model".into());
            } else if frozen.tools != inputs.tools {
                unexpected = Some("tools".to_owned());
            } else {
                let mut frozen = frozen.clone();
                let mut updates = Vec::new();
                if take_updates {
                    let current = seen_of(inputs.parts);
                    for (key, text) in &current {
                        if frozen.seen.get(key) != Some(text) {
                            updates.push(PartUpdate {
                                key: key.clone(),
                                text: Some(text.clone()),
                            });
                        }
                    }
                    for key in frozen.seen.keys() {
                        if !current.contains_key(key) {
                            updates.push(PartUpdate {
                                key: key.clone(),
                                text: None,
                            });
                        }
                    }
                    frozen.seen = current;
                }
                let system = frozen.system.clone();
                state.frozen = Some(frozen);
                return Resolved { system, updates };
            }
        }
        let first_freeze = state.frozen.is_none();
        state.frozen = Some(Frozen {
            system: inputs.system.to_owned(),
            seen: seen_of(inputs.parts),
            tools: inputs.tools.to_owned(),
            model: inputs.model.to_owned(),
        });
        if !first_freeze {
            if boundary.is_some() {
                state.next_boundary = boundary;
            }
            if unexpected.is_some() {
                state.next_unexpected = unexpected;
            }
        }
        Resolved {
            system: inputs.system.to_owned(),
            updates: Vec::new(),
        }
    }

    /// Record a request about to be sent on `lane` and say what came before
    /// it (FR-6, FR-7).
    pub fn on_request(
        &mut self,
        lane: &str,
        fingerprint: Fingerprint,
        retention: CacheRetention,
        resumed: bool,
        at_ms: i64,
    ) -> PrefixRequest {
        let state = self.lanes.entry(lane.to_owned()).or_default();
        let first = state.requests == 0;
        state.requests += 1;
        let mut boundary = state.next_boundary.take();
        let mut unexpected = state.next_unexpected.take();
        if boundary.is_none() && unexpected.is_none() {
            if let Some(last) = &state.last_sent {
                match last.changed_part(&fingerprint) {
                    Some("model") => boundary = Some("model".into()),
                    Some(part) => unexpected = Some(part.to_owned()),
                    None => {}
                }
            }
        }
        if first && resumed && boundary.is_none() {
            boundary = Some("engine_start".into());
        }
        if let Some(part) = &unexpected {
            tracing::warn!(lane, part, "prompt prefix changed without a boundary");
        }
        state.last_sent = Some(fingerprint.clone());
        let previous_at_ms = state.last_at_ms.replace(at_ms);
        PrefixRequest {
            fingerprint,
            retention,
            first,
            resumed,
            boundary,
            unexpected,
            at_ms,
            previous_at_ms,
            previous_prompt_tokens: state.last_prompt_tokens,
            caches: false,
        }
    }

    /// The response to the lane's last request used `prompt_tokens` in all.
    pub fn on_response(&mut self, lane: &str, prompt_tokens: i64) {
        self.lanes
            .entry(lane.to_owned())
            .or_default()
            .last_prompt_tokens = Some(prompt_tokens);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evo_ai::types::Schema;
    use serde_json::json;

    fn tool(name: &str) -> Tool {
        Tool {
            name: name.into(),
            description: format!("{name} tool"),
            parameters: Schema::new(json!({"type": "object"})),
            constrained_sampling: None,
        }
    }

    fn parts(memory: &str) -> Vec<PromptPart> {
        vec![
            PromptPart::new(BASE_KEY, "rules"),
            PromptPart::new("memory", memory),
        ]
    }

    fn inputs<'a>(system: &'a str, parts: &'a [PromptPart], tools: &'a str) -> PrefixInputs<'a> {
        PrefixInputs {
            system,
            parts,
            tools,
            model: "p/m#short",
        }
    }

    // FR-5: equal inputs give equal hashes, in any harness.
    #[test]
    fn fingerprints_are_stable_and_name_the_part_that_changed() {
        let tools = vec![tool("read"), tool("bash")];
        let a = Fingerprint::of(&tools, Some("system"), "p/m#short");
        let b = Fingerprint::of(&tools.clone(), Some("system"), "p/m#short");
        assert_eq!(a, b);
        assert_eq!(a.tools.len(), 16);
        let reordered = Fingerprint::of(&[tool("bash"), tool("read")], Some("system"), "p/m#short");
        assert_eq!(a.changed_part(&reordered), Some("tools"));
        let other_system = Fingerprint::of(&tools, Some("system!"), "p/m#short");
        assert_eq!(a.changed_part(&other_system), Some("system"));
        let other_model = Fingerprint::of(&tools, Some("system"), "p/m#long");
        assert_eq!(a.changed_part(&other_model), Some("model"));
    }

    // FR-1, FR-3, FR-4: the system prompt stays as frozen and changed parts
    // become update notes, each sent once.
    #[test]
    fn a_reload_keeps_the_prefix_and_owes_one_note_per_changed_part() {
        let mut state = PrefixState::default();
        let first = parts("one memory");
        let r = state.resolve("main", inputs("S1", &first, "T"), true);
        assert_eq!(
            r,
            Resolved {
                system: "S1".into(),
                updates: vec![]
            }
        );

        // Nothing changed: no note, same prompt.
        let r = state.resolve("main", inputs("S1", &first, "T"), true);
        assert_eq!(r.system, "S1");
        assert!(r.updates.is_empty());

        // The memory list changed: same prompt, one note.
        let second = parts("two memories");
        let r = state.resolve("main", inputs("S2", &second, "T"), true);
        assert_eq!(r.system, "S1");
        assert_eq!(
            r.updates,
            vec![PartUpdate {
                key: "memory".into(),
                text: Some("two memories".into())
            }]
        );
        // Sent once.
        let r = state.resolve("main", inputs("S2", &second, "T"), true);
        assert_eq!(r.system, "S1");
        assert!(r.updates.is_empty());

        // Removed part.
        let only_base = vec![PromptPart::new(BASE_KEY, "rules")];
        let r = state.resolve("main", inputs("S3", &only_base, "T"), true);
        assert_eq!(
            r.updates,
            vec![PartUpdate {
                key: "memory".into(),
                text: None
            }]
        );
    }

    // FR-3: a change that returns to what the agent saw owes nothing, and a
    // resolve that does not take updates keeps them owed.
    #[test]
    fn updates_are_owed_until_taken() {
        let mut state = PrefixState::default();
        let first = parts("a");
        state.resolve("main", inputs("S", &first, "T"), true);
        let second = parts("b");
        assert!(state
            .resolve("main", inputs("S'", &second, "T"), false)
            .updates
            .is_empty());
        assert_eq!(
            state
                .resolve("main", inputs("S'", &second, "T"), true)
                .updates
                .len(),
            1
        );
        // The agent has seen "b"; a change to "c" and back before the next
        // run owes nothing.
        state.resolve("main", inputs("S'", &parts("c"), "T"), false);
        assert!(state
            .resolve("main", inputs("S'", &parts("b"), "T"), true)
            .updates
            .is_empty());
    }

    // A-7: an acknowledged change owes no note.
    #[test]
    fn an_acknowledged_change_owes_no_note() {
        let mut state = PrefixState::default();
        state.resolve("main", inputs("S", &parts("a"), "T"), true);
        state.acknowledge("memory", "b");
        assert!(state
            .resolve("main", inputs("S'", &parts("b"), "T"), true)
            .updates
            .is_empty());
    }

    // FR-2: each boundary refreezes and is reported with the next request.
    #[test]
    fn boundaries_refreeze() {
        for (kind, mark) in [
            ("compaction", None),
            ("code_mode", Some(PrefixChange::CodeMode)),
            ("app_tools", Some(PrefixChange::AppTools)),
            ("agent_type", Some(PrefixChange::AgentType)),
            ("active_tools", Some(PrefixChange::ActiveTools)),
            ("tools", Some(PrefixChange::Tools)),
        ] {
            let mut state = PrefixState::default();
            state.resolve("main", inputs("S1", &parts("a"), "T"), true);
            state.on_request(
                "main",
                Fingerprint::default(),
                CacheRetention::Short,
                false,
                0,
            );
            match mark {
                Some(change) => state.mark_change(change),
                None => state.mark_boundary("main", kind),
            }
            let r = state.resolve("main", inputs("S2", &parts("b"), "T2"), true);
            assert_eq!(
                r,
                Resolved {
                    system: "S2".into(),
                    updates: vec![]
                },
                "{kind}"
            );
            let request = state.on_request(
                "main",
                Fingerprint::default(),
                CacheRetention::Short,
                false,
                1,
            );
            assert_eq!(request.boundary.as_deref(), Some(kind));
            assert_eq!(request.unexpected, None);
        }
    }

    // FR-2: a model or retention change is a boundary.
    #[test]
    fn a_model_change_refreezes() {
        let mut state = PrefixState::default();
        state.resolve("main", inputs("S1", &parts("a"), "T"), true);
        state.on_request(
            "main",
            Fingerprint::default(),
            CacheRetention::Short,
            false,
            0,
        );
        let p = parts("b");
        let r = state.resolve(
            "main",
            PrefixInputs {
                system: "S2",
                parts: &p,
                tools: "T",
                model: "p/m#long",
            },
            true,
        );
        assert_eq!(r.system, "S2");
        let request = state.on_request(
            "main",
            Fingerprint::default(),
            CacheRetention::Long,
            false,
            1,
        );
        assert_eq!(request.boundary.as_deref(), Some("model"));
    }

    // FR-4, FR-7: a reload is not a boundary; if its tools differ the change
    // is unexpected (and the prefix is rebuilt so the tools stay callable).
    #[test]
    fn a_reload_that_changes_tools_is_unexpected() {
        let mut state = PrefixState::default();
        state.resolve("main", inputs("S1", &parts("a"), "T"), true);
        state.on_request(
            "main",
            Fingerprint::default(),
            CacheRetention::Short,
            false,
            0,
        );
        state.mark_change(PrefixChange::Reload);
        let r = state.resolve("main", inputs("S1", &parts("a"), "T"), true);
        assert_eq!(r.system, "S1");
        let r = state.resolve("main", inputs("S1", &parts("a"), "T-other"), true);
        assert_eq!(r.system, "S1");
        let request = state.on_request(
            "main",
            Fingerprint::default(),
            CacheRetention::Short,
            false,
            1,
        );
        assert_eq!(request.unexpected.as_deref(), Some("tools"));
        assert_eq!(request.boundary, None);
    }

    // FR-6, FR-7: requests compare with the one before; the first one says
    // whether the chat is new or the harness restarted.
    #[test]
    fn requests_name_what_came_before_them() {
        let mut state = PrefixState::default();
        let tools = vec![tool("read")];
        let fp = Fingerprint::of(&tools, Some("S"), "p/m#short");
        let first = state.on_request("main", fp.clone(), CacheRetention::Short, false, 0);
        assert!(first.first);
        assert_eq!(first.boundary, None);
        state.on_response("main", 5_000);
        let same = state.on_request("main", fp.clone(), CacheRetention::Short, false, 1);
        assert!(!same.first);
        assert_eq!(same.previous_at_ms, Some(0));
        assert_eq!(same.previous_prompt_tokens, Some(5_000));
        assert_eq!((same.boundary, same.unexpected), (None, None));
        let patched = Fingerprint::of(&tools, Some("S + plugin"), "p/m#short");
        let r = state.on_request("main", patched, CacheRetention::Short, false, 2);
        assert_eq!(r.unexpected.as_deref(), Some("system"));
        let other_model = Fingerprint::of(&tools, Some("S + plugin"), "q/m#short");
        let r = state.on_request("main", other_model, CacheRetention::Short, false, 3);
        assert_eq!(r.boundary.as_deref(), Some("model"));

        let mut restarted = PrefixState::default();
        let r = restarted.on_request("main", fp, CacheRetention::Short, true, 0);
        assert_eq!(r.boundary.as_deref(), Some("engine_start"));
    }

    // FR-3: notes say which part changed and hold its new text.
    #[test]
    fn notes_hold_the_new_text() {
        let note = PartUpdate {
            key: "context:AGENTS.md".into(),
            text: Some("new".into()),
        }
        .note();
        assert!(note.contains("project instructions in AGENTS.md"), "{note}");
        assert!(note.contains("\nnew\n"), "{note}");
        let removed = PartUpdate {
            key: "memory".into(),
            text: None,
        }
        .note();
        assert!(removed.contains("memory list was removed"), "{removed}");
    }
}
