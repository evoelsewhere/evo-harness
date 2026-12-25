//! The provider calls the conversation too long: the harness compacts it and
//! goes on, also when it does not know the model's window, and gives up when
//! that does not help (docs/features/auto-compact-threshold/spec.md, FR-8).
use std::sync::{Arc, Mutex};

use evo_ai::providers::faux::{faux_assistant_message, FauxProvider, FauxScript, FauxStep};
use evo_ai::types::{AssistantMessage, Context, StopReason};
use evo_ai::Provider;
use evo_harness::agent_harness::{AgentHarness, AgentLane, HarnessRunOutcome};
use evo_harness::session::memory::{InMemorySessionStorage, SystemClock};
use evo_harness::session::types::SessionMetadata;
use evo_harness::session::{DefaultIdGenerator, Session};
use evo_harness::types::{AgentHarnessOptions, CompactionSettings, RetryPolicy};

const TOO_LONG: [&str; 4] = [
    // Chat Completions, Responses, Messages, and a gateway around one.
    "http error 400: This model's maximum context length is 128000 tokens.",
    "http error 400: Your input exceeds the context window of this model.",
    "http error 400: prompt is too long: 205000 tokens > 200000 maximum",
    r#"http error 502: {"error":{"message":"status 400: {\"code\":\"context_length_exceeded\"}"}}"#,
];

fn refusal(error: &str) -> AssistantMessage {
    let mut refusal = faux_assistant_message("", StopReason::Error);
    refusal.error_message = Some(error.into());
    refusal
}

/// The texts of each request, one string per request.
type Asked = Arc<Mutex<Vec<String>>>;

/// A model that refuses requests of more than `room` characters.
fn small_model(asked: &Asked, room: usize, error: &'static str) -> FauxStep {
    let asked = Arc::clone(asked);
    FauxStep::factory(move |context: &Context| {
        let request = serde_json::to_string(&context.messages).unwrap();
        let fits = request.len() <= room;
        let sums_up = context
            .system_prompt
            .as_deref()
            .is_some_and(|prompt| prompt.contains("summar"));
        asked.lock().unwrap().push(request);
        match (fits, sums_up) {
            (false, _) => refusal(error),
            (true, true) => faux_assistant_message("SHORT", StopReason::Stop),
            (true, false) => faux_assistant_message("answered", StopReason::Stop),
        }
    })
}

async fn harness(steps: Vec<FauxStep>, window: Option<u64>, enabled: bool) -> AgentHarness {
    let script = FauxScript::new();
    script.set_responses(steps);
    let provider = FauxProvider::new(script);
    let mut model = provider.default_model().clone();
    model.context_window = window.unwrap_or(0);
    let session = Session::new(
        Arc::new(InMemorySessionStorage::new(
            SessionMetadata {
                id: "too-long".into(),
                created_at: 0,
                parent_session_id: None,
            },
            Arc::new(SystemClock),
            Arc::new(DefaultIdGenerator::new()),
        )),
        None,
    );
    let options = AgentHarnessOptions {
        model,
        thinking_level: Default::default(),
        active_tool_names: vec![],
        tools: vec![],
        system_prompt: None,
        resources: Default::default(),
        stream_options: Default::default(),
        retry: RetryPolicy {
            base_delay_ms: 1,
            max_retries: 2,
            ..Default::default()
        },
        // As by default: more than these conversations are long.
        compaction: CompactionSettings {
            enabled,
            ..Default::default()
        },
        steering_mode: Default::default(),
        follow_up_mode: Default::default(),
        tool_execution: Default::default(),
        drive: Default::default(),
        session,
        allow_existing_session: false,
        models: vec![provider.clone() as Arc<dyn Provider>],
        to_provider_messages: None,
        entry_projectors: Default::default(),
        agent_emitter: None,
        before_tool_call: None,
        after_tool_call: None,
        transform_context: None,
        entry_transforms: Vec::new(),
        provider_hooks: None,
    };
    AgentHarness::create(options).await.unwrap()
}

