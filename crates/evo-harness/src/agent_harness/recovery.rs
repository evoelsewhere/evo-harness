//! Repairing a run that a crash or kill interrupted: open tool batches, dangling calls, unfinished operations.

use super::*;

impl AgentHarness {
    /// Rebuild the in-memory queues from the durable records.
    ///
    /// An item is still queued when its enqueue has no matching cancellation.
    /// Reconstructed in recorded order, so a restart delivers what was pending in
    /// the order the user wrote it.
    pub(super) async fn rebuild_queues(
        session: &Session,
        lane: &str,
    ) -> HarnessResult<Vec<(QueueKind, QueuedMessage)>> {
        let diagnostics = crate::session::diagnostics::RecoveryPhase::start("queue_rebuild");
        // Filter before cloning payloads. A single backend read also avoids
        // merging enqueue/cancel snapshots from different points in time.
        let records = session
            .find_records(&RecordQuery {
                lane: Some(lane.to_string()),
                record_type: Some("queue_enqueued"),
                pending_queue_only: true,
                order: Some(EntryOrder::OldestFirst),
                ..Default::default()
            })
            .await
            .map_err(session_to_harness_err)?;
        let selected = records.len();
        let mut rebuilt = Vec::new();
        for record in records {
            let LaneRecord::QueueEnqueued(enqueued) = record else {
                continue;
            };
            let Some(entry_id) = Self::target_entry_id(&enqueued.target) else {
                continue;
            };
            let Some(message) = Self::message_from_target(&enqueued.target) else {
                continue;
            };
            rebuilt.push((
                enqueued.queue,
                QueuedMessage {
                    entry_id: entry_id.to_string(),
                    lane: lane.to_string(),
                    message,
                },
            ));
        }
        diagnostics.finish(selected, rebuilt.len());
        Ok(rebuilt)
    }

    /// Startup repair must never bypass a host authorization hook or wait for
    /// an interactive UI before it exists. Unknown outcomes are safe to report;
    /// any new execution can be requested through the normal authorized loop.
    pub(super) fn recovery_tools(&self) -> Vec<HarnessTool> {
        let inner = self.inner.lock().unwrap();
        if inner.before_tool_call.is_some() {
            Vec::new()
        } else {
            inner.tools.clone()
        }
    }

    /// A record base for this lane. The store re-stamps `seq`/`lane`/`timestamp`,
    /// but the lane must still name a real one: it is how the store routes the
    /// append.
    pub(super) fn record_base(&self) -> RecordBase {
        RecordBase {
            id: self.session.id_generator().next(),
            seq: 0,
            lane: self.lane.clone(),
            timestamp: 0,
        }
    }

    pub(super) fn ensure_recovery_active(signal: &CancellationToken) -> HarnessResult<()> {
        if signal.is_cancelled() {
            return Err(HarnessError::agent(
                "Interrupted-operation recovery was cancelled",
            ));
        }
        Ok(())
    }

