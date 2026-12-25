//! Building a harness, stopping and reclaiming runs, resuming interrupted work, and the write-failure ledger.

use super::*;

impl AgentHarness {
    /// Read-only startup gate for resource transitions. Application-level idle
    /// authorization remains the caller's responsibility.
    pub async fn validate_resource_transition_idle(session: &Session) -> HarnessResult<()> {
        if Self::resource_session_has_pending_work(session, None).await? {
            return Err(HarnessError::io(
                "resource transition rejects pending native execution/queue/recovery",
            ));
        }
        Ok(())
    }
    /// Read-only pending facts, including queue/recovery/resume. No harness
    /// creation, progress pruning, recovery writes or provider registration.
    pub async fn saved_session_has_pending_work(
        session: &Session,
        deadline: std::time::Instant,
    ) -> HarnessResult<bool> {
        Self::resource_session_has_pending_work(session, Some(deadline)).await
    }
    pub(super) async fn resource_session_has_pending_work(
        session: &Session,
        deadline: Option<std::time::Instant>,
    ) -> HarnessResult<bool> {
        let runtime = crate::runtime::SessionRuntime::new(session.clone());
        for lane in session.get_lanes().await.map_err(session_to_harness_err)? {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                return Err(HarnessError::io("saved read processing deadline exceeded"));
            }
            let recovery = runtime
                .recover_lane(&lane.lane)
                .await
                .map_err(session_to_harness_err)?;
            if !recovery.is_clean()
                || !recovery.tool_frames.is_empty()
                || !Self::rebuild_queues(session, &lane.lane).await?.is_empty()
                || match deadline {
                    Some(at) => {
                        Self::lane_is_resumable_impl(session, &lane.lane, true, Some(at)).await?
                    }
                    None => Self::lane_is_resumable_checked(session, &lane.lane).await?,
                }
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Cancel the lane's run **and** reclaim its queues in one critical
    /// section.
    ///
    /// `idle_is_ok = false` keeps [`AgentLane::abort`]'s upstream contract: an
    /// idle lane is `NoActiveRun` (callers branch on it to mean "nothing to
    /// cancel"). `idle_is_ok = true` is for a plugin/remote "stop" button,
    /// which must be idempotent and must still hand back messages that landed
    /// as the run settled — erroring there would strand them.
    ///
    /// Either way the queue is reclaimed under the same `message_writes` gate as
    /// the cancellation, so a new run cannot start and drain the queue in
    /// between (which is exactly the race a separate `clear_queue()` call
    /// leaves open).
    pub async fn abort_reclaiming(&self, idle_is_ok: bool) -> HarnessResult<AbortResult> {
        let gate = self.message_writes.clone().lock_owned().await;
        let harness = self.clone();
        tokio::spawn(async move {
            let _gate = gate;
            harness.abort_reclaiming_locked(idle_is_ok).await
        })
        .await
        .map_err(|error| HarnessError::io(format!("queue abort task failed: {error}")))?
    }

    pub(super) async fn abort_reclaiming_locked(
        &self,
        idle_is_ok: bool,
    ) -> HarnessResult<AbortResult> {
        let run_id = {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            match &inner.active_run {
                Some(active) if active.lane == self.lane => {
                    active.signal.cancel();
                    Some(active.run_id.clone())
                }
                Some(_) => {
                    return Err(HarnessError::no_active_run(
                        &self.lane,
                        "No active run to abort on this lane",
                    ));
                }
                None if idle_is_ok => None,
                None => {
                    return Err(HarnessError::no_active_run(
                        &self.lane,
                        "No active run to abort",
                    ));
                }
            }
        };
        let queued = self.clear_queue_locked().await?;
        Ok(AbortResult {
            run_id: run_id.unwrap_or_default(),
            steer: queued
                .steering
                .into_iter()
                .map(|m| m.into_message())
                .collect(),
            follow_up: queued
                .follow_up
                .into_iter()
                .map(|m| m.into_message())
                .collect(),
        })
    }

    /// "Finish the current turn, then stop" — the gentle counterpart of abort.
    ///
    /// Abort interrupts the in-flight provider call and running tools; this only
    /// prevents the loop from starting **another** turn, so the current answer
    /// is not truncated.
    ///
    /// One-shot: consumed at the next turn boundary, so it never leaks into a
    /// later prompt. Setting it while idle is a harmless no-op.
    pub fn request_stop_round(&self) {
        self.stop_round
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Construct from options. Existing sessions require explicit restore opt-in.
    pub async fn create(options: AgentHarnessOptions) -> HarnessResult<Self> {
        if !options.allow_existing_session {
            let existing = options
                .session
                .find_records(&RecordQuery {
                    limit: Some(1),
                    ..Default::default()
                })
                .await
                .map_err(session_to_harness_err)?;
            if !existing.is_empty() {
                return Err(HarnessError::io(
                    "create.restore is not implemented: session already has records",
                ));
            }
        }

        if options.allow_existing_session {
            options
                .session
                .prune_completed_progress()
                .await
                .map_err(session_to_harness_err)?;
        }

        // Recovery repaired whatever the previous process left behind. If that
        // repair left the branch mid-loop (a tool result as the tip), the run can
        // be continued instead of waiting for the user to restate the request.
        // Anything still queued when the previous process died is restored here.
        // For a fresh session this is empty, and for the non-restore path there is
        // nothing to read.
        let rebuilt_queue = if options.allow_existing_session {
            Self::rebuild_queues(&options.session, "main").await?
        } else {
            Vec::new()
        };

        let mut pending_resume = None;
        if options.allow_existing_session {
            let interrupted = options
                .session
                .find_open_operations("main", Some(1))
                .await
                .map_err(session_to_harness_err)?
                .first()
                .cloned();
            // A run that died waiting to retry is continued too, and its failed
            // attempt is not salvaged. Decided before recovery so the salvage and
            // the resume gate agree.
            let died_awaiting_retry = match &interrupted {
                Some(dead) => Self::died_awaiting_retry(&options.session, &dead.base.id).await,
                None => false,
            };
            Self::finish_interrupted_operation(
                &options.session,
                "main",
                if options.before_tool_call.is_none() {
                    &options.tools
                } else {
                    &[]
                },
                &CancellationToken::new(),
                !died_awaiting_retry,
                None,
            )
            .await?;
            if let Some(dead) = interrupted {
                let died_before_any_output =
                    Self::tip_is_user_message(&options.session, "main").await;
                if died_awaiting_retry
                    || died_before_any_output
                    || Self::lane_is_resumable(&options.session, "main").await
                {
                    let (chain_origin_run_id, attempt) = Self::resume_chain(&dead);
                    pending_resume = Some(PendingResume {
                        interrupted_run_id: dead.base.id.clone(),
                        chain_origin_run_id,
                        attempt,
                    });
                }
            }
        }

        let child_scope = Arc::new(Mutex::new(CancellationToken::new()));
        let inner = HarnessInner {
            child_scope: child_scope.clone(),
            execution_scope: None,
            skill_execution_env: None,
            model: options.model,
            thinking_level: options.thinking_level,
            active_tool_names: options.active_tool_names,
            exact_resources: false,
            tools: options.tools,
            resources: options.resources,
            stream_options: options.stream_options,
            retry: options.retry,
            compaction: options.compaction,
            driving: options.drive,
            tool_execution: options.tool_execution,
            system_prompt: options.system_prompt,
            models: options.models,
            to_provider_messages: options.to_provider_messages,
            entry_projectors: options.entry_projectors,
            entry_transforms: options.entry_transforms,
            agent_emitter: options.agent_emitter,
            pending_resume,
            before_tool_call: options.before_tool_call,
            after_tool_call: options.after_tool_call,
            transform_context: options.transform_context,
            provider_hooks: options.provider_hooks,
            closed: false,
            active_run: None,
            steering_queue: Arc::new(Mutex::new(MessageQueue::new(options.steering_mode))),
            follow_up_queue: Arc::new(Mutex::new(MessageQueue::new(options.follow_up_mode))),
            next_run_queue: Arc::new(Mutex::new(MessageQueue::new(QueueMode::All))),
            pending_context_lanes: Default::default(),
            prompt_parts: None,
            prefix: Default::default(),
            prefix_observer: None,
            before_compaction: None,
        };
        for (kind, item) in rebuilt_queue {
            let queue = match kind {
                QueueKind::Steer => &inner.steering_queue,
                QueueKind::FollowUp => &inner.follow_up_queue,
                QueueKind::NextRun => &inner.next_run_queue,
                // Context writes are drained from durable records at boundaries.
                QueueKind::Context => continue,
            };
            queue.lock().unwrap().pending.push_back(item);
        }

        let harness = Self {
            session: options.session,
            inner: Arc::new(Mutex::new(inner)),
            bus: HarnessEventBus::new(),
            lane: "main".to_string(),
            message_writes: Arc::new(tokio::sync::Mutex::new(())),
            write_failures: Arc::new(Mutex::new(Vec::new())),
            unsaved_messages: Arc::new(Mutex::new(Vec::new())),
            child_scope,
            is_child: false,
            max_turns: None,
            stop_round: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        if options.allow_existing_session {
            let messages = harness.flush_context_messages_locked().await?;
            harness.emit_appended_messages(messages).await;
        }
        Ok(harness)
    }

    /// Whether the run died waiting to retry a retryable failure.
    ///
    /// Reads the durable `retry_pending` record: the frames cannot answer this
    /// (a failed attempt leaves no terminal frame, so its reduced message looks
    /// merely `pending`), and a failed attempt leaves no other trace because a
    /// `step_attempt` is only written when a message commits.
    ///
    /// Only the latest retry intent matters. A frame binding naming its reserved
    /// result means generation has started, so those new frames must be salvaged
    /// normally rather than discarded as the previous failed attempt.
    pub(super) async fn died_awaiting_retry(session: &Session, run_id: &str) -> bool {
        let records = match session
            .find_records(&RecordQuery {
                record_type: Some("retry_pending"),
                run_id: Some(run_id.to_string()),
                order: Some(EntryOrder::OldestFirst),
                ..Default::default()
            })
            .await
        {
            Ok(records) => records,
            Err(_) => return false,
        };
        let Some(pending) = records.into_iter().rev().find_map(|record| match record {
            LaneRecord::RetryPending(pending) => Some(pending),
            _ => None,
        }) else {
            return false;
        };
        if session
            .get_entry(&pending.result_entry_id)
            .await
            .ok()
            .flatten()
            .is_some()
        {
            return false;
        }
        let frames = match session
            .find_records(&RecordQuery {
                record_type: Some(crate::frame_progress::ASSISTANT_FRAME_RECORD_TYPE),
                run_id: Some(run_id.to_string()),
                ..Default::default()
            })
            .await
        {
            Ok(frames) => frames,
            Err(_) => return false,
        };
        !frames.into_iter().any(|record| matches!(record,
            LaneRecord::AssistantFrame(frame)
                if frame.base.seq > pending.base.seq
                    && frame.op == crate::session::types::AssistantFrameOp::CommitStream
                    && frame.frame.as_ref().and_then(|value| value.get("entryId")).and_then(|value| value.as_str()) == Some(pending.result_entry_id.as_str())
        ))
    }

    /// Whether the lane's branch ends in a state a run can continue from.
    ///
    /// True when the last entry is a tool result: a run that reaches its tool
    /// results always goes on to ask the provider for the next assistant message,
    /// so a tool result as the tip means the run died before it could. A tool that
    /// set `terminate` legitimately ends the run there, so it is excluded.
    pub(super) async fn lane_is_resumable(session: &Session, lane: &str) -> bool {
        // Preserve legacy recovery's best-effort read behavior. Explicit
        // transitions instead use the fallible path and fail closed.
        Self::lane_is_resumable_impl(session, lane, false, None)
            .await
            .unwrap_or(false)
    }

    pub(super) async fn lane_is_resumable_checked(
        session: &Session,
        lane: &str,
    ) -> HarnessResult<bool> {
        Self::lane_is_resumable_impl(session, lane, true, None).await
    }

    pub(super) async fn lane_is_resumable_impl(
        session: &Session,
        lane: &str,
        strict: bool,
        deadline: Option<std::time::Instant>,
    ) -> HarnessResult<bool> {
        // Pin one leaf: a concurrent append/move must not change the branch
        // between batches. Bound payload hydration even for very long histories.
        let view = session.view(lane);
        let leaf = match view.get_leaf_id().await {
            Ok(Some(leaf)) => leaf,
            Ok(None) => return Ok(false),
            Err(error) if strict => return Err(session_to_harness_err(error)),
            Err(_) => return Ok(false),
        };
        let bounds = BranchBounds {
            start: Some(leaf),
            ..Default::default()
        };
        let mut cursor = None;
        loop {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                return Err(HarnessError::io("saved read processing deadline exceeded"));
            }
            let entries = match view
                .find_entries_on_branch(
                    &EntryQuery {
                        exclude_tool_program_bodies: true,
                        order: Some(EntryOrder::NewestFirst),
                        limit: Some(16),
                        cursor,
                        ..Default::default()
                    },
                    &bounds,
                )
                .await
            {
                Ok(entries) => entries,
                Err(error) if strict => return Err(session_to_harness_err(error)),
                Err(_) => return Ok(false),
            };
            let Some(last) = entries.last() else {
                return Ok(false);
            };
            cursor = Some(EntryCursor {
                after_seq: last.base().seq,
            });
            for entry in &entries {
                let message = match entry {
                    Entry::Message(message) => message,
                    Entry::Custom(_) => continue, // extension data is not model input
                    _ => return Ok(false),
                };
                let queue = Self::queued_entry_kind_checked(session, lane, &message.base.id).await;
                let queue = if strict {
                    queue?
                } else {
                    queue.unwrap_or(None)
                };
                match queue {
                    Some(QueueKind::Steer | QueueKind::FollowUp) => return Ok(true),
                    // A silent context update doesn't request a reply. Keep
                    // looking, including across a batch boundary.
                    Some(QueueKind::Context) => continue,
                    _ => {
                        return Ok(matches!(message.message, AgentMessage::ToolResult(_))
                            && message.terminate != Some(true))
                    }
                }
            }
        }
    }

    /// Recovery uses the accepted delivery mode, not a custom message's role,
    /// to distinguish queued continuations from context-only updates.
    pub(super) async fn queued_entry_kind_checked(
        session: &Session,
        lane: &str,
        entry_id: &str,
    ) -> HarnessResult<Option<QueueKind>> {
        // The old newest-first scan collected into a map, so duplicate target
        // ids were overwritten by the OLDEST enqueue. Preserve that behavior,
        // filtering before copying payloads and returning at most one record.
        Ok(session
            .find_records(&RecordQuery {
                lane: Some(lane.to_string()),
                record_type: Some("queue_enqueued"),
                target_entry_id: Some(entry_id.to_string()),
                order: Some(EntryOrder::OldestFirst),
                limit: Some(1),
                ..Default::default()
            })
            .await
            .map_err(session_to_harness_err)?
            .into_iter()
            .find_map(|record| match record {
                LaneRecord::QueueEnqueued(record) => Some(record.queue),
                _ => None,
            }))
    }

    /// The resume chain a run belongs to: `(origin run id, resumes so far)`.
    ///
    /// Read from the run's own durable intent. The count has to be durable,
    /// because the crash that makes it matter also destroys any in-memory counter
    /// that could have held it — and a run that crashes deterministically would
    /// otherwise be re-driven on every startup, spending tokens and repeating side
    /// effects while the user only ever sees a crash.
    pub(super) fn resume_chain(started: &OperationStartedRecord) -> (String, u32) {
        match &started.intent {
            OperationIntent::Run {
                resume_data: Some(data),
                ..
            } => {
                let origin = data
                    .get("resumedFrom")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| started.base.id.clone());
                let prior = data
                    .get("resumeAttempt")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0) as u32;
                (origin, prior)
            }
            // A run with no resume data is the chain's origin.
            _ => (started.base.id.clone(), 0),
        }
    }

