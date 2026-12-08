
use super::*;
use crate::session::jsonl::{JsonlSessionCreateOptions, JsonlSessionRepo, JsonlSessionRepoOptions};
use crate::session::memory::{InMemorySessionStorage, SystemClock};
use crate::session::session::DefaultIdGenerator;
use crate::session::types::SessionMetadata;
use evo_ai::{Api, Model};
use evo_tools::{FileSystem, OsExecutionEnv};

#[tokio::test]
async fn lightweight_active_operation_matches_snapshot_for_every_kind_and_after_release() {
    let harness = AgentHarness::create(opts()).await.unwrap();
    let lane = harness.lane("main");
    assert!(harness.lane("missing").snapshot().await.is_err());
    assert!(harness.lane("missing").active_operation().await.is_err());
    for kind in [
        OperationKind::Run,
        OperationKind::Compaction,
        OperationKind::Navigation,
    ] {
        let (run_id, _, _) = harness.acquire_run(kind).await.unwrap();
        let expected = harness.snapshot().await.unwrap().active.unwrap();
        for actual in [
            AgentLane::active_operation(&harness)
                .await
                .unwrap()
                .unwrap(),
            lane.active_operation().await.unwrap().unwrap(),
        ] {
            assert_eq!(actual.run_id, expected.run_id);
            assert_eq!(actual.lane, expected.lane);
            assert_eq!(actual.kind, expected.kind);
        }
        harness.release_run(&run_id);
        assert!(AgentLane::active_operation(&harness)
            .await
            .unwrap()
            .is_none());
        assert!(lane.active_operation().await.unwrap().is_none());
    }
}

fn opts() -> AgentHarnessOptions {
    AgentHarnessOptions {
        model: Model::new("m", "m", Api::Faux, "faux", "http://x"),
        thinking_level: Default::default(),
        active_tool_names: Vec::new(),
        tools: Vec::new(),
        system_prompt: None,
        resources: AgentHarnessResources::default(),
        stream_options: Default::default(),
        retry: RetryPolicy::default(),
        compaction: CompactionSettings::default(),
        steering_mode: Default::default(),
        follow_up_mode: Default::default(),
        tool_execution: HarnessToolExecution::default(),
        drive: DrivingMode::default(),
        session: Session::new(
            Arc::new(InMemorySessionStorage::new(
                SessionMetadata {
                    id: "a".into(),
                    created_at: 0,
                    parent_session_id: None,
                },
                Arc::new(SystemClock),
                Arc::new(DefaultIdGenerator::new()),
            )),
            None,
        ),
        allow_existing_session: true,
        models: Vec::new(),
        to_provider_messages: None,
        entry_projectors: Default::default(),
        agent_emitter: None,
        before_tool_call: None,
        after_tool_call: None,
        transform_context: None,
        entry_transforms: Vec::new(),
        provider_hooks: None,
    }
}

/// The host must be able to wait for the session's durable writes.
///
/// The backend's wait existed but was unreachable: `JsonlSessionStorage::drain`
/// was public on the concrete type, while the TUI only holds `dyn AgentLane`.
/// Without this entry point the shutdown path had nothing to call, so it
/// aborted the tasks carrying a turn's writes without waiting — the wait was
/// dead code and the "in-flight append" contract covered nothing.
///
/// This asserts the call is reachable from a lane and is safe to make on an
/// idle session (no deadlock on the shutdown path). The backend's own probes
/// cover what the wait actually waits for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lane_can_wait_for_the_sessions_durable_writes() {
    let harness = AgentHarness::create(opts()).await.unwrap();
    let lane = harness.lane("main");

    tokio::time::timeout(std::time::Duration::from_secs(5), lane.drain_session())
        .await
        .expect("draining an idle lane must not block the shutdown path");

    // A write admitted through the harness must be settled by the time the
    // wait returns, so a shutdown that follows cannot drop it.
    harness
        .append_message(crate::messages::create_custom_message(
            "shutdown",
            UserContent::Text("written before exit".into()),
            true,
            None,
            0,
        ))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), lane.drain_session())
        .await
        .expect("draining after a write must complete");
}

