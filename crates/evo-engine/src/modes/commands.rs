//! Answers to the RPC commands that reply once (`get_state`, `set_model`,
//! `list_memories`, …): everything except the streaming and long-running
//! commands the loop in [`super::rpc_with_io`] handles itself.

use super::*;
use crate::rpc::protocol::Command;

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

/// The reply to one command. The match is exhaustive over [`Command`], so a
/// command added to the table without an answer here or in the loop does not
/// compile.
// The keelgate build answers fewer commands and needs less of the context.
#[cfg_attr(not(feature = "full"), allow(unused_variables))]
pub(super) async fn answer(
    ctx: Answerer<'_, '_>,
    command: Command,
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
    match command {
        Command::Abort { .. } if run_active.load(std::sync::atomic::Ordering::Acquire) => {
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
        Command::Abort { .. } => {
            let result = lane.abort().await;
            external_tools.abort();
            abort_result_reply(result)
        }
        Command::ConfigureExternalTools { .. } => {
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
        Command::ExternalToolResponse { .. } => external_tools
            .respond(&msg)
            .map(|accepted| serde_json::json!({"accepted": accepted})),
        Command::ExternalToolWaiting { .. } => external_tools
            .waiting(&msg)
            .map(|accepted| serde_json::json!({"accepted": accepted})),
        Command::GetState { .. } => Ok(rpc_get_state(&lane, harness).await),
        Command::GetMessages { .. } => rpc_get_messages(&lane, harness, &msg).await,
        Command::GetSessionBranch { .. } => rpc_get_session_branch(harness, &msg).await,
        // Turn checkpoints (checkpoints.rs; docs/features/source-control).
        #[cfg(feature = "full")]
        Command::ListCheckpoints { .. } => match &checkpoints {
            Some(checkpoints) => checkpoints.list(harness).await,
            None => Ok(serde_json::json!({ "checkpoints": [] })),
        },
        #[cfg(feature = "full")]
        Command::RevertTurn { .. } => {
            let running = run_active.load(std::sync::atomic::Ordering::Acquire);
            match &checkpoints {
                Some(checkpoints) => checkpoints.revert(harness, &msg, running).await,
                None if running => Err(evo_protocol::protocol::REVERT_BUSY.into()),
                None => Err("this engine keeps no checkpoints".into()),
            }
        }
        Command::QueueMessage { .. } => rpc_queue_message(&lane, harness, &msg).await,
        Command::CancelQueued { .. } => rpc_cancel_queued(&lane, &msg).await,
        Command::ClearQueue { .. } => rpc_clear_queue(&lane).await,
        #[cfg(feature = "full")]
        Command::Navigate { .. } => rpc_navigate(&lane, &msg).await,
        Command::GetAvailableModels { .. } => {
            Ok(rpc_get_available_models(&rpc_providers.snapshot()))
        }
        #[cfg(feature = "full")]
        Command::OAuth { .. } => rpc_oauth(&oauth_snapshot, &msg),
        #[cfg(feature = "full")]
        Command::SetApiKey { .. } => match rpc_set_api_key(&msg).await {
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
        #[cfg(feature = "full")]
        Command::ListCustomizations { .. } => {
            rpc_list_customizations(harness, &rpc_providers).await
        }
        // Switch a skill on or off (or limit it), then reload resources.
        #[cfg(feature = "full")]
        Command::SetSkillOverride { .. } => {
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
        #[cfg(feature = "full")]
        Command::ListLanguageServers { .. } => {
            Ok(crate::tools::lsp::describe(&rpc_cwd(&rpc_providers)).await)
        }
        #[cfg(feature = "full")]
        Command::InstallLanguageServer { .. }
        | Command::UninstallLanguageServer { .. }
        | Command::SetLanguageServerEnabled { .. } => {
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
        #[cfg(feature = "full")]
        Command::SetCodeIntelligenceOptions { .. } => {
            let flag = |key: &str| msg.get(key).and_then(serde_json::Value::as_bool);
            match crate::tools::lsp::set_options(flag("editDiagnostics"), flag("lspTool")) {
                Ok(()) => Ok(crate::tools::lsp::describe(&rpc_cwd(&rpc_providers)).await),
                Err(error) => Err(error),
            }
        }
        // Settings → Office: the LibreOffice runtime (`office.rs`).
        #[cfg(feature = "full")]
        Command::OfficeStatus { .. }
        | Command::OfficeInstall { .. }
        | Command::OfficeCancelInstall { .. }
        | Command::OfficeDismissError { .. }
        | Command::OfficeUninstall { .. } => crate::office::manage(kind.as_str()),
        #[cfg(feature = "full")]
        Command::OfficeConvert { .. } => {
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
        #[cfg(feature = "full")]
        Command::ListMemories { .. } => {
            crate::memory::describe(&rpc_cwd(&rpc_providers), rpc_chat_memory(&rpc_providers))
        }
        // The changes indexing made, and undoing one
        // (docs/features/memory-topics-and-chat-recall/spec.md, FR-29).
        #[cfg(feature = "full")]
        Command::ListMemoryChanges { .. } => crate::memory::changes(
            &rpc_cwd(&rpc_providers),
            msg.get("limit")
                .and_then(serde_json::Value::as_u64)
                .map_or(100, |limit| limit.min(200) as u32),
        ),
        #[cfg(feature = "full")]
        Command::UndoMemoryChange { .. } => {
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
        #[cfg(feature = "full")]
        Command::ChannelPostRetro { .. } => match crate::channel::coordinator::active() {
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
        #[cfg(feature = "full")]
        Command::ChannelPostLine { .. } => match crate::channel::coordinator::active() {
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
        #[cfg(feature = "full")]
        Command::ChannelPostNotice { .. } => match crate::channel::coordinator::active() {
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
        #[cfg(feature = "full")]
        Command::ChannelPostShare { .. } => match crate::channel::coordinator::active() {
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
        #[cfg(feature = "full")]
        Command::ChannelOpenQuestion { .. } => match crate::channel::coordinator::active() {
            Some(channel) => {
                channel.restore(harness).await;
                let line = msg.get("line").and_then(|v| v.as_str()).unwrap_or_default();
                Ok(serde_json::json!({ "state": channel.open_question_state(line) }))
            }
            None => Err("this chat is not a channel".to_string()),
        },
        // A mate reacted: the open job weighs it as an answer (FR-20).
        #[cfg(feature = "full")]
        Command::ChannelMateReacted { .. } => match crate::channel::coordinator::active() {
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
        #[cfg(feature = "full")]
        Command::ChannelLine { .. } => match crate::channel::coordinator::active() {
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
        #[cfg(feature = "full")]
        Command::ResetMemory { .. } => {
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
        #[cfg(feature = "full")]
        Command::SaveMemory { .. }
        | Command::DeleteMemory { .. }
        | Command::SetMemoryEnabled { .. }
        | Command::SetMemorySettings { .. } => {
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
        #[cfg(feature = "full")]
        Command::ListInstructions { .. } => {
            let cwd = rpc_cwd(&rpc_providers);
            crate::instructions::describe(&cwd, crate::hooks::trusted())
        }
        #[cfg(feature = "full")]
        Command::SaveInstructions { .. } => {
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
        #[cfg(feature = "full")]
        Command::SetSkillSettings { .. } => {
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
        #[cfg(feature = "full")]
        Command::ReloadResources { .. } => {
            crate::plugins::reload();
            crate::hooks::reload();
            Ok(rpc_reload_resources(harness, &rpc_providers).await)
        }
        // The plugin host API for plugins' hooks (plugin-settings FR-26).
        #[cfg(feature = "full")]
        Command::SetPluginHost { .. } => {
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
        #[cfg(feature = "full")]
        Command::ListHooks { .. } => {
            crate::hooks::reload();
            Ok(crate::hooks::describe())
        }
        #[cfg(feature = "full")]
        Command::SetHooksDisabled { .. } => {
            let disabled = msg
                .get("disabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            crate::hooks::set_disabled(disabled).map(|()| crate::hooks::describe())
        }
        // Approval modes (docs/features/approval-modes): the mode applies
        // from the next tool call, even in the middle of a run.
        // Settings → Sandbox changed a limit (session-roles-and-mail FR-5).
        #[cfg(feature = "full")]
        Command::SetLimits { .. } => match msg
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
        Command::SetApprovalMode { .. } => {
            match msg
                .get("mode")
                .and_then(serde_json::Value::as_str)
                .and_then(crate::approval::ApprovalMode::parse)
            {
                // Nobody answers a question in the keelgate build.
                Some(mode)
                    if cfg!(not(feature = "full"))
                        && mode != crate::approval::ApprovalMode::Auto =>
                {
                    Err("this build asks nothing: the mode is always auto".to_string())
                }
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
        #[cfg(feature = "full")]
        Command::SetCodeMode { .. } => {
            match msg.get("enabled").and_then(serde_json::Value::as_bool) {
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
            }
        }
        // Auto-compact (docs/features/auto-compact-threshold/spec.md, FR-3):
        // a run in progress keeps its settings; the next run uses these.
        // Web settings (web-search-and-fetch FR-11): saved in
        // settings.json and applied to this chat from its next request.
        #[cfg(feature = "full")]
        Command::GetWebSettings { .. } => Ok(rpc_web_settings()),
        #[cfg(feature = "full")]
        Command::SetWebSettings { .. } => {
            match msg.get("nativeSearch").and_then(serde_json::Value::as_bool) {
                Some(on) => crate::settings::update_settings_value(|settings| {
                    settings.insert("webNativeSearch".into(), serde_json::Value::Bool(on));
                })
                .map(|()| {
                    harness.set_native_web(on);
                    rpc_web_settings()
                }),
                None => Err("set_web_settings requires `nativeSearch`".to_string()),
            }
        }
        Command::SetCompaction { .. } => {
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
        Command::GetApprovalState { .. } => Ok(crate::approval::global().snapshot()),
        #[cfg(feature = "full")]
        Command::ClearApprovalGrants { .. } => {
            let state = crate::approval::global();
            state.clear_grants();
            Ok(state.snapshot())
        }
        #[cfg(feature = "full")]
        Command::GetContextBreakdown { .. } => {
            Ok(crate::context_breakdown::breakdown(&lane, harness, oauth_snapshot.as_ref()).await)
        }
        // Another engine (a parallel chat in the desktop) changed the
        // credentials or provider settings: rebuild provider runtimes from
        // what is saved now.
        #[cfg(feature = "full")]
        Command::ReloadProviders { .. } => Ok(rpc_reload_providers(harness, &rpc_providers).await),
        #[cfg(feature = "full")]
        Command::GetProviders { .. } => Ok(crate::provider_settings::list(&rpc_package_manifests(
            oauth_snapshot.as_ref(),
        ))),
        #[cfg(feature = "full")]
        Command::SetProvider { .. } => {
            rpc_set_provider(harness, &rpc_providers, oauth_snapshot.as_ref(), &msg).await
        }
        #[cfg(feature = "full")]
        Command::SaveEndpoint { .. } => {
            rpc_save_endpoint(harness, &rpc_providers, oauth_snapshot.as_ref(), &msg).await
        }
        #[cfg(feature = "full")]
        Command::RemoveProvider { .. } => {
            rpc_remove_provider(harness, &rpc_providers, oauth_snapshot.as_ref(), &msg).await
        }
        #[cfg(feature = "full")]
        Command::ProviderLogin { .. } => match rpc_provider_id(&msg) {
            Ok(provider) => crate::provider_login::begin(provider)
                .await
                .map(|state| serde_json::json!({"provider": provider, "login": state})),
            Err(error) => Err(error),
        },
        #[cfg(feature = "full")]
        Command::GetProviderUsage { .. } => match rpc_provider_id(&msg) {
            Ok(provider) => crate::provider_usage::get(provider)
                .await
                .and_then(|usage| serde_json::to_value(usage).map_err(|e| e.to_string())),
            Err(error) => Err(error),
        },
        #[cfg(feature = "full")]
        Command::ProviderLoginCancel { .. } => match rpc_provider_id(&msg) {
            Ok(provider) => {
                crate::provider_login::cancel(provider);
                Ok(serde_json::json!({"provider": provider}))
            }
            Err(error) => Err(error),
        },
        #[cfg(feature = "full")]
        Command::RefreshModelsCatalog { .. } => match crate::models_dev::refresh(true).await {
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
        #[cfg(feature = "full")]
        Command::RefreshProviderModels { .. } => {
            rpc_refresh_provider_models(harness, &rpc_providers, oauth_snapshot.as_ref(), &msg)
                .await
        }
        Command::SetModel { .. } if run_active.load(std::sync::atomic::Ordering::Acquire) => {
            Err("cannot set model while a run or prompt validation is active".into())
        }
        Command::SetModel { .. } => rpc_set_model(&lane, &rpc_providers.snapshot(), &msg).await,
        Command::GetDefaultModel { .. } => rpc_get_default_model(),
        #[cfg(feature = "full")]
        Command::SetDefaultModel { .. } => rpc_set_default_model(&rpc_providers.snapshot(), &msg),
        Command::GetAvailableThinkingLevels { .. } => {
            Ok(rpc_get_available_thinking_levels(&lane).await)
        }
        Command::SetThinkingLevel { .. } => rpc_set_thinking_level(&lane, &msg).await,
        Command::Ping { .. } => Ok(serde_json::json!({"pong": true})),
        // Side chat: `op` is start | new | status | cancel | clear (see side_questions.rs).
        // Answers stream into the thread; the host polls `status` for the snapshot.
        #[cfg(feature = "full")]
        Command::SideQuestion { .. } => {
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
        // Handled by the RPC loop itself, which never passes them here.
        Command::Prompt { .. }
        | Command::Compact { .. }
        | Command::Mesh { .. }
        | Command::UiDialogResponse { .. }
        | Command::OfficePreview { .. }
        | Command::DocumentVersionsGet { .. }
        | Command::DocumentVersionsAct { .. }
        | Command::DraftCommitMessage { .. }
        | Command::FindEndpointModels { .. }
        | Command::TestEndpoint { .. }
        | Command::Stop { .. } => Err(format!("{kind} is handled by the RPC loop")),
        #[cfg(not(feature = "full"))]
        _ => Err(format!("{kind} is not in this build")),
    }
}
