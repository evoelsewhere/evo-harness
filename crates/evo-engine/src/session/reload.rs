//! Live reloads: `/reload` of skills, prompts and plugins, and provider hot-swaps when credentials change.

use super::*;

/// The cell that holds the live `ExtensionSession` across a `/reload`. Cloned
/// into every site that needs the current session (the TUI, the reload
/// callback). On reload the old session is `replace`d out (its `active` flag
/// flipped) and the fresh one stored atomically. In-flight callbacks retain
/// the old keepalive until they return; callers never observe an empty
/// placeholder during the swap.
pub type ExtensionSessionCell = Arc<Mutex<ExtensionSession>>;

/// The cell that holds the live `ActionBridge` across a `/reload`. A plugin
/// stores the bridge's raw `user_data` pointer during `register`; on reload the
/// old bridge is `invalidate`d (in-flight calls fail fast) and the fresh one
/// `store`d. The fresh session's plugins are handed the fresh bridge pointer.
pub type ActionBridgeCell = Arc<Mutex<Option<Arc<evo_extensions::ActionBridge>>>>;

/// Everything `/reload` needs to rebuild extension + resource state into a live
/// harness. Built once in [`build`] (alongside the harness) and held by the TUI
/// (cloned into the reload callback the bridge carries + the `/reload` command
/// handler). The harness itself is NOT held here — the TUI already owns a
/// `&AgentHarness` / a clone; passing it at the call site keeps this struct
/// free of a harness back-reference (so it can be `Clone` and moved into the
/// reload callback without borrowing the harness).
#[derive(Clone)]
pub struct ReloadContext {
    pub(super) resource_leases: Arc<Vec<crate::resource_management::Lease>>,
    /// The live extension-session cell (swapped on reload).
    pub extension_session: ExtensionSessionCell,
    /// The session's plugin-tool context (`cwd` + session id), reused — not
    /// rebuilt — on reload so the rebuilt adapters keep serving the SAME
    /// session. A reload that made a fresh context would leave every plugin
    /// tool without a session id until the next launch.
    pub tool_context: evo_extensions::ToolCallContext,
    /// The live action-bridge cell (swapped + old invalidated on reload).
    pub action_bridge: ActionBridgeCell,
    /// The extension status registry the TUI renders in its footer (`SetStatus`).
    /// Lives in the context (not the cell) so it survives a bridge swap.
    pub ext_status: evo_extensions::ExtensionStatusMailbox,
    /// The extension editor-text queue the TUI drains into the prompt editor
    /// (`SetEditorText`, runtime action 19). Lives in the context (not the cell)
    /// so it survives a bridge swap — exactly like `ext_status`. A voice plugin
    /// writes a transcription here as a *draft*; the TUI applies it, starts the
    /// optional auto-send countdown, and submits through the normal path so the
    /// user bubble renders as usual.
    pub editor_text: evo_extensions::EditorTextMailbox,
    /// Shared authenticated model catalog for runtime actions and the TUI.
    /// Provider-package reloads replace it together with the runtime bindings.
    pub catalog: Arc<std::sync::RwLock<Vec<evo_ai::Model>>>,
    /// Current configured provider runtimes. Replaced after package reload so
    /// subsequent reloads cannot recover stale plugin snapshots.
    pub providers: Arc<std::sync::RwLock<Vec<Arc<dyn Provider>>>>,
    /// The ambient runtime handle (captured in `build`) — `PluggableProvider`
    /// + the fresh `ActionBridge` need a captured `Handle` to spawn from any
    /// thread.
    pub runtime: tokio::runtime::Handle,
    /// The cwd (for static resource-dir resolution + context-file walk).
    pub cwd: PathBuf,
    /// The project-trust decision captured before provider and session setup.
    /// Startup consumers reuse this value so extension code cannot change the
    /// effective policy by mutating the process cwd while it is loading.
    pub project_trusted: bool,
    /// Theme file paths contributed by extensions via `resources_discover`,
    /// shared so the TUI theme registry can merge them. Filled at startup,
    /// replaced on every `/reload` (paths are unattributed — the v1 divergence
    /// documented in `evo-extensions::resources`).
    pub discovered_theme_paths: Arc<std::sync::Mutex<Vec<String>>>,
    /// The parsed args (cloned) — `--no-*`/`--tools`/`--exclude-tools`/
    /// `--extensions-dir`/`--no-extensions`/`--system-prompt`/etc all apply on
    /// reload exactly as at startup (a reload re-reads the same flags; it does
    /// not pick up argv changes mid-session, which is the right contract — evo's
    /// `/reload` re-runs discovery with the same config). `session_dir` holds
    /// the resolved startup root, including saved settings/environment defaults.
    pub args: Args,
    /// The resolved model + thinking level (the harness's active model stays
    /// unless `set_model` changed it; reload does not touch the model).
    pub resolved_model: evo_ai::Model,
    /// The broadcast emitter the harness was built with. Reload rebuilds the
    /// `TeeEmitter` over the fresh `ExtensionEmitter` (the old tee's extension
    /// child is dropped, unsubscribing from the old registry). The broadcast
    /// half stays live the whole session (the TUI's drain task holds the
    /// receiver), so we keep a handle to re-wrap.
    pub broadcast: Arc<dyn evo_agent::AgentEmitter>,
    /// The session-long reload mailbox (B5d). Build creates one, installs it on
    /// the initial `ActionBridge` via [`reload_callback_from_mailbox`], and hands
    /// a clone to the TUI. The TUI installs its `TuiMessage` sender so a plugin's
    /// `runtime_action(Reload)` signals the main loop — the reload routine reuses
    /// THIS mailbox (not a fresh default) when building the fresh bridge, so the
    /// bridge always carries the mailbox the TUI installed across reloads.
    pub mailbox: evo_extensions::ReloadMailbox,
    /// Session-long UI-dialog mailbox (runtime action 17). The initial bridge
    /// carries it; the TUI attaches itself and polls `take_pending` from its key
    /// loop, and `/reload` reuses THIS mailbox when it builds the fresh bridge.
    /// A detached mailbox makes `ask_user` fail with "requires an interactive
    /// UI" (headless contract).
    pub ui_dialog: evo_extensions::UiDialogMailbox,
    /// Active `evo dev` extension builder. `/reload` rebuilds it before
    /// swapping plugin sessions; its watcher signals `mailbox` after a
    /// successful background build.
    pub dev_extension: Option<Arc<crate::dev_extension::DevExtension>>,
    /// One-line notices the host should show at startup (a session directory
    /// that fell back, an untrusted adopted directory). Filled by the CLI after
    /// the build and rendered as transcript notes in the TUI; headless modes
    /// print them to stderr. Kept as data — never `eprintln!`d from here, which
    /// would corrupt the alternate screen (issue #115).
    pub startup_notices: Vec<String>,
}

