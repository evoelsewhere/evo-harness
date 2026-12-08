//! `AgentLane` for the harness and for non-main `LaneHandle`s.

use super::*;

#[async_trait::async_trait]
impl AgentLane for AgentHarness {
    async fn send_message(
        &self,
        message: AgentMessage,
        options: SendMessageOptions,
    ) -> HarnessResult<SendMessageResult> {
        AgentHarness::send_message(self, message, options).await
    }
    async fn has_pending_resume(&self) -> bool {
        self.pending_resume().is_some()
    }

    async fn resume_pending(&self) -> HarnessResult<Option<RunResult>> {
        AgentHarness::resume_pending(self).await
    }

    fn name(&self) -> &str {
        &self.lane
    }

    async fn get_leaf_id(&self) -> HarnessResult<Option<String>> {
        self.session
            .view(&self.lane)
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)
    }

    async fn prompt_text(
        &self,
        text: &str,
        images: Vec<evo_ai::types::ImageContent>,
    ) -> HarnessResult<RunResult> {
        let content = if images.is_empty() {
            UserContent::Text(text.to_string())
        } else {
            let mut blocks: Vec<Content> = Vec::with_capacity(images.len() + 1);
            blocks.push(Content::text(text));
            for img in images {
                blocks.push(Content::Image(img));
            }
            UserContent::Blocks(blocks)
        };
        let message = AgentMessage::User(UserMessage::new(content, now_ms()));
        self.run_core(vec![message]).await
    }

    async fn prompt_message(&self, message: AgentMessage) -> HarnessResult<RunResult> {
        self.run_core(vec![message]).await
    }

    async fn prompt_messages(&self, messages: Vec<AgentMessage>) -> HarnessResult<RunResult> {
        self.run_core(messages).await
    }

    async fn skill(
        &self,
        name: &str,
        additional_instructions: Option<&str>,
    ) -> HarnessResult<RunResult> {
        // Scope the `std::sync::MutexGuard` so it is provably dropped before the
        // `.await` below (a !Send guard cannot cross an await point in a
        // `Send` future).
        let message = {
            let inner = self.inner.lock().unwrap();
            let skills: &[Skill] = inner.resources.skills.as_deref().unwrap_or(&[]);
            let skill = skills.iter().find(|s| s.name == name).ok_or_else(|| {
                HarnessError::unknown_skill(name, format!("No skill named '{name}'"))
            })?;
            let invocation = format_skill_invocation(skill, additional_instructions);
            AgentMessage::User(UserMessage::new(invocation, now_ms()))
        };
        self.run_core(vec![message]).await
    }

    async fn prompt_from_template(&self, name: &str, args: &[String]) -> HarnessResult<RunResult> {
        let message = {
            let inner = self.inner.lock().unwrap();
            let templates: &[PromptTemplate] =
                inner.resources.prompt_templates.as_deref().unwrap_or(&[]);
            let template = templates.iter().find(|t| t.name == name).ok_or_else(|| {
                HarnessError::unknown_template(name, format!("No prompt template named '{name}'"))
            })?;
            let invocation = format_prompt_template_invocation(template, args);
            AgentMessage::User(UserMessage::new(invocation, now_ms()))
        };
        self.run_core(vec![message]).await
    }

    async fn compact(&self, custom_instructions: Option<&str>) -> HarnessResult<CompactionResult> {
        self.compact_core(custom_instructions.map(|s| s.to_string()))
            .await
    }

    async fn navigate_tree(
        &self,
        target_id: Option<&str>,
        _summarize: bool,
        _custom_instructions: Option<&str>,
        _label: Option<&str>,
    ) -> HarnessResult<NavigationResult> {
        let _gate = self.message_writes.lock().await;
        {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            if let Some(active) = &inner.active_run {
                return Err(HarnessError::lane_busy(
                    self.lane.clone(),
                    active.run_id.clone(),
                    active.kind,
                    "Wait for the active operation to finish before navigating",
                ));
            }
        }
        let run_id = self.session.id_generator().next();
        let target = target_id.filter(|id| !id.is_empty());
        match self.session.move_lane(&self.lane, target).await {
            Ok(()) => {
                let leaf = self
                    .session
                    .view(&self.lane)
                    .get_leaf_id()
                    .await
                    .map_err(session_to_harness_err)?;
                Ok(NavigationResult {
                    run_id,
                    outcome: NavigationOutcome::Completed {
                        new_leaf_id: leaf,
                        summary_entry: None,
                    },
                })
            }
            Err(error) => Ok(NavigationResult {
                run_id,
                outcome: NavigationOutcome::Failed {
                    leaf_id: self
                        .session
                        .view(&self.lane)
                        .get_leaf_id()
                        .await
                        .ok()
                        .flatten(),
                    error: OperationError {
                        code: "navigation_failed".into(),
                        message: error.to_string(),
                    },
                },
            }),
        }
    }

    async fn abort(&self) -> HarnessResult<AbortResult> {
        // Cancel **and** reclaim under the same write gate.
        //
        // The agent loop drains the steering queue when it observes the
        // cancellation and emits those messages as transcript content. Doing the
        // reclaim in a separate `clear_queue()` call would leave a window: a
        // message enqueued just before is handed back *and* drained, so a remote
        // UI restores and resends it. Both the drain hooks
        // (`get_steering_messages` / `get_follow_up_messages`) and `clear_queue`
        // take `message_writes`, so holding it across the cancel excludes every
        // enqueue/drain for the whole transition.
        self.abort_reclaiming(false).await
    }

    async fn steer(&self, message: AgentMessage) -> HarnessResult<QueueResult> {
        // Mirror upstream's steering queue: enqueue unconditionally, even when
        // the run has ended. The loop drains via `getSteeringMessages` at each
        // tool-batch boundary, and a message that lands after the run finishes
        // stays queued for the next explicit run. This avoids the race between
        // `activeRun` clearing and the TUI's status check that used to send
        // messages to `next_run_queue` (which never auto-wakes).
        self.enqueue_message(normalize_user_images(message).await?, QueueKind::Steer)
            .await
    }

    async fn follow_up(&self, message: AgentMessage) -> HarnessResult<QueueResult> {
        // Same as steer: unconditional enqueue, drained by `getFollowUpMessages`
        // after the loop would otherwise stop.
        self.enqueue_message(normalize_user_images(message).await?, QueueKind::FollowUp)
            .await
    }

    async fn next_run(&self, message: AgentMessage) -> HarnessResult<QueueResult> {
        self.enqueue_message(normalize_user_images(message).await?, QueueKind::NextRun)
            .await
    }

    async fn cancel_queued(&self, entry_id: &str) -> HarnessResult<CancelQueuedResult> {
        self.cancel_queue_item(entry_id).await
    }

    async fn queued_messages(&self) -> HarnessResult<QueuedMessages> {
        let _gate = self.message_writes.lock().await;
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        let steering = inner
            .steering_queue
            .lock()
            .unwrap()
            .peek_for_lane(&self.lane);
        let follow_up = inner
            .follow_up_queue
            .lock()
            .unwrap()
            .peek_for_lane(&self.lane);
        Ok(QueuedMessages {
            steering,
            follow_up,
        })
    }

    async fn clear_queue(&self) -> HarnessResult<QueuedMessages> {
        self.clear_queue_items().await
    }

    async fn record_usage(
        &self,
        usage: Usage,
        entry_id: Option<&str>,
        details: Option<JsonValue>,
    ) -> HarnessResult<RecordUsageResult> {
        // Keep the operation association and write atomic with session swaps
        // and operation_finished. End callbacks still hold admission, but no
        // longer own an open durable operation to associate usage with.
        let _gate = self.message_writes.lock().await;
        // Scope the !Send `std::sync::MutexGuard` before the `.await`.
        let run_id = {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            inner
                .active_run
                .as_ref()
                .filter(|active| active.lane == self.lane && !active.finishing)
                .map(|active| active.run_id.clone())
        };
        // Admission also covers preparation before operation_started is
        // durable. Usage from that phase is a lane fact, not a run record.
        let run_id = if let Some(run_id) = run_id {
            self.session
                .find_open_operations(&self.lane, None)
                .await
                .map_err(session_to_harness_err)?
                .iter()
                .any(|operation| operation.base.id == run_id)
                .then_some(run_id)
        } else {
            None
        };

        let record = LaneRecord::Usage(UsageRecord {
            base: RecordBase {
                id: self.session.id_generator().next(),
                seq: 0,
                lane: self.lane.clone(),
                timestamp: 0,
            },
            usage,
            cause: UsageCause::Assistant,
            run_id,
            entry_id: entry_id.map(|s| s.to_string()),
            attempt: None,
            stop_reason: None,
            tool_call_id: None,
            details,
        });
        self.session
            .append_record(record)
            .await
            .map_err(session_to_harness_err)?;
        Ok(RecordUsageResult)
    }

    async fn wait_for_idle(&self) -> HarnessResult<()> {
        loop {
            let active = {
                let inner = self.inner.lock().unwrap();
                if inner.closed {
                    return Err(HarnessError::closed());
                }
                inner
                    .active_run
                    .as_ref()
                    .map(|active| (active.run_id.clone(), Arc::clone(&active.idle)))
            };
            let Some((run_id, notify)) = active else {
                return Ok(());
            };
            let notified = notify.notified();
            tokio::pin!(notified);
            // Register before rechecking: notify_waiters does not retain a
            // permit for a future created after the operation finished.
            notified.as_mut().enable();
            if !self
                .inner
                .lock()
                .unwrap()
                .active_run
                .as_ref()
                .is_some_and(|active| active.run_id == run_id)
            {
                continue;
            }
            notified.await;
        }
    }

    /// Forward to the backend through the session facade.
    async fn drain_session(&self) {
        AgentHarness::drain_session(self).await
    }

    fn take_write_failures(&self) -> Vec<HarnessWriteFailure> {
        AgentHarness::take_write_failures(self)
    }

    async fn run_when_idle(
        &self,
        callback: Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>,
    ) -> HarnessResult<()> {
        let is_idle = {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            inner.active_run.is_none()
        };
        if is_idle {
            callback().await;
        } else {
            self.wait_for_idle().await?;
            callback().await;
        }
        Ok(())
    }

    async fn get_model(&self) -> HarnessResult<Model> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(inner.model.clone())
    }

    async fn set_model(&self, model: Model) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        inner.model = model;
        Ok(())
    }

    async fn get_thinking_level(&self) -> HarnessResult<ThinkingLevel> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(inner.thinking_level)
    }

    async fn set_thinking_level(&self, level: ThinkingLevel) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        inner.thinking_level = level;
        Ok(())
    }

    async fn get_active_tools(&self) -> HarnessResult<Vec<String>> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(inner.active_tool_names.clone())
    }

    async fn set_active_tools(&self, names: Vec<String>) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        if inner.exact_resources {
            return Err(HarnessError::io(
                "set_active_tools unsupported with exact resources; changes require a new session and restart",
            ));
        }
        let before = offered_tools(&inner.tools, &inner.active_tool_names);
        inner.active_tool_names = names;
        if offered_tools(&inner.tools, &inner.active_tool_names) != before {
            inner
                .prefix
                .lock()
                .unwrap()
                .mark_change(crate::prompt_prefix::PrefixChange::ActiveTools);
        }
        Ok(())
    }

    fn session_view(&self) -> Arc<dyn SessionTree> {
        self.session.view(&self.lane)
    }

    async fn get_tip_id(&self) -> HarnessResult<Option<String>> {
        AgentHarness::get_tip_id(self).await
    }

    async fn find_entries(&self, query: &EntryQuery) -> HarnessResult<Vec<Entry>> {
        AgentHarness::find_entries(self, query).await
    }

    async fn find_entry(&self, query: &EntryQuery) -> HarnessResult<Option<Entry>> {
        AgentHarness::find_entry(self, query).await
    }

    async fn get_entry(&self, id: &str) -> HarnessResult<Option<Entry>> {
        AgentHarness::get_entry(self, id).await
    }

    async fn append_message(&self, message: AgentMessage) -> HarnessResult<String> {
        AgentHarness::append_message(self, message).await
    }

    async fn append_custom_entry(
        &self,
        custom_type: &str,
        data: Option<JsonValue>,
    ) -> HarnessResult<String> {
        AgentHarness::append_custom_entry(self, custom_type, data).await
    }

    async fn get_name(&self) -> HarnessResult<Option<String>> {
        AgentHarness::get_name(self).await
    }

    async fn set_name(&self, name: Option<&str>) -> HarnessResult<()> {
        AgentHarness::set_name(self, name).await
    }

    async fn get_label(&self, target_id: &str) -> HarnessResult<Option<String>> {
        AgentHarness::get_label(self, target_id).await
    }

    async fn set_label(&self, target_id: &str, label: Option<&str>) -> HarnessResult<()> {
        AgentHarness::set_label(self, target_id, label).await
    }

    async fn get_stats(&self) -> HarnessResult<SessionStats> {
        AgentHarness::get_stats(self).await
    }

    async fn snapshot(&self) -> HarnessResult<LaneSnapshot> {
        AgentHarness::snapshot(self).await
    }

    async fn active_operation(&self) -> HarnessResult<Option<ActiveOperationSnapshot>> {
        // Retain snapshot's authoritative lane/storage validation without
        // computing its best-effort labels, name, or statistics.
        self.view()
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)?;
        Ok(self.active_operation_snapshot())
    }

    async fn inspect_execution(
        &self,
        tool_call_id: &str,
    ) -> HarnessResult<Option<ToolExecutionInfo>> {
        AgentHarness::inspect_execution(self, tool_call_id).await
    }

    async fn get_result(&self, run_id: &str) -> HarnessResult<Option<RunResult>> {
        AgentHarness::get_result(self, run_id).await
    }

    async fn accept(&self, entry_id: &str) -> HarnessResult<bool> {
        AgentHarness::accept(self, entry_id).await
    }

    async fn request_abort(&self, run_id: &str) -> HarnessResult<bool> {
        AgentHarness::request_abort(self, run_id).await
    }

    async fn drive(&self, operation_id: &str) -> HarnessResult<DriveResult> {
        AgentHarness::drive(self, operation_id).await
    }

    async fn resume(&self, suspended_id: &str) -> HarnessResult<RunResult> {
        AgentHarness::resume(self, suspended_id).await
    }
}