/// A failed session write must survive as data the host can render.
///
/// `tracing::warn!` inside an alternate screen reaches nobody, so the queue is
/// the only channel by which "the conversation stopped being saved" can reach
/// the user. This pins the recording and the drain.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_write_is_recorded_and_drained_once() {
    let harness = AgentHarness::create(opts()).await.unwrap();
    assert!(harness.take_write_failures().is_empty());

    harness.record_write_failure(
        "a salvaged assistant message",
        &SessionError::storage("disk full"),
    );
    let drained = harness.take_write_failures();
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0].what, "a salvaged assistant message");
    assert_eq!(drained[0].message, "disk full");

    // Drained, not peeked at: a second call must be empty, otherwise the host
    // would re-report the same failure on every turn boundary.
    assert!(harness.take_write_failures().is_empty());
}

/// A real backend failure must reach the queue, not just the log.
///
/// The probes above call `record_write_failure` directly, which only proves
/// the queue works. This one drives the production path: the JSONL writer
/// refuses the append, `append_message` returns `Err`, and the harness has to
/// record it. Without this, "the transcript shows the failure" would rest on
/// a hand-wired call that a future edit could drop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_append_is_reported_as_a_write_failure() {
    /// Refuses every append, the way a full disk does.
    struct RefusingAppend;

    #[async_trait::async_trait]
    impl evo_tools::env::AppendFile for RefusingAppend {
        async fn append(&mut self, _: &[u8]) -> Result<(), evo_tools::FileError> {
            Err(evo_tools::FileError::new(
                evo_tools::FileErrorCode::Unknown,
                "disk full",
            ))
        }
    }

    let tmp = std::env::temp_dir().join(format!("evo-write-failure-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let env = Arc::new(OsExecutionEnv::with_cwd(tmp.clone()));
    let fs: Arc<dyn FileSystem> = env.clone();
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs,
        sessions_root: tmp.join("sessions").to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });
    let storage = repo
        .create_typed(&JsonlSessionCreateOptions {
            id: Some("sess-write".into()),
            parent_session_id: None,
            cwd: tmp.to_string_lossy().into_owned(),
            metadata: None,
        })
        .await
        .unwrap();
    storage.install_append_handle(Box::new(RefusingAppend));

    let mut options = opts();
    options.session = Session::new(Arc::new(storage), None);
    let harness = AgentHarness::create(options).await.unwrap();
    let lane = harness.lane("main");

    // A plain append through the harness must record the failure.
    let result = harness
        .append_message(crate::messages::create_custom_message(
            "probe",
            UserContent::Text("must not be saved".into()),
            true,
            None,
            0,
        ))
        .await;
    assert!(
        result.is_err(),
        "the refusing writer must surface its error"
    );
    let reported = lane.take_write_failures();
    assert!(
        reported.iter().any(|f| f.message.contains("disk full")),
        "a refused append must be queued for the host, got {reported:?}"
    );

    // The warning tells the user to export before exiting. That promise is
    // only true if the refused message has a copy somewhere the export can
    // read: JSONL storage applies an entry only after the append succeeds, so
    // the session view has none.
    let entries = harness
        .view()
        .find_entries(&EntryQuery::default())
        .await
        .unwrap();
    assert!(
        !format!("{entries:?}").contains("must not be saved"),
        "precondition: a refused write must not appear in the session view: {entries:?}"
    );
    let unsaved = harness.unsaved_messages();
    assert_eq!(unsaved.len(), 1, "the recovery copy must be retained");
    assert!(
        format!("{:?}", unsaved[0].message).contains("must not be saved"),
        "the retained copy must carry the refused message itself: {unsaved:?}"
    );
    assert!(
        unsaved[0].what.contains("a message you sent"),
        "the copy must say what could not be persisted: {unsaved:?}"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

/// A lane handle must see the failures the harness it spawned recorded.
///
/// The TUI holds `Arc<dyn AgentLane>`, not the harness, so a per-lane copy of
/// the queue would make every failure invisible on exactly the surface that
/// renders them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lane_shares_the_write_failures_of_its_harness() {
    let harness = AgentHarness::create(opts()).await.unwrap();
    let lane = harness.lane("main");
    harness.record_write_failure("the run-budget stop notice", &SessionError::storage("EIO"));
    let drained = lane.take_write_failures();
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0].what, "the run-budget stop notice");
    assert!(harness.take_write_failures().is_empty());
}