    /// Repair one interrupted run incrementally. Every message has a stable
    /// identity and commits before the next tool is considered, so recovery can
    /// itself be interrupted without losing output or duplicating entries.
    pub(super) async fn repair_interrupted_run(
        session: &Session,
        lane: &str,
        run_id: &str,
        tools: &[HarnessTool],
        signal: &CancellationToken,
        salvage_failed_attempts: bool,
    ) -> HarnessResult<()> {
        Self::ensure_recovery_active(signal)?;
        let records = session
            .find_records(&RecordQuery {
                lane: Some(lane.to_owned()),
                record_type: Some("tool_started"),
                run_id: Some(run_id.to_owned()),
                order: Some(EntryOrder::OldestFirst),
                ..Default::default()
            })
            .await
            .map_err(session_to_harness_err)?;
        let started: Vec<_> = records
            .into_iter()
            .filter_map(|record| match record {
                LaneRecord::ToolStarted(record) => Some(record),
                _ => None,
            })
            .collect();

        // Finish the durable tail's tool batch BEFORE appending any newer
        // stream. Otherwise even a synthetic abort stream can hide an older
        // missing result behind a new assistant/context boundary. Extension
        // state is not such a boundary.
        let entries = session
            .view(lane)
            .find_entries_on_branch(
                &EntryQuery {
                    exclude_tool_program_bodies: true,
                    order: Some(EntryOrder::NewestFirst),
                    ..Default::default()
                },
                &BranchBounds::default(),
            )
            .await
            .map_err(session_to_harness_err)?;
        for entry in entries {
            match entry {
                Entry::Custom(_) => continue,
                Entry::Message(message) => match message.message {
                    AgentMessage::ToolResult(_) => continue,
                    AgentMessage::Assistant(partial) => {
                        Self::repair_tool_batch(
                            session,
                            lane,
                            tools,
                            signal,
                            &started,
                            &message.base.id,
                            &partial,
                        )
                        .await?;
                        break;
                    }
                    _ => break,
                },
                _ => break,
            }
        }

        if salvage_failed_attempts {
            for stream in crate::frame_progress::replay_run_streams(session, run_id).await? {
                Self::ensure_recovery_active(signal)?;
                let entry_id = stream
                    .entry_id
                    .unwrap_or_else(|| session.id_generator().next());
                crate::frame_progress::bind_stream_entry(
                    session,
                    lane,
                    run_id,
                    stream.stream_index,
                    &entry_id,
                )
                .await?;
                let partial = crate::frame_progress::interrupted_message(stream.message);
                session
                    .append_entry(
                        ProvisionedEntry {
                            id: entry_id.clone(),
                            kind: ProvisionedKind::Message {
                                message: AgentMessage::Assistant(Box::new(partial.clone())),
                                terminate: None,
                            },
                        },
                        lane,
                    )
                    .await
                    .map_err(session_to_harness_err)?;
                Self::repair_tool_batch(
                    session, lane, tools, signal, &started, &entry_id, &partial,
                )
                .await?;
            }
        }
        Self::ensure_recovery_active(signal)
    }

    pub(super) async fn repair_tool_batch(
        session: &Session,
        lane: &str,
        tools: &[HarnessTool],
        signal: &CancellationToken,
        started: &[ToolStartedRecord],
        assistant_entry_id: &str,
        partial: &AssistantMessage,
    ) -> HarnessResult<()> {
        let recorded: BTreeMap<_, _> = started
            .iter()
            .filter(|record| record.assistant_entry_id == assistant_entry_id)
            .map(|record| (record.tool_call_id.clone(), record.clone()))
            .collect();
        for outcome in crate::frame_progress::unknown_tool_outcomes_with_started(
            session,
            lane,
            Some(assistant_entry_id),
            partial,
            started,
        )
        .await?
        {
            Self::ensure_recovery_active(signal)?;
            // A started call already reserved its result. For calls that had not
            // started, use an unambiguous identity scoped to this assistant.
            let id = recorded
                .get(&outcome.tool_call_id)
                .map(|record| record.result_entry_id.clone())
                .unwrap_or_else(|| {
                    format!(
                        "recovery:{}:{}:{}:{}",
                        assistant_entry_id.len(),
                        assistant_entry_id,
                        outcome.tool_call_id.len(),
                        outcome.tool_call_id
                    )
                });
            if session
                .get_entry(&id)
                .await
                .map_err(session_to_harness_err)?
                .is_some()
            {
                return Err(HarnessError::io(format!(
                    "Recovery result {id} exists outside its tool batch"
                )));
            }
            let message =
                Self::resolve_tool_call(tools, signal, &recorded, &outcome, partial.timestamp)
                    .await?;
            session
                .append_entry(
                    ProvisionedEntry {
                        id,
                        kind: ProvisionedKind::Message {
                            message,
                            terminate: None,
                        },
                    },
                    lane,
                )
                .await
                .map_err(session_to_harness_err)?;
        }
        Ok(())
    }

