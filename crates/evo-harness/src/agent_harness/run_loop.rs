//! The run loop: admission, the agent loop over the branch, outcome mapping and compaction.

use super::*;

impl AgentHarness {
    /// The core run loop shared by all prompt overloads + skill + template.
    pub(super) async fn run_core(&self, prompts: Vec<AgentMessage>) -> HarnessResult<RunResult> {
        // Image preparation is part of the admitted run: RPC cancellation must
        // find an active signal and await this future, not detach its blocking
        // decoder by dropping a pre-admission prompt. Bridge the lease through
        // preparation; the admitted loop installs its own run-ID-checked lease.
        let admission = self.acquire_run(OperationKind::Run).await?;
        let _preparation_lease = ActiveRunLease {
            harness: self,
            run_id: admission.0.clone(),
        };
        let mut normalized = Vec::with_capacity(prompts.len());
        for prompt in prompts {
            if admission.1.is_cancelled() {
                return Err(HarnessError::agent(
                    "Operation aborted during image preparation",
                ));
            }
            let prompt = self.expand_skill_input(prompt, Some(&admission.1)).await;
            normalized.push(normalize_user_images(prompt).await?);
        }
        // Await an already-started decoder even on abort, but never persist or
        // call the model after preparation observes cancellation.
        if admission.1.is_cancelled() {
            return Err(HarnessError::agent(
                "Operation aborted during image preparation",
            ));
        }
        self.run_core_with_admission(normalized, false, admission, None)
            .await
    }

    /// Continue a run from the assistant message at the branch tip.
    ///
    /// The deferred case: that message came from a poll, so its tool calls have
    /// not run. Entering the loop *from* it executes them before the next
    /// provider request instead of sending unanswered tool calls.
    pub(super) async fn run_core_from_assistant(
        &self,
        parked_run_id: &str,
    ) -> HarnessResult<RunResult> {
        let admission = {
            let _gate = self.message_writes.lock().await;
            // Transfer admission atomically: another prompt must not get
            // between the polled assistant and its unanswered tool calls.
            self.release_run(parked_run_id);
            self.acquire_run_locked(OperationKind::Run)?
        };
        self.run_core_with_admission(Vec::new(), true, admission, None)
            .await
    }

    pub(super) async fn run_core_with_admission(
        &self,
        prompts: Vec<AgentMessage>,
        from_assistant: bool,
        admission: (String, CancellationToken, Arc<tokio::sync::Notify>),
        resume: Option<PendingResume>,
    ) -> HarnessResult<RunResult> {
        let scope = self.inner.lock().unwrap().execution_scope.clone();
        let run = self.run_admitted_inner(prompts, from_assistant, admission, resume);
        match scope {
            Some(scope) => scope.run(run).await,
            None => run.await,
        }
    }

    pub(super) async fn run_admitted_inner(
        &self,
        prompts: Vec<AgentMessage>,
        from_assistant: bool,
        admission: (String, CancellationToken, Arc<tokio::sync::Notify>),
        resume: Option<PendingResume>,
    ) -> HarnessResult<RunResult> {
        let (run_id, signal, _idle) = admission;
        let _run_lease = ActiveRunLease {
            harness: self,
            run_id: run_id.clone(),
        };

        // `nextRun` messages are consumed when a new run starts, before the
        // caller's prompt. This matches evo's ordering and keeps them durable
        // through the normal prompt persistence path below.
        // Resuming an interrupted/deferred run is not an explicit next turn.
        let reservation = if prompts.is_empty() || from_assistant {
            None
        } else {
            Some(self.reserve_next_run().await)
        };
        let queued = reservation
            .as_ref()
            .map(|reservation| reservation.items.clone())
            .unwrap_or_default();
        let queued_ids: Vec<String> = queued.iter().map(|item| item.entry_id.clone()).collect();
        let prompts: Vec<AgentMessage> = queued
            .into_iter()
            .map(|item| item.message)
            .chain(prompts)
            .collect();
        // Recovery runs before the source leaf is snapshotted, so the salvaged
        // messages are part of the base history this run builds on.
        let recovery_tools = self.recovery_tools();
        // `true`: a run starting here retries through its own retry loop, so a
        // leftover failed attempt is settled the ordinary way.
        Self::finish_interrupted_operation(
            &self.session,
            &self.lane,
            &recovery_tools,
            &signal,
            true,
            Some(&self.write_failures),
        )
        .await?;

        // Recovery resolves interrupted calls before accepted context is added.
        let gate = self.message_writes.lock().await;
        if let Some(active) = self.inner.lock().unwrap().active_run.as_mut() {
            active.recovering = false;
        }
        let mut restored = if from_assistant {
            Vec::new()
        } else {
            self.flush_context_messages_locked().await?
        };
        // Parts of the system prompt that changed since the agent last saw
        // them reach it as hidden notes at the end of the conversation, so the
        // prefix stays as it was (docs/features/prompt-cache/spec.md, FR-3).
        if !from_assistant {
            restored.extend(self.append_prompt_updates().await?);
        }
        drop(gate);
        self.emit_appended_messages(restored).await;

        // Snapshot the source leaf (before persisting prompts) for the
        // operation_started record.
        let source_leaf = self
            .session
            .view(&self.lane)
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)?;

        // Emit RunStart.
        self.bus.emit(&HarnessEvent::RunStart(RunStartEvent {
            lane: self.lane.clone(),
            run_id: run_id.clone(),
        }));

