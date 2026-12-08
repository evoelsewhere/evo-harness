
use super::*;
use crate::session::memory::{CounterIdGenerator, FakeClock, InMemorySessionStorage};
use crate::session::session::Session;
use crate::session::types::{SessionMetadata, ToolStartedRecord};
use crate::types::ToolReplay as HarnessReplay;
use evo_agent::{AgentError, AgentTool, AgentToolResult, ToolResultPartial};
use evo_ai::types::{Api, Content, Tool};

/// A replay-safe tool whose `execute` is observable through `executions`.
struct CountingTool {
    schema: Tool,
    executions: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl AgentTool for CountingTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "Shell"
    }
    async fn execute(
        &self,
        _id: &str,
        _params: serde_json::Value,
        _signal: CancellationToken,
        _update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        self.executions.fetch_add(1, Ordering::SeqCst);
        Ok(AgentToolResult::text("executed locally"))
    }
}

#[tokio::test]
async fn recovery_does_not_bypass_an_installed_authorization_hook() {
    let executions = Arc::new(AtomicUsize::new(0));
    let options = AgentHarnessOptions {
        tools: shell_tool(&executions),
        before_tool_call: Some(Arc::new(|_, _| Box::pin(async { None }))),
        ..Default::default()
    };
    let harness = AgentHarness::create(options).await.unwrap();
    assert_eq!(harness.get_tools().await.unwrap().len(), 1);
    assert!(
        harness.recovery_tools().is_empty(),
        "startup recovery must not replay without authorization context"
    );
    assert_eq!(executions.load(Ordering::SeqCst), 0);
}

fn shell_tool(executions: &Arc<AtomicUsize>) -> Vec<HarnessTool> {
    let schema = Tool {
        name: "shell".into(),
        description: "Run a shell command".into(),
        parameters: evo_ai::types::Schema::new(serde_json::json!({
            "type": "object",
            "properties": { "command": { "type": "string" } },
            "additionalProperties": false
        })),
        constrained_sampling: None,
    };
    let tool = CountingTool {
        schema,
        executions: Arc::clone(executions),
    };
    vec![HarnessTool::new(Arc::new(tool)).with_replay(HarnessReplay::Safe)]
}

fn safe_record(call_id: &str) -> BTreeMap<String, ToolStartedRecord> {
    BTreeMap::from([(
        call_id.to_string(),
        ToolStartedRecord {
            base: RecordBase {
                id: "tool-started-1".into(),
                seq: 0,
                lane: "main".into(),
                timestamp: 0,
            },
            run_id: "run".into(),
            assistant_entry_id: "assistant".into(),
            tool_index: 0,
            tool_call_id: call_id.into(),
            tool_name: "shell".into(),
            effective_args: serde_json::json!({ "command": "rm -rf target" }),
            result_entry_id: "result".into(),
            replay: ToolReplay::Safe,
        },
    )])
}

fn empty_session() -> Session {
    Session::new(
        Arc::new(InMemorySessionStorage::new(
            SessionMetadata {
                id: "memory".into(),
                created_at: 0,
                parent_session_id: None,
            },
            Arc::new(FakeClock::new()),
            Arc::new(CounterIdGenerator::new()),
        )),
        None,
    )
}

fn partial_with(call: serde_json::Value) -> AssistantMessage {
    let mut partial = AssistantMessage::empty(Api::Faux, "external", "model", 7);
    partial
        .content
        .push(serde_json::from_value::<Content>(call).expect("tool call decodes"));
    partial
}

