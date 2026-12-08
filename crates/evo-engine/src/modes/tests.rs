use super::*;
use evo_agent::events::AgentEvent;
use evo_agent::types::AgentToolResult;
use evo_ai::types::{AssistantMessage, Content, StopReason, TextContent, TextContentType, Usage};
use evo_harness::session::types::OperationError;
#[derive(Clone, Default)]
pub(super) struct RpcOutput(Arc<Mutex<Vec<u8>>>);

impl Write for RpcOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl RpcOutput {
    pub(super) fn messages(&self) -> Vec<serde_json::Value> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    pub(super) async fn wait_for(
        &self,
        predicate: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if let Some(message) = self.messages().into_iter().find(&predicate) {
                    return message;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("RPC message not received")
    }
}

pub(super) async fn rpc_test_harness(
    text: &str,
    tokens_per_second: f64,
) -> (AgentHarness, Arc<evo_ai::providers::faux::FauxProvider>) {
    let provider = evo_ai::providers::faux::FauxProvider::new(
        evo_ai::providers::faux::FauxScript::new()
            .with_text(text)
            .with_tokens_per_second(tokens_per_second),
    );
    let options = evo_harness::types::AgentHarnessOptions {
        model: provider.default_model().clone(),
        models: vec![provider.clone()],
        ..Default::default()
    };
    (AgentHarness::create(options).await.unwrap(), provider)
}

pub(super) fn start_test_rpc(
    harness: AgentHarness,
    ui: evo_extensions::UiDialogMailbox,
) -> (
    tokio::io::DuplexStream,
    RpcOutput,
    tokio::task::JoinHandle<i32>,
) {
    let (client, input) = tokio::io::duplex(4096);
    let output = RpcOutput::default();
    let captured = output.clone();
    let task = tokio::spawn(async move {
        rpc_with_io(
            &harness,
            None,
            vec![],
            ui,
            None,
            crate::args::RpcMessageUpdates::default(),
            tokio::io::BufReader::new(input),
            captured,
        )
        .await
    });
    (client, output, task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_eof_waits_for_accepted_prompt() {
    use tokio::io::AsyncWriteExt;
    let (harness, _) = rpc_test_harness("completed", 100.0).await;
    let ui = evo_extensions::UiDialogMailbox::new();
    let (mut client, output, task) = start_test_rpc(harness, ui.clone());
    client
        .write_all(b"{\"type\":\"prompt\",\"id\":1,\"message\":\"test\"}\n")
        .await
        .unwrap();
    client.shutdown().await.unwrap();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap(),
        0
    );
    let response = output
        .messages()
        .into_iter()
        .find(|m| m["id"] == 1)
        .unwrap();
    assert_eq!(response["command"], "prompt");
    assert_eq!(response["data"]["accepted"], true);
    assert!(output.messages().iter().any(|message| {
        message["type"] == "agent_settled" && message["outcome"] == "completed"
    }));
    assert!(!ui.is_attached());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_prompt_publishes_committed_message_event() {
    use tokio::io::AsyncWriteExt;
    let (harness, _) = rpc_test_harness("completed", 0.0).await;
    let (mut client, output, task) =
        start_test_rpc(harness, evo_extensions::UiDialogMailbox::new());
    client
        .write_all(b"{\"type\":\"prompt\",\"id\":1,\"message\":\"test\"}\n")
        .await
        .unwrap();
    let event = output
        .wait_for(|message| {
            message["type"] == "session_entry_committed" && message["entryType"] == "message"
        })
        .await;
    assert_eq!(event["lane"], "main");
    assert!(event["entryId"].as_str().is_some());
    output
        .wait_for(|message| message["type"] == "agent_settled")
        .await;
    client
        .write_all(b"{\"type\":\"stop\",\"id\":2}\n")
        .await
        .unwrap();
    assert_eq!(task.await.unwrap(), 0);
}

// Commits made while the engine runs are flushed before `stop` returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_stop_flushes_all_accepted_entry_invalidations() {
    use tokio::io::AsyncWriteExt;
    let (harness, _) = rpc_test_harness("unused", 0.0).await;
    let writer = harness.clone();
    let (mut client, output, task) =
        start_test_rpc(harness, evo_extensions::UiDialogMailbox::new());
    output.wait_for(|frame| frame["type"] == "ready").await;
    for _ in 0..4 {
        writer
            .append_custom_entry("durable-state", None)
            .await
            .unwrap();
    }
    client
        .write_all(b"{\"type\":\"stop\",\"id\":5}\n")
        .await
        .unwrap();
    assert_eq!(task.await.unwrap(), 0);
    let messages = output.messages();
    let commits: std::collections::HashSet<_> = messages
        .iter()
        .filter(|m| m["type"] == "session_entry_committed")
        .map(|m| m["entryId"].as_str().unwrap())
        .collect();
    assert_eq!(
        commits.len(),
        4,
        "stop must flush every committed entry: {messages:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_eof_flushes_queued_entry_invalidations() {
    use tokio::io::AsyncWriteExt;
    let (harness, _) = rpc_test_harness("unused", 0.0).await;
    let writer = harness.clone();
    let (mut client, output, task) =
        start_test_rpc(harness, evo_extensions::UiDialogMailbox::new());
    output.wait_for(|frame| frame["type"] == "ready").await;
    writer
        .append_custom_entry("durable-state", Some(serde_json::json!({"revision": 1})))
        .await
        .unwrap();
    client.shutdown().await.unwrap();
    assert_eq!(task.await.unwrap(), 0);
    let messages = output.messages();
    let event = messages
        .iter()
        .find(|m| m["type"] == "session_entry_committed")
        .unwrap_or_else(|| panic!("EOF must flush the queued commit event: {messages:?}"));
    assert_eq!(event["customType"], "durable-state");
    assert_eq!(event["entryType"], "custom");
    assert_eq!(event["lane"], "main");
}

#[tokio::test]
async fn rpc_queue_message_takes_content_blocks() {
    let (harness, _) = rpc_test_harness("unused", 0.0).await;
    let output = RpcOutput::default();
    let input = concat!(
            "{\"type\":\"queue_message\",\"id\":1,\"deliverAs\":\"followUp\",\"contentBlocks\":[{\"type\":\"text\",\"text\":\"from blocks\"}]}\n",
            "{\"type\":\"queue_message\",\"id\":2,\"deliverAs\":\"steer\",\"message\":\"plain\"}\n",
            "{\"type\":\"queue_message\",\"id\":3,\"contentBlocks\":[{\"type\":\"video\"}]}\n",
            "{\"type\":\"get_state\",\"id\":4}\n",
        );
    let code = rpc_with_io(
        &harness,
        None,
        vec![],
        evo_extensions::UiDialogMailbox::new(),
        None,
        crate::args::RpcMessageUpdates::default(),
        tokio::io::BufReader::new(input.as_bytes()),
        output.clone(),
    )
    .await;
    assert_eq!(code, 0);
    let messages = output.messages();
    let reply = |id: i64| {
        messages
            .iter()
            .find(|m| m["type"] == "response" && m["id"] == id)
            .unwrap_or_else(|| panic!("no reply {id}: {messages:?}"))
            .clone()
    };
    assert_eq!(reply(1)["success"], true, "{messages:?}");
    assert_eq!(reply(1)["data"]["queue"], "followUp");
    assert_eq!(reply(2)["success"], true, "{messages:?}");
    assert_eq!(reply(3)["success"], false, "an invalid block is refused");
    let queue = reply(4)["data"]["queue"].clone();
    let texts: Vec<_> = ["steering", "followUp"]
        .iter()
        .flat_map(|key| queue[key].as_array().cloned().unwrap_or_default())
        .map(|text| text.as_str().unwrap_or_default().to_string())
        .collect();
    assert!(texts.contains(&"from blocks".to_string()), "{queue}");
    assert!(texts.contains(&"plain".to_string()), "{queue}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_compaction_settlement_identifies_its_durable_operation() {
    let (harness, _) = rpc_test_harness("unused", 0.0).await;
    let output = RpcOutput::default();
    let code = rpc_with_io(
        &harness,
        None,
        vec![],
        evo_extensions::UiDialogMailbox::new(),
        None,
        crate::args::RpcMessageUpdates::default(),
        tokio::io::BufReader::new(&b"{\"type\":\"compact\",\"id\":1}\n"[..]),
        output.clone(),
    )
    .await;
    assert_eq!(code, 0);
    let messages = output.messages();
    let settled = messages
        .iter()
        .find(|message| message["type"] == "agent_settled")
        .unwrap();
    assert_eq!(settled["outcome"], "declined");
    let run_id = settled["runId"]
        .as_str()
        .expect("compaction settlement needs its durable run id");
    let records = harness
        .session()
        .find_records(&Default::default())
        .await
        .unwrap();
    assert!(records.iter().any(|record| matches!(record,
            evo_harness::session::types::LaneRecord::OperationFinished(finished)
                if finished.run_id == run_id)));
}

#[tokio::test]
async fn rpc_eof_drains_queued_final_events() {
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let (tx, rx) = tokio::sync::broadcast::channel(256);
    for _ in 0..100 {
        tx.send(AgentEvent::AgentStart).unwrap();
    }
    tx.send(AgentEvent::AgentEnd { messages: vec![] }).unwrap();
    let output = RpcOutput::default();
    let code = rpc_with_io(
        &harness,
        Some(rx),
        vec![],
        evo_extensions::UiDialogMailbox::new(),
        None,
        crate::args::RpcMessageUpdates::default(),
        tokio::io::BufReader::new(&b""[..]),
        output.clone(),
    )
    .await;
    assert_eq!(code, 0);
    let messages = output.messages();
    assert_eq!(
        messages.len(),
        102,
        "ready plus every queued event must be flushed"
    );
    assert_eq!(messages.last().unwrap()["type"], "agent_end");
}

fn assert_rpc_update_mode(messages: &[serde_json::Value], mode: crate::args::RpcMessageUpdates) {
    let updates: Vec<_> = messages
        .iter()
        .filter(|m| {
            matches!(
                m["eventType"].as_str(),
                Some("text_delta" | "thinking_delta" | "toolcall_delta")
            )
        })
        .collect();
    assert!(
        !updates.is_empty(),
        "expected streaming deltas: {messages:?}"
    );
    for update in updates {
        let snapshot = mode == crate::args::RpcMessageUpdates::Snapshot;
        assert_eq!(update.get("message").is_some(), snapshot, "{update}");
        assert_eq!(
            update["assistantMessageEvent"].get("partial").is_some(),
            snapshot,
            "{update}"
        );
        assert_eq!(update["eventType"], update["assistantMessageEvent"]["type"]);
        assert_eq!(
            update["contentIndex"],
            update["assistantMessageEvent"]["contentIndex"]
        );
        assert_eq!(update["delta"], update["assistantMessageEvent"]["delta"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_selected_updates_survive_prompt_eof_and_stop() {
    use tokio::io::AsyncWriteExt;
    for mode in [
        crate::args::RpcMessageUpdates::CompactDeltas,
        crate::args::RpcMessageUpdates::Snapshot,
    ] {
        for stop in [false, true] {
            let (harness, _) =
                rpc_test_harness("one two three four five six seven eight", 100.0).await;
            let (emitter, events) = evo_agent::events::BroadcastEmitter::new(256);
            harness
                .set_agent_emitter(Some(Arc::new(emitter)))
                .await
                .unwrap();
            let (mut client, input) = tokio::io::duplex(4096);
            let output = RpcOutput::default();
            let captured = output.clone();
            let task = tokio::spawn(async move {
                rpc_with_io(
                    &harness,
                    Some(events),
                    vec![],
                    evo_extensions::UiDialogMailbox::new(),
                    None,
                    mode,
                    tokio::io::BufReader::new(input),
                    captured,
                )
                .await
            });
            let ready = output.wait_for(|m| m["type"] == "ready").await;
            assert_eq!(ready["semantics"]["messageUpdates"], mode.as_str());
            client
                .write_all(b"{\"type\":\"prompt\",\"id\":1,\"message\":\"test\"}\n")
                .await
                .unwrap();
            if stop {
                output.wait_for(|m| m["eventType"] == "text_delta").await;
                client
                    .write_all(b"{\"type\":\"stop\",\"id\":2}\n")
                    .await
                    .unwrap();
            } else {
                client.shutdown().await.unwrap();
            }
            assert_eq!(
                tokio::time::timeout(std::time::Duration::from_secs(3), task)
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            let messages = output.messages();
            assert_rpc_update_mode(&messages, mode);
            assert!(messages.iter().any(|m| m["type"] == "message_end"));
            assert!(messages.iter().any(|m| m["type"] == "agent_end"));
            assert!(messages.iter().any(|m| m["type"] == "agent_settled"));
            if !stop {
                assert!(messages
                    .iter()
                    .any(|m| m["type"] == "agent_settled" && m["outcome"] == "completed"));
            }
        }
    }
}

#[tokio::test]
async fn rpc_normal_and_explicit_drain_use_the_same_immutable_writer_mode() {
    for mode in [
        crate::args::RpcMessageUpdates::CompactDeltas,
        crate::args::RpcMessageUpdates::Snapshot,
    ] {
        let output = RpcOutput::default();
        let (writer, task, _) = start_rpc_writer(output.clone(), mode);
        let cloned_writer = writer.clone();
        let mut message = evo_ai::AssistantMessage::empty(evo_ai::Api::Faux, "faux", "m", 42);
        message.content = vec![evo_ai::Content::text("snapshot")];
        let message = Arc::new(message);
        let (tx, mut rx) = tokio::sync::broadcast::channel(16);
        for kind in 0..3 {
            let assistant_message_event = match kind {
                0 => evo_ai::AssistantMessageEvent::TextDelta {
                    content_index: 0,
                    delta: "text".into(),
                    partial: message.clone(),
                },
                1 => evo_ai::AssistantMessageEvent::ThinkingDelta {
                    content_index: 1,
                    delta: "thought".into(),
                    partial: message.clone(),
                },
                _ => evo_ai::AssistantMessageEvent::ToolCallDelta {
                    content_index: 2,
                    delta: "{}".into(),
                    partial: message.clone(),
                },
            };
            let event = AgentEvent::MessageUpdate {
                message_id: None,
                message: message.clone(),
                assistant_message_event,
            };
            write_agent_event(&writer, &event).await;
            tx.send(event).unwrap();
        }
        drain_rpc_events(&cloned_writer, &mut rx).await;
        drop(cloned_writer);
        drop(writer);
        task.await.unwrap().unwrap();
        let messages = output.messages();
        assert_eq!(messages.len(), 6);
        assert_eq!(messages[..3], messages[3..]);
        assert_rpc_update_mode(&messages, mode);
    }
}

#[tokio::test]
async fn rpc_queued_deltas_are_flushed_on_eof_and_stop_in_selected_mode() {
    for mode in [
        crate::args::RpcMessageUpdates::CompactDeltas,
        crate::args::RpcMessageUpdates::Snapshot,
    ] {
        for input in ["", "{\"type\":\"stop\",\"id\":1}\n"] {
            let harness = AgentHarness::create(Default::default()).await.unwrap();
            let (tx, rx) = tokio::sync::broadcast::channel(256);
            let mut message = evo_ai::AssistantMessage::empty(evo_ai::Api::Faux, "faux", "m", 42);
            message.content = vec![evo_ai::Content::text("snapshot")];
            let message = Arc::new(message);
            for _ in 0..100 {
                tx.send(AgentEvent::MessageUpdate {
                    message_id: None,
                    message: message.clone(),
                    assistant_message_event: evo_ai::AssistantMessageEvent::TextDelta {
                        content_index: 0,
                        delta: "x".into(),
                        partial: message.clone(),
                    },
                })
                .unwrap();
            }
            tx.send(AgentEvent::AgentEnd { messages: vec![] }).unwrap();
            let output = RpcOutput::default();
            assert_eq!(
                rpc_with_io(
                    &harness,
                    Some(rx),
                    vec![],
                    evo_extensions::UiDialogMailbox::new(),
                    None,
                    mode,
                    tokio::io::BufReader::new(input.as_bytes()),
                    output.clone()
                )
                .await,
                0
            );
            let messages = output.messages();
            assert_eq!(
                messages
                    .iter()
                    .filter(|m| m["eventType"] == "text_delta")
                    .count(),
                100
            );
            assert_eq!(
                messages.iter().find(|m| m["type"] == "ready").unwrap()["semantics"]
                    ["messageUpdates"],
                mode.as_str()
            );
            assert_rpc_update_mode(&messages, mode);
            assert!(messages.iter().any(|m| m["type"] == "agent_end"));
        }
    }
}

struct BackpressuredOutput {
    entered: Arc<std::sync::atomic::AtomicBool>,
    release: Arc<std::sync::atomic::AtomicBool>,
    output: RpcOutput,
}

impl Write for BackpressuredOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.entered
            .store(true, std::sync::atomic::Ordering::SeqCst);
        while !self.release.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        self.output.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_output_backpressure_is_bounded_and_keeps_workers_responsive() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let release = Arc::new(AtomicBool::new(false));
    struct ReleaseOnDrop(Arc<AtomicBool>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let _release = ReleaseOnDrop(release.clone());
    let entered = Arc::new(AtomicBool::new(false));
    let output = RpcOutput::default();
    let (writer, task, _) = start_rpc_writer(
        BackpressuredOutput {
            entered: entered.clone(),
            release: release.clone(),
            output: output.clone(),
        },
        crate::args::RpcMessageUpdates::default(),
    );
    write_line(&writer, &serde_json::json!({"id": 0})).await;
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !entered.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let producer_writer = writer.clone();
    let producer = tokio::spawn(async move {
        for id in 1..=100 {
            write_line(&producer_writer, &serde_json::json!({"id": id})).await;
        }
    });
    tokio::time::timeout(
        std::time::Duration::from_millis(150),
        tokio::time::sleep(std::time::Duration::from_millis(20)),
    )
    .await
    .unwrap();
    assert!(
        !producer.is_finished(),
        "the bounded queue must apply backpressure"
    );
    release.store(true, Ordering::SeqCst);
    producer.await.unwrap();
    drop(writer);
    task.await.unwrap().unwrap();
    let messages = output.messages();
    assert_eq!(messages.len(), 101);
    for (index, message) in messages.iter().enumerate() {
        assert_eq!(message["id"], index);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_completion_response_follows_final_event_under_backpressure() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (harness, _) = rpc_test_harness("completed", 0.0).await;
    let (emitter, events) = evo_agent::events::BroadcastEmitter::new(256);
    harness
        .set_agent_emitter(Some(Arc::new(emitter)))
        .await
        .unwrap();
    let output = RpcOutput::default();
    let release = Arc::new(AtomicBool::new(false));
    let release_writer = release.clone();
    let release_thread = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        release_writer.store(true, Ordering::SeqCst);
    });
    let code = rpc_with_io(
        &harness,
        Some(events),
        vec![],
        evo_extensions::UiDialogMailbox::new(),
        None,
        crate::args::RpcMessageUpdates::default(),
        tokio::io::BufReader::new(&b"{\"type\":\"prompt\",\"id\":1,\"message\":\"test\"}\n"[..]),
        BackpressuredOutput {
            entered: Arc::new(AtomicBool::new(false)),
            release,
            output: output.clone(),
        },
    )
    .await;
    release_thread.join().unwrap();
    assert_eq!(code, 0);
    let messages = output.messages();
    let end = messages
        .iter()
        .position(|message| message["type"] == "agent_end")
        .unwrap();
    let settled = messages
        .iter()
        .position(|message| message["type"] == "agent_settled")
        .unwrap();
    assert!(end < settled);
    let run_id = messages[settled]["runId"].as_str().unwrap();
    assert!(!run_id.is_empty(), "settlement identifies its durable run");
    let records = harness
        .session()
        .find_records(&Default::default())
        .await
        .unwrap();
    assert!(records.iter().any(|record| matches!(record,
            evo_harness::session::types::LaneRecord::OperationFinished(finished)
                if finished.run_id == run_id)));
    assert!(messages
        .iter()
        .any(|message| { message["type"] == "response" && message["data"]["accepted"] == true }));
    assert!(messages.iter().any(|message| {
        message["type"] == "agent_settled" && message["outcome"] == "completed"
    }));
}

#[tokio::test]
async fn rpc_output_failure_closes_without_waiting_for_more_input() {
    struct BrokenOutput;
    impl Write for BrokenOutput {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "closed client output",
            ))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let (_client, input) = tokio::io::duplex(4096);
    let ui = evo_extensions::UiDialogMailbox::new();
    let code = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        rpc_with_io(
            &harness,
            None,
            vec![],
            ui.clone(),
            None,
            crate::args::RpcMessageUpdates::default(),
            tokio::io::BufReader::new(input),
            BrokenOutput,
        ),
    )
    .await
    .unwrap();
    assert_eq!(code, 1);
    assert!(!ui.is_attached());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_stop_aborts_and_joins_active_prompt() {
    use tokio::io::AsyncWriteExt;
    let (harness, provider) = rpc_test_harness("still streaming the response", 20.0).await;
    let lane = harness.lane("main");
    let (mut client, output, task) =
        start_test_rpc(harness, evo_extensions::UiDialogMailbox::new());
    client
        .write_all(b"{\"type\":\"prompt\",\"id\":1,\"message\":\"test\"}\n")
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while provider
            .state()
            .call_count
            .load(std::sync::atomic::Ordering::SeqCst)
            == 0
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    client
        .write_all(b"{\"type\":\"stop\",\"id\":2}\n")
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap(),
        0
    );
    let messages = output.messages();
    assert!(messages.iter().any(|message| {
        message["type"] == "agent_settled"
            && (message["outcome"] == "aborted" || message["outcome"] == "failed")
    }));
    assert_eq!(
        messages.iter().find(|m| m["id"] == 2).unwrap()["data"]["stopped"],
        true
    );
    assert!(
        lane.abort().await.is_err(),
        "RPC returned with an active lane"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_immediate_stop_cancels_prompt_before_or_after_lane_start() {
    use tokio::io::AsyncWriteExt;
    let (harness, _) = rpc_test_harness("not completed", 20.0).await;
    let lane = harness.lane("main");
    let (mut client, output, task) =
        start_test_rpc(harness, evo_extensions::UiDialogMailbox::new());
    client
        .write_all(
            b"{\"type\":\"prompt\",\"id\":1,\"message\":\"test\"}\n{\"type\":\"stop\",\"id\":2}\n",
        )
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap(),
        0
    );
    let messages = output.messages();
    let response = messages
        .iter()
        .find(|message| message["type"] == "response" && message["id"] == 1)
        .expect("the prompt has one correlated admission outcome");
    assert_eq!(
        messages
            .iter()
            .filter(|message| { message["type"] == "response" && message["id"] == 1 })
            .count(),
        1
    );
    if response["success"] == true {
        assert_eq!(response["data"]["accepted"], true);
        assert!(messages.iter().any(|message| {
            message["type"] == "agent_settled"
                && (message["outcome"] == "aborted" || message["outcome"] == "failed")
        }));
    } else {
        // Stop may cancel the owned preflight BEFORE acceptance. In this
        // case there is no native run to settle, and no user is persisted.
        assert_eq!(
            response["error"].as_str(),
            Some("Operation aborted during prompt validation"),
            "{response}"
        );
        assert!(!messages
            .iter()
            .any(|message| message["type"] == "agent_start"));
    }
    assert!(messages.iter().any(|message| message["type"] == "response"
        && message["id"] == 2
        && message["success"] == true));
    assert!(lane.abort().await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_mesh_subscribe_answers_with_correlation_and_streams_session_state() {
    use tokio::io::AsyncWriteExt;
    let (harness, _) = rpc_test_harness("mesh", 200.0).await;
    let root = format!("s_{}", harness.session().storage().metadata().id);
    let (mut client, output, task) =
        start_test_rpc(harness, evo_extensions::UiDialogMailbox::new());
    let ready = output.wait_for(|m| m["type"] == "ready").await;
    assert_eq!(ready["mesh"]["version"], 1);
    assert!(ready["supportedCommands"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("mesh")));

    let subscribe = serde_json::json!({
        "type": "mesh", "v": 1, "id": "w-1", "kind": "cmd", "op": "subscribe",
        "from": "client:test", "to": "hub", "body": { "level": "state" }
    });
    let list = serde_json::json!({
        "type": "mesh", "v": 1, "id": "w-2", "kind": "cmd", "op": "list",
        "from": "client:test", "to": "hub", "body": { "scope": "all" }
    });
    let mut lines = format!("{subscribe}\n{list}\n");
    lines.push_str("{\"type\":\"mesh\",\"id\":\"w-3\",\"kind\":\"cmd\"}\n");
    lines.push_str("{\"type\":\"prompt\",\"id\":4,\"message\":\"hi\"}\n");
    client.write_all(lines.as_bytes()).await.unwrap();

    let res = output
        .wait_for(|m| m["type"] == "mesh" && m["kind"] == "res" && m["corr"] == "w-1")
        .await;
    assert_eq!(res["to"], "client:test");
    assert_eq!(res["body"]["level"], "state");
    let listed = output
        .wait_for(|m| m["type"] == "mesh" && m["corr"] == "w-2")
        .await;
    assert!(listed["body"]["nodes"].is_array());
    // A malformed envelope gets an ordinary correlated error.
    let invalid = output
        .wait_for(|m| m["type"] == "response" && m["id"] == "w-3")
        .await;
    assert_eq!(invalid["success"], false);

    // The session's own run moves its root node: running, then idle.
    let state_of = |m: &serde_json::Value, state: &str| {
        m["type"] == "mesh"
            && m["op"] == "node_state"
            && m["from"] == root.as_str()
            && m["body"]["node"]["state"] == state
    };
    output.wait_for(|m| state_of(m, "running")).await;
    output.wait_for(|m| state_of(m, "idle")).await;

    client.shutdown().await.unwrap();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_mesh_mail_queues_a_note_with_a_wake_and_turns_report() {
    use tokio::io::AsyncWriteExt;
    let (harness, _) = rpc_test_harness("the reply", 200.0).await;
    let session = harness.session().storage().metadata().id.clone();
    let root = format!("s_{session}");
    let (mut client, output, task) =
        start_test_rpc(harness, evo_extensions::UiDialogMailbox::new());
    let ready = output.wait_for(|m| m["type"] == "ready").await;
    assert_eq!(ready["mesh"]["mail"][0], "message");
    let mail = |id: &str, to: &str| {
        serde_json::json!({
            "type": "mesh", "v": 1, "id": id, "kind": "mail", "op": "message",
            "from": "s_child-chat", "to": to,
            "body": { "text": "<nested-session id=\"child-chat\" title=\"Child\" status=\"done\">
ok
</nested-session>",
                      "deliver": "wake", "title": "Child" }
        })
    };
    let subscribe = serde_json::json!({
        "type": "mesh", "v": 1, "id": "sub", "kind": "cmd", "op": "subscribe",
        "from": "client:test", "to": "hub", "body": { "level": "state" }
    });
    let lines = format!(
        "{subscribe}
{}
{}
{}
",
        mail("mail-1", &root),
        mail("mail-1", &root),
        mail("mail-2", "s_someone-else")
    );
    client.write_all(lines.as_bytes()).await.unwrap();

    // Taken while idle: queued for the next turn, with a wake request.
    let taken = output
        .wait_for(|m| m["type"] == "mesh" && m["kind"] == "res" && m["corr"] == "mail-1")
        .await;
    assert_eq!(taken["body"]["queued"], "next_turn");
    assert_eq!(taken["body"]["wake"], true);
    assert_eq!(taken["to"], "s_child-chat");
    let woken = output
        .wait_for(|m| {
            m["op"] == "node_state"
                && m["from"] == root.as_str()
                && m["body"]["node"]["meta"]["wake"][0] == "s_child-chat"
        })
        .await;
    assert_eq!(
        woken["body"]["node"]["meta"]["wakeTitles"]["s_child-chat"],
        "Child"
    );
    // The same mail again is a duplicate; mail for another session is refused.
    output
        .wait_for(|m| m["corr"] == "mail-1" && m["body"]["duplicate"] == true)
        .await;
    let refused = output.wait_for(|m| m["corr"] == "mail-2").await;
    assert_eq!(refused["body"]["error"]["code"], "not_found");

    // The woken turn clears the request and reports how it ended.
    client
        .write_all(
            b"{\"type\":\"prompt\",\"id\":5,\"message\":\"wake\"}
",
        )
        .await
        .unwrap();
    // (Parallel RPC tests share the default session id: match the text.)
    let report = output
        .wait_for(|m| {
            m["op"] == "node_report"
                && m["from"] == root.as_str()
                && m["body"]["text"] == "the reply"
        })
        .await;
    assert_eq!(report["body"]["status"], "done");
    output
        .wait_for(|m| {
            m["op"] == "node_state"
                && m["from"] == root.as_str()
                && m["body"]["node"]["state"] == "running"
                && m["body"]["node"]["meta"]["wake"] == serde_json::json!([])
        })
        .await;
    client.shutdown().await.unwrap();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_dialog_answers_and_ping_are_read_while_prompt_runs() {
    use tokio::io::AsyncWriteExt;
    let (harness, _) =
        rpc_test_harness("the streamed response finishes after the dialog", 30.0).await;
    let ui = evo_extensions::UiDialogMailbox::new();
    let (mut client, output, task) = start_test_rpc(harness, ui.clone());
    output.wait_for(|m| m["type"] == "ready").await;
    client
        .write_all(b"{\"type\":\"prompt\",\"id\":1,\"message\":\"test\"}\n")
        .await
        .unwrap();
    ui.handle(serde_json::json!({"requestId":"approval", "toolCallId":"call", "ui":{}}))
        .unwrap();
    output.wait_for(|m| m["type"] == "ui_dialog_request").await;
    client.write_all(b"{\"type\":\"ui_dialog_response\",\"requestId\":\"approval\",\"answer\":true}\n{\"type\":\"ping\",\"id\":2}\n").await.unwrap();
    output.wait_for(|m| m["id"] == 2).await;
    assert_eq!(ui.poll("approval").unwrap()["answer"], true);
    output
        .wait_for(|m| m["type"] == "ui_dialog_closed" && m["requestId"] == "approval")
        .await;
    client.shutdown().await.unwrap();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap(),
        0
    );
    assert!(output.messages().iter().any(|message| {
        message["type"] == "agent_settled" && message["outcome"] == "completed"
    }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_changes_and_reports_the_approval_mode() {
    use tokio::io::AsyncWriteExt;
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let (mut client, output, task) =
        start_test_rpc(harness, evo_extensions::UiDialogMailbox::new());
    output.wait_for(|m| m["type"] == "ready").await;
    client
        .write_all(
            b"{\"type\":\"set_approval_mode\",\"id\":1,\"mode\":\"auto-edits\"}
                  {\"type\":\"set_approval_mode\",\"id\":2,\"mode\":\"sometimes\"}
                  {\"type\":\"get_approval_state\",\"id\":3}
                  {\"type\":\"clear_approval_grants\",\"id\":4}
                  {\"type\":\"get_state\",\"id\":5}
                  {\"type\":\"set_approval_mode\",\"id\":6,\"mode\":\"auto\"}
",
        )
        .await
        .unwrap();
    let set = output.wait_for(|m| m["id"] == 1).await;
    assert_eq!(set["success"], true);
    assert_eq!(set["data"]["mode"], "auto-edits");
    let bad = output.wait_for(|m| m["id"] == 2).await;
    assert_eq!(bad["success"], false);
    let state = output.wait_for(|m| m["id"] == 3).await;
    assert_eq!(state["data"]["mode"], "auto-edits");
    assert_eq!(state["data"]["grants"], serde_json::json!([]));
    let cleared = output.wait_for(|m| m["id"] == 4).await;
    assert_eq!(cleared["success"], true);
    let full = output.wait_for(|m| m["id"] == 5).await;
    assert_eq!(full["data"]["approval"]["mode"], "auto-edits");
    output.wait_for(|m| m["id"] == 6).await;
    client.shutdown().await.unwrap();
    assert_eq!(task.await.unwrap(), 0);
}

// docs/features/auto-compact-threshold/spec.md (FR-2, FR-3, FR-5).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_changes_the_auto_compact_threshold() {
    use tokio::io::AsyncWriteExt;
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let (mut client, output, task) =
        start_test_rpc(harness.clone(), evo_extensions::UiDialogMailbox::new());
    output.wait_for(|m| m["type"] == "ready").await;
    client
        .write_all(
            b"{\"type\":\"set_compaction\",\"id\":1,\"triggerPercent\":60}
",
        )
        .await
        .unwrap();
    let set = output.wait_for(|m| m["id"] == 1).await;
    assert_eq!(set["success"], true);
    assert_eq!(set["data"]["triggerPercent"], 60);
    assert_eq!(harness.compaction_settings().trigger_percent, Some(60));
    // A refused change leaves the settings as they were.
    client
        .write_all(
            b"{\"type\":\"set_compaction\",\"id\":2,\"triggerPercent\":\"high\"}
",
        )
        .await
        .unwrap();
    let bad = output.wait_for(|m| m["id"] == 2).await;
    assert_eq!(bad["success"], false);
    assert_eq!(harness.compaction_settings().trigger_percent, Some(60));
    client
        .write_all(
            b"{\"type\":\"set_compaction\",\"id\":3,\"enabled\":false,\"triggerPercent\":5}
",
        )
        .await
        .unwrap();
    let off = output.wait_for(|m| m["id"] == 3).await;
    assert_eq!(off["data"]["enabled"], false);
    assert_eq!(off["data"]["triggerPercent"], 30);
    assert!(!harness.compaction_settings().enabled);
    client.shutdown().await.unwrap();
    assert_eq!(task.await.unwrap(), 0);
}

// docs/features/code-mode/spec.md (FR-1, FR-2, FR-3).
#[tokio::test]
async fn rpc_turns_code_mode_on_and_off() {
    use tokio::io::AsyncWriteExt;
    let _lock = crate::code_mode::TEST_LOCK.lock().await;
    crate::code_mode::set(false);
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let (mut client, output, task) =
        start_test_rpc(harness, evo_extensions::UiDialogMailbox::new());
    output.wait_for(|m| m["type"] == "ready").await;
    client
        .write_all(
            b"{\"type\":\"get_state\",\"id\":1}
{\"type\":\"set_code_mode\",\"id\":2,\"enabled\":true}
{\"type\":\"get_state\",\"id\":3}
{\"type\":\"set_code_mode\",\"id\":4,\"enabled\":\"yes\"}
{\"type\":\"set_code_mode\",\"id\":5,\"enabled\":false}
{\"type\":\"get_state\",\"id\":6}
",
        )
        .await
        .unwrap();
    let before = output.wait_for(|m| m["id"] == 1).await;
    assert_eq!(before["data"]["codeMode"], false);
    assert!(!before["data"]["activeTools"]
        .to_string()
        .contains("run_code"));
    let on = output.wait_for(|m| m["id"] == 2).await;
    assert_eq!(on["success"], true, "{on}");
    assert_eq!(on["data"]["codeMode"], true);
    let state = output.wait_for(|m| m["id"] == 3).await;
    assert_eq!(state["data"]["codeMode"], true);
    assert!(state["data"]["activeTools"]
        .to_string()
        .contains("run_code"));
    let bad = output.wait_for(|m| m["id"] == 4).await;
    assert_eq!(bad["success"], false);
    output.wait_for(|m| m["id"] == 5).await;
    let off = output.wait_for(|m| m["id"] == 6).await;
    assert_eq!(off["data"]["codeMode"], false);
    assert!(!off["data"]["activeTools"].to_string().contains("run_code"));
    client.shutdown().await.unwrap();
    assert_eq!(task.await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpc_notifies_client_when_an_approval_is_cancelled() {
    use tokio::io::AsyncWriteExt;
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let ui = evo_extensions::UiDialogMailbox::new();
    let (mut client, output, task) = start_test_rpc(harness, ui.clone());
    output.wait_for(|m| m["type"] == "ready").await;
    ui.handle(serde_json::json!({"requestId":"cancelled", "toolCallId":"c", "ui":{}}))
        .unwrap();
    output.wait_for(|m| m["type"] == "ui_dialog_request").await;
    ui.cancel_tool_call("c");
    output
        .wait_for(|m| m["type"] == "ui_dialog_closed" && m["requestId"] == "cancelled")
        .await;
    // The notification must not consume the cancellation meant for the plugin.
    assert_eq!(ui.poll("cancelled").unwrap()["status"], "cancelled");
    client.shutdown().await.unwrap();
    assert_eq!(task.await.unwrap(), 0);
}

#[tokio::test]
async fn rpc_accepts_native_dialog_responses_without_consuming_plugin_answers() {
    use crate::remote::protocol::RemoteCommand;
    use tokio::io::AsyncWriteExt;
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let ui = evo_extensions::UiDialogMailbox::new();
    let (mut client, output, task) = start_test_rpc(harness, ui.clone());
    output.wait_for(|m| m["type"] == "ready").await;
    for (request_id, answer, response_id) in [
        (
            "answered",
            Some(serde_json::json!({"values":["No"],"kind":"selector"})),
            5,
        ),
        ("cancelled", None, 6),
    ] {
        ui.handle(serde_json::json!({"requestId":request_id,"toolCallId":request_id,"ui":{}}))
            .unwrap();
        output
            .wait_for(|m| m["type"] == "ui_dialog_request" && m["requestId"] == request_id)
            .await;
        let command = RemoteCommand::UiDialogResponse {
            request_id: request_id.into(),
            cancelled: answer.is_none(),
            answer,
        }
        .with_id(response_id);
        client
            .write_all(format!("{command}\n").as_bytes())
            .await
            .unwrap();
        let ack = output.wait_for(|m| m["id"] == response_id).await;
        assert_eq!(ack["data"]["accepted"], true);
        let result = ui.poll(request_id).unwrap();
        if request_id == "answered" {
            assert_eq!(result["answer"]["values"][0], "No");
        } else {
            assert_eq!(result["status"], "cancelled");
        }
    }
    client.shutdown().await.unwrap();
    assert_eq!(task.await.unwrap(), 0);
}

fn assistant(text: &str, stop: StopReason) -> AssistantMessage {
    AssistantMessage {
        role: evo_ai::types::AssistantRole,
        content: vec![Content::Text(TextContent {
            kind: TextContentType,
            text: text.into(),
            text_signature: None,
        })],
        api: evo_ai::Api::AnthropicMessages,
        provider: "anthropic".into(),
        model: "claude-sonnet-5".into(),
        response_model: None,
        response_id: None,
        usage: Usage::zero(),
        stop_reason: stop,
        deferred: None,
        error_message: None,
        raw_stop_reason: None,
        end_turn: None,
        timestamp: 0,
    }
}

// e2e bug A: a seat's report keeps what it wrote before a tool call.
#[test]
fn a_turns_text_keeps_every_message() {
    let item = |t: &str| Some(t.to_string());
    // Texts with no mail between them are one line.
    assert_eq!(
        join_turn_text(&[
            None,
            item("Hi all, Travel here. Here's a draft for Da Nang."),
            item(""),
            item("  "),
            item("Reacted to the assignment."),
        ]),
        "Hi all, Travel here. Here's a draft for Da Nang.\n\nReacted to the assignment."
    );
    // A mail read during the run splits it: the text before is its own line.
    let break_ = crate::channel::coordinator::SEGMENT_BREAK;
    assert_eq!(
            join_turn_text(&[
                None,
                item("Hi all, Travel here. Here's a draft."),
                None,
                item("Hi Assistant, I've already posted the plan above."),
            ]),
            format!("Hi all, Travel here. Here's a draft.{break_}Hi Assistant, I've already posted the plan above.")
        );
    assert_eq!(join_turn_text(&[None, item(""), None]), "");
}

#[test]
fn assistant_text_concatenates_text_blocks() {
    let m = assistant("hello", StopReason::Stop);
    assert_eq!(assistant_text(&m), "hello");
}

#[test]
fn outcome_exit_code_maps_failed_aborted_to_1() {
    let failed = HarnessRunOutcome::Failed {
        leaf_id: "l".into(),
        error: OperationError {
            code: "boom".into(),
            message: "boom".into(),
        },
        final_entry_id: None,
        final_message: None,
    };
    assert_eq!(outcome_exit_code(&failed), 1);
    let completed = HarnessRunOutcome::Completed {
        leaf_id: "l".into(),
        final_entry_id: "e".into(),
        final_message: assistant("ok", StopReason::Stop),
    };
    assert_eq!(outcome_exit_code(&completed), 0);
}

#[test]
fn run_end_outcome_str_roundtrip() {
    assert_eq!(run_end_outcome_str(RunEndOutcome::Completed), "completed");
    assert_eq!(run_end_outcome_str(RunEndOutcome::Aborted), "aborted");
    assert_eq!(run_end_outcome_str(RunEndOutcome::Failed), "failed");
}

#[test]
fn agent_event_projection_keeps_terminal_and_tool_payloads() {
    let end = agent_event_json(&AgentEvent::AgentEnd { messages: vec![] });
    assert_eq!(end["type"], "agent_end");
    assert_eq!(end["messages"], serde_json::json!([]));

    let tool = agent_event_json(&AgentEvent::ToolExecutionEnd {
        tool_call_id: "call-1".into(),
        tool_name: "read".into(),
        result: AgentToolResult::text("hello"),
        is_error: false,
    });
    assert_eq!(tool["type"], "tool_execution_end");
    assert_eq!(tool["result"]["content"][0]["text"], "hello");
    assert_eq!(tool["result"]["terminate"], false);

    let retry = agent_event_json(&AgentEvent::RetryScheduled {
        attempt: 3,
        max_retries: 10,
        delay_ms: 8_000,
        error: "503 service unavailable".into(),
    });
    assert_eq!(retry["type"], "retry_scheduled");
    assert_eq!(retry["attempt"], 3);
    assert_eq!(retry["maxRetries"], 10);
    assert_eq!(retry["delayMs"], 8_000);
    assert_eq!(retry["error"], "503 service unavailable");
}

include!("../rpc/external_tools_configuration_tests.rs");
include!("../rpc/external_tools_lifecycle_tests.rs");
include!("../rpc/external_tools_abort_outcome_tests.rs");
