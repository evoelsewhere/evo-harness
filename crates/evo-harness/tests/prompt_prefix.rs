//! The prompt cache contract end to end through a real harness run
//! (docs/features/prompt-cache/spec.md, FR-1 to FR-7; tasks T3, T7, T14).

use std::sync::{Arc, Mutex};

use evo_ai::providers::faux::{FauxProvider, FauxScript};
use evo_ai::types::{AssistantMessage, Context as AiContext, Message, UserContent};
use evo_ai::{AssistantMessageEventStream, Provider};
use evo_harness::agent_harness::{AgentHarness, AgentLane};
use evo_harness::prompt_prefix::{PrefixChange, PrefixObserver, PrefixRequest, PromptPart};
use evo_harness::session::memory::{InMemorySessionStorage, SystemClock};
use evo_harness::session::types::SessionMetadata;
use evo_harness::session::{DefaultIdGenerator, Session};
use evo_harness::types::{AgentHarnessOptions, HarnessTool, RetryPolicy};
use evo_tools::{create_read_tool, create_write_tool, ExecutionToolContext, InMemoryExecutionEnv};

/// What one request carried.
#[derive(Debug, Clone)]
struct Seen {
    system: Option<String>,
    tools: Vec<String>,
    messages: Vec<String>,
}

fn text_of(message: &Message) -> String {
    match message {
        Message::User(user) => match &user.content {
            UserContent::Text(text) => format!("user: {text}"),
            UserContent::Blocks(blocks) => format!(
                "user: {}",
                blocks
                    .iter()
                    .filter_map(|block| match block {
                        evo_ai::types::Content::Text(t) => Some(t.text.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("")
            ),
        },
        Message::Assistant(_) => "assistant".into(),
        other => format!("{other:?}").chars().take(40).collect(),
    }
}

struct Recording {
    inner: Arc<FauxProvider>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

#[async_trait::async_trait]
impl Provider for Recording {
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
        self.seen.lock().unwrap().push(Seen {
            system: ctx.system_prompt.clone(),
            tools: ctx.tools.iter().map(|t| t.name.clone()).collect(),
            messages: ctx.messages.iter().map(text_of).collect(),
        });
        self.inner.stream_simple(model, ctx, opts).await
    }
}

#[derive(Default)]
struct Observed(Mutex<Vec<PrefixRequest>>);

impl PrefixObserver for Observed {
    fn on_response(&self, request: &PrefixRequest, _message: &AssistantMessage) {
        self.0.lock().unwrap().push(request.clone());
    }
}

struct Fixture {
    harness: AgentHarness,
    seen: Arc<Mutex<Vec<Seen>>>,
    observed: Arc<Observed>,
    read: HarnessTool,
    write: HarnessTool,
}

fn parts(memory: &str) -> (String, Vec<PromptPart>) {
    let prompt = format!("RULES\n\n{memory}");
    (
        prompt,
        vec![
            PromptPart::new("base", "RULES"),
            PromptPart::new("memory", memory),
        ],
    )
}

async fn fixture(turns: usize) -> Fixture {
    let mut script = FauxScript::new();
    for turn in 0..turns {
        script = script.with_text(format!("answer {turn}"));
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(Recording {
        inner: FauxProvider::new(script),
        seen: Arc::clone(&seen),
    });
    let model = provider.inner.default_model().clone();
    let env = Arc::new(InMemoryExecutionEnv::new());
    let env_dyn: Arc<dyn evo_tools::ExecutionEnv> = env.clone();
    let mut_env: Arc<dyn evo_tools::MutatingEnv> = env.clone();
    let ctx = ExecutionToolContext::new(env_dyn, Some(mut_env));
    let read = HarnessTool::new(create_read_tool(&ctx, None));
    let write = HarnessTool::new(create_write_tool(&ctx));
    let storage = Arc::new(InMemorySessionStorage::new(
        SessionMetadata {
            id: "prompt-prefix".into(),
            created_at: 0,
            parent_session_id: None,
        },
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    ));
    let harness = AgentHarness::create(AgentHarnessOptions {
        model,
        active_tool_names: vec!["read".into()],
        tools: vec![read.clone()],
        retry: RetryPolicy::default(),
        session: Session::new(storage, None),
        models: vec![provider.clone() as Arc<dyn Provider>],
        ..Default::default()
    })
    .await
    .expect("create harness");
    let (prompt, prompt_parts) = parts("memory: one");
    harness
        .set_system_prompt_parts(Some(prompt), prompt_parts)
        .await
        .unwrap();
    let observed = Arc::new(Observed::default());
    harness.set_prefix_observer(Some(observed.clone() as Arc<dyn PrefixObserver>));
    Fixture {
        harness,
        seen,
        observed,
        read,
        write,
    }
}

fn notes(seen: &Seen) -> Vec<&String> {
    seen.messages
        .iter()
        .filter(|m| m.contains("<prompt-update"))
        .collect()
}

// FR-1, FR-3, FR-4: a reload that changes the memory list keeps the system
// prompt and adds one stored note before the next prompt; later requests
// replay it in the same place.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_changed_part_arrives_as_one_stored_note() {
    let f = fixture(3).await;
    f.harness.prompt_text("first", vec![]).await.unwrap();

    let (prompt, prompt_parts) = parts("memory: two");
    f.harness
        .set_system_prompt_parts(Some(prompt), prompt_parts)
        .await
        .unwrap();
    f.harness.prompt_text("second", vec![]).await.unwrap();
    f.harness.prompt_text("third", vec![]).await.unwrap();

    let seen = f.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    for request in &seen {
        assert_eq!(request.system.as_deref(), Some("RULES\n\nmemory: one"));
    }
    assert!(notes(&seen[0]).is_empty());
    let second = notes(&seen[1]);
    assert_eq!(second.len(), 1, "{:?}", seen[1].messages);
    assert!(second[0].contains("memory: two"), "{}", second[0]);
    // The note comes before the prompt that followed the change.
    let at = |s: &Seen, needle: &str| s.messages.iter().position(|m| m.contains(needle)).unwrap();
    assert!(at(&seen[1], "<prompt-update") < at(&seen[1], "user: second"));
    // Replayed once, in the same place: request 2's messages are a prefix of
    // request 3's.
    assert_eq!(notes(&seen[2]).len(), 1);
    assert_eq!(
        &seen[2].messages[..seen[1].messages.len()],
        &seen[1].messages[..]
    );

    let observed = f.observed.0.lock().unwrap().clone();
    assert_eq!(observed.len(), 3);
    assert!(observed[0].first);
    assert!(observed
        .iter()
        .all(|r| r.boundary.is_none() && r.unexpected.is_none()));
    assert_eq!(observed[1].fingerprint, observed[0].fingerprint);
}

// FR-2: a tool change with a reason is a boundary: the prefix is rebuilt
// with the latest parts and no note is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_change_refreezes_the_prefix() {
    let f = fixture(2).await;
    f.harness.prompt_text("first", vec![]).await.unwrap();
    let (prompt, prompt_parts) = parts("memory: two");
    f.harness
        .set_system_prompt_parts(Some(prompt), prompt_parts)
        .await
        .unwrap();
    f.harness
        .set_tools_for(
            vec![f.read.clone(), f.write.clone()],
            None,
            PrefixChange::CodeMode,
        )
        .await
        .unwrap();
    f.harness.prompt_text("second", vec![]).await.unwrap();

    let seen = f.seen.lock().unwrap().clone();
    assert_eq!(seen[1].system.as_deref(), Some("RULES\n\nmemory: two"));
    assert_eq!(seen[1].tools, ["read", "write"]);
    assert!(notes(&seen[1]).is_empty());
    let observed = f.observed.0.lock().unwrap().clone();
    assert_eq!(observed[1].boundary.as_deref(), Some("code_mode"));
    assert_eq!(observed[1].unexpected, None);
}

// FR-4, FR-7: a reload that sets the same tools changes nothing; one that
// changes them is recorded as unexpected.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reload_keeps_the_tools_or_is_unexpected() {
    let f = fixture(3).await;
    f.harness.prompt_text("first", vec![]).await.unwrap();
    f.harness
        .set_tools_for(vec![f.read.clone()], None, PrefixChange::Reload)
        .await
        .unwrap();
    f.harness.prompt_text("second", vec![]).await.unwrap();
    f.harness
        .set_tools_for(
            vec![f.read.clone(), f.write.clone()],
            None,
            PrefixChange::Reload,
        )
        .await
        .unwrap();
    f.harness.prompt_text("third", vec![]).await.unwrap();

    let observed = f.observed.0.lock().unwrap().clone();
    assert_eq!(observed.len(), 3);
    assert_eq!(
        (observed[1].boundary.clone(), observed[1].unexpected.clone()),
        (None, None)
    );
    assert_eq!(observed[1].fingerprint, observed[0].fingerprint);
    assert_eq!(observed[2].unexpected.as_deref(), Some("tools"));
}
