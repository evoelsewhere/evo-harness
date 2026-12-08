//! Lane records the run loop writes: tool starts, retries, compaction entries, step attempts and operation start/finish.

use super::*;

impl AgentHarness {
    /// Reserve an entry id. Exposed so a settle observer can name an entry in a
    /// `step_attempt` record *before* committing it, which is what makes the
    /// record's `result_entry_id` checkable at recovery.
    pub(crate) fn next_entry_id(&self) -> String {
        self.session.id_generator().next()
    }

    /// Write a `tool_started` record on this harness's lane.
    ///
    /// This is the record that lets recovery name the tool whose side effect is
    /// unknown after a crash. It is only writable *after* the assistant message
    /// carrying the call is an entry, which is what commit-on-settle buys.
    /// Takes a fully-formed record rather than its fields: the caller already
    /// assembles the parts (assistant entry, ordinal, reserved result id), and a
    /// nine-parameter signature would only split one construction across two
    /// places.
    pub(crate) async fn write_tool_started(&self, record: ToolStartedRecord) -> HarnessResult<()> {
        self.session
            .append_record(LaneRecord::ToolStarted(record))
            .await
            .map_err(|error| {
                self.record_write_failure("a tool execution checkpoint", &error);
                session_to_harness_err(error)
            })?;
        Ok(())
    }

    /// Commit a provisioned entry on this harness's lane.
    pub(crate) async fn append_provisioned(&self, entry: ProvisionedEntry) -> HarnessResult<Entry> {
        // The ACK and queue publication must survive caller drop together.
        self.commit_reserved_prompt(entry).await
    }

    pub(super) async fn append_provisioned_locked(
        &self,
        entry: ProvisionedEntry,
    ) -> HarnessResult<Entry> {
        self.session
            .append_entry(entry, &self.lane)
            .await
            .map_err(session_to_harness_err)
    }

    /// Commit the frame-stream binding, assistant entry, and step attempt in
    /// one durable append. The logical order remains binding → entry → step.
    pub(crate) async fn append_bound_provisioned_with_step_attempt(
        &self,
        entry: ProvisionedEntry,
        run_id: &str,
        attempt: u32,
        stream_index: usize,
    ) -> HarnessResult<Entry> {
        let _gate = self.message_writes.lock().await;
        let bind = LaneRecord::AssistantFrame(AssistantFrameRecord {
            base: RecordBase {
                id: self.session.id_generator().next(),
                seq: 0,
                lane: self.lane.clone(),
                timestamp: 0,
            },
            run_id: run_id.to_string(),
            stream_index,
            op: AssistantFrameOp::CommitStream,
            frame: Some(serde_json::json!({"entryId": entry.id})),
        });
        let step = LaneRecord::StepAttempt(StepAttemptRecord {
            base: RecordBase {
                id: self.session.id_generator().next(),
                seq: 0,
                lane: self.lane.clone(),
                timestamp: 0,
            },
            run_id: run_id.to_string(),
            step: StepKind::Assistant,
            attempt,
            result_entry_id: entry.id.clone(),
            compaction_reason: None,
        });
        let (_, committed, _) = self
            .session
            .append_record_entry_and_record(bind, entry, &self.lane, step)
            .await
            .map_err(session_to_harness_err)?;
        Ok(committed)
    }

    /// Record that another attempt is scheduled for `run_id`.
    ///
    /// Written before the backoff wait, so a crash during the wait is
    /// recognisable as "this run was about to retry" rather than looking like an
    /// interrupted run. The reserved id is that attempt's assistant entry: once it
    /// lands, the retry succeeded and nothing is pending.
    pub(super) async fn write_retry_pending(
        &self,
        run_id: &str,
        attempt: u32,
        result_entry_id: &str,
    ) -> HarnessResult<()> {
        self.session
            .append_record(LaneRecord::RetryPending(RetryPendingRecord {
                base: self.record_base(),
                run_id: run_id.to_string(),
                attempt,
                result_entry_id: result_entry_id.to_string(),
            }))
            .await
            .map_err(session_to_harness_err)?;
        Ok(())
    }

