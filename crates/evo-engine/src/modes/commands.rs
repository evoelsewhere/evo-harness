//! Answers to the RPC commands that reply once (`get_state`, `set_model`,
//! `list_memories`, …): everything except the streaming and long-running
//! commands the loop in [`super::rpc_with_io`] handles itself.

use super::*;

/// What the answers read from the running loop.
pub(super) struct Answerer<'a, 'p> {
    pub harness: &'a AgentHarness,
    pub lane: &'a Arc<dyn AgentLane>,
    pub rpc_providers: &'a RpcProviders<'p>,
    pub oauth_snapshot: &'a Option<Arc<evo_extensions::RegistrySnapshot>>,
    pub checkpoints: &'a Option<Arc<crate::checkpoints::Checkpoints>>,
    pub external_tools: &'a Arc<crate::rpc::external_tools::ExternalTools>,
    pub external_names: &'a mut Vec<String>,
    pub run_active: &'a Arc<std::sync::atomic::AtomicBool>,
    pub run_cancel: &'a tokio_util::sync::CancellationToken,
    pub side_questions: &'a crate::side_questions::SideQuestions,
}

/// The reply to one command: its result, or an error for an unknown one.
pub(super) async fn answer(
    ctx: Answerer<'_, '_>,
    kind: &String,
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let Answerer {
        harness,
        lane,
        rpc_providers,
        oauth_snapshot,
        checkpoints,
        external_tools,
        mut external_names,
        run_active,
        run_cancel,
        side_questions,
    } = ctx;
    match kind.as_str() {
        "abort" if run_active.load(std::sync::atomic::Ordering::Acquire) => {
            // Keep wrapper cancellation for pre-admission aborts, but signal
            // an admitted harness run before retiring external broker waiters.
            run_cancel.cancel();
            let result = lane.abort().await;
            external_tools.abort();
            // Hand the reclaimed queue back: the caller is a remote UI with
            // an editor to restore into. Discarding it would silently swallow
            // messages the user staged while the run was in flight.
            abort_result_reply(result)
        }
        "abort" => {
            let result = lane.abort().await;
            external_tools.abort();
            abort_result_reply(result)
        }
        "configure_external_tools" => {
            rpc_configure_external_tools(
                &lane,
                harness,
                run_active.load(std::sync::atomic::Ordering::Acquire),
                &external_tools,
                &mut external_names,
                &msg,
            )
            .await
        }
        "external_tool_response" => external_tools
            .respond(&msg)
            .map(|accepted| serde_json::json!({"accepted": accepted})),
        "external_tool_waiting" => external_tools
            .waiting(&msg)
            .map(|accepted| serde_json::json!({"accepted": accepted})),
        "get_state" => Ok(rpc_get_state(&lane, harness).await),
        "get_messages" => rpc_get_messages(&lane, harness, &msg).await,
        "get_session_branch" => rpc_get_session_branch(harness, &msg).await,
        // Turn checkpoints (checkpoints.rs; docs/features/source-control).
        "list_checkpoints" => match &checkpoints {
            Some(checkpoints) => checkpoints.list(harness).await,
            None => Ok(serde_json::json!({ "checkpoints": [] })),
        },
        "revert_turn" => {
            let running = run_active.load(std::sync::atomic::Ordering::Acquire);
            match &checkpoints {
                Some(checkpoints) => checkpoints.revert(harness, &msg, running).await,
                None if running => Err(evo_protocol::protocol::REVERT_BUSY.into()),
                None => Err("this engine keeps no checkpoints".into()),
            }
        }
        "queue_message" => rpc_queue_message(&lane, harness, &msg).await,
        "cancel_queued" => rpc_cancel_queued(&lane, &msg).await,
        "clear_queue" => rpc_clear_queue(&lane).await,
        "navigate" => rpc_navigate(&lane, &msg).await,
        "get_available_models" => Ok(rpc_get_available_models(&rpc_providers.snapshot())),
        "oauth" => rpc_oauth(&oauth_snapshot, &msg),
        "set_api_key" => match rpc_set_api_key(&msg).await {
            Ok(mut result) => {
                let reload = rpc_reload_providers(harness, &rpc_providers).await;
                result["requiresRestart"] = serde_json::json!(rpc_providers.reload.is_none());
                result["reload"] = reload;
                Ok(result)
            }
            Err(error) => Err(error),
        },
        // Skills (incl. commands), templates and agent types for the
        // desktop's Customize view and the composer's `/` menu.
        "list_customizations" => rpc_list_customizations(harness, &rpc_providers).await,
        // Switch a skill on or off (or limit it), then reload resources.
        "set_skill_override" => {
            let name = msg
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim();
            let state = msg
                .get("state")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("on");
            if name.is_empty() {
                Err("`name` is required".to_string())
            } else {
                match crate::customize::set_override(name, state) {
                    Ok(()) => Ok(rpc_reload_resources(harness, &rpc_providers).await),
                    Err(error) => Err(error),
                }
            }
        }
        // Customize → Code intelligence.
        "list_language_servers" => Ok(crate::tools::lsp::describe(&rpc_cwd(&rpc_providers)).await),
        "install_language_server" | "uninstall_language_server" | "set_language_server_enabled" => {
            let id = msg
                .get("server")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            let done = match kind.as_str() {
                "install_language_server" => crate::tools::lsp::start_install(&id),
                "uninstall_language_server" => crate::tools::lsp::uninstall(&id).await,
                _ => crate::tools::lsp::set_enabled(
                    &id,
                    msg.get("enabled")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true),
                ),
            };
            match done {
                Ok(()) => Ok(crate::tools::lsp::describe(&rpc_cwd(&rpc_providers)).await),
                Err(error) => Err(error),
            }
        }
        "set_code_intelligence_options" => {
            let flag = |key: &str| msg.get(key).and_then(serde_json::Value::as_bool);
            match crate::tools::lsp::set_options(flag("editDiagnostics"), flag("lspTool")) {
                Ok(()) => Ok(crate::tools::lsp::describe(&rpc_cwd(&rpc_providers)).await),
                Err(error) => Err(error),
            }
        }
        // Settings → Office: the LibreOffice runtime (`office.rs`).
        "office_status"
        | "office_install"
        | "office_cancel_install"
        | "office_dismiss_error"
        | "office_uninstall" => crate::office::manage(kind.as_str()),
        "office_convert" => {
            let path = msg
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if path.is_empty() {
                Err("`path` is required".to_string())
            } else {
                crate::office::convert(path).await
            }
        }
        // The Memory panel. Changes re-read this chat's resources so its
        // prompt has the new index; the app reloads the other idle chats.
        "list_memories" => {
            crate::memory::describe(&rpc_cwd(&rpc_providers), rpc_chat_memory(&rpc_providers))
        }
        // The changes indexing made, and undoing one
        // (docs/features/memory-topics-and-chat-recall/spec.md, FR-29).
        "list_memory_changes" => crate::memory::changes(
            &rpc_cwd(&rpc_providers),
            msg.get("limit")
                .and_then(serde_json::Value::as_u64)
                .map_or(100, |limit| limit.min(200) as u32),
        ),
        "undo_memory_change" => {
            let cwd = rpc_cwd(&rpc_providers);
            let change = msg.get("change").and_then(serde_json::Value::as_i64);
            match change
                .ok_or_else(|| "`change` is required".to_string())
                .and_then(|id| crate::memory::undo_change(&cwd, id))
            {
                Ok(()) => {
                    let _ = rpc_reload_resources(harness, &rpc_providers).await;
                    crate::memory::changes(&cwd, 100)
                }
                Err(error) => Err(error),
            }
        }
        // **Reset memory** (FR-9): every topic in every scope goes.
        // A retro's card (learning-layers FR-21): a channel line, not a
        // message, so no mate is woken by it.
        "channel_post_retro" => match crate::channel::coordinator::active() {
            Some(channel) => {
                channel
                    .post_retro(
                        harness,
                        msg.get("card").cloned().unwrap_or(serde_json::Value::Null),
                    )
                    .await
            }
            None => Err("this chat is not a channel".to_string()),
        },
        // A board line from a mate's board tool (evo-mates-threads-board
        // FR-13): shown in the channel, never delivered to mates.
        "channel_post_line" => match crate::channel::coordinator::active() {
            Some(channel) => {
                let text = msg.get("text").and_then(|v| v.as_str()).unwrap_or_default();
                let card = msg.get("card").and_then(|v| v.as_str()).unwrap_or_default();
                let card_id = msg
                    .get("cardId")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                channel
                    .post_board_line(harness, text, card, card_id, false)
                    .await;
                Ok(serde_json::json!({ "posted": true }))
            }
            None => Err("this chat is not a channel".to_string()),
        },
        // A membership line from the person's change of the channel
        // (evo-mates-team-work FR-11): shown, never delivered.
        "channel_post_notice" => match crate::channel::coordinator::active() {
            Some(channel) => {
                let field = |key: &str| msg.get(key).and_then(|v| v.as_str()).unwrap_or_default();
                let author = msg.get("author").and_then(|v| v.as_str());
                channel
                    .post_notice(harness, field("notice"), field("text"), author)
                    .await;
                Ok(serde_json::json!({ "posted": true }))
            }
            None => Err("this chat is not a channel".to_string()),
        },
        // A mate's `share_to` into this channel (evo-mates-threads-board
        // FR-18): a share card, read as information, waking nobody.
        "channel_post_share" => match crate::channel::coordinator::active() {
            Some(channel) => {
                let field = |key: &str| {
                    msg.get(key)
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string()
                };
                let files: Vec<String> = msg
                    .get("files")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|f| f.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                channel
                    .post_share(harness, &field("by"), &field("from"), &field("text"), files)
                    .await
            }
            None => Err("this chat is not a channel".to_string()),
        },
        // Whether a line is a question a reaction answers (evo-mates-messaging FR-19).
        "channel_open_question" => match crate::channel::coordinator::active() {
            Some(channel) => {
                channel.restore(harness).await;
                let line = msg.get("line").and_then(|v| v.as_str()).unwrap_or_default();
                Ok(serde_json::json!({ "state": channel.open_question_state(line) }))
            }
            None => Err("this chat is not a channel".to_string()),
        },
        // A mate reacted: the open job weighs it as an answer (FR-20).
        "channel_mate_reacted" => match crate::channel::coordinator::active() {
            Some(channel) => {
                let field = |key: &str| {
                    msg.get(key)
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string()
                };
                let taken =
                    channel.mate_reacted(&field("mate"), &field("line"), &field("reaction"));
                Ok(serde_json::json!({ "taken": taken }))
            }
            None => Err("this chat is not a channel".to_string()),
        },
        // A channel line's author, for a mate's `react` (evo-mates-messaging FR-4).
        "channel_line" => match crate::channel::coordinator::active() {
            Some(channel) => {
                channel.restore(harness).await;
                let line = msg.get("line").and_then(|v| v.as_str()).unwrap_or_default();
                match channel.line_author(line) {
                    Some(author) => Ok(serde_json::json!({ "author": author })),
                    None => Err(format!("no line {line} in this channel")),
                }
            }
            None => Err("this chat is not a channel".to_string()),
        },
        "reset_memory" => {
            let cwd = rpc_cwd(&rpc_providers);
            match crate::memory::reset() {
                Ok(deleted) => {
                    let _ = rpc_reload_resources(harness, &rpc_providers).await;
                    crate::memory::describe(&cwd, rpc_chat_memory(&rpc_providers)).map(
                        |mut state| {
                            state["deleted"] = serde_json::json!(deleted);
                            state
                        },
                    )
                }
                Err(error) => Err(error),
            }
        }
        "save_memory" | "delete_memory" | "set_memory_enabled" | "set_memory_settings" => {
            let cwd = rpc_cwd(&rpc_providers);
            let mut conflict: Option<serde_json::Value> = None;
            let text = |key: &str| {
                msg.get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            let done = match kind.as_str() {
                // A save is refused when the topic changed since the
                // panel opened it (learning-layers FR-3).
                "save_memory" => crate::memory::Scope::parse(&text("scope")).and_then(|scope| {
                    let previous = text("previous");
                    let hash = text("hash");
                    crate::memory::save(
                        &cwd,
                        scope,
                        &text("name"),
                        &text("description"),
                        &text("kind"),
                        &text("content"),
                        (!previous.is_empty()).then_some(previous.as_str()),
                        (!hash.is_empty()).then_some(hash.as_str()),
                    )
                    .map(|saved| match saved {
                        crate::memory::Saved::Done(_) => {}
                        crate::memory::Saved::Conflict(current) => {
                            conflict = Some(current);
                        }
                    })
                }),
                "delete_memory" => crate::memory::Scope::parse(&text("scope"))
                    .and_then(|scope| crate::memory::delete(&cwd, scope, &text("name"))),
                "set_memory_settings" => {
                    let flag = |key: &str| msg.get(key).and_then(serde_json::Value::as_bool);
                    flag("sensitive")
                        .map_or(Ok(()), crate::memory::set_sensitive)
                        .and_then(|()| {
                            flag("usePersonal")
                                .map_or(Ok(()), |on| crate::memory::set_personal(&cwd, on))
                        })
                }
                _ => crate::memory::set_enabled(
                    msg.get("enabled")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true),
                ),
            };
            match done {
                Ok(()) => {
                    let _ = rpc_reload_resources(harness, &rpc_providers).await;
                    crate::memory::describe(&cwd, rpc_chat_memory(&rpc_providers)).map(
                        |mut described| {
                            if let Some(current) = conflict {
                                described["conflict"] = serde_json::json!({ "current": current });
                            }
                            described
                        },
                    )
                }
                Err(error) => Err(error),
            }
        }
        // Customize → Instructions.
        "list_instructions" => {
            let cwd = rpc_cwd(&rpc_providers);
            crate::instructions::describe(&cwd, crate::hooks::trusted())
        }
        "save_instructions" => {
            let cwd = rpc_cwd(&rpc_providers);
            let scope = msg
                .get("scope")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let content = msg
                .get("content")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            match crate::instructions::save(&cwd, scope, content) {
                Ok(()) => {
                    // Re-read so this chat's next turn has them.
                    let _ = rpc_reload_resources(harness, &rpc_providers).await;
                    crate::instructions::describe(&cwd, crate::hooks::trusted())
                }
                Err(error) => Err(error),
            }
        }
        // Customize → Skills settings; reloads so the listing follows.
        "set_skill_settings" => {
            let budget = msg.get("listingBudget").and_then(serde_json::Value::as_u64);
            let shell_off = msg
                .get("shellDisabled")
                .and_then(serde_json::Value::as_bool);
            match crate::customize::set_skill_settings(budget, shell_off) {
                Ok(()) => Ok(rpc_reload_resources(harness, &rpc_providers).await),
                Err(error) => Err(error),
            }
        }
        // Re-read skills, templates and extensions (files changed on disk,
        // or another engine changed an override).
        "reload_resources" => {
            crate::plugins::reload();
            crate::hooks::reload();
            Ok(rpc_reload_resources(harness, &rpc_providers).await)
        }
        // The plugin host API for plugins' hooks (plugin-settings FR-26).
        "set_plugin_host" => {
            let url = msg.get("url").and_then(serde_json::Value::as_str);
            let keys = msg.get("keys").and_then(serde_json::Value::as_object);
            match (url, keys) {
                (Some(url), Some(keys)) => {
                    let keys: std::collections::HashMap<String, String> = keys
                        .iter()
                        .filter_map(|(id, key)| Some((id.clone(), key.as_str()?.to_string())))
                        .collect();
                    let count = keys.len();
                    crate::hooks::set_plugin_host(crate::hooks::PluginHost {
                        url: url.to_string(),
                        keys,
                    });
                    Ok(serde_json::json!({ "plugins": count }))
                }
                _ => Err("set_plugin_host needs `url` and `keys`".to_string()),
            }
        }
        // Customize → Hooks: the hooks in effect, problems, recent runs.
        "list_hooks" => {
            crate::hooks::reload();
            Ok(crate::hooks::describe())
        }
        "set_hooks_disabled" => {
            let disabled = msg
                .get("disabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            crate::hooks::set_disabled(disabled).map(|()| crate::hooks::describe())
        }
        // Approval modes (docs/features/approval-modes): the mode applies
        // from the next tool call, even in the middle of a run.
        // Settings → Sandbox changed a limit (session-roles-and-mail FR-5).
        "set_limits" => match msg
            .get("maxRunningSubagents")
            .and_then(serde_json::Value::as_u64)
        {
            Some(limit) => {
                crate::tools::agent::set_running_limit(limit as usize);
                Ok(serde_json::json!({
                    "maxRunningSubagents": crate::tools::agent::running_limit()
                }))
            }
            None => Err("maxRunningSubagents must be a number".to_string()),
        },
        "set_approval_mode" => {
            match msg
                .get("mode")
                .and_then(serde_json::Value::as_str)
                .and_then(crate::approval::ApprovalMode::parse)
            {
                Some(mode) => {
                    let state = crate::approval::global();
                    state.set_mode(mode);
                    Ok(state.snapshot())
                }
                None => Err("mode must be ask, auto-edits or auto".to_string()),
            }
        }
        // Code mode (docs/features/code-mode/spec.md, FR-2): `run_code`
        // is offered, or not, from the next model request.
        // The style and the declarations' budget come with it when the
        // person changed them (FR-24, FR-25); absent ones stay.
        "set_code_mode" => match msg.get("enabled").and_then(serde_json::Value::as_bool) {
            Some(on) => {
                let style = match msg.get("style").and_then(serde_json::Value::as_str) {
                    None => Ok(None),
                    Some(text) => crate::code_mode::Style::parse(text)
                        .map(Some)
                        .ok_or_else(|| "style must be on or only".to_string()),
                };
                match style {
                    Err(error) => Err(error),
                    Ok(style) => {
                        crate::code_mode::set(on);
                        if let Some(style) = style {
                            crate::code_mode::set_style(style);
                        }
                        if let Some(tokens) =
                            msg.get("inlineBudget").and_then(serde_json::Value::as_u64)
                        {
                            crate::code_mode::set_inline_budget(tokens as usize);
                        }
                        crate::code_mode::apply(harness).await.map(|()| {
                            serde_json::json!({
                                "codeMode": on,
                                "codeModeStyle": crate::code_mode::style().as_str(),
                                "codeInlineBudget": crate::code_mode::inline_budget(),
                            })
                        })
                    }
                }
            }
            None => Err("enabled must be true or false".to_string()),
        },
        // Auto-compact (docs/features/auto-compact-threshold/spec.md, FR-3):
        // a run in progress keeps its settings; the next run uses these.
        // Web settings (web-search-and-fetch FR-11): saved in
        // settings.json and applied to this chat from its next request.
        "get_web_settings" => Ok(rpc_web_settings()),
        "set_web_settings" => match msg.get("nativeSearch").and_then(serde_json::Value::as_bool) {
            Some(on) => crate::settings::update_settings_value(|settings| {
                settings.insert("webNativeSearch".into(), serde_json::Value::Bool(on));
            })
            .map(|()| {
                harness.set_native_web(on);
                rpc_web_settings()
            }),
            None => Err("set_web_settings requires `nativeSearch`".to_string()),
        },
        "set_compaction" => {
            crate::settings::apply_compaction_change(harness.compaction_settings(), &msg).map(
                |applied| {
                    harness.set_compaction(applied);
                    serde_json::json!({
                        "enabled": applied.enabled,
                        "triggerPercent": applied.trigger_percent,
                    })
                },
            )
        }
        "get_approval_state" => Ok(crate::approval::global().snapshot()),
        "clear_approval_grants" => {
            let state = crate::approval::global();
            state.clear_grants();
            Ok(state.snapshot())
        }
        "get_context_breakdown" => {
            Ok(crate::context_breakdown::breakdown(&lane, harness, oauth_snapshot.as_ref()).await)
        }
        // Another engine (a parallel chat in the desktop) changed the
        // credentials or provider settings: rebuild provider runtimes from
        // what is saved now.
        "reload_providers" => Ok(rpc_reload_providers(harness, &rpc_providers).await),
        "get_providers" => Ok(crate::provider_settings::list(&rpc_package_manifests(
            oauth_snapshot.as_ref(),
        ))),
        "set_provider" => {
            rpc_set_provider(harness, &rpc_providers, oauth_snapshot.as_ref(), &msg).await
        }
        "remove_provider" => {
            rpc_remove_provider(harness, &rpc_providers, oauth_snapshot.as_ref(), &msg).await
        }
        "provider_login" => match rpc_provider_id(&msg) {
            Ok(provider) => crate::provider_login::begin(provider)
                .await
                .map(|state| serde_json::json!({"provider": provider, "login": state})),
            Err(error) => Err(error),
        },
        "get_provider_usage" => match rpc_provider_id(&msg) {
            Ok(provider) => crate::provider_usage::get(provider)
                .await
                .and_then(|usage| serde_json::to_value(usage).map_err(|e| e.to_string())),
            Err(error) => Err(error),
        },
        "provider_login_cancel" => match rpc_provider_id(&msg) {
            Ok(provider) => {
                crate::provider_login::cancel(provider);
                Ok(serde_json::json!({"provider": provider}))
            }
            Err(error) => Err(error),
        },
        "refresh_models_catalog" => match crate::models_dev::refresh(true).await {
            Ok(changed) => {
                let reload = if changed {
                    rpc_reload_providers(harness, &rpc_providers).await
                } else {
                    serde_json::Value::Null
                };
                Ok(serde_json::json!({
                    "changed": changed,
                    "modelsDev": crate::models_dev::status(),
                    "reload": reload,
                }))
            }
            Err(error) => Err(error),
        },
        "refresh_provider_models" => {
            rpc_refresh_provider_models(harness, &rpc_providers, oauth_snapshot.as_ref(), &msg)
                .await
        }
        "set_model" if run_active.load(std::sync::atomic::Ordering::Acquire) => {
            Err("cannot set model while a run or prompt validation is active".into())
        }
        "set_model" => rpc_set_model(&lane, &rpc_providers.snapshot(), &msg).await,
        "get_default_model" => rpc_get_default_model(),
        "set_default_model" => rpc_set_default_model(&rpc_providers.snapshot(), &msg),
        "get_available_thinking_levels" => Ok(rpc_get_available_thinking_levels(&lane).await),
        "set_thinking_level" => rpc_set_thinking_level(&lane, &msg).await,
        "ping" => Ok(serde_json::json!({"pong": true})),
        // Side chat: `op` is start | new | status | cancel | clear (see side_questions.rs).
        // Answers stream into the thread; the host polls `status` for the snapshot.
        "side_question" => {
            let args = serde_json::json!({
                "op": msg.get("op").cloned().unwrap_or(serde_json::Value::Null),
                "question": msg.get("question").cloned().unwrap_or(serde_json::Value::Null),
            });
            side_questions
                .handle(
                    harness,
                    RPC_SIDE_CHAT_OWNER,
                    args,
                    Arc::new(|_| Ok(serde_json::Value::Null)),
                )
                .await
        }
        // Subagents report, wake their parent and are cancelled through
        // the session mesh (`mesh` above, crate::mesh).
        other => Err(format!("unknown command type: {other}")),
    }
}