/// A few turns; the answers are long, the person's messages are not.
async fn talk(harness: &AgentHarness) {
    for n in 0..6 {
        let result = harness.prompt_text(&format!("question {n}"), vec![]).await;
        let outcome = result.unwrap().outcome;
        assert!(matches!(outcome, HarnessRunOutcome::Completed { .. }));
    }
}

fn long_answers() -> Vec<FauxStep> {
    (0..6)
        .map(|n| FauxStep::text(format!("answer {n} {}", "word ".repeat(1000))))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_too_long_conversation_is_compacted_and_goes_on() {
    for error in TOO_LONG {
        for window in [None, Some(1_000_000)] {
            let asked = Asked::default();
            let mut steps = long_answers();
            steps.extend((0..8).map(|_| small_model(&asked, 28_000, error)));
            let harness = harness(steps, window, true).await;
            talk(&harness).await;
            let last = harness.prompt_text("and now", vec![]).await.unwrap();
            assert!(
                matches!(last.outcome, HarnessRunOutcome::Completed { .. }),
                "{error}: {:?}",
                last.outcome
            );
            let asked = asked.lock().unwrap();
            // Refused, summed up (in two calls when a turn is split), answered.
            assert!((3..=4).contains(&asked.len()), "{error}: {}", asked.len());
            let answered = asked.last().unwrap();
            assert!(answered.contains("SHORT"), "{answered}");
            assert_eq!(answered.matches("and now").count(), 1);
            // The refusal is no part of the conversation.
            assert!(!answered.contains("http error"), "{answered}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_history_too_long_to_sum_up_is_summed_up_in_parts() {
    let asked = Asked::default();
    let mut steps = long_answers();
    steps.extend((0..20).map(|_| small_model(&asked, 14_000, TOO_LONG[0])));
    let harness = harness(steps, None, true).await;
    talk(&harness).await;
    let last = harness.prompt_text("and now", vec![]).await.unwrap();
    assert!(
        matches!(last.outcome, HarnessRunOutcome::Completed { .. }),
        "{:?}",
        last.outcome
    );
    assert!(asked.lock().unwrap().len() > 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_ends_when_compacting_does_not_help_or_is_off() {
    for (enabled, room) in [(true, 0), (false, 28_000)] {
        let asked = Asked::default();
        let mut steps = long_answers();
        steps.extend((0..60).map(|_| small_model(&asked, room, TOO_LONG[0])));
        let harness = harness(steps, None, enabled).await;
        talk(&harness).await;
        let last = harness.prompt_text("and now", vec![]).await.unwrap();
        let HarnessRunOutcome::Failed { error, .. } = last.outcome else {
            panic!("{:?}", last.outcome);
        };
        assert_eq!(error.message, TOO_LONG[0]);
        let asked = asked.lock().unwrap().len();
        assert!(asked <= 16, "asked {asked} times");
        assert!(enabled || asked == 1, "asked {asked} times");
    }
}

/// Sums up well, but the model still refuses what is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_is_compacted_only_once_until_the_model_answers() {
    let asked = Arc::new(Mutex::new((0, 0)));
    let mut steps = long_answers();
    steps.extend((0..20).map(|_| {
        let asked = Arc::clone(&asked);
        FauxStep::factory(move |context: &Context| {
            let prompt = context.system_prompt.as_deref().unwrap_or_default();
            let mut asked = asked.lock().unwrap();
            if prompt.contains("summar") {
                asked.1 += 1;
                return faux_assistant_message("SHORT", StopReason::Stop);
            }
            asked.0 += 1;
            refusal(TOO_LONG[2])
        })
    }));
    let harness = harness(steps, None, true).await;
    talk(&harness).await;
    let last = harness.prompt_text("and now", vec![]).await.unwrap();
    assert!(matches!(last.outcome, HarnessRunOutcome::Failed { .. }));
    let (answers, _summaries) = *asked.lock().unwrap();
    assert_eq!(answers, 2);
}