        // Write operation_started.
        // A resumed run records the chain it belongs to. `resume_data` was an
        // unused placeholder until now; the attempt budget has to be durable,
        // because the crash that makes it matter also destroys every in-memory
        // counter that could have held it.
        let resume_data = resume.map(|pending| {
            let mut data = std::collections::BTreeMap::new();
            data.insert(
                "resumedFrom".to_string(),
                JsonValue::String(pending.chain_origin_run_id),
            );
            data.insert(
                "resumeAttempt".to_string(),
                JsonValue::from(pending.attempt + 1),
            );
            data
        });
        let intent = OperationIntent::Run {
            original_prompt: prompts.clone(),
            initial_messages: Vec::new(),
            system_prompt_override: None,
            resume_data,
        };
        let mut prompt_ids = Vec::with_capacity(prompts.len());
        let prompt_start = if let Some(first) = prompts.first() {
            let first_entry_id = queued_ids
                .first()
                .cloned()
                .unwrap_or_else(|| self.next_entry_id());
            self.append_operation_started_and_entry(
                &run_id,
                source_leaf.clone(),
                intent,
                ProvisionedEntry {
                    id: first_entry_id.clone(),
                    kind: ProvisionedKind::Message {
                        message: first.clone(),
                        terminate: None,
                    },
                },
            )
            .await
            .map_err(|error| {
                // The first user prompt rides the operation_started append, so
                // this is the normal prompt path's refused-write point — the
                // same "on screen but not saved" case `append_message` covers.
                // Without a recovery copy here the warning's /export advice is
                // hollow for the one write every conversation starts with.
                self.record_write_failure_message("a message you sent", &error.to_string());
                self.keep_unsaved_message("a message you sent", first.clone());
                error
            })?;
            prompt_ids.push(first_entry_id);
            1
        } else {
            self.write_operation_started(&run_id, source_leaf.clone(), intent)
                .await?;
            0
        };

        // Persist the remaining prompts (the user's input) BEFORE the run so
        // they're durable. The first prompt, when present, was committed with
        // operation_started above.
        for (index, msg) in prompts.iter().enumerate().skip(prompt_start) {
            let persisted = if let Some(entry_id) = queued_ids.get(index) {
                self.commit_reserved_prompt(ProvisionedEntry {
                    id: entry_id.clone(),
                    kind: ProvisionedKind::Message {
                        message: msg.clone(),
                        terminate: None,
                    },
                })
                .await
                .map(|entry| entry.base().id.clone())
            } else {
                self.view()
                    .append_message(msg.clone())
                    .await
                    .map_err(session_to_harness_err)
            };
            if let Ok(id) = &persisted {
                prompt_ids.push(id.clone());
            }
            if let Err(error) = persisted {
                // Same recovery contract as the first prompt: the text is on
                // screen, the write was refused, and /export must be able to
                // keep it. Each refused prompt gets its own copy so the export
                // shows the whole unsent turn, not just its first line.
                self.record_write_failure_message("a message you sent", &error.to_string());
                self.keep_unsaved_message("a message you sent", msg.clone());
                return Err(error);
            }
        }

        self.emit_appended_messages(
            prompt_ids
                .into_iter()
                .zip(prompts.iter().cloned())
                .take(queued_ids.len())
                .collect(),
        )
        .await;

        let snap = self.snapshot_config()?;
        let build_opts = Self::build_opts(&snap.entry_projectors, &snap.entry_transforms);
        if snap.models.is_empty() {
            let mut outcome = HarnessRunOutcome::Failed {
                leaf_id: String::new(),
                error: OperationError {
                    code: "no_provider".into(),
                    message: "No models/providers configured".into(),
                },
                final_entry_id: None,
                final_message: None,
            };
            self.finish_run_result(&run_id, &mut outcome).await?;
            return Ok(RunResult { run_id, outcome });
        }

        // Pre-run compaction evaluation; a context it built and kept is reused.
        let prebuilt_context = match self
            .pre_run_compaction(&snap, &build_opts, &run_id, &signal)
            .await?
        {
            Ok(context) => context,
            Err(mut outcome) => {
                self.finish_run_result(&run_id, &mut outcome).await?;
                return Ok(RunResult { run_id, outcome });
            }
        };

        let ctx = if let Some(ctx) = prebuilt_context {
            ctx
        } else if build_opts.entry_transforms.is_empty() && build_opts.entry_projectors.is_empty() {
            self.branch_context_default().await?
        } else {
            let path = self.branch_path_oldest_first().await?;
            build_session_context_owned(path, &build_opts)
        };
        // The lane's fixed system prompt (prompt-cache FR-1): today's
        // composition at a boundary, else the one the prefix was frozen with.
        let system_prompt = self.resolve_prefix(&snap, false).system;
        let tools = Self::active_tools(&snap.tools, &snap.active_tool_names);

        let mut agent_context = AgentContext {
            system_prompt,
            messages: ctx.messages,
            tools,
        };

        // Build the config.
        let custom_converter = snap.to_provider_messages.is_some();
        let prefix_tap = PrefixTap::new(&self.lane, &snap);
        let convert = Self::build_convert_to_llm(snap.to_provider_messages);
        let convert_to_llm_incremental = if custom_converter {
            None
        } else {
            Some(Arc::new(harness_convert_to_llm_incremental) as evo_agent::IncrementalConvertToLlm)
        };
        let image_budget = Arc::new(crate::image_budget::ImageBudget::default());
        let stream_fn = Self::build_stream_fn(
            snap.models.clone(),
            snap.provider_hooks.clone(),
            snap.stream_options.clone(),
            Arc::clone(&image_budget),
            Some(prefix_tap.clone()),
        )?;
        let post_compaction_cut = Arc::new(AtomicUsize::new(0));
        // Run-level turn ceiling shared with the post-loop notice below. The
        // loop's only other exit is "the model stopped asking for tools", which
        // nothing bounds — one observed session ran 112 turns / 867s in a single
        // run (`docs/debugging/llm-repetition-forensics.md` §2). Upstream has no such
        // ceiling either, so this is **off unless** `EVO_MAX_TURNS_PER_RUN=<n>`
        // asks for it; when off the hook stays `None` and the loop is unchanged.
        let run_budget = Arc::new(Mutex::new(match self.max_turns {
            Some(limit) => crate::run_budget::RunBudget::new(limit),
            None => crate::run_budget::RunBudget::from_env(),
        }));
        // `should_stop_after_turn` is `Option<fn>` — only one hook fits — so the
        // turn budget and the user's `StopRound` request share it. Either one
        // being true ends the run at the turn boundary.
        //
        let should_stop_after_turn = turn_stop_hook(Arc::clone(&self.stop_round), &run_budget);