    /// The compaction budget in force, so a client can show how close the
    /// context is to the threshold without duplicating the defaults.
    pub fn compaction_settings(&self) -> crate::types::CompactionSettings {
        self.inner.lock().unwrap().compaction.clone()
    }

    /// The run recovery repaired and that is waiting to be continued, if any.
    pub fn pending_resume(&self) -> Option<PendingResume> {
        self.inner
            .lock()
            .unwrap()
            .pending_resume
            .clone()
            .filter(|pending| pending.attempt < MAX_RESUME_ATTEMPTS)
    }

    /// Continue the interrupted run, if recovery left one to continue.
    ///
    /// Returns `Ok(None)` when there is nothing to resume, when the resume budget
    /// is exhausted, or when the branch is not in a continuable state — in all of
    /// those cases the caller should simply carry on with a normal prompt.
    ///
    /// This is a *product-visible* action: it spends tokens and runs tools without
    /// the user asking a question, which is why it is bounded and why it announces
    /// itself in the transcript.
    pub async fn resume_pending(&self) -> HarnessResult<Option<RunResult>> {
        // Take admission before any session reads or notices. Clearing the
        // pending marker on a session swap cannot cancel a resume that already
        // took it; the operation lease must protect that whole preparation.
        let gate = self.message_writes.lock().await;
        {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            if inner.pending_resume.is_none() {
                return Ok(None);
            }
        }
        let admission = self.acquire_run_locked(OperationKind::Run)?;
        let _run_lease = ActiveRunLease {
            harness: self,
            run_id: admission.0.clone(),
        };
        // A rejected admission leaves the marker intact for a later attempt.
        let pending = self.inner.lock().unwrap().pending_resume.take().unwrap();
        drop(gate);
        if pending.attempt >= MAX_RESUME_ATTEMPTS {
            tracing::warn!(
                run_id = %pending.interrupted_run_id,
                attempts = pending.attempt,
                "not resuming the interrupted run again: its resume budget is exhausted"
            );
            self.record_resume_notice(&format!(
                "The interrupted run was not resumed again: it has already been resumed {} times, \
                 and resuming it again could repeat its side effects without making progress.",
                pending.attempt
            ))
            .await;
            return Ok(None);
        }
        // The one hard requirement is that the continuation is a *valid request*:
        // a trailing assistant message is rejected by providers (and by
        // `run_agent_loop_continue`), so that case must not be resumed even if a
        // pending resume was recorded. Whether a resume is *offered* in the first
        // place is decided in `create`; this is the last-line check.
        if Self::tip_is_assistant(&self.session, &self.lane).await {
            tracing::warn!(
                lane = %self.lane,
                "not continuing the interrupted run: the branch ends at an assistant message"
            );
            return Ok(None);
        }
        self.record_resume_notice(&format!(
            "Continuing the run that was interrupted (resume {} of {}).",
            pending.attempt + 1,
            MAX_RESUME_ATTEMPTS
        ))
        .await;
        // An empty prompt is exactly a continuation: the loop's next action is the
        // provider call the interrupted run never reached.
        self.run_core_with_admission(Vec::new(), false, admission, Some(pending))
            .await
            .map(Some)
    }

