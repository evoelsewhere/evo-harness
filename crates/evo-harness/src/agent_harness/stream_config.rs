//! Per-run configuration: the provider stream function, LLM conversion, options, the prompt prefix and the composed system prompt.

use super::*;

impl AgentHarness {
    /// Resolve the provider for `model.provider`. Returns the first registered
    /// provider whose `id()` matches.
    pub(super) fn resolve_provider(
        models: &[Arc<dyn AiProvider>],
        model: &Model,
    ) -> HarnessResult<Arc<dyn AiProvider>> {
        models
            .iter()
            .find(|p| p.id() == model.provider)
            .cloned()
            .ok_or_else(|| {
                HarnessError::agent(format!(
                    "No provider registered for model provider '{}'",
                    model.provider
                ))
            })
    }

    /// Build a `StreamFn` that bridges the sync-return contract to the async
    /// `Provider::stream_simple`. Mirrors `examples/minimal`'s `make_stream_fn`:
    /// `block_in_place` + `Handle::current().block_on`.
    ///
    /// B4: the closure also captures `provider_hooks`; before each
    /// `stream_simple` it fires `before_request` and applies the returned
    /// `SimpleStreamOptionsPatch` to a clone of `opts`, so an extension's
    /// `before_provider_request`/`before_provider_headers` `on()` handlers can
    /// patch the LIVE per-call options (not a run-once config-build — that
    /// would not be equivalent to evo's `beforeRequest`, which fires before
    /// every provider call). `after_response` observation is wired on the
    /// emitter side (B3+) where the terminal `MessageEnd` is visible without
    /// stealing the stream from the loop; the per-call patch is the
    /// load-bearing B4 deliverable here.
    pub(super) fn build_stream_fn(
        models: Vec<Arc<dyn AiProvider>>,
        provider_hooks: Option<Arc<dyn evo_ai::ProviderHooks>>,
        stream_options: AgentHarnessStreamOptions,
        image_budget: Arc<crate::image_budget::ImageBudget>,
        prefix_tap: Option<PrefixTap>,
    ) -> HarnessResult<StreamFn> {
        // Resolve the provider lazily per call (the model may change between
        // turns via prepare_next_turn). If no provider matches, emit an Error
        // terminal event on a synthetic stream.
        let stream_fn = evo_agent::stream_fn(
            move |model: &Model,
                  ctx: &evo_ai::types::Context,
                  opts: &evo_ai::SimpleStreamOptions| {
                let provider = models.iter().find(|p| p.id() == model.provider).cloned();
                match provider {
                    Some(p) => {
                        let model = model.clone();
                        // Hooks usually observe the context without replacing it.
                        // Keep the history borrowed until an actual patch needs
                        // a private mutable copy for this request.
                        let mut ctx = std::borrow::Cow::Borrowed(ctx);
                        // Keep the request's image bytes within budget: a long
                        // run of screenshots otherwise ends in HTTP 413. Only
                        // this request changes; the stored session does not.
                        if let Some(trimmed) = image_budget.trim(&ctx) {
                            ctx = std::borrow::Cow::Owned(trimmed);
                        }
                        // B4 [merge_into]: the loop builds `opts` via
                        // `AgentLoopConfig::to_stream_options`, which DROPS the
                        // harness's pinned `headers`/`metadata` (AgentLoopConfig
                        // has no such fields → to_stream_options sets them None).
                        // Fold the pinned `AgentHarnessStreamOptions` into the
                        // live opts here, at the per-call site, so headers/metadata
                        // reach the provider — then layer the per-call
                        // `ProviderHooks::before_request` patch on top.
                        let mut opts = stream_options.merge_into(opts.clone());
                        if let Some(hooks) = &provider_hooks {
                            // evo's `transform_context`: the last chance to change
                            // what the model reads. Applied to `ctx` before the
                            // request, so a plugin's forced prompt is what this
                            // request carries — and only this one, since `ctx` is
                            // rebuilt per call from the loop's context.
                            if let Some(patch) = hooks.transform_context(&model, &ctx) {
                                if patch != evo_ai::ContextPatch::default() {
                                    patch.apply(ctx.to_mut());
                                }
                            }
                            if let Some(patch) = hooks.before_request(&model, &ctx, &opts) {
                                patch.apply(&mut opts);
                            }
                        }
                        // The prefix this request carries, after every hook
                        // (docs/features/prompt-cache/spec.md, FR-6, FR-7).
                        if let Some(tap) = &prefix_tap {
                            tap.on_request(&model, &ctx, opts.cache_retention);
                        }
                        tokio::task::block_in_place(|| {
                            Handle::current()
                                .block_on(async move { p.stream_simple(&model, &ctx, &opts).await })
                        })
                    }
                    None => {
                        // No provider: synthesize an Error terminal stream.
                        let (mut producer, stream) =
                            evo_ai::event_stream::create_assistant_message_event_stream();
                        let msg = AssistantMessage::terminal(
                            model.api.clone(),
                            &model.provider,
                            &model.id,
                            StopReason::Error,
                            format!("No provider registered for '{}'", model.provider),
                            0,
                        );
                        // Terminal publication never waits for ordinary queue capacity.
                        let _ = futures::executor::block_on(producer.push(
                            evo_ai::types::AssistantMessageEvent::Error {
                                reason: evo_ai::types::ErrorReason::Error,
                                error: msg,
                            },
                        ));
                        stream
                    }
                }
            },
        );
        Ok(stream_fn)
    }