        let retry_policy = snap.retry.clone();
        let mut retry_attempt = 0u32;
        // Commit-on-settle: persist an assistant message carrying tool calls as
        // soon as it is final, so the tools it calls can be recorded before they
        // run (`tool_started` requires the assistant entry to exist).
        let settle_state = crate::settle::SettleState::new(
            run_id.clone(),
            retry_policy.enabled,
            retry_policy.max_retries,
            snap.tools
                .iter()
                .map(|tool| {
                    // `HarnessTool` carries the harness-level policy; a record
                    // carries the persisted one. They are separate types with the
                    // same two cases, so map explicitly rather than relying on
                    // them staying in sync.
                    let replay = match tool.replay {
                        crate::types::ToolReplay::Never => ToolReplay::Never,
                        crate::types::ToolReplay::Safe => ToolReplay::Safe,
                    };
                    (tool.tool.schema().name.clone(), replay)
                })
                .collect(),
        );
        let settle_state = Arc::new(settle_state.compacting_on_overflow(snap.compaction.enabled));
        // A deferred poll's assistant is already history, but this fresh run
        // has not observed its MessageEnd. Seed call registrations from the
        // durable source entry, never by searching for matching text/content
        // and never by re-appending it or inventing an assistant identity.
        if from_assistant {
            self.seed_resumed_assistant(
                &run_id,
                source_leaf.as_deref(),
                &agent_context,
                &settle_state,
            )
            .await?;
        }
        // Shared fail-closed exit for execution checkpoints and context writes.
        let context_write_error = Arc::new(Mutex::new(None));
        agent_context.tools = agent_context
            .tools
            .into_iter()
            .map(|tool| {
                Arc::new(crate::tool_execution::ToolExecutionBarrier {
                    tool,
                    harness: self.clone(),
                    settle: Arc::clone(&settle_state),
                    write_error: Arc::clone(&context_write_error),
                    signal: signal.clone(),
                }) as Arc<dyn evo_agent::AgentTool>
            })
            .collect();
        let mut config = AgentLoopConfig {
            model: snap.model.clone(),
            convert_to_llm: convert,
            convert_to_llm_incremental,
            transform_context: snap.transform_context.clone(),
            get_api_key: None,
            should_stop_after_turn,
            prepare_next_turn: None,
            after_tool_results: {
                let harness = self.clone();
                let enabled = snap.compaction.enabled;
                let settings = snap.compaction;
                let stream_options = snap.stream_options.clone();
                let model = snap.model.clone();
                let provider = snap
                    .models
                    .iter()
                    .find(|p| p.id() == model.provider)
                    .cloned();
                let compaction_signal = signal.clone();
                let compaction_run_id = run_id.clone();
                if enabled && model.context_window > 0 && provider.is_some() {
                    let cut_for_hook = Arc::clone(&post_compaction_cut);
                    // One unusable summary is enough for a run: the next tool
                    // step would pay for another.
                    let gave_up = Arc::new(AtomicBool::new(false));
                    Some(Arc::new(move |ctx: ShouldStopAfterTurnContext<'_>| -> BoxFuture<'static, Option<evo_agent::AgentLoopTurnUpdate>> {
                        let harness = harness.clone();
                        let model = model.clone();
                        let provider = provider.clone().expect("checked above");
                        let cut = Arc::clone(&cut_for_hook);
                        let gave_up = Arc::clone(&gave_up);
                        let compaction_signal = compaction_signal.clone();
                        let stream_options = stream_options.clone();
                        let compaction_run_id = compaction_run_id.clone();
                        let context = ctx.context.clone();
                        let new_messages_len = ctx.new_messages.len();
                        Box::pin(async move {
                            let tokens = estimate_context_tokens(&context.messages).tokens;
                            if gave_up.load(Ordering::Acquire) || !should_compact(tokens, model.context_window as i64, &settings) {
                                return None;
                            }
                            let entries: Vec<Entry> = context.messages.iter().enumerate().map(|(i, message)| Entry::Message(crate::session::types::MessageEntry {
                                base: crate::session::types::EntryBase { entry_type: "message".into(), id: format!("runtime-{i}"), seq: i as u64 + 1, parent_id: None, timestamp: i as i64 },
                                message: message.clone(), terminate: None,
                            })).collect();
                            let prep = match prepare_compaction(&entries, settings) { Ok(Some(p)) => p, _ => return None };
                            harness.before_compaction(false, &compaction_signal).await;
                            let opts = CompactionLlmOptions { provider, model: model.clone(), api_key: None, signal: compaction_signal, thinking_level: None, retry: None, custom_instructions: None, stream_options };
                            let result = match { let _progress = crate::events::CompactionProgressGuard::new(&harness.bus, &harness.lane, false); compact(&prep, &opts).await } {
                                Ok(r) => r,
                                Err(error) => {
                                    gave_up.store(error.code == CompactionErrorCode::UnusableSummary, Ordering::Release);
                                    return None;
                                }
                            };
                            // Mid-loop compaction fires because the turn pushed the
                            // context over the threshold.
                            if harness.persist_compaction_entry(&compaction_run_id, &result, CompactionReason::Threshold).await.is_err() { return None; }
                            cut.store(new_messages_len, Ordering::Release);
                            let mut messages = Vec::with_capacity(result.retained_tail.len() + 1);
                            let estimated_before = result.details.as_ref().and_then(|d| d.estimated_before);
                            messages.push(crate::messages::with_compaction_facts(create_compaction_summary_message(&result.summary, result.tokens_before, 0), result.retained_tail.len(), estimated_before));
                            messages.extend(result.retained_tail);
                            Some(evo_agent::AgentLoopTurnUpdate { context: Some(AgentContext { system_prompt: context.system_prompt.clone(), messages, tools: context.tools.clone() }), model: None, thinking_level: None })
                        })
                    }) as AfterToolResults)
                } else {
                    None
                }
            },
            get_steering_messages: Some({
                let queue = Arc::clone(&snap.steering_queue);
                let harness = self.clone();
                let settle = Arc::clone(&settle_state);
                Arc::new(move || {
                    let harness = harness.clone();
                    let queue = Arc::clone(&queue);
                    let settle = Arc::clone(&settle);
                    Box::pin(async move { harness.drain_injected(queue, &settle).await })
                })
            }),
            get_follow_up_messages: Some({
                let queue = Arc::clone(&snap.follow_up_queue);
                let harness = self.clone();
                let settle = Arc::clone(&settle_state);
                Arc::new(move || {
                    let harness = harness.clone();
                    let queue = Arc::clone(&queue);
                    let settle = Arc::clone(&settle);
                    Box::pin(async move { harness.drain_injected(queue, &settle).await })
                })
            }),
            // Read-only queue depth (**does not drain**).
            //
            // The two drain hooks above cannot answer "how many are left?" —
            // calling them would consume the messages. This reads the harness's
            // own queues, the same data the drains read, so the "⇥ N queued"
            // indicator cannot drift from reality.
            pending_message_count: Some({
                let steer = Arc::clone(&snap.steering_queue);
                let follow = Arc::clone(&snap.follow_up_queue);
                // Queues are per lane, so ask for **this** harness's lane rather
                // than hardcoding "main": lanes made by `AgentHarness::lane(name)`
                // run through the same `run_admitted_inner`, and hardcoding would
                // count their messages as main's (or always report 0).
                let lane = self.lane.clone();
                Arc::new(move || {
                    steer.lock().map(|q| q.len_for_lane(&lane)).unwrap_or(0)
                        + follow.lock().map(|q| q.len_for_lane(&lane)).unwrap_or(0)
                })
            }),
            before_tool_call: snap.before_tool_call.clone(),
            after_tool_call: snap.after_tool_call.clone(),
            tool_execution: snap.tool_execution.to_agent_mode(),
            thinking_level: snap.thinking_level,
            api_key: None,
            timeout: snap.stream_options.timeout,
            stream_idle_timeout: snap.stream_options.stream_idle_timeout,
            // Evo's `retry.maxRetries` is an assistant-level retry budget. The
            // provider/SDK retry budget is intentionally independent and
            // defaults to zero, so transient failures are retried by the
            // harness exactly once per agent attempt.
            max_retries: None,
            max_retry_delay: Some(std::time::Duration::from_millis(
                snap.retry.max_agent_delay_ms,
            )),
            cache_retention: snap.stream_options.cache_retention.unwrap_or_default(),
            // Providers key prompt caching and session affinity on it (TS
            // `sessionId: this.session.id`); without it every turn may miss.
            session_id: Some(self.session.storage().metadata().id),
            signal: signal.clone(),
        };