    /// Whether the branch tip is a user message the run died on.
    ///
    /// That is the `starting` crash: the operation opened, the prompt was
    /// persisted, and the process died before the first provider call. Nothing
    /// was produced, so the tip is still the prompt — and the run should simply
    /// continue, which is what upstream does by re-entering its `starting` state.
    pub(super) async fn tip_is_user_message(session: &Session, lane: &str) -> bool {
        let entries = match session
            .view(lane)
            .find_entries_on_branch(
                &EntryQuery {
                    exclude_tool_program_bodies: true,
                    order: Some(EntryOrder::OldestFirst),
                    ..Default::default()
                },
                &BranchBounds::default(),
            )
            .await
        {
            Ok(entries) => entries,
            Err(_) => return false,
        };
        // Extension state (for example durable's AgentStart journal) can be
        // appended after the prompt without advancing the conversation. Match
        // lane_is_resumable: inspect the last non-custom entry, not an arbitrary
        // older user message hidden behind an assistant reply.
        let tip = entries
            .iter()
            .rev()
            .find(|entry| !matches!(entry, Entry::Custom(_)));
        let Some(Entry::Message(message)) = tip else {
            return false;
        };
        matches!(message.message, AgentMessage::User(_))
            && Self::queued_entry_kind_checked(session, lane, &message.base.id)
                .await
                .unwrap_or(None)
                != Some(QueueKind::Context)
    }

    /// Whether the branch tip is an assistant message.
    pub(super) async fn tip_is_assistant(session: &Session, lane: &str) -> bool {
        let entries = match session
            .view(lane)
            .find_entries_on_branch(
                &EntryQuery {
                    exclude_tool_program_bodies: true,
                    order: Some(EntryOrder::OldestFirst),
                    ..Default::default()
                },
                &BranchBounds::default(),
            )
            .await
        {
            Ok(entries) => entries,
            Err(_) => return true,
        };
        matches!(
            entries.iter().rev().find(|entry| !matches!(entry, Entry::Custom(_))),
            Some(Entry::Message(message)) if matches!(message.message, AgentMessage::Assistant(_))
        )
    }

    /// Resolve one unresolved tool call: replay it when that is safe, otherwise
    /// record that its outcome is unknown.
    pub(super) async fn resolve_tool_call(
        tools: &[HarnessTool],
        signal: &CancellationToken,
        recorded: &std::collections::BTreeMap<String, ToolStartedRecord>,
        outcome: &crate::frame_progress::UnknownToolOutcome,
        timestamp: i64,
    ) -> HarnessResult<AgentMessage> {
        Self::ensure_recovery_active(signal)?;
        // A call that already ran upstream is answered from its recording and is
        // never replayed, whatever the tool declares about replay.
        if let Some(recording) = &outcome.recorded {
            return Ok(crate::frame_progress::recorded_tool_result(
                outcome, recording, timestamp,
            ));
        }
        let frame = recorded.get(&outcome.tool_call_id);
        let tool = tools
            .iter()
            .find(|tool| tool.tool.schema().name == outcome.tool_name);
        // Dual confirmation, exactly like native: the call must have been
        // recorded as safe *and* the tool must still declare itself safe.
        // Either alone would replay calls that are not safe to repeat.
        let may_replay = frame.is_some_and(|frame| frame.replay == ToolReplay::Safe)
            && tool.is_some_and(|tool| tool.replay == crate::types::ToolReplay::Safe);
        if !may_replay {
            return Ok(crate::frame_progress::interrupted_tool_result(
                outcome, timestamp,
            ));
        }
        let (Some(frame), Some(tool)) = (frame, tool) else {
            return Ok(crate::frame_progress::interrupted_tool_result(
                outcome, timestamp,
            ));
        };

        // Do not detach/select away an entered call: its actual outcome must
        // land before cancellation is propagated at the next recovery boundary.
        Self::ensure_recovery_active(signal)?;
        let replayed = tool
            .tool
            .execute(
                &outcome.tool_call_id,
                frame.effective_args.clone(),
                signal.child_token(),
                Arc::new(|_| {}),
            )
            .await
            .map_err(|error| error.to_string());
        Ok(match replayed {
            Ok(result) => {
                // The tool's own output first, then the marker: mirrors upstream's
                // `interruptedOutcome`, which appends its marker after the content
                // the tool had already produced, and keeps the result readable —
                // the reader sees the output before the note about it.
                let mut content = result.clone().into_content();
                content.push(Content::text(crate::tool_recovery::REPLAYED_TOOL_RESULT));
                AgentMessage::ToolResult(Box::new(evo_ai::types::ToolResultMessage {
                    role: evo_ai::types::ToolResultRole,
                    tool_call_id: outcome.tool_call_id.clone(),
                    tool_name: outcome.tool_name.clone(),
                    content,
                    details: Some(result.details.clone()),
                    usage: result.usage.clone(),
                    added_tool_names: result.added_tool_names.clone(),
                    is_error: false,
                    timestamp,
                }))
            }
            Err(error) => AgentMessage::ToolResult(Box::new(evo_ai::types::ToolResultMessage {
                role: evo_ai::types::ToolResultRole,
                tool_call_id: outcome.tool_call_id.clone(),
                tool_name: outcome.tool_name.clone(),
                content: vec![Content::text(format!(
                    "{}\n\nThe re-run failed: {error}",
                    crate::tool_recovery::REPLAYED_TOOL_RESULT
                ))],
                details: None,
                usage: None,
                added_tool_names: Vec::new(),
                is_error: true,
                timestamp,
            })),
        })
    }

