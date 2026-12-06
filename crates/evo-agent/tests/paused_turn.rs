//! A provider that pauses its own server-side tools (a long web search) gets
//! the turn back (docs/features/web-search-and-fetch/spec.md, FR-11): a
//! `ToolUse` stop with none of Evo's tool calls and a provider tool record
//! continues the loop, and a provider that never stops pausing is bounded.

#[path = "common/mod.rs"]
mod common;

use common::{assistant_text, base_config, mock_stream_fn, run_and_collect, user_message};
use evo_agent::AgentContext;
use evo_ai::types::{AssistantMessage, Content, ServerToolContent, StopReason};

fn paused() -> AssistantMessage {
    let mut message = assistant_text("Searching…", StopReason::ToolUse);
    message.content.insert(
        0,
        Content::ServerTool(ServerToolContent {
            kind: Default::default(),
            id: "srvtoolu_1".into(),
            name: "web_search".into(),
            input: serde_json::json!({"query": "q"}),
            sources: Vec::new(),
            error: None,
            raw: vec![serde_json::json!({"type": "server_tool_use"})],
        }),
    );
    message
}

fn context() -> AgentContext {
    AgentContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: Vec::new(),
    }
}

#[tokio::test]
async fn a_paused_provider_turn_is_sent_back_once_more() {
    let stream_fn = mock_stream_fn(vec![paused(), assistant_text("done", StopReason::Stop)]);
    let (_events, new_messages) = run_and_collect(
        vec![user_message("search")],
        context(),
        base_config(),
        stream_fn,
    )
    .await;
    let assistants: Vec<_> = new_messages
        .iter()
        .filter(|m| m.role().as_str() == "assistant")
        .collect();
    assert_eq!(assistants.len(), 2, "the paused turn and its continuation");
}

#[tokio::test]
async fn a_plain_tool_use_stop_without_calls_does_not_loop() {
    // No provider tool record: nothing paused, the run ends.
    let stream_fn = mock_stream_fn(vec![
        assistant_text("odd", StopReason::ToolUse),
        assistant_text("never asked for", StopReason::Stop),
    ]);
    let (_events, new_messages) = run_and_collect(
        vec![user_message("hi")],
        context(),
        base_config(),
        stream_fn,
    )
    .await;
    let assistants = new_messages
        .iter()
        .filter(|m| m.role().as_str() == "assistant")
        .count();
    assert_eq!(assistants, 1);
}

#[tokio::test]
async fn a_provider_that_keeps_pausing_is_bounded() {
    let stream_fn = mock_stream_fn((0..30).map(|_| paused()).collect());
    let (_events, new_messages) = run_and_collect(
        vec![user_message("search")],
        context(),
        base_config(),
        stream_fn,
    )
    .await;
    let assistants = new_messages
        .iter()
        .filter(|m| m.role().as_str() == "assistant")
        .count();
    assert_eq!(assistants, 11, "the first turn and ten continuations");
}