    /// Record the user-visible "why is a run starting by itself" notice.
    pub(super) async fn record_resume_notice(&self, text: &str) {
        let notice = crate::messages::create_custom_message(
            "runResume",
            UserContent::Text(text.to_string()),
            true,
            None,
            now_ms(),
        );
        if let Err(error) = self.session.view(&self.lane).append_message(notice).await {
            tracing::warn!(
                lane = %self.lane,
                %error,
                "could not record the run-resume notice"
            );
        }
    }
    /// The event bus. Callers register `RunStart`/`RunEnd` listeners here.
    pub fn events(&self) -> &HarnessEventBus {
        &self.bus
    }

    /// The durable id of the session this harness is currently bound to.
    /// Returns an owned `String` (the metadata read hands back a temporary),
    /// and stays synchronous so write failure paths can stamp records without
    /// introducing an await.
    pub fn session_id(&self) -> String {
        self.session.storage().metadata().id
    }

    /// The session facade (for direct entry/record queries the harness API
    /// doesn't surface).
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Wait for every in-flight durable write to settle.
    ///
    /// A mutation is acknowledged to its caller only after the backend commits
    /// it, but a turn's writes are issued by the harness while the UI is already
    /// painting the result. An exit that aborts the tasks carrying those writes
    /// can therefore leave a turn the user saw with no durable counterpart.
    /// Callers on a shutdown path must await this before aborting them.
    pub async fn drain_session(&self) {
        self.session.drain().await;
    }