impl ReloadContext {
    pub(crate) fn session_dir(&self) -> PathBuf {
        // The fallback also supports contexts constructed by embedding hosts.
        self.args
            .session_dir
            .clone()
            .unwrap_or_else(|| configured_session_dir(&self.args, &self.cwd))
    }
}

/// Dispatch a no-payload lifecycle event (e.g. `SessionStart`, `SessionShutdown`,
/// the evo-specific `BeforeTuiStart`) to every extension handler subscribed to
/// that tag, with **veto** + **timeout** semantics (P1).
///
/// Resolves the **current** extension session from the reload cell so a
/// `/reload`-swapped session is honored. Each handler runs on a blocking thread
/// with a per-event timeout ([`evo_extensions::lifecycle_timeout_for`]); a
/// handler returning [`evo_plugin_sdk::EVENT_HANDLER_ABORT`] vetoes the phase
/// and this returns `Some(reason)`. No-op (`None`) when no plugins loaded, no
/// handler subscribes, or the registry is stale.
///
/// The caller decides what a veto means: a `BeforeTuiStart` veto aborts startup
/// (never enter the TUI); `SessionStart`/`SessionShutdown` vetoes are advisory
/// (the session is already up or already closing).
pub async fn dispatch_session_event_async(
    reload_context: &ReloadContext,
    tag: evo_plugin_sdk::EventTag,
) -> Option<String> {
    // Take the snapshot Arc + keepalive, drop the session lock, then dispatch —
    // we must not hold the session cell's mutex across the await (a handler
    // could re-enter a reload path that locks it). Holding the keepalive across
    // the await keeps the cdylibs (owning the handler fn pointers) mapped even
    // if a concurrent `/reload` swaps the session cell out.
    let (snapshot, keepalive) = {
        let session = reload_context.extension_session.lock().unwrap();
        (session.snapshot_arc(), session.keepalive())
    };
    match snapshot {
        Some(snapshot) => evo_extensions::dispatch_lifecycle_event(&snapshot, tag, keepalive).await,
        None => None,
    }
}