        // Deliver accepted context before compaction and again after turn-end
        // handlers, including turns with no tools. Neither hook drives a turn.
        config.after_tool_results = Some(self.context_boundary_hook(
            config.after_tool_results.take(),
            Arc::clone(&settle_state),
            signal.clone(),
            Arc::clone(&context_write_error),
        ));
        config.prepare_next_turn = Some(self.context_boundary_hook(
            None,
            Arc::clone(&settle_state),
            signal.clone(),
            Arc::clone(&context_write_error),
        ));

        // Emitter: use the caller's override if one was supplied (e.g. the TUI
        // installs a BroadcastEmitter so it can render AgentEvents live);
        // otherwise fall back to a collector that discards events (the harness
        // still surfaces RunStart/RunEnd via its own bus).
        let base_emitter: Arc<dyn AgentEmitter> = snap
            .agent_emitter
            .clone()
            .unwrap_or_else(|| Arc::new(evo_agent::CollectorEmitter::default()));
        // Each response meets its request's prefix before anyone records it
        // (docs/features/prompt-cache/spec.md, FR-6).
        let base_emitter: Arc<dyn AgentEmitter> =
            Arc::new(PrefixEmitter::new(base_emitter, prefix_tap));
        // Durable progress: every streamed assistant frame is appended to the
        // session as it arrives, so a crash mid-run leaves a committed prefix
        // that `salvage_run_frames` can replay instead of losing the whole run.
        // Mirrors upstream's `openFrameProgress`. See
        // `docs/debugging/llm-repetition-forensics.md` §11.
        let frame_recorder = Arc::new(crate::frame_progress::FrameRecordingEmitter::new(
            base_emitter,
            self.session.clone(),
            self.lane.clone(),
            run_id.clone(),
        ));
        settle_state.set_frame_recorder(Arc::clone(&frame_recorder));
        let emitter: Arc<dyn AgentEmitter> = frame_recorder.clone();

