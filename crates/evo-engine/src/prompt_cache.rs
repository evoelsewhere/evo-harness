//! The engine side of the prompt cache contract
//! (docs/features/prompt-cache/spec.md; plan 3.4, 3.5).
//!
//! - [`Classifier`] is the harness's prefix observer: for each response it
//!   decides the cache outcome and, for a miss, the reason (FR-6, FR-7), and
//!   leaves the result where [`crate::usage_log`] picks it up when it records
//!   the response's row ([`take`]). Child harnesses inherit it, so subagents
//!   are classified too (FR-10).
//! - Own changes (A-7): when this chat's own tool call saves a memory or edits
//!   a project instruction file, the next reload tells the harness the agent
//!   already knows ([`acknowledge_own`]), so no update note repeats it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use evo_agent::{AgentEmitter, AgentEvent};
use evo_ai::provider::CacheRetention;
use evo_ai::types::{AssistantMessage, Usage};
use evo_harness::agent_harness::AgentHarness;
use evo_harness::prompt_prefix::{PrefixObserver, PrefixRequest, PromptPart};

/// What one response's row records about the prompt cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheRecord {
    pub prefix_tools: String,
    pub prefix_system: String,
    pub prefix_model: String,
    pub outcome: &'static str,
    pub reason: Option<String>,
}

/// How long a provider keeps a cached prefix for each retention.
fn ttl_ms(retention: CacheRetention) -> i64 {
    match retention {
        CacheRetention::Long => 60 * 60 * 1000,
        CacheRetention::Short | CacheRetention::None => 5 * 60 * 1000,
    }
}

/// A response's cache outcome and, when the cache was not (fully) used, why
/// (plan 3.5). Pure, so every case is a unit test.
pub fn classify(request: &PrefixRequest, usage: &Usage) -> (&'static str, Option<String>) {
    if request.retention == CacheRetention::None {
        return ("off", None);
    }
    let reported = usage.cache_read > 0 || usage.cache_write > 0;
    if !request.caches && !reported {
        return ("unknown", None);
    }
    let prompt = usage.input + usage.cache_read + usage.cache_write;
    let hit = match request.previous_prompt_tokens.filter(|tokens| *tokens > 0) {
        // The previous request's whole prompt should be readable now.
        Some(previous) => usage.cache_read * 10 >= previous * 9,
        // No earlier response on this lane: most of the prompt came cached.
        None => usage.cache_read > 0 && usage.cache_read * 2 >= prompt,
    };
    if hit {
        return ("hit", None);
    }
    let outcome = if usage.cache_read > 0 {
        "partial"
    } else {
        "miss"
    };
    let reason = if request.first && request.boundary.is_none() {
        "first".to_owned()
    } else if let Some(boundary) = &request.boundary {
        format!("boundary:{boundary}")
    } else if request
        .previous_at_ms
        .is_some_and(|previous| request.at_ms - previous > ttl_ms(request.retention))
    {
        "expired".to_owned()
    } else if let Some(part) = &request.unexpected {
        format!("unexpected:{part}")
    } else {
        "provider".to_owned()
    };
    (outcome, Some(reason))
}

/// Results waiting for their usage row, keyed by the response.
const KEPT: usize = 256;
static PENDING: Mutex<VecDeque<(String, CacheRecord)>> = Mutex::new(VecDeque::new());

fn key(message: &AssistantMessage) -> String {
    format!(
        "{}|{}|{}|{}",
        message.provider,
        message.model,
        message.timestamp,
        message.response_id.as_deref().unwrap_or_default()
    )
}

/// The cache record of `message`, once: [`crate::usage_log`] calls this when
/// it records the response.
pub fn take(message: &AssistantMessage) -> Option<CacheRecord> {
    let wanted = key(message);
    let mut pending = PENDING.lock().unwrap_or_else(|error| error.into_inner());
    let index = pending.iter().position(|(key, _)| *key == wanted)?;
    pending.remove(index).map(|(_, record)| record)
}

/// The harness's prefix observer (FR-6, FR-7, FR-10).
pub struct Classifier;