/// A backend failing every write must not grow the queue without bound.
///
/// The host drains at turn boundaries, but one run can fail many writes before
/// reaching one, and an unbounded queue turns a disk problem into an
/// out-of-memory one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn write_failures_are_bounded() {
    let harness = AgentHarness::create(opts()).await.unwrap();
    for _ in 0..(MAX_WRITE_FAILURES * 4) {
        harness.record_write_failure(
            "a salvaged assistant message",
            &SessionError::storage("disk full"),
        );
    }
    assert_eq!(harness.take_write_failures().len(), MAX_WRITE_FAILURES);
}

/// A refused write must not masquerade as a provider failure.
///
/// Both used to collapse into `HarnessError::Io`, so the UI printed a model
/// error for a full disk. The user's next action differs: retry a request
/// versus export the transcript. The distinction is carried by the error tag
/// (and by the `SessionStorage` code on a failed run outcome).
#[test]
fn a_storage_error_keeps_its_own_tag() {
    let storage = crate::error::SessionError::storage("disk full");
    let mapped = session_to_harness_err(storage);
    assert_eq!(mapped.tag(), crate::result::HarnessErrorTag::SessionStorage);

    // The neighbouring codes keep their existing mapping, so this cannot be
    // passing merely because every session error now reports the same tag.
    let not_found =
        crate::error::SessionError::new(crate::error::SessionErrorCode::NotFound, "no such entry");
    assert_eq!(
        session_to_harness_err(not_found).tag(),
        crate::result::HarnessErrorTag::Io
    );
}

/// The tag must survive to the string the run outcome carries.
///
/// `HarnessRunOutcome::Failed` carries `OperationError { code, message }`, and
/// the TUI/print paths branch on `code`. If the constructors disagreed, the UI
/// would key on a value the harness never produces.
#[test]
fn the_storage_tag_has_a_stable_wire_name() {
    assert_eq!(
        crate::result::HarnessErrorTag::SessionStorage.as_str(),
        "SessionStorage"
    );
    assert_eq!(
        HarnessError::session_storage("disk full").tag().as_str(),
        "SessionStorage"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_accepted_at_run_start_is_drained_even_without_a_provider() {
    let harness = AgentHarness::create(opts()).await.unwrap();
    let reserved = Arc::new(Mutex::new(None));
    let writer = harness.clone();
    let captured = Arc::clone(&reserved);
    let _subscription = harness.bus.on::<RunStartEvent, _>(move |_| {
        let id = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(writer.append_message(
                crate::messages::create_custom_message(
                    "goal",
                    UserContent::Text("accepted context".into()),
                    true,
                    None,
                    0,
                ),
            ))
        })
        .unwrap();
        *captured.lock().unwrap() = Some(id);
    });
    let result = harness.prompt_text("answer", Vec::new()).await.unwrap();
    let HarnessRunOutcome::Failed { leaf_id, error, .. } = result.outcome else {
        panic!("no provider")
    };
    assert_eq!(error.code, "no_provider");
    let id = reserved.lock().unwrap().clone().unwrap();
    assert_eq!(leaf_id, id);
    assert!(harness.get_entry(&id).await.unwrap().is_some());
    assert!(!harness.has_pending_context());
}

