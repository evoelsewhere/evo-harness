//! SC-1 of docs/features/prompt-cache/spec.md (task T25): a scripted chat of
//! 30 requests through a real harness, on a provider that caches whatever
//! prefix two requests share, with a settings reload, memory saves from
//! another chat and a skill install between requests. Every request after the
//! first is served from the cache and none is an unexpected change.

use std::sync::{Arc, Mutex};

use evo_ai::providers::faux::{FauxProvider, FauxScript};
use evo_ai::types::{AssistantMessageEvent, Context as AiContext, DoneReason};
use evo_ai::{AssistantMessageEventStream, Provider};
use evo_harness::agent_harness::{AgentHarness, AgentLane};
use evo_harness::prompt_prefix::{PrefixChange, PrefixObserver, PrefixRequest, PromptPart};
use evo_harness::session::memory::{InMemorySessionStorage, SystemClock};
use evo_harness::session::types::SessionMetadata;
use evo_harness::session::{DefaultIdGenerator, Session};
use evo_harness::types::{AgentHarnessOptions, AgentHarnessResources, HarnessTool, Skill};

use super::classify;

/// Caches the longest prefix the request shares with the one before, the way
/// a prompt-caching provider bills it: shared bytes are read from the cache,
/// the rest is written to it (4 bytes a token).
struct Caching {
    inner: Arc<FauxProvider>,
    previous: Mutex<String>,
}

fn serialized(ctx: &AiContext) -> String {
    format!(
        "{}\u{1}{}\u{1}{}",
        serde_json::to_string(&ctx.tools).unwrap(),
        ctx.system_prompt.as_deref().unwrap_or_default(),
        serde_json::to_string(&ctx.messages).unwrap(),
    )
}