impl PrefixObserver for Classifier {
    fn on_response(&self, request: &PrefixRequest, message: &AssistantMessage) {
        let (outcome, reason) = classify(request, &message.usage);
        let record = CacheRecord {
            prefix_tools: request.fingerprint.tools.clone(),
            prefix_system: request.fingerprint.system.clone(),
            prefix_model: request.fingerprint.model.clone(),
            outcome,
            reason,
        };
        let mut pending = PENDING.lock().unwrap_or_else(|error| error.into_inner());
        if pending.len() >= KEPT {
            pending.pop_front();
        }
        pending.push_back((key(message), record));
    }
}

/// The classifier for a harness.
pub fn observer() -> Arc<dyn PrefixObserver> {
    Arc::new(Classifier)
}

// ---------------------------------------------------------------------------
// Own changes (A-7)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Own {
    memory: bool,
    files: HashSet<PathBuf>,
}

static OWN: Mutex<Option<Own>> = Mutex::new(None);

fn with_own<T>(f: impl FnOnce(&mut Own) -> T) -> T {
    let mut own = OWN.lock().unwrap_or_else(|error| error.into_inner());
    f(own.get_or_insert_with(Own::default))
}

/// This chat's memory tool changed the memory list.
pub fn memory_changed_by_chat() {
    with_own(|own| own.memory = true);
}

/// This chat's own `edit` or `write` changed `path`.
pub fn file_changed_by_chat(path: PathBuf) {
    with_own(|own| {
        own.files.insert(canonical(&path));
    });
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Before a reload sets `parts`: tell the harness which of them this chat's
/// own tool calls changed, so they owe no update note. Clears the record.
pub fn acknowledge_own(harness: &AgentHarness, parts: &[PromptPart]) {
    let own = with_own(std::mem::take);
    if !own.memory && own.files.is_empty() {
        return;
    }
    for part in parts {
        let mine = match part.key.split_once(':') {
            None => own.memory && part.key == "memory",
            Some(("context", path)) => own.files.contains(&canonical(Path::new(path))),
            Some(_) => false,
        };
        if mine {
            harness.acknowledge_prompt_part(&part.key, &part.text);
        }
    }
}

/// Passes every event on, noting the files this chat's own `edit` and
/// `write` calls changed (A-7).
pub struct OwnChanges {
    inner: Arc<dyn AgentEmitter>,
    cwd: PathBuf,
    started: Mutex<HashMap<String, PathBuf>>,
}

impl OwnChanges {
    pub fn new(inner: Arc<dyn AgentEmitter>, cwd: PathBuf) -> Self {
        Self {
            inner,
            cwd,
            started: Mutex::new(HashMap::new()),
        }
    }

    fn observe(&self, event: &AgentEvent) {
        match event {
            AgentEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } if matches!(tool_name.as_str(), "edit" | "write") => {
                if let Some(path) = args.get("path").and_then(|path| path.as_str()) {
                    let path = self.cwd.join(path);
                    self.started
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .insert(tool_call_id.clone(), path);
                }
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                is_error,
                ..
            } => {
                let path = self
                    .started
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(tool_call_id);
                if let (Some(path), false) = (path, *is_error) {
                    file_changed_by_chat(path);
                }
            }
            _ => {}
        }
    }
}

impl AgentEmitter for OwnChanges {
    fn tool_program_observer(
        &self,
    ) -> Option<Arc<dyn evo_agent::tool_program_observation::ToolProgramObserver>> {
        self.inner.tool_program_observer()
    }