impl LaneHandle {
    pub(super) fn runner(&self) -> AgentHarness {
        AgentHarness {
            session: self.session.clone(),
            inner: Arc::clone(&self.inner),
            bus: self.bus.clone(),
            lane: self.lane.clone(),
            message_writes: Arc::clone(&self.message_writes),
            write_failures: Arc::clone(&self.write_failures),
            unsaved_messages: Arc::clone(&self.unsaved_messages),
            child_scope: self.child_scope.clone(),
            is_child: self.is_child,
            max_turns: self.max_turns,
            stop_round: Arc::clone(&self.stop_round),
        }
    }
}

#[async_trait::async_trait]
impl AgentLane for LaneHandle {
    async fn send_message(
        &self,
        message: AgentMessage,
        options: SendMessageOptions,
    ) -> HarnessResult<SendMessageResult> {
        self.runner().send_message(message, options).await
    }
    async fn has_pending_resume(&self) -> bool {
        self.runner().pending_resume().is_some()
    }

    async fn resume_pending(&self) -> HarnessResult<Option<RunResult>> {
        self.runner().resume_pending().await
    }

    fn name(&self) -> &str {
        &self.lane
    }

    async fn get_leaf_id(&self) -> HarnessResult<Option<String>> {
        self.view
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)
    }

    async fn prompt_text(
        &self,
        text: &str,
        images: Vec<evo_ai::types::ImageContent>,
    ) -> HarnessResult<RunResult> {
        self.runner().prompt_text(text, images).await
    }

    async fn prompt_message(&self, message: AgentMessage) -> HarnessResult<RunResult> {
        self.runner().prompt_message(message).await
    }

    async fn prompt_messages(&self, messages: Vec<AgentMessage>) -> HarnessResult<RunResult> {
        self.runner().prompt_messages(messages).await
    }

    async fn skill(
        &self,
        name: &str,
        additional_instructions: Option<&str>,
    ) -> HarnessResult<RunResult> {
        self.runner().skill(name, additional_instructions).await
    }

    async fn prompt_from_template(&self, name: &str, args: &[String]) -> HarnessResult<RunResult> {
        self.runner().prompt_from_template(name, args).await
    }

    async fn compact(&self, custom_instructions: Option<&str>) -> HarnessResult<CompactionResult> {
        self.runner().compact(custom_instructions).await
    }

    async fn navigate_tree(
        &self,
        target_id: Option<&str>,
        summarize: bool,
        custom_instructions: Option<&str>,
        label: Option<&str>,
    ) -> HarnessResult<NavigationResult> {
        self.runner()
            .navigate_tree(target_id, summarize, custom_instructions, label)
            .await
    }

    async fn abort(&self) -> HarnessResult<AbortResult> {
        self.runner().abort().await
    }

    async fn steer(&self, message: AgentMessage) -> HarnessResult<QueueResult> {
        self.runner().steer(message).await
    }

    async fn follow_up(&self, message: AgentMessage) -> HarnessResult<QueueResult> {
        self.runner().follow_up(message).await
    }

    async fn next_run(&self, message: AgentMessage) -> HarnessResult<QueueResult> {
        self.runner().next_run(message).await
    }

    async fn cancel_queued(&self, entry_id: &str) -> HarnessResult<CancelQueuedResult> {
        self.runner().cancel_queued(entry_id).await
    }

    async fn queued_messages(&self) -> HarnessResult<QueuedMessages> {
        self.runner().queued_messages().await
    }

    async fn clear_queue(&self) -> HarnessResult<QueuedMessages> {
        self.runner().clear_queue().await
    }

    async fn record_usage(
        &self,
        usage: Usage,
        entry_id: Option<&str>,
        details: Option<JsonValue>,
    ) -> HarnessResult<RecordUsageResult> {
        // Scope the !Send `std::sync::MutexGuard` before the `.await`.
        let run_id = {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            inner.active_run.as_ref().map(|a| a.run_id.clone())
        };

        let record = LaneRecord::Usage(UsageRecord {
            base: RecordBase {
                id: self.session.id_generator().next(),
                seq: 0,
                lane: self.lane.clone(),
                timestamp: 0,
            },
            usage,
            cause: UsageCause::Assistant,
            run_id,
            entry_id: entry_id.map(|s| s.to_string()),
            attempt: None,
            stop_reason: None,
            tool_call_id: None,
            details,
        });
        self.session
            .append_record(record)
            .await
            .map_err(session_to_harness_err)?;
        Ok(RecordUsageResult)
    }

    async fn wait_for_idle(&self) -> HarnessResult<()> {
        self.runner().wait_for_idle().await
    }

    /// Forward to the backend through the session facade.
    async fn drain_session(&self) {
        AgentHarness::drain_session(&self.runner()).await
    }

    fn take_write_failures(&self) -> Vec<HarnessWriteFailure> {
        AgentHarness::take_write_failures(&self.runner())
    }

    async fn run_when_idle(
        &self,
        callback: Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>,
    ) -> HarnessResult<()> {
        let is_idle = {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            inner.active_run.is_none()
        };
        if is_idle {
            callback().await;
        } else {
            self.wait_for_idle().await?;
            callback().await;
        }
        Ok(())
    }

    async fn get_model(&self) -> HarnessResult<Model> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(inner.model.clone())
    }

    async fn set_model(&self, model: Model) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        inner.model = model;
        Ok(())
    }

    async fn get_thinking_level(&self) -> HarnessResult<ThinkingLevel> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(inner.thinking_level)
    }

    async fn set_thinking_level(&self, level: ThinkingLevel) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        inner.thinking_level = level;
        Ok(())
    }

    async fn get_active_tools(&self) -> HarnessResult<Vec<String>> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(inner.active_tool_names.clone())
    }

    async fn set_active_tools(&self, names: Vec<String>) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        if inner.exact_resources {
            return Err(HarnessError::io(
                "set_active_tools unsupported with exact resources; changes require a new session and restart",
            ));
        }
        let before = offered_tools(&inner.tools, &inner.active_tool_names);
        inner.active_tool_names = names;
        if offered_tools(&inner.tools, &inner.active_tool_names) != before {
            inner
                .prefix
                .lock()
                .unwrap()
                .mark_change(crate::prompt_prefix::PrefixChange::ActiveTools);
        }
        Ok(())
    }

    fn session_view(&self) -> Arc<dyn SessionTree> {
        Arc::clone(&self.view)
    }

    async fn get_tip_id(&self) -> HarnessResult<Option<String>> {
        self.view
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)
    }

    async fn find_entries(&self, query: &EntryQuery) -> HarnessResult<Vec<Entry>> {
        self.view
            .find_entries(query)
            .await
            .map_err(session_to_harness_err)
    }

    async fn find_entry(&self, query: &EntryQuery) -> HarnessResult<Option<Entry>> {
        self.view
            .find_entry(query)
            .await
            .map_err(session_to_harness_err)
    }

    async fn get_entry(&self, id: &str) -> HarnessResult<Option<Entry>> {
        self.view
            .get_entry(id)
            .await
            .map_err(session_to_harness_err)
    }

    async fn append_message(&self, message: AgentMessage) -> HarnessResult<String> {
        self.runner().append_message(message).await
    }

    async fn append_custom_entry(
        &self,
        custom_type: &str,
        data: Option<JsonValue>,
    ) -> HarnessResult<String> {
        self.view
            .append_custom_entry(custom_type, data)
            .await
            .map_err(session_to_harness_err)
    }

    async fn get_name(&self) -> HarnessResult<Option<String>> {
        self.view.get_name().await.map_err(session_to_harness_err)
    }

    async fn set_name(&self, name: Option<&str>) -> HarnessResult<()> {
        self.view
            .set_name(name)
            .await
            .map_err(session_to_harness_err)
    }

    async fn get_label(&self, target_id: &str) -> HarnessResult<Option<String>> {
        self.view
            .get_label(target_id)
            .await
            .map_err(session_to_harness_err)
    }

    async fn set_label(&self, target_id: &str, label: Option<&str>) -> HarnessResult<()> {
        self.view
            .set_label(target_id, label)
            .await
            .map_err(session_to_harness_err)
    }

    async fn get_stats(&self) -> HarnessResult<SessionStats> {
        self.view.get_stats().await.map_err(session_to_harness_err)
    }

    async fn snapshot(&self) -> HarnessResult<LaneSnapshot> {
        self.runner().snapshot().await
    }

    async fn active_operation(&self) -> HarnessResult<Option<ActiveOperationSnapshot>> {
        self.view
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)?;
        Ok(self.runner().active_operation_snapshot())
    }

    async fn inspect_execution(
        &self,
        tool_call_id: &str,
    ) -> HarnessResult<Option<ToolExecutionInfo>> {
        self.runner().inspect_execution(tool_call_id).await
    }

    async fn get_result(&self, run_id: &str) -> HarnessResult<Option<RunResult>> {
        self.runner().get_result(run_id).await
    }

    async fn accept(&self, entry_id: &str) -> HarnessResult<bool> {
        self.runner().accept(entry_id).await
    }

    async fn request_abort(&self, run_id: &str) -> HarnessResult<bool> {
        self.runner().request_abort(run_id).await
    }

    async fn drive(&self, operation_id: &str) -> HarnessResult<DriveResult> {
        self.runner().drive(operation_id).await
    }

    async fn resume(&self, suspended_id: &str) -> HarnessResult<RunResult> {
        self.runner().resume(suspended_id).await
    }
}
