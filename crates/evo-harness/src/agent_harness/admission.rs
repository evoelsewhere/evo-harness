//! Admitting a run (the active-run guard), skill expansion and the message queue.

use super::*;

impl AgentHarness {
    // -- private helpers ----------------------------------------------------

    /// Reject if closed or if a lane already has an active operation. On
    /// success, installs the `ActiveRun` guard and returns `(run_id, signal,
    /// idle_notify)`.
    pub(super) async fn acquire_run(
        &self,
        kind: OperationKind,
    ) -> HarnessResult<(String, CancellationToken, Arc<tokio::sync::Notify>)> {
        let _gate = self.message_writes.lock().await;
        self.acquire_run_locked(kind)
    }

    /// Caller holds `message_writes` while deciding whether to start a run.
    pub(super) fn acquire_run_locked(
        &self,
        kind: OperationKind,
    ) -> HarnessResult<(String, CancellationToken, Arc<tokio::sync::Notify>)> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        if let Some(active) = &inner.active_run {
            return Err(HarnessError::lane_busy(
                self.lane.clone(),
                active.run_id.clone(),
                active.kind,
                format!(
                    "Lane {} already has an active {} operation",
                    self.lane,
                    active.kind.as_str()
                ),
            ));
        }
        // Clear a request left over from an *idle* call. The documented contract
        // is that `StopRound` on an idle lane is a no-op, and without this the
        // flag would be consumed by the next run's first turn boundary — i.e.
        // the next prompt would stop after one turn as if the user had asked.
        //
        // This has to happen *here*, while `message_writes` and `inner` are
        // both held and before `active_run` becomes visible: once the run is
        // advertised, a caller may legitimately issue `StopRound` for it, and a
        // reset that lands afterwards would erase exactly that request.
        self.stop_round
            .store(false, std::sync::atomic::Ordering::SeqCst);