    /// Record a session write that failed while the run kept going.
    ///
    /// Keeps the `tracing::warn!` at the call site: the log is still the place a
    /// developer looks. The queue exists because a warning inside an alternate
    /// screen reaches nobody, and "your conversation stopped being saved" is the
    /// one failure a user must see before exiting.
    ///
    /// Dropping past [`MAX_WRITE_FAILURES`] is deliberate: a backend failing every
    /// write would otherwise grow this for as long as the run lasts, and the host
    /// drains at every turn boundary anyway.
    pub(super) fn record_write_failure(&self, what: &str, error: &SessionError) {
        record_write_failure(&self.write_failures, what, &error.message);
    }

    /// Record a failure whose error type is already flattened to a message.
    pub(super) fn record_write_failure_message(&self, what: &str, message: &str) {
        record_write_failure(&self.write_failures, what, message);
    }

    /// Keep a message whose append was refused so the export path can still
    /// write it.
    ///
    /// The recovery guidance tells the user to export before exiting, but
    /// `export_session` reads session entries and a refused append never becomes
    /// one. Retaining the message here is what makes that guidance true rather
    /// than merely hopeful. Bounded like [`MAX_WRITE_FAILURES`]: a backend that
    /// refuses every write during a long run must not grow this without limit.
    ///
    /// The copy is stamped with the session and lane the message was written
    /// on. The vector is harness-wide and outlives `set_session` switches, so
    /// the stamp is what lets `unsaved_messages` hand each session back only its
    /// own recovery data — discarding it instead would destroy the recovery the
    /// user was promised when they return to the original session.
    pub(super) fn keep_unsaved_message(&self, what: &str, message: AgentMessage) {
        // Resolve the stamp before taking the vector lock: both reads go through
        // the shared binding with no await in between, so the stamp always
        // describes the session the caller was writing to.
        let (session_id, lane) = (self.session_id(), self.lane.clone());
        let mut unsaved = self
            .unsaved_messages
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if unsaved.len() >= MAX_WRITE_FAILURES {
            return;
        }
        unsaved.push(UnsavedMessage {
            message,
            what: what.to_string(),
            at: now_ms(),
            session_id,
            lane,
        });
    }

