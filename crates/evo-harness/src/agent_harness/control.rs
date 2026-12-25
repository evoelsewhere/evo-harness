//! Driving and aborting runs, deferred resumes, and the harness-level config accessors and reload setters.

use super::*;

impl AgentHarness {
    /// `requestAbort(runId)` — abort the named run when it is the active one.
    /// Returns `true` when the abort was delivered. Mirrors the TS runtime
    /// `requestAbort`.
    pub async fn request_abort(&self, run_id: &str) -> HarnessResult<bool> {
        let matches_active = {
            let inner = self.inner.lock().unwrap();
            inner
                .active_run
                .as_ref()
                .map(|a| a.run_id == run_id)
                .unwrap_or(false)
        };
        if !matches_active {
            return Ok(false);
        }
        AgentLane::abort(self).await?;
        Ok(true)
    }

    /// `drive(operationId)` — drive a parked deferred operation to its next
    /// disposition. When no suspended operation matches, reports
    /// [`DriveOutcome::Idle`]. Mirrors the TS runtime `drive` step.
    pub async fn drive(&self, operation_id: &str) -> HarnessResult<DriveResult> {
        let Some(deferred) = self.find_deferred_handle(operation_id).await? else {
            return Ok(DriveResult {
                operation_id: operation_id.to_string(),
                outcome: DriveOutcome::Idle,
            });
        };
        let result = self.resume_deferred(deferred).await?;
        Ok(DriveResult {
            operation_id: operation_id.to_string(),
            outcome: match result.outcome {
                HarnessRunOutcome::Suspended { deferred, .. } => DriveOutcome::Suspended(deferred),
                _ => DriveOutcome::Completed(Box::new(result)),
            },
        })
    }

    /// `resume(suspendedId)` — resume a parked deferred operation.
    /// `suspended_id` is either the deferred handle id or the entry id of the
    /// suspended assistant message. Mirrors the TS `resume` operation.
    pub async fn resume(&self, suspended_id: &str) -> HarnessResult<RunResult> {
        let Some(deferred) = self.find_deferred_handle(suspended_id).await? else {
            return Err(HarnessError::NothingToResume {
                lane: self.lane.clone(),
                message: format!("no suspended operation matches '{suspended_id}'"),
            });
        };
        self.resume_deferred(deferred).await
    }

    // -- internal helpers for the surface above ------------------------------

    pub(super) fn active_operation_snapshot(&self) -> Option<ActiveOperationSnapshot> {
        let inner = self.inner.lock().unwrap();
        inner.active_run.as_ref().map(|a| ActiveOperationSnapshot {
            run_id: a.run_id.clone(),
            lane: a.lane.clone(),
            kind: a.kind,
        })
    }

    pub(super) async fn lane_labels(
        &self,
        view: &Arc<dyn SessionTree>,
    ) -> std::collections::BTreeMap<String, String> {
        let mut labels = std::collections::BTreeMap::new();
        if let Ok(entries) = view
            .find_entries(&EntryQuery {
                order: Some(EntryOrder::OldestFirst),
                ..Default::default()
            })
            .await
        {
            for entry in entries {
                if let Ok(Some(label)) = view.get_label(entry.id()).await {
                    labels.insert(entry.id().to_string(), label);
                }
            }
        }
        labels
    }

    /// Find a parked deferred handle by deferred-id or by the entry id of the
    /// suspended assistant message that carries it.
    pub(super) async fn find_deferred_handle(
        &self,
        suspended_id: &str,
    ) -> HarnessResult<Option<DeferredHandle>> {
        // Only the current branch's latest assistant may still be parked.
        // Historical handles must not poll again after a terminal answer (or
        // after a newer handle supersedes them).
        let entries = self
            .view()
            .find_entries_on_branch(
                &EntryQuery {
                    entry_type: Some("message"),
                    order: Some(EntryOrder::NewestFirst),
                    ..Default::default()
                },
                &BranchBounds::default(),
            )
            .await
            .map_err(session_to_harness_err)?;
        for entry in entries {
            let Entry::Message(me) = &entry else {
                continue;
            };
            let AgentMessage::Assistant(a) = &me.message else {
                continue;
            };
            if a.stop_reason != StopReason::Deferred {
                return Ok(None);
            }
            let Some(deferred) = &a.deferred else {
                return Ok(None);
            };
            return Ok((deferred.id == suspended_id || entry.id() == suspended_id)
                .then(|| deferred.clone()));
        }
        Ok(None)
    }