#[tokio::test]
async fn clearing_image_queues_restores_attachments_without_losing_text() {
    // A complete 1x1 GIF, small enough to retain its original bytes.
    let image = evo_ai::types::ImageContent {
        kind: evo_ai::types::ImageContentType,
        data: "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7".into(),
        mime_type: "image/gif".into(),
    };
    let harness = AgentHarness::create(opts()).await.unwrap();
    let message = |text: &str| {
        AgentMessage::User(UserMessage::new(
            UserContent::Blocks(vec![Content::text(text), Content::Image(image.clone())]),
            0,
        ))
    };
    harness.steer(message("steer")).await.unwrap();
    harness.follow_up(message("follow")).await.unwrap();
    let restored = harness.clear_queue().await.unwrap();
    // Each entry keeps **its own** text and image together: a flat image
    // list could not express this pairing once two messages differ.
    assert_eq!(restored.steering.len(), 1);
    assert_eq!(restored.steering[0].text, "steer");
    assert_eq!(restored.steering[0].images, vec![image.clone()]);
    assert_eq!(restored.follow_up.len(), 1);
    assert_eq!(restored.follow_up[0].text, "follow");
    assert_eq!(restored.follow_up[0].images, vec![image]);
    assert!(harness.queued_messages().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_is_reentrant_across_every_durable_commit_boundary() {
    struct FailAfter {
        remaining: usize,
        uncertain: bool,
        inner: Box<dyn evo_tools::env::AppendFile>,
    }
    #[async_trait::async_trait]
    impl evo_tools::env::AppendFile for FailAfter {
        async fn append(&mut self, bytes: &[u8]) -> Result<(), evo_tools::FileError> {
            if self.remaining == 0 {
                // Simulate both a definite failure and an append which reached
                // disk but whose successful acknowledgement was lost.
                if self.uncertain {
                    self.inner.append(bytes).await?;
                }
                return Err(evo_tools::FileError::new(
                    evo_tools::FileErrorCode::Unknown,
                    "injected recovery failure",
                ));
            }
            self.remaining -= 1;
            self.inner.append(bytes).await
        }
    }
    for (tool_batch, uncertain) in [(false, false), (false, true), (true, false), (true, true)] {
        for fail_after in 0..=2 {
            let tmp = std::env::temp_dir().join(format!(
                "evo-recovery-reentry-{}-{fail_after}",
                uuid::Uuid::now_v7()
            ));
            let fs: Arc<dyn FileSystem> = Arc::new(OsExecutionEnv::with_cwd(tmp.clone()));
            let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
                fs: fs.clone(),
                sessions_root: tmp.to_string_lossy().into_owned(),
                clock: Arc::new(SystemClock),
                ids: Arc::new(DefaultIdGenerator::new()),
            });
            let storage = repo
                .create_typed(&JsonlSessionCreateOptions {
                    id: Some("session".into()),
                    cwd: tmp.to_string_lossy().into_owned(),
                    parent_session_id: None,
                    metadata: None,
                })
                .await
                .unwrap();
            let session = Session::new(Arc::new(storage.clone()), None);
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
            let recorder = crate::frame_progress::FrameRecordingEmitter::new(
                Arc::new(evo_agent::CollectorEmitter::default()),
                session.clone(),
                "main",
                "run",
            );
            let mut partial = AssistantMessage::empty(evo_ai::Api::Faux, "faux", "m", 7);
            if tool_batch {
                for id in ["call-a", "call-b"] {
                    partial
                        .content
                        .push(Content::ToolCall(evo_ai::types::ToolCall {
                            kind: evo_ai::types::ToolCallType,
                            id: id.into(),
                            name: "unavailable".into(),
                            arguments: serde_json::json!({}),
                            thought_signature: None,
                            namespace: None,
                            recorded: None,
                        }));
                }
                session
                    .view("main")
                    .append_message(AgentMessage::Assistant(Box::new(partial)))
                    .await
                    .unwrap();
            } else {
                recorder
                    .emit(AgentEvent::MessageStart {
                        message_id: None,
                        message: AgentMessage::Assistant(Box::new(partial.clone())),
                    })
                    .await;
                partial.content.push(Content::text("kept prefix"));
                let partial = Arc::new(partial);
                recorder
                    .emit(AgentEvent::MessageUpdate {
                        message_id: None,
                        message: partial.clone(),
                        assistant_message_event: evo_ai::types::AssistantMessageEvent::TextStart {
                            content_index: 0,
                            partial: partial.clone(),
                        },
                    })
                    .await;
                recorder
                    .emit(AgentEvent::MessageUpdate {
                        message_id: None,
                        message: partial.clone(),
                        assistant_message_event: evo_ai::types::AssistantMessageEvent::TextDelta {
                            content_index: 0,
                            delta: "kept prefix".into(),
                            partial,
                        },
                    })
                    .await;
            }
            recorder.flush().await.unwrap();
            let metadata = repo
                .list_typed(&Default::default())
                .await
                .unwrap()
                .remove(0);
            storage.install_append_handle(Box::new(FailAfter {
                remaining: fail_after,
                uncertain,
                inner: fs.open_append_file(&metadata.path).await.unwrap().unwrap(),
            }));
            let error = AgentHarness::finish_interrupted_operation(
                &session,
                "main",
                &[],
                &CancellationToken::new(),
                true,
                None,
            )
            .await
            .expect_err("injected failure must propagate");
            assert!(error.to_string().contains("injected recovery failure"));
            assert_eq!(
                session
                    .find_open_operations("main", None)
                    .await
                    .unwrap()
                    .len(),
                1
            );
            drop(recorder);
            drop(session);
            drop(storage);
            let reopened = Session::new(
                Arc::new(repo.open_by_jsonl_metadata(&metadata).await.unwrap()),
                None,
            );
            for _ in 0..2 {
                AgentHarness::finish_interrupted_operation(
                    &reopened,
                    "main",
                    &[],
                    &CancellationToken::new(),
                    true,
                    None,
                )
                .await
                .unwrap();
            }
            let entries = reopened.find_entries(&EntryQuery::default()).await.unwrap();
            assert_eq!(entries.len(), if tool_batch { 3 } else { 1 },
                "recovery duplicates: tools={tool_batch}, uncertain={uncertain}, boundary={fail_after}");
            if tool_batch {
                let results: std::collections::BTreeSet<_> = entries
                    .iter()
                    .filter_map(|entry| match entry {
                        Entry::Message(message) => match &message.message {
                            AgentMessage::ToolResult(result) => Some(result.tool_call_id.as_str()),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect();
                assert_eq!(results, ["call-a", "call-b"].into_iter().collect());
            } else {
                assert!(format!("{entries:?}").contains("kept prefix"));
            }
            assert!(reopened
                .find_open_operations("main", None)
                .await
                .unwrap()
                .is_empty());
            drop(reopened);
            std::fs::remove_dir_all(tmp).unwrap();
        }
    }
}

#[tokio::test]
async fn recovery_results_are_scoped_to_the_exact_assistant_batch() {
    let session = opts().session;
    let mut partial = AssistantMessage::empty(Api::Faux, "faux", "m", 0);
    partial.content.push(Content::ToolCall(
        serde_json::from_value(serde_json::json!({
            "id":"reused-call", "name":"echo", "arguments":{}
        }))
        .unwrap(),
    ));
    let result = crate::frame_progress::interrupted_tool_result(
        &crate::frame_progress::UnknownToolOutcome {
            tool_call_id: "reused-call".into(),
            tool_name: "echo".into(),
            arguments: serde_json::json!({}),
            recorded: None,
        },
        0,
    );
    for (id, message) in [
        ("old", AgentMessage::Assistant(Box::new(partial.clone()))),
        ("old-result", result.clone()),
        ("new", AgentMessage::Assistant(Box::new(partial.clone()))),
    ] {
        session
            .append_entry(
                ProvisionedEntry {
                    id: id.into(),
                    kind: ProvisionedKind::Message {
                        message,
                        terminate: None,
                    },
                },
                "main",
            )
            .await
            .unwrap();
    }
    assert!(
        crate::frame_progress::unknown_tool_outcomes(&session, "main", Some("old"), &partial)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        crate::frame_progress::unknown_tool_outcomes(&session, "main", Some("new"), &partial)
            .await
            .unwrap()
            .len(),
        1
    );
    session
        .append_entry(
            ProvisionedEntry {
                id: "new-result".into(),
                kind: ProvisionedKind::Message {
                    message: result,
                    terminate: None,
                },
            },
            "main",
        )
        .await
        .unwrap();
    assert!(
        crate::frame_progress::unknown_tool_outcomes(&session, "main", Some("new"), &partial)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(crate::frame_progress::unknown_tool_outcomes(
        &session,
        "main",
        Some("missing"),
        &partial
    )
    .await
    .is_err());
}

#[tokio::test]
async fn create_closes_interrupted_operation_when_restoring() {
    let options = opts();
    options
        .session
        .append_record(LaneRecord::OperationStarted(OperationStartedRecord {
            base: RecordBase {
                id: "interrupted-run".into(),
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

    let harness = AgentHarness::create(options).await.unwrap();

    assert!(harness
        .session()
        .find_open_operations("main", Some(1))
        .await
        .unwrap()
        .is_empty());
    let records = harness
        .session()
        .find_records(&RecordQuery {
            record_type: Some("operation_finished"),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(matches!(
        records.as_slice(),
        [LaneRecord::OperationFinished(finished)]
            if finished.run_id == "interrupted-run"
                && finished.outcome == OperationOutcome::Aborted
    ));
}

/// `set_session` swaps the durable backing: the harness's `session()`
/// facade (shared with lane handles) then reads the NEW storage's entries
/// — the TUI `/session` hot-switch path.
#[tokio::test]
async fn set_session_swaps_durable_backing() {
    let h = AgentHarness::create(opts()).await.unwrap();
    // Build two JSONL sessions with one user message each.
    let tmp = std::env::temp_dir().join(format!("evo-set-session-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let cwd = tmp.to_string_lossy().into_owned();
    let env = Arc::new(OsExecutionEnv::with_cwd(tmp.clone()));
    let fs: Arc<dyn FileSystem> = env.clone();
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs,
        sessions_root: tmp.join("sessions").to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });
    let s1 = repo
        .create_typed(&JsonlSessionCreateOptions {
            id: Some("sess-one".into()),
            parent_session_id: None,
            cwd: cwd.clone(),
            metadata: None,
        })
        .await
        .unwrap();
    let s2 = repo
        .create_typed(&JsonlSessionCreateOptions {
            id: Some("sess-two".into()),
            parent_session_id: None,
            cwd,
            metadata: None,
        })
        .await
        .unwrap();
    let sess1 = Session::new(Arc::new(s1), None);
    let sess2 = Session::new(Arc::new(s2), None);
    sess1
        .append_message(evo_agent::AgentMessage::User(
            evo_ai::types::UserMessage::new(String::from("alpha"), 1),
        ))
        .await
        .unwrap();
    sess2
        .append_message(evo_agent::AgentMessage::User(
            evo_ai::types::UserMessage::new(String::from("beta"), 2),
        ))
        .await
        .unwrap();

    h.set_session(sess1).await.unwrap();
    let e1 = h
        .session()
        .view("main")
        .find_entries(&EntryQuery::default())
        .await
        .unwrap();
    assert_eq!(e1.len(), 1);

    h.set_session(sess2).await.unwrap();
    let e2 = h
        .session()
        .view("main")
        .find_entries(&EntryQuery::default())
        .await
        .unwrap();
    assert_eq!(e2.len(), 1);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn non_main_lane_runner_persists_prompt_on_its_branch() {
    let h = AgentHarness::create(opts()).await.unwrap();
    h.session().create_lane("side", None).await.unwrap();
    let side = h.lane("side");

    let result = side.prompt_text("side branch", Vec::new()).await.unwrap();
    assert!(matches!(result.outcome, HarnessRunOutcome::Failed { .. }));

    let entries = side
        .session_view()
        .find_entries(&EntryQuery::default())
        .await
        .unwrap();
    assert!(entries.iter().any(|entry| {
        matches!(
            entry,
            Entry::Message(message)
                if matches!(
                    &message.message,
                    AgentMessage::User(user)
                        if matches!(&user.content, UserContent::Text(text) if text == "side branch")
                )
        )
    }));
}