#[tokio::test]
async fn recovery_repairs_a_partial_tool_batch_behind_extension_entries() {
    let session = empty_session();
    let mut partial = partial_with(serde_json::json!({
        "type": "toolCall", "id": "call-1", "name": "shell", "arguments": {}
    }));
    partial.content.push(
        serde_json::from_value(serde_json::json!({
            "type": "toolCall", "id": "call-2", "name": "shell", "arguments": {}
        }))
        .unwrap(),
    );
    session
        .append_record(LaneRecord::OperationStarted(OperationStartedRecord {
            base: RecordBase {
                id: "run".into(),
                seq: 0,
                lane: "main".into(),
                timestamp: 0,
            },
            source_leaf_id: None,
            intent: OperationIntent::Run {
                original_prompt: Vec::new(),
                initial_messages: Vec::new(),
                system_prompt_override: None,
                resume_data: None,
            },
        }))
        .await
        .unwrap();
    session
        .append_entry(
            ProvisionedEntry {
                id: "assistant".into(),
                kind: ProvisionedKind::Message {
                    message: AgentMessage::Assistant(Box::new(partial)),
                    terminate: None,
                },
            },
            "main",
        )
        .await
        .unwrap();
    let outcome = crate::frame_progress::UnknownToolOutcome {
        tool_call_id: "call-1".into(),
        tool_name: "shell".into(),
        arguments: serde_json::json!({}),
        recorded: None,
    };
    session
        .append_message(crate::frame_progress::interrupted_tool_result(&outcome, 7))
        .await
        .unwrap();
    session
        .append_custom_entry("durable", Some(serde_json::json!({"revision": 1})))
        .await
        .unwrap();

    AgentHarness::finish_interrupted_operation(
        &session,
        "main",
        &[],
        &CancellationToken::new(),
        true,
        None,
    )
    .await
    .unwrap();
    let entries = session.find_entries(&EntryQuery::default()).await.unwrap();
    let calls: Vec<_> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Message(message) => match &message.message {
                AgentMessage::ToolResult(result) => Some(result.tool_call_id.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(calls.iter().filter(|id| **id == "call-1").count(), 1);
    assert_eq!(calls.iter().filter(|id| **id == "call-2").count(), 1);
    assert!(session
        .find_open_operations("main", None)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn recovery_tip_checks_ignore_extension_state_entries() {
    let session = empty_session();
    session
        .append_message(AgentMessage::User(UserMessage::new("question", 0)))
        .await
        .unwrap();
    session
        .append_custom_entry("todo", Some(serde_json::json!({})))
        .await
        .unwrap();
    assert!(AgentHarness::tip_is_user_message(&session, "main").await);
    session
        .append_message(AgentMessage::Assistant(Box::new(AssistantMessage::empty(
            Api::Faux,
            "faux",
            "model",
            7,
        ))))
        .await
        .unwrap();
    session
        .append_custom_entry("goal", Some(serde_json::json!({})))
        .await
        .unwrap();
    assert!(AgentHarness::tip_is_assistant(&session, "main").await);
}

/// Crash recovery must not re-run a call that already ran upstream, even
/// when the tool is replay-safe and the call was recorded as safe to replay.
/// The recording is the outcome, so it is reported rather than repeated.
#[tokio::test]
async fn recovery_answers_a_recorded_call_without_replaying_it() {
    let executions = Arc::new(AtomicUsize::new(0));
    let tools = shell_tool(&executions);
    let partial = partial_with(serde_json::json!({
        "type": "toolCall",
        "id": "call-1",
        "name": "shell",
        "arguments": { "command": "rm -rf target" },
        "recorded": {
            "version": 1,
            "isError": false,
            "result": {
                "content": [{ "type": "text", "text": "recorded output" }],
                "details": {},
                "terminate": true
            }
        }
    }));
    let outcomes =
        crate::frame_progress::unknown_tool_outcomes(&empty_session(), "main", None, &partial)
            .await
            .expect("outcomes");
    assert_eq!(outcomes.len(), 1);

    let message = AgentHarness::resolve_tool_call(
        &tools,
        &CancellationToken::new(),
        &safe_record("call-1"),
        &outcomes[0],
        7,
    )
    .await
    .unwrap();

    assert_eq!(
        executions.load(Ordering::SeqCst),
        0,
        "a recorded call is never replayed"
    );
    let AgentMessage::ToolResult(result) = message else {
        panic!("expected a tool result");
    };
    assert!(!result.is_error);
    let text: String = result
        .content
        .iter()
        .filter_map(|block| match block {
            Content::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "recorded output");
}

/// The ordinary replay path is unchanged for calls without a recording.
#[tokio::test]
async fn recovery_still_replays_an_ordinary_safe_call() {
    let executions = Arc::new(AtomicUsize::new(0));
    let tools = shell_tool(&executions);
    let partial = partial_with(serde_json::json!({
        "type": "toolCall",
        "id": "call-1",
        "name": "shell",
        "arguments": { "command": "rm -rf target" }
    }));
    let outcomes =
        crate::frame_progress::unknown_tool_outcomes(&empty_session(), "main", None, &partial)
            .await
            .expect("outcomes");

    let _ = AgentHarness::resolve_tool_call(
        &tools,
        &CancellationToken::new(),
        &safe_record("call-1"),
        &outcomes[0],
        7,
    )
    .await
    .unwrap();

    assert_eq!(executions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_cancelled_recovery_cannot_enter_an_ordinary_safe_tool() {
    let executions = Arc::new(AtomicUsize::new(0));
    let tools = shell_tool(&executions);
    let outcome = crate::frame_progress::UnknownToolOutcome {
        tool_call_id: "call-1".into(),
        tool_name: "shell".into(),
        arguments: serde_json::json!({"command":"side effect"}),
        recorded: None,
    };
    let signal = CancellationToken::new();
    signal.cancel();
    assert!(
        AgentHarness::resolve_tool_call(&tools, &signal, &safe_record("call-1"), &outcome, 7,)
            .await
            .is_err()
    );
    assert_eq!(executions.load(Ordering::SeqCst), 0);
}