    /// Persist a `Compaction` entry and return the stamped `Entry`.
    ///
    /// Writes the durable intent records around the commit:
    ///
    /// - `write_deferred` *before* the append, naming the entry this step means
    ///   to commit. A compaction's content is known up front, so its target JSON
    ///   is exact — which is what `validate_exact_provisioned_entry` demands
    ///   (it deep-compares the committed entry against the recorded intent).
    /// - `step_attempt` *after* the append, so `result_entry_id` names the entry
    ///   that actually landed. `validate_attempt_result` accepts an absent entry,
    ///   but a step record whose id never resolves is worse than none: recovery
    ///   would appear to have information it cannot check.
    pub(super) async fn persist_compaction_entry(
        &self,
        run_id: &str,
        result: &crate::compaction::CompactResult,
        reason: CompactionReason,
    ) -> HarnessResult<Entry> {
        // Compaction rewrites the history: a prompt prefix boundary
        // (docs/features/prompt-cache/spec.md, FR-2).
        let prefix = self.inner.lock().unwrap().prefix.clone();
        prefix
            .lock()
            .unwrap()
            .mark_boundary(&self.lane, "compaction");
        let id = self.session.id_generator().next();
        let details = result
            .details
            .as_ref()
            .map(|d| serde_json::to_value(d).unwrap_or(JsonValue::Null));
        let entry = ProvisionedEntry {
            id: id.clone(),
            kind: ProvisionedKind::Compaction {
                summary: result.summary.clone(),
                retained_tail: result.retained_tail.clone(),
                tokens_before: result.tokens_before,
                details,
                usage: result.usage.clone(),
            },
        };

        self.write_write_deferred(run_id, &entry).await?;
        let _gate = self.message_writes.lock().await;
        let committed = self
            .session
            .append_entry(entry, &self.lane)
            .await
            .map_err(session_to_harness_err)?;
        // A compaction is a step series of its own, so its first attempt is 1
        // (the reducer resets the series when `step` changes).
        self.write_step_attempt(run_id, StepKind::Compaction, 1, &id, Some(reason))
            .await?;
        Ok(committed)
    }

    /// Record a `write_deferred`: an entry whose content is already known but
    /// which has not been committed yet.
    ///
    /// `target` is the entry's *provisioned* JSON (its flat serialization minus
    /// the storage-assigned `seq`/`parentId`/`timestamp`), built through the same
    /// helper the reducer compares against, so the recorded intent and the
    /// eventual commit cannot drift.
    pub(super) async fn write_write_deferred(
        &self,
        run_id: &str,
        entry: &ProvisionedEntry,
    ) -> HarnessResult<()> {
        let placeholder = crate::session::types::provisioned_into_entry(entry.clone(), 0, None, 0);
        let target = crate::session::reducer::entry_provisioned_json(&placeholder);
        self.session
            .append_record(LaneRecord::WriteDeferred(WriteDeferredRecord {
                base: RecordBase {
                    id: self.session.id_generator().next(),
                    seq: 0,
                    lane: self.lane.clone(),
                    timestamp: 0,
                },
                run_id: run_id.to_string(),
                target,
            }))
            .await
            .map_err(session_to_harness_err)?;
        Ok(())
    }

    /// Record a `step_attempt`: one durable step of a run, naming the entry that
    /// will (or did) hold its result.
    pub(super) async fn write_step_attempt(
        &self,
        run_id: &str,
        step: StepKind,
        attempt: u32,
        result_entry_id: &str,
        compaction_reason: Option<CompactionReason>,
    ) -> HarnessResult<()> {
        self.session
            .append_record(LaneRecord::StepAttempt(StepAttemptRecord {
                base: RecordBase {
                    id: self.session.id_generator().next(),
                    seq: 0,
                    lane: self.lane.clone(),
                    timestamp: 0,
                },
                run_id: run_id.to_string(),
                step,
                attempt,
                result_entry_id: result_entry_id.to_string(),
                compaction_reason,
            }))
            .await
            .map_err(session_to_harness_err)?;
        Ok(())
    }

    pub(super) fn operation_started_record(
        &self,
        run_id: &str,
        source_leaf_id: Option<String>,
        intent: OperationIntent,
    ) -> LaneRecord {
        LaneRecord::OperationStarted(OperationStartedRecord {
            base: RecordBase {
                id: run_id.to_string(),
                seq: 0,
                lane: self.lane.clone(),
                timestamp: 0,
            },
            source_leaf_id,
            intent,
        })
    }

    /// Write an `operation_started` record. Returns the stamped record (its
    /// `base.id` is the run_id the caller generated; `seq`/`lane`/`timestamp`
    /// are overwritten by storage).
    pub(super) async fn write_operation_started(
        &self,
        run_id: &str,
        source_leaf_id: Option<String>,
        intent: OperationIntent,
    ) -> HarnessResult<OperationStartedRecord> {
        let stamped = self
            .session
            .append_record(self.operation_started_record(run_id, source_leaf_id, intent))
            .await
            .map_err(session_to_harness_err)?;
        match stamped {
            LaneRecord::OperationStarted(s) => Ok(s),
            _ => unreachable!("append_record(OperationStarted) stamps into OperationStarted"),
        }
    }

    /// Commit `operation_started` followed by the first prompt entry in one
    /// durable append when the backend supports it. The record remains first.
    pub(super) async fn append_operation_started_and_entry(
        &self,
        run_id: &str,
        source_leaf_id: Option<String>,
        intent: OperationIntent,
        entry: ProvisionedEntry,
    ) -> HarnessResult<Entry> {
        self.commit_initial_prompt(
            self.operation_started_record(run_id, source_leaf_id, intent),
            entry,
        )
        .await
    }