    /// Test-only entry point for [`Self::keep_unsaved_message`].
    ///
    /// The production path is `append_message` failing, which needs a hostile
    /// backend; callers that want to check what the *host* does with a recovery
    /// copy (the export) should not have to rebuild that backend.
    #[doc(hidden)]
    pub fn keep_unsaved_message_for_test(&self, what: &str, message: AgentMessage) {
        self.keep_unsaved_message(what, message);
    }

    /// Every message whose append was refused and that storage therefore never
    /// applied, oldest first, scoped to the session and lane this harness is
    /// currently bound to.
    ///
    /// Read-only on purpose: the host consults it while building an export,
    /// which must stay repeatable (a user who exports twice after one failure
    /// gets the same file, and a second export after another failure includes
    /// both). The copies live as long as the harness, which is the same window
    /// in which the transcript is still on screen — and they are retained, not
    /// cleared, across `set_session` switches, so returning to the original
    /// session restores access to its recovery data while another session's
    /// export can never pick them up.
    pub fn unsaved_messages(&self) -> Vec<UnsavedMessage> {
        let session_id = self.session_id();
        self.unsaved_messages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|copy| copy.session_id == session_id && copy.lane == self.lane)
            .cloned()
            .collect()
    }

    /// Take the write failures recorded since the last drain.
    ///
    /// The host calls this at `AgentEnd` and when a run finishes, then renders
    /// them: a failed write is not a run failure, so it cannot ride the run
    /// outcome. Lane handles share the queue with the harness that spawned them.
    pub fn take_write_failures(&self) -> Vec<HarnessWriteFailure> {
        let mut failures = self
            .write_failures
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *failures)
    }

    /// Return a runner bound to a session lane. All lanes share configuration,
    /// cancellation, and the event bus, while persistence and context use the
    /// selected lane's branch. The lane must already exist in the session.
    pub fn lane(&self, name: &str) -> Arc<dyn AgentLane> {
        Arc::new(Self {
            session: self.session.clone(),
            inner: Arc::clone(&self.inner),
            bus: self.bus.clone(),
            lane: name.to_string(),
            message_writes: Arc::clone(&self.message_writes),
            write_failures: Arc::clone(&self.write_failures),
            unsaved_messages: Arc::clone(&self.unsaved_messages),
            child_scope: self.child_scope.clone(),
            is_child: self.is_child,
            max_turns: self.max_turns,
            stop_round: Arc::clone(&self.stop_round),
        })
    }
}