    /// Build the `ConvertToLlm` Arc for `AgentLoopConfig`: use the caller's
    /// override if provided, else wrap the harness-level `convert_to_llm`.
    pub(super) fn build_convert_to_llm(to_provider_messages: Option<ConvertToLlm>) -> ConvertToLlm {
        to_provider_messages.unwrap_or_else(|| {
            Arc::new(|messages: Vec<AgentMessage>| {
                let out = harness_convert_to_llm(messages);
                Box::pin(async move { out })
            })
        })
    }

    /// Build the `SessionContextBuildOptions` from the entry projectors + the
    /// caller-supplied context-entry transforms (B3b). Previously
    /// `entry_transforms` was hardcoded to `Vec::new()`; the options field now
    /// flows through so a host (evo-cli, via evo-extensions) can inject transforms.
    pub(super) fn build_opts(
        projectors: &BTreeMap<String, CustomEntryContextMessageProjector>,
        entry_transforms: &[ContextEntryTransform],
    ) -> SessionContextBuildOptions {
        SessionContextBuildOptions {
            entry_transforms: entry_transforms.to_vec(),
            entry_projectors: projectors.clone(),
        }
    }

    /// Load this lane's branch path, oldest-first. Returns an empty vec when
    /// the lane is empty (no leaf).
    pub(super) async fn branch_path_oldest_first(&self) -> HarnessResult<Vec<Entry>> {
        let diagnostics =
            std::env::var_os("EVO_AGENT_DIAGNOSTICS").is_some_and(|value| value != "0");
        let started = diagnostics.then(std::time::Instant::now);
        let leaf = self
            .session
            .view(&self.lane)
            .get_leaf_id()
            .await
            .map_err(session_to_harness_err)?;
        let Some(leaf_id) = leaf else {
            return Ok(Vec::new());
        };
        let query = EntryQuery {
            exclude_tool_program_bodies: true,
            order: Some(EntryOrder::OldestFirst),
            ..Default::default()
        };
        let bounds = BranchBounds {
            start: Some(leaf_id),
            ..Default::default()
        };
        let result = self
            .session
            .view(&self.lane)
            .find_entries_on_branch(&query, &bounds)
            .await
            .map_err(session_to_harness_err);
        if let Some(started) = started {
            eprintln!(
                "EVO_CONTEXT_DIAGNOSTICS path_load_ns={} path_entries={}",
                started.elapsed().as_nanos().min(u64::MAX as u128),
                result.as_ref().map(Vec::len).unwrap_or_default(),
            );
        }
        result
    }

    /// Load the default context through the storage binding. This avoids
    /// materializing the complete branch; storage validates the same parent
    /// chain and clones only model-visible messages.
    pub(super) async fn branch_context_default(
        &self,
    ) -> HarnessResult<crate::session::context::SessionContext> {
        self.session
            .context_on_branch_for_lane(&self.lane, &BranchBounds::default())
            .await
            .map_err(session_to_harness_err)
    }