#[async_trait::async_trait]
impl Provider for Caching {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn models(&self) -> &[evo_ai::Model] {
        self.inner.models()
    }
    async fn stream_simple(
        &self,
        model: &evo_ai::Model,
        ctx: &AiContext,
        opts: &evo_ai::SimpleStreamOptions,
    ) -> AssistantMessageEventStream {
        let now = serialized(ctx);
        let shared = {
            let mut previous = self.previous.lock().unwrap();
            let shared = previous
                .bytes()
                .zip(now.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            *previous = now.clone();
            shared
        };
        let mut message = self
            .inner
            .stream_simple(model, ctx, opts)
            .await
            .result()
            .await
            .expect("faux answers");
        message.usage.input = 1;
        message.usage.cache_read = (shared / 4) as i64;
        message.usage.cache_write = ((now.len() - shared) / 4) as i64;
        let (mut producer, stream) = evo_ai::event_stream::create_assistant_message_event_stream();
        tokio::spawn(async move {
            producer
                .push(AssistantMessageEvent::Done {
                    reason: DoneReason::Stop,
                    message,
                })
                .await;
        });
        stream
    }
}

#[derive(Default)]
struct Outcomes(Mutex<Vec<(PrefixRequest, &'static str, Option<String>)>>);

impl PrefixObserver for Outcomes {
    fn on_response(&self, request: &PrefixRequest, message: &evo_ai::types::AssistantMessage) {
        let (outcome, reason) = classify(request, &message.usage);
        self.0
            .lock()
            .unwrap()
            .push((request.clone(), outcome, reason));
    }
}

fn prompt(memory: &str) -> (String, Vec<PromptPart>) {
    (
        format!("RULES\n\n{memory}"),
        vec![
            PromptPart::new("base", "RULES"),
            PromptPart::new("memory", memory),
        ],
    )
}

fn skill(name: &str) -> Skill {
    Skill {
        name: name.into(),
        description: format!("{name} skill"),
        content: "c".into(),
        file_path: format!("/skills/{name}/SKILL.md"),
        disable_model_invocation: None,
        requires_tools: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_chat_keeps_its_cache_through_reloads_and_memory_saves() {
    const REQUESTS: usize = 30;
    let mut script = FauxScript::new();
    for turn in 0..REQUESTS {
        script = script.with_text(format!("answer {turn}"));
    }
    let provider = Arc::new(Caching {
        inner: FauxProvider::new(script),
        previous: Mutex::new(String::new()),
    });
    let model = provider.inner.default_model().clone();
    let env = Arc::new(evo_tools::InMemoryExecutionEnv::new());
    let env_dyn: Arc<dyn evo_tools::ExecutionEnv> = env.clone();
    let mut_env: Arc<dyn evo_tools::MutatingEnv> = env.clone();
    let ctx = evo_tools::ExecutionToolContext::new(env_dyn, Some(mut_env));
    let tools = vec![
        HarnessTool::new(evo_tools::create_read_tool(&ctx, None)),
        HarnessTool::new(evo_tools::create_write_tool(&ctx)),
    ];
    let storage = Arc::new(InMemorySessionStorage::new(
        SessionMetadata {
            id: "sc-1".into(),
            created_at: 0,
            parent_session_id: None,
        },
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    ));
    let harness = AgentHarness::create(AgentHarnessOptions {
        model,
        active_tool_names: vec!["read".into(), "write".into()],
        tools: tools.clone(),
        resources: AgentHarnessResources {
            skills: Some(vec![skill("alpha")]),
            ..Default::default()
        },
        session: Session::new(storage, None),
        models: vec![provider.clone() as Arc<dyn Provider>],
        ..Default::default()
    })
    .await
    .unwrap();
    let (text, parts) = prompt("memory: one");
    harness
        .set_system_prompt_parts(Some(text), parts)
        .await
        .unwrap();
    let outcomes = Arc::new(Outcomes::default());
    harness.set_prefix_observer(Some(outcomes.clone() as Arc<dyn PrefixObserver>));

    for turn in 0..REQUESTS {
        match turn {
            // A settings reload: same prompt, same tools (FR-4).
            6 => {
                let (text, parts) = prompt("memory: one");
                harness
                    .set_system_prompt_parts(Some(text), parts)
                    .await
                    .unwrap();
                harness
                    .set_tools_for(tools.clone(), None, PrefixChange::Reload)
                    .await
                    .unwrap();
            }
            // Memory saved from another chat, then reloaded (FR-3).
            12 | 18 => {
                let (text, parts) = prompt(&format!("memory: saved before turn {turn}"));
                harness
                    .set_system_prompt_parts(Some(text), parts)
                    .await
                    .unwrap();
            }
            // A skill installed (FR-3).
            24 => {
                harness
                    .set_resources(AgentHarnessResources {
                        skills: Some(vec![skill("alpha"), skill("beta")]),
                        ..Default::default()
                    })
                    .await
                    .unwrap();
            }
            _ => {}
        }
        harness
            .prompt_text(&format!("question {turn}"), vec![])
            .await
            .unwrap();
    }

    let outcomes = outcomes.0.lock().unwrap().clone();
    assert_eq!(outcomes.len(), REQUESTS);
    assert_eq!(outcomes[0].1, "miss");
    assert_eq!(outcomes[0].2.as_deref(), Some("first"));
    for (turn, (request, outcome, reason)) in outcomes.iter().enumerate().skip(1) {
        assert_eq!(*outcome, "hit", "request {turn}: {reason:?} {request:?}");
        assert_eq!(request.unexpected, None, "request {turn}");
    }
}

/// The prompts the provider saw, as text.
struct Seen {
    inner: Arc<FauxProvider>,
    messages: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Provider for Seen {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn models(&self) -> &[evo_ai::Model] {
        self.inner.models()
    }
    async fn stream_simple(
        &self,
        model: &evo_ai::Model,
        ctx: &AiContext,
        opts: &evo_ai::SimpleStreamOptions,
    ) -> AssistantMessageEventStream {
        *self.messages.lock().unwrap() = vec![serde_json::to_string(&ctx.messages).unwrap()];
        self.inner.stream_simple(model, ctx, opts).await
    }
}

// A-7 (T10): a memory change this chat's own tool call made owes no update
// note; one from elsewhere does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_own_memory_change_owes_no_note() {
    let provider = Arc::new(Seen {
        inner: FauxProvider::new(
            FauxScript::new()
                .with_text("a")
                .with_text("b")
                .with_text("c"),
        ),
        messages: Mutex::new(Vec::new()),
    });
    let model = provider.inner.default_model().clone();
    let storage = Arc::new(InMemorySessionStorage::new(
        SessionMetadata {
            id: "a-7".into(),
            created_at: 0,
            parent_session_id: None,
        },
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    ));
    let harness = AgentHarness::create(AgentHarnessOptions {
        model,
        session: Session::new(storage, None),
        models: vec![provider.clone() as Arc<dyn Provider>],
        ..Default::default()
    })
    .await
    .unwrap();
    let (text, parts) = prompt("memory: one");
    harness
        .set_system_prompt_parts(Some(text), parts)
        .await
        .unwrap();
    harness.prompt_text("first", vec![]).await.unwrap();

    // The chat's own memory tool saved it: acknowledged on reload.
    super::memory_changed_by_chat();
    let (text, parts) = prompt("memory: two");
    super::acknowledge_own(&harness, &parts);
    harness
        .set_system_prompt_parts(Some(text), parts)
        .await
        .unwrap();
    harness.prompt_text("second", vec![]).await.unwrap();
    assert!(!provider.messages.lock().unwrap()[0].contains("prompt-update"));

    // Saved from another chat: one note.
    let (text, parts) = prompt("memory: three");
    super::acknowledge_own(&harness, &parts);
    harness
        .set_system_prompt_parts(Some(text), parts)
        .await
        .unwrap();
    harness.prompt_text("third", vec![]).await.unwrap();
    let seen = provider.messages.lock().unwrap()[0].clone();
    assert_eq!(seen.matches("prompt-update part=").count(), 1, "{seen}");
    assert!(seen.contains("memory: three"));
}