    /// Drive a reconstructed deferred handle to a terminal outcome. Kept
    /// separate so `drive`/`resume` share one path.
    ///
    /// Mirrors upstream's `readDeferredSourceHandle` + `publishResponse`: poll
    /// the provider, record what it returned, and then either stay suspended (the
    /// provider handed back another handle) or carry on with the run. "Carry on"
    /// means the whole reason this is not a plain continuation: a polled assistant
    /// message arrives from outside the loop, so its tool calls have **not** been
    /// executed, and the next provider request would be rejected while they are
    /// unanswered — hence the run is entered *from that assistant*.
    pub(super) async fn resume_deferred(
        &self,
        deferred: DeferredHandle,
    ) -> HarnessResult<RunResult> {
        let snap = self.snapshot_config()?;
        let provider = snap
            .models
            .iter()
            .find(|provider| provider.id() == deferred.provider)
            .cloned()
            .ok_or_else(|| {
                HarnessError::agent(format!(
                    "no provider '{}' is registered for the deferred handle the run parked on",
                    deferred.provider
                ))
            })?;
        let Some(capability) = provider.deferred() else {
            // Not silently "finished": a provider that cannot poll cannot answer,
            // and pretending otherwise would record a result nobody produced.
            return Err(HarnessError::not_implemented(
                "resume_deferred: this provider has no long-poll continuation",
            ));
        };
        let model = provider
            .models()
            .iter()
            .find(|model| model.id == deferred.model_id)
            .cloned()
            .unwrap_or_else(|| snap.model.clone());

        // Polling owns the same admission/settlement lease as a normal run.
        // Retain the parked operation's identity instead of inventing a second
        // terminal run ID when its final answer arrives.
        let gate = self.message_writes.lock().await;
        if self.find_deferred_handle(&deferred.id).await?.is_none() {
            return Err(HarnessError::NothingToResume {
                lane: self.lane.clone(),
                message: "the deferred handle is no longer current".into(),
            });
        }
        let parked_run_id = self
            .session
            .find_open_operations(&self.lane, Some(1))
            .await
            .map_err(session_to_harness_err)?
            .first()
            .map(|operation| operation.base.id.clone());
        let (admitted_id, signal, _idle) = self.acquire_run_locked(OperationKind::Run)?;
        let run_id = parked_run_id.clone().unwrap_or(admitted_id);
        if let Some(active) = self.inner.lock().unwrap().active_run.as_mut() {
            active.run_id = run_id.clone();
            active.recovering = false;
        }
        let _run_lease = ActiveRunLease {
            harness: self,
            run_id: run_id.clone(),
        };
        drop(gate);
        if parked_run_id.is_none() {
            // Public session APIs can import a deferred message without its
            // original operation. Establish terminal proof before settling it.
            self.write_operation_started(
                &run_id,
                self.get_tip_id().await?,
                OperationIntent::Run {
                    original_prompt: Vec::new(),
                    initial_messages: Vec::new(),
                    system_prompt_override: None,
                    resume_data: None,
                },
            )
            .await?;
        }
        let mut options = self.deferred_stream_options(&snap);
        options.signal = signal;

        let message = capability
            .stream_deferred(&model, &deferred, &options)
            .await
            .result()
            .await
            .map_err(|error| {
                HarnessError::agent(format!("the deferred poll produced no message: {error}"))
            })?;

        // Record the polled message: it is real history (the model wrote it), and
        // a *new* handle it carries has to be discoverable, which is what
        // `find_deferred_handle` reads.
        let entry_id = self.next_entry_id();
        self.append_provisioned(ProvisionedEntry {
            id: entry_id.clone(),
            kind: ProvisionedKind::Message {
                message: AgentMessage::Assistant(Box::new(message.clone())),
                terminate: None,
            },
        })
        .await?;
        let leaf_id = self
            .session
            .view(&self.lane)
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)?
            .unwrap_or_else(|| entry_id.clone());