    /// Snapshot the inner config fields needed to build an `AgentLoopConfig`.
    pub(super) fn snapshot_config(&self) -> HarnessResult<ConfigSnapshot> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(HarnessError::closed());
        }
        Ok(ConfigSnapshot {
            child_scope: inner.active_run.as_ref().map_or_else(
                || self.child_scope.lock().unwrap().child_token(),
                |run| run.children.child_token(),
            ),
            parent_signal: inner.active_run.as_ref().map(|run| run.signal.clone()),
            model: inner.model.clone(),
            thinking_level: inner.thinking_level,
            active_tool_names: if !inner.exact_resources && inner.active_tool_names.is_empty() {
                inner
                    .tools
                    .iter()
                    .map(|t| t.tool.schema().name.clone())
                    .collect()
            } else {
                inner
                    .active_tool_names
                    .iter()
                    .filter(|name| inner.tools.iter().any(|t| t.tool.schema().name == **name))
                    .cloned()
                    .collect()
            },
            tools: inner.tools.clone(),
            system_prompt: inner.system_prompt.clone(),
            resources: inner.resources.clone(),
            stream_options: inner.stream_options.clone(),
            retry: inner.retry.clone(),
            compaction: inner.compaction,
            tool_execution: inner.tool_execution,
            driving: inner.driving,
            models: inner.models.clone(),
            to_provider_messages: inner.to_provider_messages.clone(),
            entry_projectors: inner.entry_projectors.clone(),
            entry_transforms: inner.entry_transforms.clone(),
            agent_emitter: inner.agent_emitter.clone(),
            before_tool_call: inner.before_tool_call.clone(),
            after_tool_call: inner.after_tool_call.clone(),
            transform_context: inner.transform_context.clone(),
            provider_hooks: inner.provider_hooks.clone(),
            steering_queue: Arc::clone(&inner.steering_queue),
            follow_up_queue: Arc::clone(&inner.follow_up_queue),
            prompt_parts: inner.prompt_parts.clone(),
            prefix: Arc::clone(&inner.prefix),
            prefix_observer: inner.prefix_observer.clone(),
        })
    }

    /// Filter an already normalized execution selection. Legacy empty-means-all
    /// is resolved in snapshot_config, before both prompt and schema construction.
    /// What a run's prompt prefix is built from: the composed system prompt,
    /// its named parts (with the skills list), the offered tools' hash and
    /// the model key (docs/features/prompt-cache/spec.md, FR-1).
    pub(super) fn prefix_inputs(
        snap: &ConfigSnapshot,
    ) -> (
        String,
        Vec<crate::prompt_prefix::PromptPart>,
        String,
        String,
    ) {
        use crate::prompt_prefix::{model_key, tools_hash, PromptPart, BASE_KEY, SKILLS_KEY};
        let system = Self::compose_prompt(
            snap.system_prompt.as_deref(),
            &snap.resources,
            &snap.active_tool_names,
        );
        let mut parts = snap.prompt_parts.clone().unwrap_or_else(|| {
            snap.system_prompt
                .iter()
                .map(|prompt| PromptPart::new(BASE_KEY, prompt.clone()))
                .collect()
        });
        let skills = Self::compose_prompt(None, &snap.resources, &snap.active_tool_names);
        if !skills.is_empty() {
            parts.push(PromptPart::new(SKILLS_KEY, skills));
        }
        let tools = tools_hash(&offered_tools(&snap.tools, &snap.active_tool_names));
        let model = model_key(
            &snap.model.provider,
            &snap.model.id,
            snap.stream_options.cache_retention.unwrap_or_default(),
        );
        (system, parts, tools, model)
    }

    /// Resolve this lane's prompt prefix for a run: the system prompt to send
    /// and, with `take_updates`, the update notes owed (prompt-cache FR-1 to
    /// FR-4).
    pub(super) fn resolve_prefix(
        &self,
        snap: &ConfigSnapshot,
        take_updates: bool,
    ) -> crate::prompt_prefix::Resolved {
        let (system, parts, tools, model) = Self::prefix_inputs(snap);
        snap.prefix.lock().unwrap().resolve(
            &self.lane,
            crate::prompt_prefix::PrefixInputs {
                system: &system,
                parts: &parts,
                tools: &tools,
                model: &model,
            },
            take_updates,
        )
    }

    /// Store the update notes this lane owes the agent as hidden messages
    /// (docs/features/prompt-cache/spec.md, FR-3). Stored, so later requests
    /// replay them in the same place and the message cache holds.
    pub(super) async fn append_prompt_updates(&self) -> HarnessResult<Vec<(String, AgentMessage)>> {
        let snap = self.snapshot_config()?;
        let updates = self.resolve_prefix(&snap, true).updates;
        let mut appended = Vec::with_capacity(updates.len());
        for update in updates {
            let message = crate::messages::create_custom_message(
                crate::prompt_prefix::UPDATE_TYPE,
                UserContent::Text(update.note()),
                false,
                Some(serde_json::json!({ "part": update.key })),
                now_ms(),
            );
            let id = self
                .session
                .view(&self.lane)
                .append_message(message.clone())
                .await
                .map_err(session_to_harness_err)?;
            appended.push((id, message));
        }
        Ok(appended)
    }

    pub(super) fn active_tools(
        tools: &[HarnessTool],
        active: &[String],
    ) -> Vec<Arc<dyn AgentTool>> {
        tools
            .iter()
            .filter(|t| active.contains(&t.tool.schema().name))
            .map(|t| crate::image_tool::wrap(Arc::clone(&t.tool)))
            .collect()
    }

    /// Compose the system prompt: base prompt + skills listing. The base prompt
    /// the CLI hands the harness already carries the `append` + `context`
    /// sections (folded in by `session.rs` via `compose_system_prompt` before
    /// `AgentHarness::create`), so here the harness only appends the
    /// `<available_skills>` listing — the one section it owns itself.
    ///
    /// **Read-tool gate** (evo `skills.ts:335-336`): the skills listing is
    /// injected only when the `read` tool is in `active_tool_names`. The model
    /// needs `read` to load a skill's full file on invocation; without it, the
    /// listing would advertise skills the model cannot act on, so evo suppresses
    /// it. The `disable_model_invocation` filter is applied inside
    /// `format_skills_for_system_prompt`.
    pub(super) fn compose_prompt(
        base: Option<&str>,
        resources: &AgentHarnessResources,
        active_tool_names: &[String],
    ) -> String {
        let all_skills: &[Skill] = resources.skills.as_deref().unwrap_or(&[]);
        // A skill about a tool the run does not have is not offered.
        let offered = crate::skills::skills_for_tools(all_skills, active_tool_names);
        let skills: &[Skill] = if active_tool_names.iter().any(|n| n == "read") {
            &offered
        } else {
            &[]
        };
        compose_system_prompt(base, skills, None, None)
    }
}