    fn emit(&self, event: AgentEvent) -> futures::future::BoxFuture<'static, ()> {
        self.observe(&event);
        self.inner.emit(event)
    }

    fn emit_injected(&self, event: AgentEvent) -> futures::future::BoxFuture<'static, ()> {
        self.observe(&event);
        self.inner.emit_injected(event)
    }

    fn try_emit(&self, event: AgentEvent) {
        self.observe(&event);
        self.inner.try_emit(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evo_harness::prompt_prefix::Fingerprint;

    fn request() -> PrefixRequest {
        PrefixRequest {
            fingerprint: Fingerprint::default(),
            retention: CacheRetention::Short,
            first: false,
            resumed: false,
            boundary: None,
            unexpected: None,
            at_ms: 1_000_000,
            previous_at_ms: Some(1_000_000 - 30_000),
            previous_prompt_tokens: Some(10_000),
            caches: true,
        }
    }

    fn usage(input: i64, cache_read: i64, cache_write: i64) -> Usage {
        let mut usage = Usage::zero();
        usage.input = input;
        usage.cache_read = cache_read;
        usage.cache_write = cache_write;
        usage
    }

    // FR-6: off, unknown, hit, partial and miss.
    #[test]
    fn outcomes() {
        let off = PrefixRequest {
            retention: CacheRetention::None,
            ..request()
        };
        assert_eq!(classify(&off, &usage(100, 0, 0)), ("off", None));
        let no_cache = PrefixRequest {
            caches: false,
            ..request()
        };
        assert_eq!(classify(&no_cache, &usage(100, 0, 0)), ("unknown", None));
        // A provider that reports cached tokens caches, prices or not.
        assert_eq!(classify(&no_cache, &usage(100, 9_500, 300)).0, "hit");
        assert_eq!(classify(&request(), &usage(200, 9_800, 400)), ("hit", None));
        assert_eq!(classify(&request(), &usage(5_000, 5_000, 500)).0, "partial");
        assert_eq!(classify(&request(), &usage(10_500, 0, 10_500)).0, "miss");
        // The first response of a lane: hit when most of it came cached.
        let first = PrefixRequest {
            first: true,
            previous_prompt_tokens: None,
            previous_at_ms: None,
            ..request()
        };
        assert_eq!(classify(&first, &usage(100, 4_000, 0)), ("hit", None));
    }

    // FR-6, FR-7: the reasons, first match wins.
    #[test]
    fn reasons() {
        let miss = usage(10_500, 0, 10_500);
        let first = PrefixRequest {
            first: true,
            previous_prompt_tokens: None,
            previous_at_ms: None,
            ..request()
        };
        assert_eq!(classify(&first, &miss).1.as_deref(), Some("first"));
        let restarted = PrefixRequest {
            boundary: Some("engine_start".into()),
            ..first.clone()
        };
        assert_eq!(
            classify(&restarted, &miss).1.as_deref(),
            Some("boundary:engine_start")
        );
        let compacted = PrefixRequest {
            boundary: Some("compaction".into()),
            ..request()
        };
        assert_eq!(
            classify(&compacted, &miss).1.as_deref(),
            Some("boundary:compaction")
        );
        let idle = PrefixRequest {
            previous_at_ms: Some(1_000_000 - 6 * 60 * 1000),
            ..request()
        };
        assert_eq!(classify(&idle, &miss).1.as_deref(), Some("expired"));
        let long = PrefixRequest {
            retention: CacheRetention::Long,
            ..idle.clone()
        };
        assert_eq!(classify(&long, &miss).1.as_deref(), Some("provider"));
        let long_idle = PrefixRequest {
            previous_at_ms: Some(1_000_000 - 61 * 60 * 1000),
            ..long
        };
        assert_eq!(classify(&long_idle, &miss).1.as_deref(), Some("expired"));
        let changed = PrefixRequest {
            unexpected: Some("system".into()),
            ..request()
        };
        assert_eq!(
            classify(&changed, &miss).1.as_deref(),
            Some("unexpected:system")
        );
        assert_eq!(classify(&request(), &miss).1.as_deref(), Some("provider"));
    }

    // FR-6, NFR-2: a record is taken once, by its response; hashes only.
    #[test]
    fn records_wait_for_their_row() {
        let mut message = AssistantMessage::terminal(
            evo_ai::Api::OpenaiResponses,
            "prov",
            "model-records-wait",
            evo_ai::types::StopReason::Stop,
            String::new(),
            42,
        );
        message.usage = usage(10, 9_990, 0);
        Classifier.on_response(&request(), &message);
        let record = take(&message).expect("recorded");
        assert_eq!(record.outcome, "hit");
        assert_eq!(record.prefix_tools, Fingerprint::default().tools);
        assert!(take(&message).is_none());
    }
}

#[cfg(test)]
#[path = "prompt_cache_tests.rs"]
mod chat_tests;