        // Still not ready: stay suspended. The operation stays open, so the next
        // start (or the next `drive`) polls the new handle in turn.
        if message.stop_reason == StopReason::Deferred {
            return Ok(RunResult {
                run_id,
                outcome: HarnessRunOutcome::Suspended {
                    leaf_id,
                    final_entry_id: entry_id,
                    deferred: message.deferred.clone().unwrap_or(deferred),
                },
            });
        }

        // Anything left to do? A polled message that carries tool calls needs them
        // executed before the next provider request.
        let has_tool_calls = message
            .content
            .iter()
            .any(|block| matches!(block, Content::ToolCall(_)));
        if has_tool_calls && !matches!(message.stop_reason, StopReason::Error | StopReason::Aborted)
        {
            self.write_operation_finished(&run_id, OperationOutcome::Completed, None)
                .await?;
            // The continuation owns a new native operation and performs the
            // logical run's one final RunEnd after its tools/results settle.
            return self.run_core_from_assistant(&run_id).await;
        }

        let mut outcome = Self::derive_outcome(
            &[AgentMessage::Assistant(Box::new(message))],
            Some(leaf_id),
            Some(entry_id),
        );
        self.finish_run_result(&run_id, &mut outcome).await?;
        Ok(RunResult { run_id, outcome })
    }

    /// The options a deferred poll runs with. Built from the harness snapshot so a
    /// poll sees the same timeout/thinking settings as an ordinary request.
    /// The caller replaces the fresh default token with its admitted run token.
    pub(super) fn deferred_stream_options(
        &self,
        snap: &ConfigSnapshot,
    ) -> evo_ai::SimpleStreamOptions {
        evo_ai::SimpleStreamOptions {
            timeout: snap.stream_options.timeout,
            stream_idle_timeout: snap.stream_options.stream_idle_timeout,
            session_id: None,
            signal: CancellationToken::new(),
            reasoning: match snap.thinking_level {
                ThinkingLevel::Off => None,
                other => Some(other),
            },
            ..Default::default()
        }
    }

    // -- harness-level config accessors (TS `AgentHarness` class surface, not
    //    on the `AgentLane` interface). Defensive-copy: setters Clone/move in,
    //    getters return clones. ---------------------------------------------

    /// `getTools()`. Mirrors TS `AgentHarness.getTools` — returns a defensive
    /// clone of the tool registry.
    pub async fn get_tools(&self) -> HarnessResult<Vec<HarnessTool>> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(inner.tools.clone())
    }

    /// Seal the host's exact startup selection. Empty means no tools. Resource
    /// mutations require a restart; the legacy defaults are unchanged until sealed.
    pub fn seal_resources(&self, active: Vec<String>) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.exact_resources {
            return Err(HarnessError::io("exact resources already sealed"));
        }
        for name in &active {
            if !inner.tools.iter().any(|t| t.tool.schema().name == *name) {
                return Err(HarnessError::io(format!("unknown selected tool: {name}")));
            }
        }
        inner.active_tool_names = active;
        inner.exact_resources = true;
        Ok(())
    }

    pub fn has_exact_resources(&self) -> bool {
        self.inner.lock().unwrap().exact_resources
    }

    /// `setTools(tools, activeNames?)`. Mirrors TS `AgentHarness.setTools` —
    /// replaces the registry and (when `active_names` is `None`) resets
    /// `active_tool_names` to every tool's schema name. Inputs are moved in
    /// (Rust ownership already isolates them from the caller).
    pub async fn set_tools(
        &self,
        tools: Vec<HarnessTool>,
        active_names: Option<Vec<String>>,
    ) -> HarnessResult<()> {
        self.set_tools_for(
            tools,
            active_names,
            crate::prompt_prefix::PrefixChange::Tools,
        )
        .await
    }

    /// [`Self::set_tools`] saying why the tools changed: every reason but a
    /// reload is a prompt prefix boundary (docs/features/prompt-cache/spec.md,
    /// FR-2, FR-4).
    pub async fn set_tools_for(
        &self,
        tools: Vec<HarnessTool>,
        active_names: Option<Vec<String>>,
        change: crate::prompt_prefix::PrefixChange,
    ) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        if inner.exact_resources {
            return Err(HarnessError::io(
                "exact resources are restart-required; tool registry mutation unsupported",
            ));
        }
        let active = active_names
            .unwrap_or_else(|| tools.iter().map(|t| t.tool.schema().name.clone()).collect());
        let before = offered_tools(&inner.tools, &inner.active_tool_names);
        inner.tools = tools;
        inner.active_tool_names = active;
        if offered_tools(&inner.tools, &inner.active_tool_names) != before {
            inner.prefix.lock().unwrap().mark_change(change);
        }
        Ok(())
    }

    /// `close()`. Mirrors TS `AgentHarness.close` — flips the closed flag so
    /// every subsequent operation rejects with [`HarnessError::Closed`]. An
    /// in-flight run is not interrupted (its guard holds its own signal); the
    /// flag gates new operations.
    pub async fn close(&self) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        inner.closed = true;
        self.child_scope.lock().unwrap().cancel();
        Ok(())
    }

    /// Swap the harness's durable session facade (TUI `/session` hot-switch).
    /// `run_core` re-reads the session on every run (branch path, leaf id,
    /// context build), so replacing `inner.session` makes the next run
    /// continue in the new session file — no harness rebuild, no lane/event
    /// wiring churn. Abort and wait for any in-flight operation before switching;
    /// otherwise this rejects with `LaneBusy` and leaves the old session intact.
    pub async fn set_session(&self, session: Session) -> HarnessResult<()> {
        let _gate = self.message_writes.lock().await;
        {
            let inner = self.inner.lock().unwrap();
            if inner.closed {
                return Err(HarnessError::closed());
            }
            if inner.exact_resources {
                return Err(HarnessError::io(
                    "exact resource session switching unsupported; restart required",
                ));
            }
            if let Some(active) = &inner.active_run {
                return Err(HarnessError::lane_busy(
                    self.lane.clone(),
                    active.run_id.clone(),
                    active.kind,
                    "Wait for the active operation to finish before switching sessions",
                ));
            }
        }
        // Prepare everything against a pinned target before publishing the swap.
        // A failed read must leave the old session and its queues untouched.
        let target = session.pin(Arc::clone(self.session.id_generator()));
        let lanes = target.get_lanes().await.map_err(session_to_harness_err)?;
        if !lanes.iter().any(|lane| lane.lane == self.lane) {
            return Err(HarnessError::io(
                "Target session does not contain the bound lane",
            ));
        }
        target
            .prune_completed_progress()
            .await
            .map_err(session_to_harness_err)?;
        let mut rebuilt = Vec::new();
        for lane in lanes {
            rebuilt.extend(Self::rebuild_queues(&target, &lane.lane).await?);
        }
        let mut inner = self.inner.lock().unwrap();
        // Keep the queue handles: existing lane handles share these Arcs.
        if inner.closed {
            return Err(HarnessError::closed());
        }
        inner.steering_queue.lock().unwrap().pending.clear();
        inner.follow_up_queue.lock().unwrap().pending.clear();
        inner.next_run_queue.lock().unwrap().pending.clear();
        inner.pending_context_lanes.clear();
        inner.pending_resume = None;
        // Another conversation: its prompt prefix starts afresh
        // (docs/features/prompt-cache/spec.md, FR-2).
        *inner.prefix.lock().unwrap() = Default::default();
        for (kind, item) in rebuilt {
            let queue = match kind {
                QueueKind::Steer => &inner.steering_queue,
                QueueKind::FollowUp => &inner.follow_up_queue,
                QueueKind::NextRun => &inner.next_run_queue,
                QueueKind::Context => {
                    inner.pending_context_lanes.insert(item.lane);
                    continue;
                }
            };
            queue.lock().unwrap().pending.push_back(item);
        }
        // Retire children of the old session, but permit new children after the swap.
        {
            let mut scope = self.child_scope.lock().unwrap();
            scope.cancel();
            *scope = CancellationToken::new();
        }
        self.session.rebind_to(&target);
        Ok(())
    }

    /// `getResources()`. Mirrors TS `AgentHarness.getResources`
    /// (`agent-harness.ts:460-464`) — returns a defensive clone of the
    /// resources (skills + prompt-templates) the harness was built with.
    /// Callers (e.g. the interactive TUI's `/`-autocomplete, which lists
    /// prompt-template names alongside built-in slash commands) read the
    /// discovered set through this accessor without touching the lock-held
    /// inner directly.
    pub async fn get_resources(&self) -> HarnessResult<AgentHarnessResources> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(inner.resources.clone())
    }

    /// `getSystemPrompt()`. Mirrors TS `AgentHarness.getSystemPrompt` — a
    /// defensive clone of the composed base system prompt the harness was built
    /// with (base + append + context; the `<available_skills>` listing is added
    /// at run time from the resource skills, so this returns the *base* prompt
    /// the plugin's `runtime_action(GetSystemPrompt)` sees). B5a: backs the
    /// [`evo_extensions::RuntimeActionHost::get_system_prompt`] action.
    pub async fn get_system_prompt(&self) -> HarnessResult<Option<String>> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(inner.system_prompt.clone())
    }

    // ---- B5d: reload mutation setters -------------------------------------
    //
    // `/reload` re-runs skill/prompt/context/SYSTEM discovery and must push the
    // rebuilt state into a *live* harness without rebuilding it (rebuilding
    // would tear down the session/lane/event wiring). These setters mirror
    // `set_tools`/`set_session`: take the lock, reject if closed, assign, drop.
    // The next `run_core` snapshots the new values via `snapshot_config`, so a
    // mutation here takes effect on the NEXT run — exactly the contract evo's
    // `/reload` offers (in-flight runs finish on the old config; the reloaded
    // resources apply to the subsequent turn).
    //
    // All five are `pub async` (uniform with the existing setters) even though
    // the bodies are sync; the `async` keeps the call sites uniform with
    // `set_tools`/`set_session` and leaves room for future emission (e.g. a
    // `ResourcesChanged` harness event) without an API break.

    /// `setSystemPrompt(prompt)`. Replace the composed base system prompt the
    /// harness was built with. B5d `/reload` calls this after recomposing
    /// (base + context + append); the next run's `snapshot_config` picks it up.
    pub async fn set_system_prompt(&self, prompt: Option<String>) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        if inner.exact_resources {
            return Err(HarnessError::io("exact resources are restart-required"));
        }
        inner.system_prompt = prompt;
        inner.prompt_parts = None;
        Ok(())
    }

    /// [`Self::set_system_prompt`] with the prompt's named parts, so a change
    /// to one part between boundaries reaches the agent as an update note
    /// instead of a new prefix (docs/features/prompt-cache/spec.md, FR-3).
    /// `prompt` is what the parts compose to.
    pub async fn set_system_prompt_parts(
        &self,
        prompt: Option<String>,
        parts: Vec<crate::prompt_prefix::PromptPart>,
    ) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        if inner.exact_resources {
            return Err(HarnessError::io("exact resources are restart-required"));
        }
        inner.system_prompt = prompt;
        inner.prompt_parts = Some(parts);
        Ok(())
    }

    /// The agent already knows the part `key` now reads `text`: its own tool
    /// call changed it, so no update note follows (prompt-cache A-7).
    pub fn acknowledge_prompt_part(&self, key: &str, text: &str) {
        let prefix = self.inner.lock().unwrap().prefix.clone();
        prefix.lock().unwrap().acknowledge(key, text);
    }

    /// Tell `observer` about every response with its request's prefix
    /// (prompt-cache FR-6). Child harnesses inherit it.
    pub fn set_prefix_observer(
        &self,
        observer: Option<Arc<dyn crate::prompt_prefix::PrefixObserver>>,
    ) {
        self.inner.lock().unwrap().prefix_observer = observer;
    }

    /// Wait for `before` ahead of every compaction of this session and of its
    /// child harnesses.
    pub fn set_before_compaction(&self, before: Option<BeforeCompaction>) {
        self.inner.lock().unwrap().before_compaction = before;
    }

    pub(super) async fn before_compaction(&self, manual: bool, signal: &CancellationToken) {
        let before = self.inner.lock().unwrap().before_compaction.clone();
        if let Some(before) = before {
            before(manual, signal.clone()).await;
        }
    }

    /// Replace the compaction settings. A run in progress keeps the ones it
    /// started with; the next run's `snapshot_config` picks these up.
    pub fn set_compaction(&self, compaction: crate::types::CompactionSettings) {
        self.inner.lock().unwrap().compaction = compaction;
    }

    /// Use the model maker's own web tools from the next request
    /// (web-search-and-fetch FR-11).
    pub fn set_native_web(&self, on: bool) {
        self.inner.lock().unwrap().stream_options.native_web = Some(on);
    }

    /// `setResources(resources)`. Replace the skills + prompt-templates the
    /// harness advertises (TUI `/context` listing, `<available_skills>` gate).
    pub async fn set_resources(&self, resources: AgentHarnessResources) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        if inner.exact_resources {
            return Err(HarnessError::io("exact resources are restart-required"));
        }
        inner.resources = resources;
        Ok(())
    }
    /// `setAgentEmitter(emitter)`. Replace the emitter override (B3a's
    /// `ExtensionEmitter` fans `AgentEvent`s to plugin `on()` handlers). On
    /// `/reload` the old emitter is dropped (unsubscribing from the broadcast)
    /// and a fresh one over the reloaded registry takes its place.
    pub async fn set_agent_emitter(
        &self,
        emitter: Option<Arc<dyn AgentEmitter>>,
    ) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        inner.agent_emitter = emitter;
        Ok(())
    }

    /// `setModels(models)`. Replace the provider registry. B5d `/reload`
    /// rebuilds `vec![gateway] + PluggableProvider::from_session(&new_session)`
    /// and installs it here so the next run resolves provider plugins from the
    /// reloaded registry (the old `ActionBridge`/`ExtensionSession` are
    /// invalidated; their `PluggableProvider`s reject calls via the staleness
    /// guard).
    /// A token on the session-lifetime scope: cancelled when the harness
    /// closes or switches session, not when a run ends. For work that
    /// outlives the run that started it (a background subagent).
    pub fn session_scope_token(&self) -> CancellationToken {
        self.child_scope.lock().unwrap().child_token()
    }

    /// Whether a run is in progress on this harness.
    pub fn has_active_run(&self) -> bool {
        self.inner.lock().unwrap().active_run.is_some()
    }

    /// Every model the harness's providers offer (for picking a child's model).
    pub fn available_models(&self) -> Vec<Model> {
        let inner = self.inner.lock().unwrap();
        inner
            .models
            .iter()
            .flat_map(|provider| provider.models().iter().cloned())
            .collect()
    }

    pub async fn set_models(&self, models: Vec<Arc<dyn AiProvider>>) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        inner.models = models;
        Ok(())
    }

    /// `setProviderHooks(hooks)`. Replace the per-call provider hooks (B4's
    /// `ExtensionProviderHooks` fires `before_request`/`after_response` inside
    /// the `StreamFn` closure). `/reload` builds a fresh hooks adapter over the
    /// reloaded registry snapshot.
    pub async fn set_provider_hooks(
        &self,
        hooks: Option<Arc<dyn evo_ai::ProviderHooks>>,
    ) -> HarnessResult<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        inner.provider_hooks = hooks;
        Ok(())
    }
}