        // Drive the loop. We pass an EMPTY prompts vec to `run_agent_loop`
        // (NOT `prompts`): the prompts were already persisted to the session
        // and are present in `agent_context.messages` via the branch-path
        // build above. Passing them again would extend `current_context` a
        // second time and double-count them in the provider context.
        //
        // Consequence for persistence: `run_agent_loop` seeds `new_messages`
        // from `prompts.clone()` (empty here), so the returned `new_messages`
        // contains ONLY the loop-produced messages (assistant / tool-result /
        // assistant-final) — NO prompt prefix. `persist_new_messages` must
        // therefore persist ALL of them (skip 0). The old `skip(prompts_len)`
        // was a leftover from a design that passed `prompts` in; it wrongly
        // dropped the first real assistant message.
        let emitter: Arc<dyn AgentEmitter> = Arc::new(crate::settle::SettlingEmitter::new(
            Arc::clone(&emitter),
            Arc::clone(&frame_recorder),
            Arc::clone(&settle_state),
            self.clone(),
            signal.clone(),
        ));
        let result = loop {
            // An attempt owns its history. A retry reloads the durable branch
            // below, so retaining a deep copy of these messages is unnecessary.
            let attempt_context = AgentContext {
                system_prompt: agent_context.system_prompt.clone(),
                messages: std::mem::take(&mut agent_context.messages),
                tools: agent_context.tools.clone(),
            };
            // Entering from an assistant runs that message's tools as its very
            // first action, which is exactly why it is never retried (see below).
            let attempt_result = if from_assistant {
                run_agent_loop_from_assistant(
                    attempt_context,
                    config.clone(),
                    Arc::clone(&emitter),
                    Arc::clone(&stream_fn),
                )
                .await
            } else {
                run_agent_loop(
                    Vec::new(),
                    attempt_context,
                    config.clone(),
                    Arc::clone(&emitter),
                    Arc::clone(&stream_fn),
                )
                .await
            };

            if let Some(error) = settle_state.identity_error() {
                return Err(HarnessError::io(error));
            }
            let last_reply = attempt_result.as_ref().ok().and_then(|messages| {
                messages.iter().rev().find_map(|message| match message {
                    AgentMessage::Assistant(assistant) => Some(assistant.as_ref()),
                    _ => None,
                })
            });
            // The provider says that the conversation is too long: compact it
            // and ask again, once until the model has answered
            // (docs/features/auto-compact-threshold/spec.md, FR-8).
            if !from_assistant && last_reply.is_some_and(|reply| settle_state.will_compact(reply)) {
                settle_state.note_compacted();
                let options = CompactionLlmOptions {
                    provider: Self::resolve_provider(&snap.models, &snap.model)?,
                    model: snap.model.clone(),
                    api_key: None,
                    signal: signal.clone(),
                    thinking_level: Some(snap.thinking_level),
                    retry: retry_policy.enabled.then(|| retry_policy.clone()),
                    custom_instructions: None,
                    stream_options: snap.stream_options.clone(),
                };
                let compacted = self
                    .compact_after_overflow(&run_id, snap.compaction, &options)
                    .await?;
                if !compacted || signal.is_cancelled() {
                    break attempt_result;
                }
                Self::discard_last_generation(&attempt_result, &settle_state, &frame_recorder)
                    .await;
                settle_state.set_attempt(retry_attempt);
                post_compaction_cut.store(0, Ordering::Release);
                agent_context.messages = self.durable_context(&build_opts).await?;
                continue;
            }
            let retry_error = attempt_result
                .as_ref()
                .ok()
                .and_then(|messages| {
                    messages.iter().rev().find_map(|message| match message {
                        AgentMessage::Assistant(assistant) => Some(assistant.as_ref()),
                        _ => None,
                    })
                })
                .filter(|assistant| {
                    assistant.stop_reason == StopReason::Error
                        && crate::compaction::is_retryable_assistant_error(assistant)
                })
                .map(|assistant| {
                    assistant
                        .error_message
                        .clone()
                        .unwrap_or_else(|| "Provider request failed.".to_string())
                });
            if !retry_policy.enabled
                || retry_attempt >= retry_policy.max_retries
                || retry_error.is_none()
                // A from-assistant attempt already ran the polled message's tools,
                // so retrying would run them a second time. One attempt only.
                || from_assistant
            {
                break attempt_result;
            }

            retry_attempt += 1;
            // A "request too large" answer: the next attempt sends fewer old images.
            if retry_error
                .as_deref()
                .is_some_and(crate::image_budget::is_request_too_large)
            {
                let level = image_budget.tighten();
                tracing::warn!(level, "request too large; trimming older images");
            }
            // Record the retry before waiting, so a crash during the wait is
            // recognised as "this run was about to retry" rather than looking like
            // an interrupted run. The reserved id is that attempt's assistant
            // entry: if it ever lands, the retry succeeded and nothing is pending.
            let retry_result_id = self.next_entry_id();
            if let Err(error) = self
                .write_retry_pending(&run_id, retry_attempt + 1, &retry_result_id)
                .await
            {
                tracing::warn!(%error, "could not record a scheduled retry");
            }
            Self::discard_last_generation(&attempt_result, &settle_state, &frame_recorder).await;
            let delay_ms = retry_policy
                .base_delay_ms
                .saturating_mul(1u64 << retry_attempt.saturating_sub(1))
                .min(retry_policy.max_agent_delay_ms);
            emitter
                .emit(AgentEvent::RetryScheduled {
                    attempt: retry_attempt,
                    max_retries: retry_policy.max_retries,
                    delay_ms,
                    error: retry_error.expect("retry eligibility requires an error"),
                })
                .await;
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_millis(delay_ms)) => {}
                _ = signal.cancelled() => break attempt_result,
            }
            if signal.is_cancelled() {
                break attempt_result;
            }
            // A `StopRound` requested while the scheduler announced the retry or
            // during its backoff wait lands exactly on this turn boundary. It is
            // one-shot, so consume it here too: without this the next provider
            // attempt runs anyway and the request is only honored one turn late.
            if self
                .stop_round
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                break attempt_result;
            }
            // Only discard the old attempt's indices once another invocation
            // will actually run. Compaction cuts use the same per-attempt
            // new_messages indices and must restart with them.
            settle_state.set_attempt(retry_attempt);
            settle_state.reserve_retry_result(retry_result_id);
            post_compaction_cut.store(0, Ordering::Release);
            // Prior tools and delivered context are durable. Rebuild after the
            // wait so any writes accepted during it are included as well.
            agent_context.messages = self.durable_context(&build_opts).await?;
        };

        if let Some(error) = context_write_error.lock().unwrap().take() {
            // Keep the operation's recovery frames and context enqueue intact.
            return Err(HarnessError::io(error));
        }

        // Persist new messages + derive outcome.
        let mut outcome = match result {
            Ok(new_messages) => {
                self.settle_completed_run(
                    &new_messages,
                    post_compaction_cut.load(Ordering::Acquire),
                    &settle_state,
                    &frame_recorder,
                    &run_budget,
                )
                .await?
            }
            Err(error) => {
                self.settle_failed_run(error, &frame_recorder, &signal)
                    .await?
            }
        };

        // Suspended operations remain open; all terminal paths share one ACK.
        self.finish_run_result(&run_id, &mut outcome).await?;

        Ok(RunResult { run_id, outcome })
    }

    /// The conversation as the session has it now.
    async fn durable_context(
        &self,
        build_opts: &SessionContextBuildOptions,
    ) -> HarnessResult<Vec<AgentMessage>> {
        if build_opts.entry_transforms.is_empty() && build_opts.entry_projectors.is_empty() {
            return Ok(self.branch_context_default().await?.messages);
        }
        let path = self.branch_path_oldest_first().await?;
        Ok(build_session_context_owned(path, build_opts).messages)
    }

    /// Discard only the failed generation of an attempt that is followed by
    /// another, not every stream in the run. Once the next generation starts,
    /// recovery must retain its progress.
    async fn discard_last_generation<E>(
        attempt: &Result<Vec<AgentMessage>, E>,
        settle_state: &crate::settle::SettleState,
        frame_recorder: &crate::frame_progress::FrameRecordingEmitter,
    ) {
        let last = attempt.as_ref().ok().and_then(|messages| {
            messages
                .iter()
                .rposition(|message| matches!(message, AgentMessage::Assistant(_)))
        });
        let Some(stream) = last.and_then(|index| settle_state.stream_at(index)) else {
            return;
        };
        if let Err(error) = frame_recorder.clear_stream(stream).await {
            tracing::warn!(%error, "could not retire the failed generation");
        }
    }

    /// Compact because the provider called the conversation too long. `false`:
    /// nothing could be made shorter, and the provider's error stands.
    async fn compact_after_overflow(
        &self,
        run_id: &str,
        mut settings: crate::types::CompactionSettings,
        options: &CompactionLlmOptions,
    ) -> HarnessResult<bool> {
        let path = self.branch_path_oldest_first().await?;
        // What is kept as it is must be a small part of what did not fit: the
        // setting can be more than the whole window of this model.
        let size = estimate_context_tokens(&self.branch_context_default().await?.messages).tokens;
        settings.keep_recent_tokens = settings.keep_recent_tokens.min(size / 4);
        let Ok(Some(prep)) = prepare_compaction(&path, settings) else {
            return Ok(false);
        };
        if prep.messages_to_summarize.is_empty() && prep.turn_prefix_messages.is_empty() {
            return Ok(false);
        }
        self.before_compaction(false, &options.signal).await;
        let result = {
            let _progress =
                crate::events::CompactionProgressGuard::new(&self.bus, &self.lane, false);
            compact(&prep, options).await
        };
        match result {
            Ok(result) => {
                self.persist_compaction_entry(run_id, &result, CompactionReason::Overflow)
                    .await?;
                Ok(true)
            }
            Err(error) => {
                tracing::warn!(error = %error.message, "could not compact a too long conversation");
                Ok(false)
            }
        }
    }

    /// Explicit compaction. Drives `prepare_compaction` + `compact` and
    /// persists the result entry.
    pub(super) async fn compact_core(
        &self,
        custom_instructions: Option<String>,
    ) -> HarnessResult<CompactionResult> {
        let (run_id, signal, _idle) = self.acquire_run(OperationKind::Compaction).await?;
        let _run_lease = ActiveRunLease {
            harness: self,
            run_id: run_id.clone(),
        };
        let recovery_tools = self.recovery_tools();
        // `true`: a run starting here retries through its own retry loop, so a
        // leftover failed attempt is settled the ordinary way.
        Self::finish_interrupted_operation(
            &self.session,
            &self.lane,
            &recovery_tools,
            &signal,
            true,
            Some(&self.write_failures),
        )
        .await?;
        {
            let _gate = self.message_writes.lock().await;
            if let Some(active) = self.inner.lock().unwrap().active_run.as_mut() {
                active.recovering = false;
            }
        }

        let source_leaf = self
            .session
            .view(&self.lane)
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)?;

        // Write operation_started.
        let result_entry_id = self.session.id_generator().next();
        let intent = OperationIntent::Compaction {
            custom_instructions: custom_instructions.clone(),
            result_entry_id: result_entry_id.clone(),
        };
        self.write_operation_started(&run_id, source_leaf.clone(), intent)
            .await?;

        let snap = self.snapshot_config()?;
        let path = self.branch_path_oldest_first().await?;

        let outcome = if path.is_empty() {
            CompactionOutcome::Declined {
                leaf_id: source_leaf.unwrap_or_default(),
            }
        } else {
            match prepare_compaction(&path, snap.compaction) {
                Ok(None) => CompactionOutcome::Declined {
                    leaf_id: source_leaf.unwrap_or_default(),
                },
                Ok(Some(prep)) => {
                    let provider = match Self::resolve_provider(&snap.models, &snap.model) {
                        Ok(p) => p,
                        Err(_) => match snap.models.first() {
                            Some(p) => Arc::clone(p),
                            None => {
                                let err = OperationError {
                                    code: "no_provider".into(),
                                    message: "No provider for compaction".into(),
                                };
                                self.write_operation_finished(
                                    &run_id,
                                    OperationOutcome::Failed,
                                    Some(err.clone()),
                                )
                                .await?;
                                self.finish_context_writes(&run_id, None).await?;
                                return Ok(CompactionResult {
                                    run_id,
                                    outcome: CompactionOutcome::Failed {
                                        leaf_id: source_leaf.unwrap_or_default(),
                                        error: err,
                                    },
                                });
                            }
                        },
                    };
                    let llm_opts = CompactionLlmOptions {
                        provider,
                        model: snap.model.clone(),
                        api_key: None,
                        signal: signal.clone(),
                        thinking_level: Some(snap.thinking_level),
                        retry: if snap.retry.enabled {
                            Some(snap.retry.clone())
                        } else {
                            None
                        },
                        custom_instructions: custom_instructions.clone(),
                        stream_options: snap.stream_options.clone(),
                    };
                    self.before_compaction(true, &signal).await;
                    match {
                        let _progress = crate::events::CompactionProgressGuard::new(
                            &self.bus, &self.lane, true,
                        );
                        compact(&prep, &llm_opts).await
                    } {
                        Ok(result) => {
                            let entry = self
                                .persist_compaction_entry(
                                    &run_id,
                                    &result,
                                    // `/compact` and the compaction command run when
                                    // the user asks for them.
                                    CompactionReason::Manual,
                                )
                                .await?;
                            let leaf = entry.base().id.clone();
                            self.write_operation_finished(
                                &run_id,
                                OperationOutcome::Completed,
                                None,
                            )
                            .await?;
                            CompactionOutcome::Completed {
                                leaf_id: leaf,
                                entry,
                            }
                        }
                        Err(e) => {
                            let err = OperationError {
                                code: "compaction_failed".into(),
                                message: e.message.clone(),
                            };
                            self.write_operation_finished(
                                &run_id,
                                OperationOutcome::Failed,
                                Some(err.clone()),
                            )
                            .await?;
                            CompactionOutcome::Failed {
                                leaf_id: source_leaf.unwrap_or_default(),
                                error: err,
                            }
                        }
                    }
                }
                Err(e) => {
                    let err = OperationError {
                        code: "prepare_failed".into(),
                        message: e.message.clone(),
                    };
                    self.write_operation_finished(
                        &run_id,
                        OperationOutcome::Failed,
                        Some(err.clone()),
                    )
                    .await?;
                    CompactionOutcome::Failed {
                        leaf_id: source_leaf.unwrap_or_default(),
                        error: err,
                    }
                }
            }
        };

        if matches!(outcome, CompactionOutcome::Declined { .. }) {
            self.write_operation_finished(&run_id, OperationOutcome::Declined, None)
                .await?;
        }
        self.finish_context_writes(&run_id, None).await?;
        Ok(CompactionResult { run_id, outcome })
    }

    /// Pre-run compaction: when the branch's context crosses the threshold,
    /// compact it before the run. Builds the same context the run will use and
    /// hands it back when nothing changed it (no compaction, no entry
    /// transforms), so the run does not build it twice. `Err` is the outcome
    /// of a run whose compaction failed.
    async fn pre_run_compaction(
        &self,
        snap: &ConfigSnapshot,
        build_opts: &SessionContextBuildOptions,
        run_id: &str,
        signal: &CancellationToken,
    ) -> HarnessResult<Result<Option<crate::session::context::SessionContext>, HarnessRunOutcome>>
    {
        let mut prebuilt_context: Option<crate::session::context::SessionContext> = None;
        if snap.compaction.enabled && snap.model.context_window > 0 {
            let ctx = if build_opts.entry_transforms.is_empty()
                && build_opts.entry_projectors.is_empty()
            {
                self.branch_context_default().await?
            } else {
                let path = self.branch_path_oldest_first().await?;
                build_session_context(&path, build_opts)
            };
            let ctx_tokens = estimate_context_tokens(&ctx.messages).tokens;
            let window = snap.model.context_window as i64;
            if !should_compact(ctx_tokens, window, &snap.compaction) {
                if build_opts.entry_transforms.is_empty() && build_opts.entry_projectors.is_empty()
                {
                    prebuilt_context = Some(ctx);
                }
            } else {
                // Only materialize the full entry path when the cheap context
                // check says compaction may actually be necessary.
                let path = self.branch_path_oldest_first().await?;
                let mut compaction_applied = false;
                if let Ok(Some(prep)) = prepare_compaction(&path, snap.compaction) {
                    let compaction_provider = Self::resolve_provider(&snap.models, &snap.model)
                        .or_else(|_| {
                            // Fall back to first provider if the model's
                            // provider isn't registered but others are.
                            snap.models
                                .first()
                                .cloned()
                                .ok_or_else(|| HarnessError::agent("No provider for compaction"))
                        });
                    if let Ok(provider) = compaction_provider {
                        let llm_opts = CompactionLlmOptions {
                            provider,
                            model: snap.model.clone(),
                            api_key: None,
                            signal: signal.clone(),
                            thinking_level: Some(snap.thinking_level),
                            retry: if snap.retry.enabled {
                                Some(snap.retry.clone())
                            } else {
                                None
                            },
                            custom_instructions: None,
                            stream_options: snap.stream_options.clone(),
                        };
                        self.before_compaction(false, signal).await;
                        match {
                            let _progress = crate::events::CompactionProgressGuard::new(
                                &self.bus, &self.lane, false,
                            );
                            compact(&prep, &llm_opts).await
                        } {
                            Ok(result) => {
                                let _ = self
                                    .persist_compaction_entry(
                                        run_id,
                                        &result,
                                        // The pre-run check fires when the context
                                        // crosses the configured threshold, i.e.
                                        // proactively, not in reaction to a provider
                                        // overflow error.
                                        CompactionReason::Threshold,
                                    )
                                    .await?;
                                compaction_applied = true;
                            }
                            // Go on with the whole history: failing here would
                            // fail every later prompt the same way. It often
                            // still fits, and when the provider refuses it the
                            // run compacts once more (`compact_after_overflow`).
                            Err(e) if e.code == CompactionErrorCode::UnusableSummary => {
                                tracing::warn!(error = %e.message, "kept the history as it is");
                            }
                            Err(e) => {
                                let outcome = HarnessRunOutcome::Failed {
                                    leaf_id: String::new(),
                                    error: OperationError {
                                        code: "compaction_failed".into(),
                                        message: e.message.clone(),
                                    },
                                    final_entry_id: None,
                                    final_message: None,
                                };
                                return Ok(Err(outcome));
                            }
                        }
                    }
                }
                if !compaction_applied
                    && build_opts.entry_transforms.is_empty()
                    && build_opts.entry_projectors.is_empty()
                {
                    prebuilt_context = Some(ctx);
                }
            }
        }
        Ok(Ok(prebuilt_context))
    }

    /// A deferred poll resumes from an assistant that is already history but
    /// that this fresh run has not seen end: seed its tool-call registrations
    /// from the durable source entry, after checking the context still holds
    /// the same calls in the same slots. Never matches by text and never
    /// re-appends the assistant.
    async fn seed_resumed_assistant(
        &self,
        run_id: &str,
        source_leaf: Option<&str>,
        agent_context: &AgentContext,
        settle_state: &crate::settle::SettleState,
    ) -> HarnessResult<()> {
        let entry_id = source_leaf
            .ok_or_else(|| HarnessError::agent("resumed assistant has no durable source entry"))?;
        let Some(Entry::Message(entry)) = self.get_entry(entry_id).await? else {
            return Err(HarnessError::agent(
                "resumed assistant source entry is missing",
            ));
        };
        let AgentMessage::Assistant(assistant) = &entry.message else {
            return Err(HarnessError::agent(
                "resumed source entry is not an assistant",
            ));
        };
        let Some(AgentMessage::Assistant(context_assistant)) = agent_context.messages.last() else {
            return Err(HarnessError::agent(
                "resumed context does not end in an assistant",
            ));
        };
        // Tools execute in content-block order. A context transform must
        // not silently reassign a durable call to a different slot.
        let call_slots = |message: &AssistantMessage| {
            message
                .content
                .iter()
                .enumerate()
                .filter_map(|(index, block)| {
                    if let Content::ToolCall(call) = block {
                        Some((index, call.id.clone(), call.name.clone()))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        if call_slots(assistant) != call_slots(context_assistant) {
            return Err(HarnessError::agent(
                "resumed tool call slots differ from durable assistant",
            ));
        }
        self.write_step_attempt(run_id, StepKind::Assistant, 1, entry_id, None)
            .await?;
        settle_state.record_tool_calls(entry_id, assistant);
        Ok(())
    }

    /// A run whose loop finished: make its messages durable, release a held
    /// `AgentEnd`, note a turn-budget stop in the transcript, then retire its
    /// progress frames. `cut` skips messages a mid-run compaction already
    /// folded away.
    async fn settle_completed_run(
        &self,
        new_messages: &[AgentMessage],
        cut: usize,
        settle_state: &crate::settle::SettleState,
        frame_recorder: &crate::frame_progress::FrameRecordingEmitter,
        run_budget: &Mutex<crate::run_budget::RunBudget>,
    ) -> HarnessResult<HarnessRunOutcome> {
        let start = cut.min(new_messages.len());
        let (leaf, final_id) = self
            .persist_new_messages(&new_messages[start..], start, settle_state)
            .await?;
        // A refused final ACK held AgentEnd at the settle barrier. All
        // loop messages are durable now; release through the original
        // recorder, without handling/settling the event a second time.
        settle_state.release_pending_agent_end(frame_recorder).await;
        // A budget stop ends the run "Completed" (the loop's normal exit
        // path), which would otherwise look like a finished task. Record
        // *why* it stopped so the user sees it in the transcript and the
        // next turn's context knows the work was cut short.
        // Bind the reason before awaiting: the `MutexGuard` is not
        // `Send`, and holding it across `append_message` would make the
        // whole run future non-`Send`.
        let budget_stop = run_budget.lock().unwrap().stop();
        if let Some(stop) = budget_stop {
            let notice = crate::messages::create_custom_message(
                "runBudget",
                UserContent::Text(stop.message()),
                true,
                None,
                now_ms(),
            );
            if let Err(error) = self.session.view(&self.lane).append_message(notice).await {
                tracing::warn!(
                    lane = %self.lane,
                    %error,
                    "could not record the run-budget stop notice"
                );
                self.record_write_failure("the run-budget stop notice", &error);
            }
        }
        let outcome = Self::derive_outcome(new_messages, leaf.clone(), final_id.clone());
        // The run's messages are durable now, so its frames are no
        // longer needed as progress. Retiring them here (rather than at
        // each `MessageEnd`) is what keeps a *failed retry attempt*'s
        // frames from being salvaged as if they were real history.
        if let Err(error) = frame_recorder.clear().await {
            tracing::warn!(lane = %self.lane, %error, "could not clear assistant frames");
        }
        Ok(outcome)
    }

    /// A run whose loop failed: flush and repair what its streams left, keep
    /// the recovered entries, and fail the run at the branch's new leaf.
    async fn settle_failed_run(
        &self,
        error: impl std::fmt::Display,
        frame_recorder: &crate::frame_progress::FrameRecordingEmitter,
        signal: &CancellationToken,
    ) -> HarnessResult<HarnessRunOutcome> {
        // A broken stream may leave its last deltas in the writer's
        // queue without ever emitting MessageEnd. Join that writer
        // before reading progress; otherwise terminal history could
        // seal the run before those deltas become recoverable. If the
        // flush fails, leave the operation open instead.
        frame_recorder
            .flush_with_reason(crate::frame_progress::FrameFlushReason::ErrorRecovery)
            .await?;
        // Settled messages may already be durable. Repair only the
        // remaining streams, pairing unresolved calls with synthetic
        // error results so the transcript stays a valid request.
        let recovery_tools = self.recovery_tools();
        Self::repair_interrupted_run(
            &self.session,
            &self.lane,
            frame_recorder.run_id(),
            &recovery_tools,
            signal,
            true,
        )
        .await?;
        // Every recovered entry is durable now. Retirement failure is
        // safe here: startup/switch cleanup can retry it using the
        // OperationFinished proof written below, without replaying.
        if let Err(error) = frame_recorder.clear().await {
            tracing::warn!(lane = %self.lane, %error, "could not clear recovered assistant frames");
        }
        let leaf_after_salvage = self
            .session
            .view(&self.lane)
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)?
            .unwrap_or_default();
        let failure = OperationError {
            code: "agent_error".into(),
            message: error.to_string(),
        };
        Ok(HarnessRunOutcome::Failed {
            leaf_id: leaf_after_salvage,
            error: failure,
            final_entry_id: None,
            final_message: None,
        })
    }
}

/// The run's turn-boundary stop hook. Only one hook fits, so the turn
/// ceiling (`EVO_MAX_TURNS_PER_RUN`, off unless set) and the user's one-shot
/// "stop after this round" share it; either ends the run at the boundary.
/// The hook always exists, or `StopRound` would have nowhere to take effect.
fn turn_stop_hook(
    stop_round_flag: Arc<std::sync::atomic::AtomicBool>,
    run_budget: &Arc<Mutex<crate::run_budget::RunBudget>>,
) -> Option<evo_agent::ShouldStopAfterTurn> {
    let budget_enabled = run_budget.lock().unwrap().is_enabled();
    if budget_enabled {
        let budget = Arc::clone(run_budget);
        Some(Arc::new(
            move |_ctx: ShouldStopAfterTurnContext<'_>| -> BoxFuture<'static, bool> {
                let budget = Arc::clone(&budget);
                let flag = Arc::clone(&stop_round_flag);
                Box::pin(async move {
                    // The user's "stop after this round" wins and is
                    // **one-shot**: consume the flag, or the next prompt
                    // would stop immediately too.
                    let requested = flag.swap(false, std::sync::atomic::Ordering::SeqCst);
                    requested || budget.lock().unwrap().observe_turn().is_some()
                })
            },
        ))
    } else {
        // No turn ceiling, but the hook must still exist — without it
        // `StopRound` has nowhere to take effect.
        Some(Arc::new(
            move |_ctx: ShouldStopAfterTurnContext<'_>| -> BoxFuture<'static, bool> {
                let flag = Arc::clone(&stop_round_flag);
                Box::pin(async move { flag.swap(false, std::sync::atomic::Ordering::SeqCst) })
            },
        ))
    }
}