    /// Settle an operation left open by a process that died, repairing what it
    /// left behind.
    ///
    /// Successful repair closes the old operation. Failure or cancellation leaves
    /// it open for a later attempt. Safe tool replays obey the existing policy;
    /// this settlement never starts a provider request or continuation itself.
    /// When repair leaves the branch continuable, `create` records a
    /// [`PendingResume`] so the run can be picked up again.
    pub(super) async fn finish_interrupted_operation(
        session: &Session,
        lane: &str,
        tools: &[HarnessTool],
        signal: &CancellationToken,
        salvage_failed_attempts: bool,
        write_failures: Option<&Mutex<Vec<HarnessWriteFailure>>>,
    ) -> HarnessResult<()> {
        let open = session
            .find_open_operations(lane, Some(2))
            .await
            .map_err(session_to_harness_err)?;
        if open.len() > 1 {
            return Err(HarnessError::io(format!(
                "Lane {lane} has multiple open operations; the session log is corrupted"
            )));
        }
        let Some(operation) = open.first() else {
            return Ok(());
        };
        let run_id = operation.base.id.clone();

        if let Err(error) = Self::repair_interrupted_run(
            session,
            lane,
            &run_id,
            tools,
            signal,
            salvage_failed_attempts,
        )
        .await
        {
            match (&error, write_failures) {
                // User cancellation is not a refused session write.
                (HarnessError::Agent { .. }, _) | (_, None) => {}
                (_, Some(queue)) => {
                    record_write_failure(queue, "repairing an interrupted run", &error.to_string())
                }
            }
            return Err(error);
        }

        // All recovered entries are now durable. A failed retirement leaves the
        // operation open for retry; a later terminal-write failure is also safe
        // because transcript identity/bindings no longer depend on payloads.
        crate::frame_progress::retire_run_frames(session, lane, &run_id).await?;
        Self::ensure_recovery_active(signal)?;
        // This terminal record is the recovery commit barrier, not its intent.
        session
            .append_record(LaneRecord::OperationFinished(OperationFinishedRecord {
                base: RecordBase {
                    id: session.id_generator().next(),
                    seq: 0,
                    lane: lane.to_string(),
                    timestamp: 0,
                },
                run_id: run_id.clone(),
                outcome: OperationOutcome::Aborted,
                result: None,
                error: Some(OperationError {
                    code: "interrupted".to_string(),
                    message: "Operation was interrupted before it could finish".to_string(),
                }),
            }))
            .await
            .map_err(session_to_harness_err)?;

        Ok(())
    }
}
