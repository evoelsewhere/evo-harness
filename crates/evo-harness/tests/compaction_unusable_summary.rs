//! A summary that is blank or cut off at the output limit does not take the
//! place of the history, and the chat goes on with the history it has.

use std::sync::{Arc, Mutex};

use evo_agent::message::AgentMessage;
use evo_ai::providers::faux::{
    faux_assistant_message, FauxBlock, FauxProvider, FauxScript, FauxStep,
};
use evo_ai::types::{AssistantMessage, Context, StopReason, UserContent, UserMessage};
use evo_ai::{Model, Provider, ThinkingLevel};
use evo_harness::agent_harness::{AgentHarness, AgentLane, CompactionOutcome, HarnessRunOutcome};
use evo_harness::compaction::{
    compact, CompactionErrorCode, CompactionLlmOptions, CompactionPreparation, FileOperations,
};
use evo_harness::session::memory::{InMemorySessionStorage, SystemClock};
use evo_harness::session::types::{EntryQuery, SessionMetadata};
use evo_harness::session::{DefaultIdGenerator, Session};
use evo_harness::types::{AgentHarnessOptions, CompactionSettings, HarnessTool};
use evo_tools::{create_read_tool, ExecutionToolContext, InMemoryExecutionEnv};

fn unusable() -> [AssistantMessage; 3] {
    [
        // Reasoning used the limit up, a summary cut off, and nothing at all.
        faux_assistant_message(vec![FauxBlock::thinking("hm")], StopReason::Length),
        faux_assistant_message("## Goal\nHalf a", StopReason::Length),
        faux_assistant_message(" \n", StopReason::Stop),
    ]
}

fn user(text: &str) -> AgentMessage {
    AgentMessage::User(UserMessage::new(UserContent::Text(text.to_string()), 0))
}

fn options(provider: Arc<FauxProvider>, model: Model) -> CompactionLlmOptions {
    CompactionLlmOptions {
        provider,
        model,
        api_key: None,
        signal: Default::default(),
        thinking_level: None,
        retry: None,
        custom_instructions: None,
        stream_options: Default::default(),
    }
}

#[tokio::test]
async fn an_unusable_summary_is_an_error() {
    for answer in unusable() {
        for split in [false, true] {
            let mut preparation = CompactionPreparation {
                messages_to_summarize: vec![user("Fix the parser.")],
                turn_prefix_messages: Vec::new(),
                retained_tail: Vec::new(),
                is_split_turn: split,
                tokens_before: 100,
                previous_summary: None,
                file_ops: FileOperations::default(),
                settings: CompactionSettings::default(),
            };
            if split {
                std::mem::swap(
                    &mut preparation.messages_to_summarize,
                    &mut preparation.turn_prefix_messages,
                );
            }
            let script = FauxScript::new();
            script.set_responses(vec![FauxStep::Message(answer.clone())]);
            let provider = FauxProvider::new(script);
            let model = provider.default_model().clone();
            let error = compact(&preparation, &options(provider, model))
                .await
                .expect_err("no summary to use");
            assert_eq!(error.code, CompactionErrorCode::UnusableSummary);
        }
    }
}