/// Join plugin teardown before unloading modules. A detached timed-out handler
/// could still execute code in the old DLL, so it cannot safely permit a swap.
pub(super) async fn shutdown_extensions_for_reload(
    snapshot: Option<Arc<evo_extensions::RegistrySnapshot>>,
    keepalive: Arc<evo_extensions::PluginKeepalive>,
) -> Result<(), String> {
    if let Some(snapshot) = snapshot {
        tokio::task::spawn_blocking(move || {
            let _keepalive = keepalive;
            evo_extensions::dispatch_empty_event(
                &snapshot,
                evo_plugin_sdk::EventTag::SessionShutdown,
            );
        })
        .await
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// The outcome of a reload: a human-readable status line for the transcript
/// (counts of what reloaded), and whether any load diagnostics appeared.
pub struct ReloadOutcome {
    /// One-line summary for the transcript note (e.g. "Reloaded 2 plugin(s),
    /// 5 skill(s), 1 prompt(s).").
    pub summary: String,
    /// True iff at least one extension load warning fired (ABI mismatch / skip).
    pub had_warnings: bool,
    /// Formatted diagnostic lines (package / skill / prompt-template warnings)
    /// that the caller should surface in its UI. Kept out of `eprintln!`
    /// because the TUI owns the terminal: direct stderr writes during a run
    /// would corrupt the alternate-screen input row.
    pub details: Vec<String>,
    /// True iff the reload itself failed hard (e.g. the extension build or
    /// settings reload errored) and the previous resources were kept. Soft
    /// diagnostics (skill shadowing, name validation) do not set this.
    pub had_errors: bool,
    /// The project-trust policy this reload actually resolved and applied.
    /// `None` when the reload failed hard and kept the previous resources, so
    /// consumers (e.g. theme discovery) should stay on the snapshot they
    /// already match instead of re-reading a stale startup bool.
    pub project_trusted: Option<bool>,
}

pub(super) struct PreparedReloadInputs {
    pub(super) extension_dirs: Vec<PathBuf>,
    pub(super) skill_base_dirs: Vec<PathBuf>,
    pub(super) prompt_base_dirs: Vec<PathBuf>,
}

/// Append the resource sources that are specific to a reload after the
/// conventional project/global directories. Keep this order aligned with the
/// initial build: explicit CLI paths must remain available after `/reload`,
/// while discovered and package resources retain their lower precedence.
pub(super) fn append_reload_resource_paths(
    mut paths: Vec<PathBuf>,
    explicit: &[PathBuf],
    discovered: &[String],
    js_paths: &[PathBuf],
    package_paths: &[PathBuf],
) -> Vec<PathBuf> {
    paths.extend(explicit.iter().cloned());
    paths.extend(discovered.iter().map(PathBuf::from));
    paths.extend(js_paths.iter().cloned());
    paths.extend(package_paths.iter().cloned());
    paths
}

/// Re-run extension + resource discovery and push the rebuilt state into the
/// live `harness` via the B5d setters. The old `ExtensionSession` +
/// `ActionBridge` are invalidated + swapped in [`ReloadContext`]'s cells. This
/// is the single routine both `/reload` (TUI) and a plugin's
/// `runtime_action(Reload)` drive (the latter via the mailbox signal).
///
/// Returns a [`ReloadOutcome`] for the transcript. Best-effort: a failure in
/// one channel (e.g. a plugin that fails to reload) does not abort the others —
/// the reload completes with whatever loaded, mirroring evo's per-plugin
/// skip-on-error. A hard failure (e.g. the harness is closed) surfaces as an
/// error summary.
pub async fn reload_extension_resources(
    harness: &AgentHarness,
    ctx: &ReloadContext,
) -> ReloadOutcome {
    reload_extension_resources_inner(harness, ctx, || {}).await
}

pub(super) async fn reload_extension_resources_inner<F>(
    harness: &AgentHarness,
    ctx: &ReloadContext,
    after_prepare: F,
) -> ReloadOutcome
where
    F: FnOnce() + Send,
{
    if harness.has_exact_resources()
        || ctx.args.resource_config.is_some()
        || ctx.args.resource_transition.is_some()
    {
        return ReloadOutcome {
            summary:
                "Exact resource selection is restart-required; reload/dev hot apply unsupported"
                    .into(),
            had_warnings: true,
            details: Vec::new(),
            had_errors: true,
            project_trusted: None,
        };
    }
    // Resolve the arguments once for this reload. `evo dev` may append its
    // freshly staged extension directory; every subsequent loader and policy
    // decision must observe that same effective set rather than falling back
    // to the pre-dev snapshot held in `ctx.args`.
    let mut effective_args = ctx.args.clone();
    if let Some(dev) = &ctx.dev_extension {
        if let Err(error) = dev
            .rebuild()
            .and_then(|_| dev.apply_to_args(&mut effective_args))
        {
            return ReloadOutcome {
                summary: format!(
                    "Extension build failed for {}: {error}. Keeping the currently loaded version.",
                    dev.package_name()
                ),
                had_warnings: true,
                details: Vec::new(),
                had_errors: true,
                project_trusted: None,
            };
        }
    }
    let cwd_str = ctx.cwd.to_string_lossy().to_string();
    let project_trusted = resolve_project_trust(&effective_args, &ctx.cwd);
    let prepared = match prepare_reload_inputs(&effective_args, &ctx.cwd, project_trusted) {
        Ok(prepared) => prepared,
        Err(error) => {
            return ReloadOutcome {
                summary: format!(
                    "Settings reload failed: {error}. Keeping the currently loaded resources."
                ),
                had_warnings: true,
                details: Vec::new(),
                had_errors: true,
                project_trusted: None,
            };
        }
    };
    after_prepare();
    let PreparedReloadInputs {
        extension_dirs,
        skill_base_dirs,
        prompt_base_dirs,
    } = prepared;
    let mut warnings = false;

    // Shutdown callbacks must finish before a replacement can unload old DLLs.
    // Ordinary lifecycle dispatch can time out or stop on a veto; unload cleanup
    // instead joins every handler while keeping its module mapped.
    let (shutdown_snapshot, shutdown_keepalive) = {
        let session = ctx.extension_session.lock().unwrap();
        (session.snapshot_arc(), session.keepalive())
    };
    if let Err(reason) = shutdown_extensions_for_reload(shutdown_snapshot, shutdown_keepalive).await
    {
        return ReloadOutcome {
            summary: "Reload failed during extension shutdown".into(),
            had_warnings: true,
            details: vec![reason],
            had_errors: true,
            project_trusted: None,
        };
    }

    // ---- 1. Build a fresh ActionBridge + ExtensionSession ----
    // The fresh bridge carries the SAME `HarnessActionHost` (the host's harness
    // cell already points at this harness; the host impl is reusable across
    // reloads — only the bridge's staleness flag + reload callback differ). We
    // re-use the host by reading it off the OLD bridge (it's the same
    // `Arc<dyn RuntimeActionHost>`).
    let old_bridge = ctx.action_bridge.lock().unwrap().clone();
    let host: Arc<dyn evo_extensions::RuntimeActionHost> = match &old_bridge {
        Some(b) => b.clone_host(),
        None => {
            // No prior bridge (no extensions ever loaded). Build a fresh host so
            // a reload that newly discovers plugins can still drive actions.
            let (action_host, _cell) = crate::extensions_actions::HarnessActionHost::new_empty(
                ctx.catalog
                    .read()
                    .unwrap_or_else(|error| error.into_inner())
                    .clone(),
                ctx.cwd.clone(),
                ctx.runtime.clone(),
                ctx.args.unknown_flags.clone(),
                ctx.tool_context.clone(),
            );
            crate::extensions_actions::HarnessActionHost::set_harness(
                &_cell,
                Arc::new(harness.clone()),
            );
            Arc::new(action_host.with_session_dir(ctx.session_dir()))
        }
    };

    let reload_cb = evo_extensions::reload_callback_from_mailbox(ctx.mailbox.clone());
    let publish_host = Arc::clone(&host);
    let fresh_bridge = evo_extensions::ActionBridge::with_reload_and_ui(
        ctx.runtime.clone(),
        host,
        reload_cb,
        ctx.ui_dialog.clone(),
        ctx.ext_status.clone(),
        ctx.editor_text.clone(),
    );

    let extension_session = if effective_args.no_extensions {
        evo_extensions::ExtensionSession::none()
    } else {
        load_extensions_from_dirs(
            &effective_args,
            &extension_dirs,
            Some(Arc::clone(&fresh_bridge)),
            Some(ctx.resource_leases.clone()),
        )
    };
    if extension_session.is_empty() && !effective_args.no_extensions {
        // The fresh session may be empty if no cdylibs are present — not a
        // warning per se, but note it.
    }
    if effective_args.verbose {
        if let Some(s) = extension_session.summary() {
            eprintln!("reload: {s}");
        }
        report_deferred_renderers(&extension_session);
    }

    let has_package_providers = |session: &ExtensionSession| {
        session.snapshot().is_some_and(|snapshot| {
            snapshot
                .providers()
                .iter()
                .any(|provider| snapshot.provider_manifest(&provider.provider_id).is_some())
        })
    };
    let packaged = has_package_providers(&extension_session)
        || has_package_providers(&ctx.extension_session.lock().unwrap());
    let refreshed = if packaged {
        let mut args = effective_args.clone();
        if let Ok(current) = harness.lane("main").get_model().await {
            let was_package = ctx
                .extension_session
                .lock()
                .unwrap()
                .snapshot()
                .is_some_and(|snapshot| snapshot.provider_manifest(&current.provider).is_some());
            let has_replacement = extension_session.snapshot().is_some_and(|snapshot| {
                snapshot
                    .providers()
                    .iter()
                    .any(|provider| provider.provider_id == current.provider)
            });
            if was_package && !has_replacement {
                return ReloadOutcome {
                    summary: "Reload failed while resolving provider packages".into(),
                    had_warnings: true,
                    details: vec![format!(
                        "active provider package '{}' is no longer loaded",
                        current.provider
                    )],
                    had_errors: true,
                    project_trusted: None,
                };
            }
            args.provider = Some(current.provider.clone());
            args.model = Some(current.id);
            if current.provider != ctx.resolved_model.provider {
                args.api_key = None;
                args.base_url = None;
            }
        }
        match crate::provider::resolve_with_extensions(
            &args,
            &ctx.cwd,
            ctx.project_trusted,
            &extension_session,
        ) {
            Ok(resolved) => Some(resolved),
            Err(error) => {
                return ReloadOutcome {
                    summary: "Reload failed while resolving provider packages".into(),
                    had_warnings: true,
                    details: vec![error.to_string()],
                    had_errors: true,
                    project_trusted: None,
                }
            }
        }
    } else {
        None
    };

    // ---- 2. Invalidate the old session + bridge BEFORE the swap ----
    // The old registry's `active` flag flips false so any in-flight
    // `emit_resources_discover`/event dispatch on the old snapshot no-ops; the
    // old bridge's flag flips false so in-flight `runtime_action` calls parked
    // on the old `user_data` hit the staleness guard. Invalidate under the
    // session lock before exposing the replacement to approval callbacks.
    //
    // Swap directly to the fresh session under the same lock that approvals
    // use. A temporary empty session would let a concurrent call bypass its gate.
    // In-flight approvals retain their old session until their callback exits;
    // its staleness flag prevents them from authorizing after this swap.
    let old_session = {
        let mut session_guard = ctx.extension_session.lock().unwrap();
        let old_session = std::mem::replace(&mut *session_guard, extension_session.clone());
        if let Some(old_snap) = old_session.snapshot_arc() {
            // `invalidate` is on the registry, but the snapshot shares the flag —
            // flipping the snapshot's flag invalidates the registry too (same Arc).
            // `RegistrySnapshot` exposes `active_flag()` for this.
            old_snap.active_flag().store(false, Ordering::SeqCst);
        }
        old_session
    };
    if let Some(old_b) = old_bridge {
        old_b.invalidate();
    }
    // Shutdown callbacks see stale host actions and run outside session locks.
    old_session.begin_shutdown();

    // The session was swapped atomically above; expose its matching bridge.
    *ctx.action_bridge.lock().unwrap() = Some(Arc::clone(&fresh_bridge));
    // Republish the registry so `ListCommands` reflects the commands the reload
    // just discovered — without this a remote UI keeps serving the startup set
    // until the host process restarts. Via the trait method because all we hold
    // here is `Arc<dyn RuntimeActionHost>`.
    // Publish even when the reload found nothing: a nonempty -> empty reload
    // returns `ExtensionSession::none()`, and skipping it would leave the old
    // snapshot advertised.
    publish_host.publish_registry_opt(extension_session.snapshot_arc());

    // ---- 3. resources_discover ("reload") over the fresh snapshot ----
    let discovered = extension_session
        .snapshot_arc()
        .map(|snap| evo_extensions::emit_resources_discover(&cwd_str, "reload", &snap))
        .unwrap_or_default();
    // Publish the fresh theme paths so the TUI registry rebuild sees the same
    // set the skill/prompt loaders just consumed.
    if let Ok(mut guard) = ctx.discovered_theme_paths.lock() {
        *guard = discovered.theme_paths.clone();
    }

    // ---- 4. Re-run the Part-A loaders (same precedence + --no-* gates) ----
    let env = Arc::new(evo_tools::OsExecutionEnv::with_cwd(ctx.cwd.clone()));
    let env_dyn: Arc<dyn evo_tools::ExecutionEnv> = env.clone();

    let mut skills: Vec<evo_harness::types::Skill> = Vec::new();
    let mut skill_diags: Vec<evo_harness::skills::SkillDiagnostic> = Vec::new();
    let mut resource_diags: Vec<evo_harness::diagnostics::ResourceDiagnostic> = Vec::new();
    if !effective_args.no_skills {
        // JS discovery is backed by the session-long lazy Node host. Until
        // that host is swapped as part of a future full JS reload, preserve
        // the paths it contributed at startup across `/reload`.
        let js_paths: &[PathBuf] = &[];
        let package_paths: &[PathBuf] = &[];
        let dirs = append_reload_resource_paths(
            skill_base_dirs,
            &effective_args.skill,
            &discovered.skill_paths,
            js_paths,
            package_paths,
        );
        let mut result = load_skills_with_precedence(&env_dyn, &dirs).await;
        crate::plugins::reload();
        result.skills.extend(crate::plugins::skills(&env_dyn).await);
        skills = crate::customize::finish_skills(&ctx.cwd, ctx.project_trusted, result.skills);
        skill_diags = result.diagnostics;
        resource_diags.extend(result.resource_diagnostics);
    }

    let mut prompt_templates: Vec<evo_harness::types::PromptTemplate> = Vec::new();
    let mut prompt_diags: Vec<evo_harness::prompt_templates::PromptTemplateDiagnostic> = Vec::new();
    if !effective_args.no_prompt_templates {
        let js_paths: &[PathBuf] = &[];
        let package_paths: &[PathBuf] = &[];
        let dirs = append_reload_resource_paths(
            prompt_base_dirs,
            &effective_args.prompt_template,
            &discovered.prompt_paths,
            js_paths,
            package_paths,
        );
        let result = load_prompt_templates_with_precedence(&env_dyn, &dirs).await;
        prompt_templates = result.prompt_templates;
        prompt_diags = result.diagnostics;
        resource_diags.extend(result.resource_diagnostics);
    }

    let context_files = if effective_args.no_context_files || !project_trusted {
        Vec::new()
    } else {
        let agent_dir = crate::config::agent_dir().ok();
        let agent_dir_path = agent_dir.unwrap_or_else(|| ctx.cwd.clone());
        load_project_context_files(&env_dyn, &ctx.cwd, &agent_dir_path).await
    };
    let context_block = format_project_context(&context_files);

    let mut details: Vec<String> = Vec::new();
    if let Some(resolved) = &refreshed {
        warnings |= !resolved.compat_warnings.is_empty();
        details.extend(
            resolved
                .compat_warnings
                .iter()
                .map(|warning| format!("warning: models.json: {warning}")),
        );
    }
    if !skill_diags.is_empty() || !prompt_diags.is_empty() || !resource_diags.is_empty() {
        warnings = true;
        // Collect formatted diagnostics for the caller to surface in its UI
        // instead of writing to stderr directly: the TUI owns the terminal,
        // and a raw `eprintln!` during a run would scribble over the
        // alternate-screen input row.
        for d in &skill_diags {
            details.push(format!(
                "warning: skill {} ({}): {}",
                d.path,
                d.code.as_str(),
                d.message
            ));
        }
        for d in &prompt_diags {
            details.push(format!(
                "warning: prompt template {} ({}): {}",
                d.path,
                d.code.as_str(),
                d.message
            ));
        }
        // Structured collisions: winner (kept) · loser (shadowed).
        for d in &resource_diags {
            if let evo_harness::diagnostics::ResourceDiagnostic::Collision(c) = d {
                details.push(format!(
                    "warning: {} name \"{}\" collision: keeping {} (shadowed {})",
                    c.resource_type.as_str(),
                    c.name,
                    c.winner_path,
                    c.loser_path
                ));
            }
        }
    }

    // ---- Re-compose the system prompt (same precedence as build) ----
    // Same working-state wording rule as `build`; a mid-session `/model` switch
    // re-composes the prompt on the next reload, which is the same staleness the
    // rest of this path already has (provider resolution is a startup concern).
    // Re-merge extension tools (a reloaded plugin may have added/removed a
    // tool). The built-in set is rebuilt from scratch + extension tools merged
    // on top, mirroring `build`. Built before the
    // prompt so the prompt lists exactly the active tools.
    let mut_env: Arc<dyn evo_tools::MutatingEnv> = env.clone();
    let tool_ctx = evo_tools::ExecutionToolContext::new(env_dyn.clone(), Some(mut_env));
    let agent_cell: crate::tools::agent::HarnessCell = Arc::new(std::sync::OnceLock::new());
    let _ = agent_cell.set(harness.downgrade());
    let mut tools = build_tools(&tool_ctx, &effective_args, &agent_cell);
    merge_extension_tools(
        &mut tools,
        &extension_session,
        &effective_args,
        &ctx.tool_context,
    );
    let mut active = active_tool_names(&tools, &effective_args);
    active = filter_active_tool_names(active, &effective_args);
    let prompt_tools = active.clone();
    let prompt_metadata = extension_tool_prompt_metadata(&extension_session);
    let prior_reasoning_replayed = evo_ai::model::prior_reasoning_is_replayed(&ctx.resolved_model);
    let default_prompt = || {
        default_system_prompt_with_tool_prompts(
            &cwd_str,
            prior_reasoning_replayed,
            &prompt_tools,
            &prompt_metadata,
        )
    };
    let mut context_paths = Vec::new();
    let base_prompt = match effective_args.system_prompt.as_deref() {
        Some(explicit) => explicit.to_string(),
        None if project_trusted => match discover_system_prompt_file(&ctx.cwd) {
            Some(path) => {
                read_prompt_source(&path, &mut context_paths).unwrap_or_else(default_prompt)
            }
            None => default_prompt(),
        },
        None => default_prompt(),
    };
    let mut append_texts: Vec<(String, String)> = Vec::new();
    for (index, extra) in effective_args.append_system_prompt.iter().enumerate() {
        let text = read_append_target(extra, &mut context_paths).unwrap_or_else(|| extra.clone());
        append_texts.push((format!("append:{index}"), text));
    }
    if effective_args.append_system_prompt.is_empty() {
        if let Some(path) = project_trusted
            .then(|| discover_append_system_prompt_file(&ctx.cwd))
            .flatten()
        {
            if let Some(text) = read_prompt_source(&path, &mut context_paths) {
                append_texts.push(("append:file".into(), text));
            }
        }
    }
    // The role a nested session runs as (session_roles.rs, FR-1).
    append_texts.extend(crate::session_roles::prompt_block().map(|text| ("role".into(), text)));
    if !effective_args.no_memory {
        append_texts
            .extend(crate::memory::prompt_block(&ctx.cwd).map(|text| ("memory".into(), text)));
    }
    context_paths.extend(
        context_files
            .iter()
            .map(|file| file.path.to_string_lossy().into_owned()),
    );
    let append_join = joined_texts(&append_texts);
    let reload_prompt_parts = prompt_parts(&base_prompt, &append_texts, &context_files);
    let system_prompt = compose_system_prompt(
        Some(&base_prompt),
        &[],
        if context_block.is_empty() {
            None
        } else {
            Some(&context_block)
        },
        append_join.as_deref(),
    );

    // ---- Rebuild the emitter (TeeEmitter over fresh ExtensionEmitter) ----
    let emitter: Arc<dyn evo_agent::AgentEmitter> = match extension_session.snapshot_arc() {
        Some(snapshot) => {
            let ext = ExtensionEmitter::new(snapshot, extension_session.keepalive());
            Arc::new(TeeEmitter::new(vec![ctx.broadcast.clone(), Arc::new(ext)]))
        }
        None => ctx.broadcast.clone(),
    };

    // ---- 5. Push the rebuilt state into the live harness via the B5d setters ----
    let resources = AgentHarnessResources {
        context_files: context_paths,
        skills: if skills.is_empty() {
            None
        } else {
            Some(skills.clone())
        },
        prompt_templates: if prompt_templates.is_empty() {
            None
        } else {
            Some(prompt_templates.clone())
        },
    };
    // A reload is not a prompt prefix boundary: what changed reaches the
    // agent as update notes (docs/features/prompt-cache/spec.md, FR-3, FR-4).
    crate::prompt_cache::acknowledge_own(harness, &reload_prompt_parts);
    let _ = harness
        .set_system_prompt_parts(Some(system_prompt), reload_prompt_parts)
        .await;
    let _ = harness.set_resources(resources).await;
    let _ = harness.set_agent_emitter(Some(emitter)).await;
    let _ = harness
        .set_models(build_models_with_extensions_for_reload(
            &refreshed
                .as_ref()
                .map(|resolved| resolved.providers.clone())
                .unwrap_or_else(|| {
                    ctx.providers
                        .read()
                        .unwrap_or_else(|error| error.into_inner())
                        .clone()
                }),
            &extension_session,
            ctx.runtime.clone(),
        ))
        .await;
    let _ = harness
        .set_provider_hooks(
            evo_extensions::ExtensionProviderHooks::from_session(&extension_session)
                .map(|h| Arc::new(h) as Arc<dyn evo_ai::ProviderHooks>),
        )
        .await;

    if let Some(resolved) = &refreshed {
        *ctx.providers
            .write()
            .unwrap_or_else(|error| error.into_inner()) = resolved.providers.clone();
        let catalog = crate::provider::authenticated_catalog(resolved);
        fresh_bridge
            .clone_host()
            .replace_model_catalog(catalog.clone());
        *ctx.catalog
            .write()
            .unwrap_or_else(|error| error.into_inner()) = catalog;
        // Refresh the public descriptor. Credentials remain in the newly bound
        // provider instances installed above and never enter the lane model.
        let _ = harness.lane("main").set_model(resolved.model.clone()).await;
    }

    // The tools the app configured over RPC (`configure_external_tools`) are
    // not built here: carry them over, or a reload would drop the app's
    // browser, terminal and past-chat tools until it configured them again.
    let (tools, active) = keep_external_tools(harness, tools, active).await;
    let (tools, active) = crate::code_mode::shape(tools, active);
    let _ = harness
        .set_tools_for(
            tools,
            Some(active),
            evo_harness::prompt_prefix::PrefixChange::Reload,
        )
        .await;

    let summary = format!(
        "Reloaded {} plugin(s), {} skill(s), {} prompt(s).",
        extension_session.loaded_paths().len(),
        skills.len(),
        prompt_templates.len(),
    );
    ReloadOutcome {
        summary,
        had_warnings: warnings,
        details,
        // Reload completed; any diagnostics here are soft (shadowing / name
        // validation / skipped optional resources), not hard failures.
        had_errors: false,
        project_trusted: Some(project_trusted),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReloadSettingsFields {
    pub(super) skill_dirs: Option<Vec<String>>,
    pub(super) prompt_dirs: Option<Vec<String>>,
    pub(super) extension_dirs: Option<Vec<String>>,
}

impl From<crate::settings::Settings> for ReloadSettingsFields {
    fn from(settings: crate::settings::Settings) -> Self {
        Self {
            skill_dirs: settings.skill_dirs,
            prompt_dirs: settings.prompt_dirs,
            extension_dirs: settings.extension_dirs,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReloadSettingsSnapshot {
    pub(super) global: ReloadSettingsFields,
    pub(super) project: Option<ReloadSettingsFields>,
}

pub(super) fn reload_reads_settings(args: &Args) -> bool {
    !args.dev_local_only && (!args.no_extensions || !args.no_skills || !args.no_prompt_templates)
}

/// Strictly read the settings fields consumed while preparing a reload. The
/// snapshot intentionally excludes UI/model fields that `/reload` does not
/// use, so an unrelated settings save does not invalidate the operation.
pub(super) fn load_reload_settings_snapshot(
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
) -> Result<Option<ReloadSettingsSnapshot>, String> {
    if !reload_reads_settings(args) {
        return Ok(None);
    }
    let global = crate::settings::load_settings()
        .map_err(|error| format!("could not load global settings: {error}"))?
        .into();
    let project = if project_trusted {
        crate::settings::load_active_project_settings(cwd)
            .map_err(|error| format!("could not load project settings: {error}"))?
            .map(|(_, settings)| settings.into())
    } else {
        None
    };
    Ok(Some(ReloadSettingsSnapshot { global, project }))
}

/// Validate every settings document that this reload will consume before
/// replacing any live extension, bridge, or harness resource.
#[cfg(test)]
pub(super) fn validate_settings_for_reload(
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
) -> Result<(), String> {
    load_reload_settings_snapshot(args, cwd, project_trusted).map(|_| ())
}

pub(super) fn prepare_reload_inputs(
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
) -> Result<PreparedReloadInputs, String> {
    prepare_reload_inputs_inner(args, cwd, project_trusted, || {})
}

pub(super) fn prepare_reload_inputs_inner<F>(
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
    before_verify: F,
) -> Result<PreparedReloadInputs, String>
where
    F: FnOnce(),
{
    let settings_before = load_reload_settings_snapshot(args, cwd, project_trusted)?;

    let mut extension_dirs = if args.no_extensions || args.dev_local_only {
        Vec::new()
    } else if args.project_only {
        project_extension_dirs(cwd)
    } else if project_trusted {
        extension_dirs(cwd)
    } else {
        global_extension_dirs()
    };
    if !args.no_extensions {
        extension_dirs.extend(args.extensions_dir.iter().cloned());
    }

    let skill_base_dirs = if args.no_skills {
        Vec::new()
    } else if args.dev_local_only || args.project_only {
        project_skill_dirs(cwd)
    } else if project_trusted {
        skill_dirs(cwd)
    } else {
        global_skill_dirs()
    };

    let prompt_base_dirs = if args.no_prompt_templates {
        Vec::new()
    } else if args.dev_local_only || args.project_only {
        project_prompt_template_dirs(cwd)
    } else if project_trusted {
        prompt_template_dirs(cwd)
    } else {
        global_prompt_template_dirs()
    };

    before_verify();
    let settings_after = load_reload_settings_snapshot(args, cwd, project_trusted)?;
    if settings_before != settings_after {
        return Err(
            "settings changed while reload inputs were being prepared; retry /reload".to_string(),
        );
    }

    Ok(PreparedReloadInputs {
        extension_dirs,
        skill_base_dirs,
        prompt_base_dirs,
    })
}

/// The outcome of [`reload_providers`], safe to send to a client.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersReloaded {
    pub provider: String,
    pub model_id: String,
    /// The active model changed (the previous one is gone, or there was none).
    pub model_changed: bool,
    /// No provider is connected; requests answer with setup guidance.
    pub unconfigured: bool,
    pub model_count: usize,
}

/// Re-resolve provider runtimes from the current credentials, provider
/// settings and packages, and swap them into the live harness.
///
/// This is how a credential change takes effect without restarting the
/// engine: the session, transcript and tools stay as they are; only the
/// provider registry, the model catalog and — when the active model is no
/// longer available — the lane's model change. The active model is kept
/// whenever it still resolves.
pub async fn reload_providers(
    harness: &AgentHarness,
    ctx: &ReloadContext,
) -> Result<ProvidersReloaded, String> {
    // Saves from the settings page and background events (a finished
    // sign-in, a models.dev update) may race; swap one at a time.
    static RELOAD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _serialized = RELOAD.lock().await;
    let lane = harness.lane("main");
    let current = lane.get_model().await.ok();
    let current = current.filter(|model| !evo_runtime::provider::is_unconfigured(model));

    let (resolved, providers) = {
        let session = ctx
            .extension_session
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let resolve = |args: &Args| {
            crate::provider::resolve_with_extensions(args, &ctx.cwd, ctx.project_trusted, &session)
        };
        let mut keep = ctx.args.clone();
        if let Some(model) = &current {
            keep.provider = Some(model.provider.clone());
            keep.model = Some(model.id.clone());
        }
        let resolved = match resolve(&keep) {
            Ok(resolved) => resolved,
            Err(_) if current.is_some() => {
                // The active model's provider was removed: fall back to the
                // saved default, then the first connected model.
                let mut fresh = ctx.args.clone();
                fresh.provider = None;
                fresh.model = None;
                fresh.api_key = None;
                fresh.base_url = None;
                resolve(&fresh).or_else(unconfigured_on_missing)?
            }
            Err(error) => unconfigured_on_missing(error)?,
        };
        let providers = build_models_with_extensions_for_reload(
            &resolved.providers,
            &session,
            ctx.runtime.clone(),
        );
        (resolved, providers)
    };

    harness
        .set_models(providers)
        .await
        .map_err(|error| error.to_string())?;
    *ctx.providers
        .write()
        .unwrap_or_else(|error| error.into_inner()) = resolved.providers.clone();
    let catalog = crate::provider::authenticated_catalog(&resolved);
    if let Some(bridge) = ctx
        .action_bridge
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
    {
        bridge.clone_host().replace_model_catalog(catalog.clone());
    }
    let model_count = catalog.len();
    *ctx.catalog
        .write()
        .unwrap_or_else(|error| error.into_inner()) = catalog;

    let model_changed = current.as_ref().is_none_or(|model| {
        model.provider != resolved.model.provider
            || !model.id.eq_ignore_ascii_case(&resolved.model.id)
    });
    // Refresh the descriptor even when unchanged: its endpoint may have moved.
    lane.set_model(resolved.model.clone())
        .await
        .map_err(|error| error.to_string())?;
    if model_changed && !resolved.is_unconfigured() {
        let _ = lane.set_thinking_level(resolved.thinking_level).await;
    }
    Ok(ProvidersReloaded {
        provider: resolved.model.provider.clone(),
        model_id: resolved.model.id.clone(),
        model_changed,
        unconfigured: resolved.is_unconfigured(),
        model_count,
    })
}

pub(super) fn unconfigured_on_missing(
    error: crate::provider::ResolveError,
) -> Result<ResolvedModel, String> {
    match error {
        crate::provider::ResolveError::NoApiKey { .. }
        | crate::provider::ResolveError::NoMatch { .. } => Ok(ResolvedModel::unconfigured(None)),
        other => Err(other.to_string()),
    }
}

/// `build_models_with_extensions` for the reload path: the resolved provider
/// runtimes (NOT `resolved` — the reload context carries the `Arc<dyn Provider>`
/// list directly, since provider/auth did not change) first, then one
/// `PluggableProvider` per registered extension provider in the fresh session.
pub(super) fn build_models_with_extensions_for_reload(
    providers: &[Arc<dyn Provider>],
    extension_session: &ExtensionSession,
    runtime: tokio::runtime::Handle,
) -> Vec<Arc<dyn Provider>> {
    let mut models: Vec<Arc<dyn Provider>> = providers.to_vec();
    let pluggable = evo_extensions::PluggableProvider::from_session(extension_session, runtime);
    for provider in pluggable {
        // Declared packages must enter through credential-bound factories.
        // Falling back to a raw adapter would reintroduce packages rejected by
        // auth filtering and would discard their configured model snapshot.
        if extension_session
            .snapshot()
            .is_some_and(|snapshot| snapshot.provider_manifest(provider.id()).is_some())
        {
            continue;
        }
        if !models.iter().any(|known| known.id() == provider.id()) {
            models.push(provider);
        }
    }
    models
}

/// Diagnostic for registered TUI renderers. All three renderer kinds are
/// consumed by the interactive TUI's JSON component adapter; this line remains
/// useful under `--verbose` for extension authors.
pub(super) fn report_deferred_renderers(session: &ExtensionSession) {
    let Some(snap) = session.snapshot_arc() else {
        return;
    };
    let all = snap.renderers();
    let markdown = all
        .iter()
        .filter(|r| r.kind == evo_extensions::RegisteredRendererKind::Markdown)
        .count();
    let message = all
        .iter()
        .filter(|r| r.kind == evo_extensions::RegisteredRendererKind::Message)
        .count();
    let entry = all
        .iter()
        .filter(|r| r.kind == evo_extensions::RegisteredRendererKind::Entry)
        .count();
    if markdown + message + entry == 0 {
        return;
    }
    eprintln!(
        "renderers: {} markdown-transform, {} message-render, {} entry-render (active)",
        markdown, message, entry
    );
}
