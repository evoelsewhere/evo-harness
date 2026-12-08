//! The lane's durable-session reads and writes: entries, messages, context writes at turn boundaries, names, labels and snapshots.

use super::*;

impl AgentHarness {
    /// The harness's bound lane name ("main" for a top-level harness).
    pub fn lane_name(&self) -> &str {
        &self.lane
    }

    // -- durable-session read/write surface (TS `AgentHarness` getTipId /
    //    findEntries / appendMessage / …). Each delegates to the lane-scoped
    //    `SessionTree` view so non-main lanes behave identically. -----------

    /// The lane-scoped session view backing the read/write surface below.
    pub fn view(&self) -> Arc<dyn SessionTree> {
        self.session.view(&self.lane)
    }

    /// `getTipId()` — the lane's current leaf entry id. Mirrors TS
    /// `AgentHarness.getTipId`.
    pub async fn get_tip_id(&self) -> HarnessResult<Option<String>> {
        self.view()
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)
    }

    /// `findEntries(query)` — query the lane's entries. Mirrors TS
    /// `AgentHarness.findEntries`.
    pub async fn find_entries(&self, query: &EntryQuery) -> HarnessResult<Vec<Entry>> {
        self.view()
            .find_entries(query)
            .await
            .map_err(session_to_harness_err)
    }

    /// `findEntry(query)` — first matching entry on the lane. Mirrors TS
    /// `AgentHarness.findEntry`.
    pub async fn find_entry(&self, query: &EntryQuery) -> HarnessResult<Option<Entry>> {
        self.view()
            .find_entry(query)
            .await
            .map_err(session_to_harness_err)
    }

    /// `findEntriesOnBranch(query, bounds)` — branch path of the lane.
    pub async fn find_entries_on_branch(
        &self,
        query: &EntryQuery,
        bounds: &BranchBounds,
    ) -> HarnessResult<Vec<Entry>> {
        self.view()
            .find_entries_on_branch(query, bounds)
            .await
            .map_err(session_to_harness_err)
    }

    /// Optional storage-selected transcript page. `None` asks the caller to
    /// use its legacy projection; storage errors must not trigger that fallback.
    pub async fn transcript_page(
        &self,
        query: &crate::session::types::TranscriptPageQuery,
    ) -> HarnessResult<Option<crate::session::types::TranscriptPage>> {
        self.view()
            .transcript_page(query)
            .await
            .map_err(session_to_harness_err)
    }

    /// Optional bounded, hook-free context token estimate. Unsupported storage
    /// returns `None`; actual errors must not trigger a full-body fallback.
    pub async fn context_usage(
        &self,
    ) -> HarnessResult<Option<crate::compaction::ContextUsageEstimate>> {
        self.view()
            .context_usage()
            .await
            .map_err(session_to_harness_err)
    }

    /// `getEntry(id)` — look up a single entry by id. Mirrors TS
    /// `AgentHarness.getEntry`.
    pub async fn get_entry(&self, id: &str) -> HarnessResult<Option<Entry>> {
        self.view()
            .get_entry(id)
            .await
            .map_err(session_to_harness_err)
    }

    /// `appendMessage(message)` — persist an out-of-band message entry on the
    /// lane without running the agent. During an operation the message is
    /// durably queued until a turn boundary. The returned id is reserved, so
    /// `get_entry` may return `None` until the message has been committed.
    pub async fn append_message(&self, message: AgentMessage) -> HarnessResult<String> {
        let gate = self.message_writes.lock().await;
        let result = self.append_message_locked(message.clone()).await;
        drop(gate);
        let (id, _, appended) = match result {
            Ok(appended) => appended,
            Err(error) => {
                // A user message that failed to persist is the clearest form of
                // "your conversation is not being saved": the text is on screen
                // and the write was refused. Record it for the host and keep the
                // error flowing to the caller.
                self.record_write_failure_message("a message you sent", &error.to_string());
                // Keep a copy the export path can read: JSONL storage applies an
                // entry only after the append succeeds, so a refused message has
                // no representation in the session view `/export` reads.
                self.keep_unsaved_message("a message you sent", message);
                return Err(error);
            }
        };
        self.emit_appended_messages(appended).await;
        Ok(id)
    }

    /// Caller holds the message admission gate.
    pub(super) async fn append_message_locked(
        &self,
        message: AgentMessage,
    ) -> HarnessResult<(String, bool, Vec<(String, AgentMessage)>)> {
        let active = {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            inner
                .active_run
                .as_ref()
                .is_some_and(|run| run.lane == self.lane)
        };
        let operation_open = !self
            .session
            .find_open_operations(&self.lane, Some(1))
            .await
            .map_err(session_to_harness_err)?
            .is_empty();
        if active || operation_open {
            let entry_id = self.next_entry_id();
            // Not tied to the operation: accepted context must survive aborts,
            // retries and the operation finishing before its final drain.
            self.write_queue_enqueued(QueueKind::Context, &entry_id, &message)
                .await?;
            self.inner
                .lock()
                .unwrap()
                .pending_context_lanes
                .insert(self.lane.clone());
            return Ok((entry_id, true, Vec::new()));
        }
        let mut appended = self.flush_context_messages_locked().await?;
        let id = self
            .view()
            .append_message(message.clone())
            .await
            .map_err(session_to_harness_err)?;
        appended.push((id.clone(), message));
        Ok((id, false, appended))
    }

    /// Send a message through the shared lane delivery queues. Like Evo, default
    /// idle sends are context-only, default active sends steer, and `nextTurn`
    /// never starts or joins the current run. Admission and delivery selection
    /// are serialized so a concurrent prompt cannot turn an idle send into a
    /// reentrant run or insert it inside a tool batch.
    pub async fn send_message(
        &self,
        message: AgentMessage,
        options: SendMessageOptions,
    ) -> HarnessResult<SendMessageResult> {
        let message = self.expand_skill_input(message, None).await;
        let message = normalize_user_images(message).await?;
        let gate = self.message_writes.clone().lock_owned().await;
        let active = {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            inner
                .active_run
                .as_ref()
                .is_some_and(|run| run.lane == self.lane)
        };
        let queue = match options.deliver_as {
            MessageDelivery::NextTurn => Some(QueueKind::NextRun),
            MessageDelivery::FollowUp if active && options.trigger_turn != Some(false) => {
                Some(QueueKind::FollowUp)
            }
            MessageDelivery::Steer if active && options.trigger_turn != Some(false) => {
                Some(QueueKind::Steer)
            }
            _ => None,
        };
        if let Some(queue) = queue {
            // Sends can arrive before operation_started or after abort/finish.
            // Their acceptance belongs to the lane, not the current operation.
            let queued = self.enqueue_message_locked(message, queue, gate).await?;
            return Ok(SendMessageResult::Queued {
                entry_id: queued.entry_id,
                queue,
            });
        }
        if !active && options.trigger_turn == Some(true) {
            let admission = self.acquire_run_locked(OperationKind::Run)?;
            drop(gate);
            return self
                .run_core_with_admission(vec![message], false, admission, None)
                .await
                .map(SendMessageResult::Run);
        }
        let (entry_id, queued, messages) = self.append_message_locked(message).await?;
        drop(gate);
        self.emit_appended_messages(messages).await;
        Ok(if queued {
            SendMessageResult::Queued {
                entry_id,
                queue: QueueKind::Context,
            }
        } else {
            SendMessageResult::Appended { entry_id }
        })
    }

    /// Pending context targets are consumed by committing their reserved entry,
    /// not by cancelling the enqueue first. A crash between those two writes
    /// would otherwise lose an acknowledged message. Entry existence makes
    /// replay idempotent, including a crash immediately after the commit.
    pub(super) async fn pending_context_entries(&self) -> HarnessResult<Vec<ProvisionedEntry>> {
        let records = self
            .session
            .find_records(&RecordQuery {
                lane: Some(self.lane.clone()),
                record_type: Some("queue_enqueued"),
                queue_kind: Some(QueueKind::Context),
                pending_queue_only: true,
                order: Some(EntryOrder::OldestFirst),
                ..Default::default()
            })
            .await
            .map_err(session_to_harness_err)?;
        let mut pending = Vec::new();
        for record in records {
            let LaneRecord::QueueEnqueued(record) = record else {
                continue;
            };
            if record.queue != QueueKind::Context {
                continue;
            }
            let id = Self::target_entry_id(&record.target)
                .ok_or_else(|| HarnessError::io("context enqueue has no entry id"))?;
            if self
                .view()
                .get_entry(id)
                .await
                .map_err(session_to_harness_err)?
                .is_some()
            {
                continue;
            }
            let message = Self::message_from_target(&record.target)
                .ok_or_else(|| HarnessError::io("context enqueue has an invalid message"))?;
            if !self.notice_source_on_branch(&message).await? {
                continue;
            }
            pending.push(ProvisionedEntry {
                id: id.to_string(),
                kind: ProvisionedKind::Message {
                    message,
                    terminate: None,
                },
            });
        }
        Ok(pending)
    }

    /// Caller owns `message_writes`, or is constructing an unshared harness.
    pub(super) async fn commit_context_entries(
        &self,
        entries: Vec<ProvisionedEntry>,
    ) -> HarnessResult<Vec<(String, AgentMessage)>> {
        let mut messages = Vec::with_capacity(entries.len());
        for entry in entries {
            let ProvisionedKind::Message { message, .. } = &entry.kind else {
                unreachable!()
            };
            let message = message.clone();
            let id = entry.id.clone();
            self.append_provisioned_locked(entry).await?;
            messages.push((id, message));
        }
        Ok(messages)
    }

    pub(super) async fn flush_context_messages_locked(
        &self,
    ) -> HarnessResult<Vec<(String, AgentMessage)>> {
        let messages = self
            .commit_context_entries(self.pending_context_entries().await?)
            .await?;
        self.inner
            .lock()
            .unwrap()
            .pending_context_lanes
            .remove(&self.lane);
        Ok(messages)
    }

    pub(super) fn has_pending_context(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .pending_context_lanes
            .contains(&self.lane)
    }

    /// Context-only messages are already durable. Emit directly to the client
    /// emitter so they do not increment the loop's persistence indices.
    pub(super) async fn emit_appended_messages(&self, messages: Vec<(String, AgentMessage)>) {
        let emitter = self.inner.lock().unwrap().agent_emitter.clone();
        if let Some(emitter) = emitter {
            for (id, message) in messages {
                emitter
                    .emit(AgentEvent::MessageStart {
                        message_id: Some(id.clone()),
                        message: message.clone(),
                    })
                    .await;
                emitter
                    .emit(AgentEvent::MessageEnd {
                        message,
                        message_id: Some(id),
                    })
                    .await;
            }
        }
    }

    /// Commit the current turn before appending external context, then return
    /// that context to the running loop. This also handles a final assistant
    /// message that normally would only be persisted at run end.
    pub(super) async fn append_context_at_boundary(
        &self,
        assistant: &AssistantMessage,
        new_messages: &[AgentMessage],
        settle: &crate::settle::SettleState,
    ) -> HarnessResult<Vec<AgentMessage>> {
        let retry = self.inner.lock().unwrap().retry.clone();
        if crate::settle::will_retry(
            assistant,
            retry.enabled,
            settle.attempt(),
            retry.max_retries,
        ) {
            return Ok(Vec::new());
        }
        let gate = self.message_writes.lock().await;
        let pending = self.pending_context_entries().await?;
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let committed = settle.committed_indices();
        for (index, message) in new_messages.iter().enumerate() {
            if committed.contains(&index) {
                continue;
            }
            let entry_id = settle.reserve_entry_id(index, self);
            settle.prepare_commit(index, &entry_id, self).await?;
            self.append_provisioned_locked(ProvisionedEntry {
                id: entry_id.clone(),
                kind: ProvisionedKind::Message {
                    message: message.clone(),
                    terminate: None,
                },
            })
            .await?;
            settle.record_commit(index, &entry_id);
        }
        let messages = self.commit_context_entries(pending).await?;
        self.inner
            .lock()
            .unwrap()
            .pending_context_lanes
            .remove(&self.lane);
        drop(gate);
        self.emit_appended_messages(messages.clone()).await;
        Ok(messages.into_iter().map(|(_, message)| message).collect())
    }

    /// Finish callbacks before admitting another operation. RunEnd and the
    /// returned outcome use the same snapshot; writes from RunEnd listeners
    /// are drained afterward without changing that completed run's leaf.
    pub(super) async fn finish_context_writes(
        &self,
        run_id: &str,
        end: Option<RunEndOutcome>,
    ) -> HarnessResult<Option<String>> {
        self.finish_context_writes_with_result(run_id, end, None)
            .await
    }

    pub(super) async fn finish_context_writes_with_result(
        &self,
        run_id: &str,
        end: Option<RunEndOutcome>,
        mut terminal: Option<(
            OperationOutcome,
            Option<OperationError>,
            crate::session::types::RunResultIdentity,
        )>,
    ) -> HarnessResult<Option<String>> {
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(active) = inner
                .active_run
                .as_mut()
                .filter(|active| active.run_id == run_id)
            {
                active.finishing = true;
            }
        }
        let mut first_drain = true;
        let mut end_emitted = false;
        let mut terminal_leaf = None;
        loop {
            let gate = self.message_writes.lock().await;
            let messages = if first_drain || self.has_pending_context() {
                self.flush_context_messages_locked().await?
            } else {
                Vec::new()
            };
            first_drain = false;
            if !messages.is_empty() {
                drop(gate);
                self.emit_appended_messages(messages).await;
                continue;
            }
            if !end_emitted {
                terminal_leaf = self
                    .view()
                    .get_leaf_id()
                    .await
                    .map_err(session_to_harness_err)?;
                if let Some((outcome, error, mut identity)) = terminal.take() {
                    identity.leaf_id = terminal_leaf.clone().unwrap_or_default();
                    self.session
                        .append_record(LaneRecord::OperationFinished(OperationFinishedRecord {
                            base: self.record_base(),
                            run_id: run_id.to_owned(),
                            outcome,
                            error,
                            result: Some(identity),
                        }))
                        .await
                        .map_err(session_to_harness_err)?;
                }
                if let Some(outcome) = end {
                    drop(gate);
                    // External listeners run with no locks held, while the
                    // operation's lease still prevents overlapping admission.
                    self.bus.emit(&HarnessEvent::RunEnd(RunEndEvent {
                        lane: self.lane.clone(),
                        run_id: run_id.to_string(),
                        outcome,
                        leaf_id: terminal_leaf.clone().unwrap_or_default(),
                    }));
                    end_emitted = true;
                    continue;
                }
            }
            self.release_run(run_id);
            drop(gate);
            return Ok(terminal_leaf);
        }
    }

    /// Compose ordered transcript persistence, boundary delivery and compaction.
    /// The common fully committed path borrows the context unchanged; only a
    /// pending write or an actual queued append needs a snapshot.
    pub(super) fn context_boundary_hook(
        &self,
        next: Option<AfterToolResults>,
        settle: Arc<crate::settle::SettleState>,
        signal: CancellationToken,
        error: Arc<Mutex<Option<String>>>,
    ) -> AfterToolResults {
        let harness = self.clone();
        Arc::new(move |ctx: ShouldStopAfterTurnContext<'_>| {
            // Both after_tool_results and prepare_next_turn use this hook. Once
            // a boundary write failed, do not retry it again in the same turn
            // or invoke the next (possibly compaction/provider) callback.
            if error.lock().unwrap().is_some() {
                return Box::pin(async { None });
            }
            let prefix_len = settle.required_prefix_len(ctx.new_messages);
            let pending_prefix = settle.committed_count() < prefix_len;
            if !pending_prefix && !harness.has_pending_context() {
                return match &next {
                    Some(next) => next(ctx),
                    None => Box::pin(async { None }),
                };
            }
            let harness = harness.clone();
            let settle = Arc::clone(&settle);
            let signal = signal.clone();
            let error = Arc::clone(&error);
            let next = next.clone();
            let assistant = ctx.message.clone();
            let tool_results = ctx.tool_results.to_vec();
            let new_messages = ctx.new_messages.to_vec();
            let mut context = ctx.context.clone();
            Box::pin(async move {
                if pending_prefix {
                    if let Err(failure) = harness
                        .persist_new_messages(&new_messages[..prefix_len], 0, &settle)
                        .await
                    {
                        *error.lock().unwrap() = Some(failure.to_string());
                        signal.cancel();
                        return None;
                    }
                }
                let messages = match harness
                    .append_context_at_boundary(&assistant, &new_messages, &settle)
                    .await
                {
                    Ok(messages) => messages,
                    Err(failure) => {
                        *error.lock().unwrap() = Some(failure.to_string());
                        signal.cancel();
                        return None;
                    }
                };
                let changed = !messages.is_empty();
                context.messages.extend(messages);
                if let Some(next) = next {
                    if let Some(update) = next(ShouldStopAfterTurnContext {
                        message: &assistant,
                        tool_results: &tool_results,
                        new_messages: &new_messages,
                        context: &context,
                    })
                    .await
                    {
                        return Some(update);
                    }
                }
                changed.then_some(evo_agent::AgentLoopTurnUpdate {
                    context: Some(context),
                    ..Default::default()
                })
            })
        })
    }

    /// `appendCustomEntry(customType, data?)` — persist a custom entry on the
    /// lane. Mirrors TS `AgentHarness.appendCustomEntry`.
    pub async fn append_custom_entry(
        &self,
        custom_type: &str,
        data: Option<JsonValue>,
    ) -> HarnessResult<String> {
        let _gate = self.message_writes.lock().await;
        self.view()
            .append_custom_entry(custom_type, data)
            .await
            .map_err(session_to_harness_err)
    }

    /// `getName()` — the session name. Mirrors TS `AgentHarness.getName`.
    pub async fn get_name(&self) -> HarnessResult<Option<String>> {
        self.view().get_name().await.map_err(session_to_harness_err)
    }

    /// `setName(name)` — set/clear the session name. Mirrors TS
    /// `AgentHarness.setName`.
    pub async fn set_name(&self, name: Option<&str>) -> HarnessResult<()> {
        self.view()
            .set_name(name)
            .await
            .map_err(session_to_harness_err)
    }

    /// `getLabel(targetId)` — the label attached to an entry, when set.
    pub async fn get_label(&self, target_id: &str) -> HarnessResult<Option<String>> {
        self.view()
            .get_label(target_id)
            .await
            .map_err(session_to_harness_err)
    }

    /// `setLabel(targetId, label)` — attach/clear an entry label.
    pub async fn set_label(&self, target_id: &str, label: Option<&str>) -> HarnessResult<()> {
        self.view()
            .set_label(target_id, label)
            .await
            .map_err(session_to_harness_err)
    }

    /// `getStats()` — rolled-up token/cost/message counters.
    pub async fn get_stats(&self) -> HarnessResult<SessionStats> {
        self.view()
            .get_stats()
            .await
            .map_err(session_to_harness_err)
    }

    /// `snapshot()` — the lane read model (leaf, name, stats, active op).
    /// Mirrors the TS runtime lane snapshot. `labels` folds in every labelled
    /// entry the lane can see.
    pub async fn snapshot(&self) -> HarnessResult<LaneSnapshot> {
        let view = self.view();
        let leaf_id = view.get_leaf_id().await.map_err(session_to_harness_err)?;
        let stats = view.get_stats().await.ok();
        let name = view.get_name().await.ok().flatten();
        let active = self.active_operation_snapshot();
        let labels = self.lane_labels(&view).await;
        Ok(LaneSnapshot {
            lane: self.lane.clone(),
            leaf_id,
            name,
            stats,
            active,
            labels,
        })
    }

    /// `watchSession()` — watch this lane's event stream. Mirrors TS
    /// `AgentHarness.watchSession`: the listener receives every event on the
    /// harness bus. The returned [`HarnessWatcher`] unsubscribes on drop.
    pub fn watch_session<F>(&self, callback: F) -> HarnessWatcher
    where
        F: Fn(&HarnessEvent) + Send + Sync + 'static,
    {
        let mut handle = self.bus.watch(|| ());
        handle.start(watch_listener(callback));
        HarnessWatcher::new(handle)
    }

    /// `watch()` — harness-level alias of [`Self::watch_session`]. Mirrors the
    /// TS `AgentHarness.watch` entry point.
    pub fn watch<F>(&self, callback: F) -> HarnessWatcher
    where
        F: Fn(&HarnessEvent) + Send + Sync + 'static,
    {
        self.watch_session(callback)
    }

    /// `inspectExecution(toolCallId)` — locate the persisted tool-call entry
    /// (and its matching result, when present) for a tool call id. Mirrors the
    /// TS runtime `inspectExecution` read model.
    pub async fn inspect_execution(
        &self,
        tool_call_id: &str,
    ) -> HarnessResult<Option<ToolExecutionInfo>> {
        self.read_execution(tool_call_id).await
    }

    /// `getResult(runId)` — the terminal result of a completed run, read back
    /// from the durable `operation_finished` record. Mirrors TS
    /// `AgentHarness.getResult`.
    pub async fn get_result(&self, run_id: &str) -> HarnessResult<Option<RunResult>> {
        self.read_run_result(run_id).await
    }

    /// `accept(entryId)` — commit a pending/steering entry as a durable lane
    /// message. Returns `true` when the entry existed and was accepted.
    /// Mirrors the TS runtime accept step.
    pub async fn accept(&self, entry_id: &str) -> HarnessResult<bool> {
        let Some(entry) = self.get_entry(entry_id).await? else {
            return Ok(false);
        };
        let Entry::Message(me) = entry else {
            return Ok(false);
        };
        self.append_message(me.message).await?;
        Ok(true)
    }
}