        let run_id = self.session.id_generator().next();
        let signal = CancellationToken::new();
        let idle = Arc::new(tokio::sync::Notify::new());
        inner.active_run = Some(ActiveRun {
            finishing: false,
            recovering: true,
            run_id: run_id.clone(),
            lane: self.lane.clone(),
            signal: signal.clone(),
            children: self.child_scope.lock().unwrap().child_token(),
            idle: Arc::clone(&idle),
            kind,
        });
        Ok((run_id, signal, idle))
    }

    /// Release the active-run guard and notify idle waiters.
    pub(super) fn release_run(&self, run_id: &str) {
        let idle = {
            let mut inner = self.inner.lock().unwrap();
            if inner
                .active_run
                .as_ref()
                .is_some_and(|run| run.run_id == run_id)
            {
                inner.active_run.take().map(|a| {
                    // Every admitted run owns its tools, including a root whose
                    // caller drops the foreground future. The loop drops owned
                    // execute futures before this lease releases admission.
                    a.signal.cancel();
                    a.children.cancel();
                    a.idle
                })
            } else {
                None
            }
        };
        if let Some(idle) = idle {
            idle.notify_waiters();
        }
    }

    /// Enqueue a message into a steering/follow-up queue, **requiring an active run**.
    ///
    /// This implementation is now **unused** after aligning with upstream's
    /// design: `steer()` and `follow_up()` now enqueue unconditionally,
    /// mirroring the TS Agent class and avoiding the race between `activeRun`
    /// clearing and the TUI status check. The function is kept for reference
    /// and for potential future queue kinds that may need the active-run guard.
    #[allow(dead_code)]
    /// Provisioned JSON for an entry — the shape a queue record stores as its
    /// `target`. Built through the reducer's own helper so the recorded intent
    /// and the eventual commit cannot drift.
    pub(super) fn provisioned_target(entry: &ProvisionedEntry) -> JsonValue {
        let placeholder = crate::session::types::provisioned_into_entry(entry.clone(), 0, None, 0);
        crate::session::reducer::entry_provisioned_json(&placeholder)
    }

    /// Recover the queued message from a recorded `target`.
    ///
    /// The target is the entry's flat JSON minus the storage-assigned fields, so
    /// those three are put back with placeholders before deserializing.
    pub(super) fn message_from_target(target: &JsonValue) -> Option<AgentMessage> {
        let mut object = target.as_object()?.clone();
        object.insert("seq".to_string(), JsonValue::from(0));
        object.insert("parentId".to_string(), JsonValue::Null);
        object.insert("timestamp".to_string(), JsonValue::from(0));
        let entry: Entry = serde_json::from_value(JsonValue::Object(object)).ok()?;
        match crate::session::types::provisioned_from_entry(&entry).kind {
            ProvisionedKind::Message { message, .. } => Some(message),
            _ => None,
        }
    }

    /// The entry id a queue record's `target` names.
    pub(super) fn target_entry_id(target: &JsonValue) -> Option<&str> {
        target.get("id").and_then(|value| value.as_str())
    }

    /// Bind manual skill reads to the host's execution environment (including
    /// remote/read routing). Sealed resources use their validated snapshot instead.
    /// No local filesystem fallback is used. Lane handles share this binding;
    /// independent child harnesses must inherit it explicitly.
    pub fn set_skill_execution_env(&self, env: Arc<dyn evo_tools::ExecutionEnv>) {
        self.inner.lock().unwrap().skill_execution_env = Some(env);
    }

    pub(super) async fn expand_skill_input(
        &self,
        mut message: AgentMessage,
        signal: Option<&CancellationToken>,
    ) -> AgentMessage {
        let AgentMessage::User(user) = &mut message else {
            return message;
        };
        // A command belongs to the whole user input, not arbitrary substrings
        // or later text blocks. Keep images and all other blocks untouched.
        let text = match &mut user.content {
            UserContent::Text(text) => Some(text),
            UserContent::Blocks(blocks) => blocks.iter_mut().find_map(|block| match block {
                Content::Text(text) => Some(&mut text.text),
                _ => None,
            }),
        };
        let Some(text) = text else { return message };
        // `/skill:name args`, or `/name args` when `name` is a known
        // skill (or command), else a prompt template.
        let explicit = parse_skill_command(text);
        let Some((name, args)) = explicit.or_else(|| crate::skills::parse_slash_command(text))
        else {
            return message;
        };
        let (skill, template, env, exact_resources) = {
            let inner = self.inner.lock().unwrap();
            let skills = inner.resources.skills.as_deref().unwrap_or(&[]);
            let skill = skills
                .iter()
                .find(|skill| skill.name == name)
                .or_else(|| {
                    // A bare name finds a namespaced one (`/deploy` finds
                    // `tools:deploy`) when it is the only match.
                    if explicit.is_some() || name.contains(':') {
                        return None;
                    }
                    let mut found = skills.iter().filter(|skill| {
                        skill
                            .name
                            .rsplit_once(':')
                            .is_some_and(|(_, last)| last == name)
                    });
                    match (found.next(), found.next()) {
                        (Some(one), None) => Some(one),
                        _ => None,
                    }
                })
                .cloned();
            let template = if skill.is_none() && explicit.is_none() {
                inner
                    .resources
                    .prompt_templates
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .find(|template| template.name == name)
                    .cloned()
            } else {
                None
            };
            (
                skill,
                template,
                inner.skill_execution_env.clone(),
                inner.exact_resources,
            )
        };
        if let Some(template) = template {
            let parts = crate::prompt_templates::parse_command_args(args);
            *text = crate::prompt_templates::format_prompt_template_invocation(&template, &parts);
            return message;
        }
        let Some(skill) = skill else { return message };
        if exact_resources {
            // Exact startup selection validated and pinned this body. Rereading
            // here would bypass its hash/lease checks and restart-only contract.
            *text = crate::skills::format_skill_with_arguments(&skill, args);
            return message;
        }
        let Some(env) = env else {
            tracing::warn!(path = %skill.file_path, event = "skill_expansion",
                "Cannot expand skill command without an execution environment");
            return message;
        };
        match env
            .read_text_file(&skill.file_path, signal)
            .await
            .map_err(|error| error.to_string())
            .and_then(|source| format_skill_command(&skill, &source, args))
        {
            Ok(expanded) => *text = expanded,
            Err(error) => tracing::warn!(path = %skill.file_path, event = "skill_expansion",
                error = %error, "Could not expand skill command"),
        }
        message
    }

    /// Enqueue a message and record the intent durably.
    ///
    /// The record is what lets a queued message survive a crash: the in-memory
    /// queue is rebuilt from these records on the next start. Without it the
    /// queue is purely process-local, so a steer typed while the agent works is
    /// simply lost.
    pub(super) async fn enqueue_message(
        &self,
        message: AgentMessage,
        kind: QueueKind,
    ) -> HarnessResult<QueueResult> {
        let message = self.expand_skill_input(message, None).await;
        let gate = self.message_writes.clone().lock_owned().await;
        self.enqueue_message_locked(message, kind, gate).await
    }

    /// Publish to the in-memory queue only after the durable enqueue succeeds.
    /// Caller holds `message_writes`, shared with queue drains.
    pub(super) async fn enqueue_message_locked(
        &self,
        message: AgentMessage,
        kind: QueueKind,
        gate: tokio::sync::OwnedMutexGuard<()>,
    ) -> HarnessResult<QueueResult> {
        let harness = self.clone();
        tokio::spawn(async move {
            let _gate = gate;
            let (entry_id, queue) = {
                let inner = harness.inner.lock().unwrap();
                if inner.closed {
                    return Err(HarnessError::closed());
                }
                let queue = match kind {
                    QueueKind::Steer => Arc::clone(&inner.steering_queue),
                    QueueKind::FollowUp => Arc::clone(&inner.follow_up_queue),
                    QueueKind::NextRun => Arc::clone(&inner.next_run_queue),
                    QueueKind::Context => unreachable!("context appends use the boundary writer"),
                };
                (harness.session.id_generator().next(), queue)
            };
            harness
                .write_queue_enqueued(kind, &entry_id, &message)
                .await?;
            queue.lock().unwrap().pending.push_back(QueuedMessage {
                entry_id: entry_id.clone(),
                lane: harness.lane.clone(),
                message,
            });
            Ok(QueueResult { entry_id })
        })
        .await
        .map_err(|error| HarnessError::io(format!("queue enqueue task failed: {error}")))?
    }

    /// Record that `entry_id` is queued.
    pub(super) async fn write_queue_enqueued(
        &self,
        kind: QueueKind,
        entry_id: &str,
        message: &AgentMessage,
    ) -> HarnessResult<()> {
        let target = Self::provisioned_target(&ProvisionedEntry {
            id: entry_id.to_string(),
            kind: ProvisionedKind::Message {
                message: message.clone(),
                terminate: None,
            },
        });
        self.session
            .append_record(LaneRecord::QueueEnqueued(QueueEnqueuedRecord {
                base: self.record_base(),
                queue: kind,
                // Queue acceptance belongs to the lane. It can precede the
                // operation's durable start or survive its completion.
                run_id: None,
                target,
            }))
            .await
            .map_err(session_to_harness_err)?;
        Ok(())
    }

    /// Find one pending enqueue in this lane; do not hide storage failures.
    pub(super) async fn find_enqueue(
        &self,
        entry_id: &str,
    ) -> HarnessResult<Option<QueueEnqueuedRecord>> {
        let records = self
            .session
            .find_records(&RecordQuery {
                lane: Some(self.lane.clone()),
                record_type: Some("queue_enqueued"),
                target_entry_id: Some(entry_id.to_owned()),
                pending_queue_only: true,
                limit: Some(1),
                ..Default::default()
            })
            .await
            .map_err(session_to_harness_err)?;
        Ok(records.into_iter().find_map(|record| match record {
            LaneRecord::QueueEnqueued(enqueued) => Some(enqueued),
            _ => None,
        }))
    }

    /// Take every queued item for this lane the way the loop's injection
    /// callbacks need: record the consumption, and hand the reserved entry id to
    /// the settle observer so the injected message is committed when it settles
    /// rather than surviving only until the run ends.
    pub(super) async fn drain_injected(
        &self,
        queue: SharedMessageQueue,
        settle: &Arc<crate::settle::SettleState>,
    ) -> Vec<AgentMessage> {
        let _gate = self.message_writes.lock().await;
        let reservation = QueueReservation::reserve(queue, &self.lane, false);
        let mut messages = Vec::with_capacity(reservation.items.len());
        for item in &reservation.items {
            settle.push_injected(item.entry_id.clone(), item.message.clone());
            messages.push(item.message.clone());
        }
        settle.hold_injected_reservation(reservation);
        messages
    }
}