/// A chat that compacts by itself from about 1,000 tokens. `answer` gets each
/// request and whether it asks for a summary.
async fn harness(
    answer: impl Fn(&Context, bool) -> AssistantMessage + Send + Sync + 'static,
) -> AgentHarness {
    let answer = Arc::new(answer);
    let script = FauxScript::new();
    script.set_responses(
        (0..20)
            .map(|_| {
                let answer = Arc::clone(&answer);
                FauxStep::factory(move |context: &Context| {
                    let prompt = context.system_prompt.as_deref().unwrap_or_default();
                    answer(context, prompt.contains("summar"))
                })
            })
            .collect(),
    );
    let provider = FauxProvider::new(script);
    let model = provider.default_model().clone();
    let window = model.context_window as i64;
    let session = Session::new(
        Arc::new(InMemorySessionStorage::new(
            SessionMetadata {
                id: "unusable-summary".into(),
                created_at: 0,
                parent_session_id: None,
            },
            Arc::new(SystemClock),
            Arc::new(DefaultIdGenerator::new()),
        )),
        None,
    );
    let env = Arc::new(InMemoryExecutionEnv::new());
    let read = create_read_tool(&ExecutionToolContext::new(env, None), None);
    AgentHarness::create(AgentHarnessOptions {
        model,
        thinking_level: ThinkingLevel::Off,
        active_tool_names: vec!["read".into()],
        tools: vec![HarnessTool::new(read)],
        system_prompt: None,
        resources: Default::default(),
        stream_options: Default::default(),
        retry: Default::default(),
        compaction: CompactionSettings {
            enabled: true,
            reserve_tokens: window - 1_000,
            keep_recent_tokens: 50,
            trigger_percent: None,
        },
        steering_mode: Default::default(),
        follow_up_mode: Default::default(),
        tool_execution: Default::default(),
        drive: Default::default(),
        session,
        allow_existing_session: false,
        models: vec![provider as Arc<dyn Provider>],
        to_provider_messages: None,
        entry_projectors: Default::default(),
        agent_emitter: None,
        before_tool_call: None,
        after_tool_call: None,
        transform_context: None,
        entry_transforms: Vec::new(),
        provider_hooks: None,
    })
    .await
    .unwrap()
}

async fn compactions(harness: &AgentHarness) -> usize {
    let query = EntryQuery {
        entry_type: Some("compaction"),
        ..Default::default()
    };
    harness.find_entries(&query).await.unwrap().len()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chat_goes_on_with_the_whole_history() {
    for bad in unusable() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let harness = harness(move |context, summary| {
            if summary {
                seen.lock().unwrap().push("summary".to_string());
                return bad.clone();
            }
            let request = serde_json::to_string(&context.messages).unwrap();
            seen.lock().unwrap().push(request);
            faux_assistant_message("word ".repeat(1_500), StopReason::Stop)
        })
        .await;
        for question in ["first question", "second question", "third question"] {
            let result = harness.prompt_text(question, vec![]).await.unwrap();
            assert!(
                matches!(result.outcome, HarnessRunOutcome::Completed { .. }),
                "{:?}",
                result.outcome
            );
        }
        let asked = std::mem::take(&mut *asked.lock().unwrap());
        // The second and the third prompt found the chat over the threshold.
        assert_eq!(asked.iter().filter(|a| *a == "summary").count(), 2);
        assert!(asked.last().unwrap().contains("first question"));
        assert_eq!(compactions(&harness).await, 0);

        let manual = harness.compact(None).await.unwrap().outcome;
        assert!(
            matches!(manual, CompactionOutcome::Failed { .. }),
            "{manual:?}"
        );
        assert_eq!(compactions(&harness).await, 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_asks_for_an_unusable_summary_only_once() {
    let asked = Arc::new(Mutex::new((0, 0)));
    let seen = Arc::clone(&asked);
    let harness = harness(move |_, summary| {
        let mut seen = seen.lock().unwrap();
        if summary {
            seen.0 += 1;
            return faux_assistant_message("", StopReason::Length);
        }
        seen.1 += 1;
        if seen.1 > 4 {
            return faux_assistant_message("done", StopReason::Stop);
        }
        let blocks = vec![
            FauxBlock::text("word ".repeat(1_500)),
            FauxBlock::tool_call("read", serde_json::json!({"path": "/work/none"})),
        ];
        faux_assistant_message(blocks, StopReason::ToolUse)
    })
    .await;
    let result = harness.prompt_text("go", vec![]).await.unwrap();
    assert!(matches!(
        result.outcome,
        HarnessRunOutcome::Completed { .. }
    ));
    // Four tool steps over the threshold, one request for a summary.
    assert_eq!(*asked.lock().unwrap(), (1, 5));
}