    /// Write an `operation_finished` record.
    pub(super) async fn write_operation_finished(
        &self,
        run_id: &str,
        outcome: OperationOutcome,
        error: Option<OperationError>,
    ) -> HarnessResult<()> {
        let _gate = self.message_writes.lock().await;
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(active) = inner
                .active_run
                .as_mut()
                .filter(|active| active.run_id == run_id)
            {
                // Serialize this transition with legacy queue enqueues too:
                // their records must not name an operation that just closed.
                active.finishing = true;
            }
        }
        let record = LaneRecord::OperationFinished(OperationFinishedRecord {
            base: RecordBase {
                id: self.session.id_generator().next(),
                seq: 0,
                lane: self.lane.clone(),
                timestamp: 0,
            },
            run_id: run_id.to_string(),
            outcome,
            error,
            result: None,
        });
        self.session
            .append_record(record)
            .await
            .map_err(session_to_harness_err)?;
        Ok(())
    }

    /// Persist each `AgentMessage` produced by the loop. The prompts were
    /// already persisted before the run, and `run_agent_loop` is called with
    /// an empty prompts vec (see `run_core`), so `new_messages` contains ONLY
    /// loop-produced messages — persist every one of them. Returns
    /// `(leaf_id, final_entry_id)`.
    pub(super) async fn persist_new_messages(
        &self,
        new_messages: &[AgentMessage],
        start_index: usize,
        settle: &crate::settle::SettleState,
    ) -> HarnessResult<(Option<String>, Option<String>)> {
        // `start_index` is where `new_messages[0]` sits in the loop's full message
        // sequence, so a settle-committed index lines up with slice offsets.
        // `committed` holds the indices the settle observer already persisted.
        let mut leaf_id = self
            .session
            .view(&self.lane)
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)?;
        let committed = settle.committed_indices();
        let mut final_entry_id: Option<String> = leaf_id.clone();
        for (offset, msg) in new_messages.iter().enumerate() {
            // A message the settle observer already committed is durable; writing
            // it again would duplicate it in the branch.
            if committed.contains(&(start_index + offset)) {
                final_entry_id = settle.entry_at(start_index + offset).or(final_entry_id);
                continue;
            }
            let id = settle.reserve_entry_id(start_index + offset, self);
            settle
                .prepare_commit(start_index + offset, &id, self)
                .await?;
            self.append_provisioned(ProvisionedEntry {
                id: id.clone(),
                kind: ProvisionedKind::Message {
                    message: msg.clone(),
                    terminate: None,
                },
            })
            .await?;
            settle.record_commit(start_index + offset, &id);
            leaf_id = Some(id.clone());
            final_entry_id = Some(id);
        }
        Ok((leaf_id, final_entry_id))
    }

    /// Derive the harness `RunOutcome` from the terminal assistant message.
    pub(super) fn derive_outcome(
        new_messages: &[AgentMessage],
        leaf_id: Option<String>,
        final_entry_id: Option<String>,
    ) -> HarnessRunOutcome {
        let leaf = leaf_id.unwrap_or_default();
        let final_id = final_entry_id.unwrap_or_default();
        // Find the last assistant message.
        let last_assistant = new_messages.iter().rev().find_map(|m| match m {
            AgentMessage::Assistant(a) => Some(a.as_ref()),
            _ => None,
        });
        match last_assistant {
            None => HarnessRunOutcome::Failed {
                leaf_id: leaf,
                error: OperationError {
                    code: "no_assistant".into(),
                    message: "Run ended without producing an assistant message".into(),
                },
                final_entry_id: if final_id.is_empty() {
                    None
                } else {
                    Some(final_id)
                },
                final_message: None,
            },
            Some(am) => match am.stop_reason {
                StopReason::Error => HarnessRunOutcome::Failed {
                    leaf_id: leaf,
                    error: OperationError {
                        code: "error".into(),
                        message: am.error_message.clone().unwrap_or_default(),
                    },
                    final_entry_id: if final_id.is_empty() {
                        None
                    } else {
                        Some(final_id)
                    },
                    final_message: Some(am.clone()),
                },
                StopReason::Aborted => HarnessRunOutcome::Aborted {
                    leaf_id: leaf,
                    final_entry_id: final_id,
                    final_message: am.clone(),
                },
                StopReason::Deferred => match &am.deferred {
                    Some(handle) => HarnessRunOutcome::Suspended {
                        leaf_id: leaf,
                        final_entry_id: final_id,
                        deferred: handle.clone(),
                    },
                    None => HarnessRunOutcome::Failed {
                        leaf_id: leaf,
                        error: OperationError {
                            code: "deferred_no_handle".into(),
                            message: "Assistant returned Deferred stop reason without a handle"
                                .into(),
                        },
                        final_entry_id: if final_id.is_empty() {
                            None
                        } else {
                            Some(final_id)
                        },
                        final_message: Some(am.clone()),
                    },
                },
                _ => HarnessRunOutcome::Completed {
                    leaf_id: leaf,
                    final_entry_id: final_id,
                    final_message: am.clone(),
                },
            },
        }
    }
}
