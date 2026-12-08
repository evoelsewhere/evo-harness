//! Building a session's harness: preparing extensions before any plugin code runs, then the harness, its tools, models and hooks.

use super::*;

/// Extensions are loaded exactly once before model resolution. Their action
/// host remains unbound until the harness and authenticated catalog exist.
pub struct PreparedExtensions {
    pub(super) resource_leases: Arc<Vec<crate::resource_management::Lease>>,
    pub(super) resource_selection: Option<crate::resource_selection::ResolvedSelection>,
    pub(super) session_selection: SessionSelection,
    pub(super) transition_session: Option<Session>,
    pub extension_session: ExtensionSession,
    pub(super) session_dir: PathBuf,
    pub(super) runtime: tokio::runtime::Handle,
    pub(super) tool_context: evo_extensions::ToolCallContext,
    pub(super) action_host: Arc<crate::extensions_actions::HarnessActionHost>,
    pub(super) harness_cell: Arc<std::sync::OnceLock<evo_harness::agent_harness::WeakAgentHarness>>,
    pub(super) reload_mailbox: evo_extensions::ReloadMailbox,
    pub(super) ui_dialog_mailbox: evo_extensions::UiDialogMailbox,
    pub(super) ext_status_mailbox: evo_extensions::ExtensionStatusMailbox,
    pub(super) editor_text_mailbox: evo_extensions::EditorTextMailbox,
    pub(super) action_bridge: Arc<evo_extensions::ActionBridge>,
}

/// Validate native durable resource ownership BEFORE loading any executable code.
/// The synchronous public prepare_extensions API is retained: a scoped reader
/// thread uses its own runtime so this also works inside current-thread Tokio.
/// It does no registration, provider callbacks, session creation, or lock claiming.
pub(crate) fn preflight_extension_startup(
    args: &Args,
    cwd: &Path,
    trusted: bool,
) -> Result<
    (
        Option<crate::resource_selection::ResolvedSelection>,
        SessionSelection,
    ),
    BuildError,
> {
    let mut resources = crate::resource_selection::ResolvedSelection::load(args, cwd, trusted)
        .map_err(BuildError::HarnessCreate)?;
    let selection = select_session(args, cwd);
    let pinned = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| BuildError::SessionOpen(e.to_string()))?
                    .block_on(async {
                        if let Some(selected) = &mut resources {
                            let env: Arc<dyn evo_tools::ExecutionEnv> =
                                Arc::new(OsExecutionEnv::with_cwd(cwd.to_path_buf()));
                            selected
                                .validate_skills(&env)
                                .await
                                .map_err(BuildError::HarnessCreate)?;
                        }
                        let cwd_str = cwd.to_string_lossy();
                        let target = match &selection {
                            SessionSelection::Fork { source, dir } => {
                                match session_metadata_at(Path::new(source)) {
                                    Some(meta) => Some(meta),
                                    None => find_session_metadata(source, &cwd_str, dir).await?,
                                }
                            }
                            _ => resolve_restore_target(&selection, &cwd_str).await?,
                        };
                        let Some(meta) = target else {
                            if resources.as_ref().is_some_and(|r| r.transition.is_some()) {
                                return Err(BuildError::SessionOpen("resource transition requires an existing native session".into()));
                            }
                            return Ok(selection.clone());
                        };
                        if resources.as_ref().is_some_and(|r| r.transition.is_some()) && matches!(selection, SessionSelection::Fork { .. }) {
                            return Err(BuildError::SessionOpen("resource transition cannot fork".into()));
                        }
                        use evo_harness::session::jsonl::{
                            JsonlSessionRepo, JsonlSessionRepoOptions,
                        };
                        let dir = selection_dir(&selection);
                        let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
                            fs: Arc::new(OsExecutionEnv::with_cwd(cwd.to_path_buf())),
                            sessions_root: dir.to_string_lossy().into_owned(),
                            clock: Arc::new(SystemClock),
                            ids: Arc::new(DefaultIdGenerator::new()),
                        });
                        let binding_facts = StartupSpan::start(Phase::BindingFacts);
                        let facts = if resources.as_ref().is_some_and(|r| r.transition.is_some()) {
                            evo_harness::session::jsonl::JsonlSessionStorage::read_resource_transition_facts(
                                Arc::new(OsExecutionEnv::with_cwd(cwd.to_path_buf())), &meta.path,
                                Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
                            ).await
                        } else { repo.read_facts_by_jsonl_metadata(&meta).await }
                            .map_err(|e| BuildError::SessionOpen(e.to_string()))?;
                        crate::resource_selection::validate_session_binding(
                            &facts.values,
                            resources.as_ref(),
                        )
                        .map_err(BuildError::SessionOpen)?;
                        binding_facts.finish();
                        Ok(match selection {
                            SessionSelection::Fork { .. } => SessionSelection::Fork {
                                source: meta.path,
                                dir,
                            },
                            _ => SessionSelection::ByExactId { id: meta.id, dir },
                        })
                    })
            })
            .join()
            .map_err(|_| BuildError::SessionOpen("resource preflight reader panicked".into()))?
    })?;
    Ok((resources, pinned))
}

pub fn prepare_extensions(
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
) -> Result<PreparedExtensions, BuildError> {
    let resource_leases =
        crate::resource_management::host_leases(cwd).map_err(BuildError::HarnessCreate)?;
    let (resource_selection, session_selection) =
        preflight_extension_startup(args, cwd, project_trusted)?;
    // Transition hosts own the writer before any DLL registration. The strict
    // loader cannot repair history/progress or migrate metadata on rejection.
    let transition_session = if resource_selection
        .as_ref()
        .is_some_and(|r| r.transition.is_some())
    {
        Some(std::thread::scope(|scope| {
            scope.spawn(|| {
            tokio::runtime::Builder::new_current_thread().enable_all().build()
                .map_err(|e| BuildError::SessionOpen(e.to_string()))?.block_on(async {
                    let meta = resolve_restore_target(&session_selection, &cwd.to_string_lossy()).await?
                        .ok_or_else(|| BuildError::SessionOpen("transition session disappeared".into()))?;
                    let path = std::fs::canonicalize(&meta.path).map_err(|e| BuildError::SessionOpen(e.to_string()))?;
                    claim_session_lock_inner(&path.to_string_lossy(), false).map_err(BuildError::SessionOpen)?;
                    let storage = evo_harness::session::jsonl::JsonlSessionStorage::load_for_resource_transition(
                        Arc::new(OsExecutionEnv::with_cwd(cwd.to_path_buf())), &path.to_string_lossy(),
                        Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
                    ).await.map_err(|e| BuildError::SessionOpen(e.to_string()))?;
                    let session = Session::new(Arc::new(storage), None);
                    crate::resource_selection::bind_session(&session, resource_selection.as_ref()).await.map_err(BuildError::SessionOpen)?;
                    Ok::<_, BuildError>(session)
                })
        }).join().map_err(|_| BuildError::SessionOpen("transition writer preparation panicked".into()))?
        })?)
    } else {
        None
    };
    let session_dir = if matches!(session_selection, SessionSelection::Ephemeral) {
        configured_session_dir(args, cwd)
    } else {
        selection_dir(&session_selection)
    };
    let cwd_str = cwd.to_string_lossy().to_string();
    let tool_context = evo_extensions::ToolCallContext::new(cwd_str.clone());
    if !project_trusted && args.verbose {
        eprintln!(
            "warning: current-project settings, resources, and discovered extensions are explicitly disabled (use --approve or /trust yes to re-enable)"
        );
    }
    // Evo packages are explicitly opt-in because discovery can start Node and
    // execute package code. An explicit project opt-out limits discovery to
    // global settings.

    // ---- B5a: build the action bridge BEFORE extension load ----
    // Extensions load before `AgentHarness::create` (extensions provide tools the
    // harness is built with), but a plugin stores the `ActionBridge`'s raw
    // `user_data` pointer during `register` and it must remain valid + the host
    // must be ready for the whole session. So:
    //  1. Capture the current tokio `Handle` (the async main-thread runtime) —
    //     the bridge spawns dispatch from any thread via `Handle::spawn`.
    //  2. Build an *empty* `HarnessActionHost` (its harness cell is unset; no
    //     plugin can call a runtime action before the harness runs).
    //  3. Wrap it as `Arc<dyn RuntimeActionHost>` + `ActionBridge`, thread
    //     `Some(bridge)` into `load_extensions` so every plugin's `user_data`
    //     points at this bridge.
    //  4. After `AgentHarness::create` succeeds, call `set_harness(&cell, …)` to
    //     fill the host cell the bridge recovers on the first action call.
    let runtime = tokio::runtime::Handle::try_current().map_err(|e| {
        BuildError::HarnessCreate(format!("no tokio runtime for action bridge: {e}"))
    })?;
    let catalog = Vec::new();
    let (action_host, harness_cell) = crate::extensions_actions::HarnessActionHost::new_empty(
        catalog.clone(),
        cwd.to_path_buf(),
        runtime.clone(),
        args.unknown_flags.clone(),
        tool_context.clone(),
    );
    let action_host = Arc::new(action_host.with_session_dir(session_dir.clone()));
    let host_arc: Arc<dyn evo_extensions::RuntimeActionHost> = action_host.clone();
    // `runtime` is reused below (B5c: `PluggableProvider` needs a captured
    // `Handle` to `spawn_blocking` the sync `ProviderRequestFn`), so clone here.
    //
    // B5d: build the initial bridge WITH a reload callback backed by a session-
    // long `ReloadMailbox` (cloned into `ReloadContext` + handed to the TUI). A
    // plugin's `runtime_action(Reload)` then signals the TUI's main loop instead
    // of hitting the "not configured" fallback. The same mailbox is reused on
    // `/reload` (the fresh bridge carries `ctx.mailbox`), so the bridge always
    // points at the one TUI-installed sender across reloads.
    let reload_mailbox = evo_extensions::ReloadMailbox::new();
    // Session-scoped UI-dialog mailbox (runtime action 17 / `ask_user`). The
    // initial bridge carries it and the TUI attaches itself once it starts
    // polling; a headless run leaves it detached so `ask_user` fails loudly
    // instead of fabricating a user answer. The SAME mailbox is reused across
    // `/reload` so in-flight prompts + TUI attachment survive a plugin swap.
    let ui_dialog_mailbox = evo_extensions::UiDialogMailbox::new();
    // Session-scoped extension status registry (runtime action 18 / `SetStatus`).
    // The bridge lets plugins write; the TUI polls the revision and repaints its
    // footer. Reused across `/reload` so a plugin's status survives the swap.
    let ext_status_mailbox = evo_extensions::ExtensionStatusMailbox::new();
    // Session-scoped editor-text queue (runtime action 19 / `SetEditorText`).
    // The bridge lets a plugin drop a draft into the prompt editor; the TUI
    // drains it each tick. Reused across `/reload` so a pending transcription
    // survives a plugin swap.
    let editor_text_mailbox = evo_extensions::EditorTextMailbox::new();
    let action_bridge = evo_extensions::ActionBridge::with_reload_and_ui(
        runtime.clone(),
        host_arc,
        evo_extensions::reload_callback_from_mailbox(reload_mailbox.clone()),
        ui_dialog_mailbox.clone(),
        ext_status_mailbox.clone(),
        editor_text_mailbox.clone(),
    );

    let extension_register = StartupSpan::start(Phase::ExtensionRegister);
    let extension_session = if let Some(selected) = &resource_selection {
        let session = evo_extensions::load_session_mixed_guarded(
            &[],
            &selected.extensions,
            Arc::new(NullDiagnostics),
            Some(Arc::clone(&action_bridge)),
            Some(resource_leases.clone()),
        );
        if session.loaded_paths() != selected.extensions.as_slice() {
            return Err(BuildError::HarnessCreate(
                "selected native extension failed to load/register".into(),
            ));
        }
        if session.owns_stdio() {
            return Err(BuildError::HarnessCreate(
                "stdio-owning extensions are unsupported with --resource-config".into(),
            ));
        }
        session
    } else if args.no_extensions {
        ExtensionSession::none()
    } else {
        load_extensions(args, cwd, project_trusted, Some(Arc::clone(&action_bridge)))
    };
    extension_register.finish();
    if args.verbose {
        if let Some(s) = extension_session.summary() {
            eprintln!("extensions: {s}");
        }
        report_deferred_renderers(&extension_session);
    }
    // Publish the extension registry so `ListCommands` can enumerate slash
    // commands. Done here rather than at host construction because the registry
    // only exists after extensions load; `/reload` republishes the new snapshot
    // via `RuntimeActionHost::publish_registry`.
    action_host.publish_registry_impl(extension_session.snapshot_arc());
    Ok(PreparedExtensions {
        resource_leases,
        resource_selection,
        session_selection,
        transition_session,
        session_dir,
        runtime,
        tool_context,
        action_host,
        harness_cell,
        reload_mailbox,
        ui_dialog_mailbox,
        ext_status_mailbox,
        editor_text_mailbox,
        action_bridge,
        extension_session,
    })
}

/// Build the `AgentHarness` from the resolved model + parsed args + cwd.
///
/// This is the v1 equivalent of TS `createAgentSession`. It:
/// 1. Builds the `OsExecutionEnv` rooted at `cwd`.
/// 2. Constructs the built-in tools (optionally filtered by `--tools`/
///    `--exclude-tools`/`--no-tools`/`--no-builtin-tools`).
/// 3. Resolves the session storage (ephemeral vs fresh JSONL vs restore-error).
/// 4. Assembles `AgentHarnessOptions` and calls `AgentHarness::create`.
///
/// Returns the harness plus a `broadcast::Receiver<AgentEvent>` carrying the
/// live `AgentEvent` stream from every run (backed by a `BroadcastEmitter`
/// installed on the harness). Interactive mode drains this to render streaming
/// responses; the non-interactive modes simply drop it.
/// Returns the harness, the live `AgentEvent` broadcast receiver, and a
/// [`ReloadContext`] the interactive TUI holds to drive `/reload` (and a
/// plugin's `runtime_action(Reload)` via the mailbox). Non-interactive modes
/// drop the context (no `/reload` surface in print/json mode).
pub async fn build(
    resolved: &ResolvedModel,
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
) -> Result<
    (
        AgentHarness,
        tokio::sync::broadcast::Receiver<evo_agent::AgentEvent>,
        ReloadContext,
    ),
    BuildError,
> {
    let prepared = prepare_extensions(args, cwd, project_trusted)?;
    build_prepared(resolved, args, cwd, project_trusted, prepared).await
}

pub async fn build_prepared(
    resolved: &ResolvedModel,
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
    prepared: PreparedExtensions,
) -> Result<
    (
        AgentHarness,
        tokio::sync::broadcast::Receiver<evo_agent::AgentEvent>,
        ReloadContext,
    ),
    BuildError,
> {
    let cwd_str = cwd.to_string_lossy().to_string();
    // Plugin tools get the session's identity injected into every call's
    // arguments (see `evo_extensions::ToolCallContext`). It is created here,
    // before the tools are built, and completed with the session id below once
    // the session exists — the tool set has to exist before the harness does.
    let PreparedExtensions {
        resource_leases,
        resource_selection,
        session_selection: selection,
        transition_session,
        session_dir,
        runtime,
        tool_context,
        action_host,
        harness_cell,
        reload_mailbox,
        ui_dialog_mailbox,
        ext_status_mailbox,
        editor_text_mailbox,
        action_bridge,
        extension_session,
    } = prepared;
    let catalog = crate::provider::authenticated_catalog(resolved);
    action_host.set_catalog(catalog.clone());

    // ---- Execution env + tools ----
    let env = Arc::new(
        OsExecutionEnv::with_cwd(cwd.to_path_buf())
            .with_shell_env_provider(crate::office::shell_env_provider()),
    );
    let env_dyn: Arc<dyn evo_tools::ExecutionEnv> = env.clone();
    let mut_env: Arc<dyn evo_tools::MutatingEnv> = env.clone();
    let _registry = Arc::new(MutationQueueRegistry::new());
    // `env_dyn` is shared between the tool context (moved in) and the resource
    // loaders below (borrowed); clone one branch so both hold a reference.
    let ctx = ExecutionToolContext::new(env_dyn.clone(), Some(mut_env));

    let mut tools = build_tools(&ctx, args, &harness_cell);
    // The code tool keeps its stored values in this chat's session (FR-31).
    crate::code_mode::set_host(harness_cell.clone());

    // ---- Extensions (Part B2) ----
    // Load cdylib plugins from the resolved extension dirs, merge their tools
    // into the built-in set (extension overrides same-named built-in; first-
    // extension-wins across plugins; explicit `--tools`/`--exclude-tools` still
    // apply to the merged set), and keep the loaded `Library` handles alive for
    // the harness lifetime via the returned session guard. `--no-extensions`
    // skips discovery entirely (no dirs scanned, no plugins loaded).
    merge_extension_tools(&mut tools, &extension_session, args, &tool_context);
    let active = if let Some(selected) = &resource_selection {
        selected
            .active_tools(
                &tools
                    .iter()
                    .map(|t| t.tool.schema().name.clone())
                    .collect::<Vec<_>>(),
            )
            .map_err(BuildError::HarnessCreate)?
    } else {
        filter_active_tool_names(active_tool_names(&tools, args), args)
    };
    // Code mode shapes the tools last, after every selection
    // (docs/features/code-mode/spec.md, FR-3, FR-23 – FR-25).
    let (tools, active) = crate::code_mode::shape(tools, active);

    // ---- Session storage ----
    // The root is the one `prepare_extensions` froze at startup, never a fresh
    // `configured_session_dir(args, cwd)`: settings and `EVO_CODING_AGENT_SESSION_DIR`
    // can change while extensions load, and an adopted session cwd would point
    // at another project's tree. Both the cwd peek and this build must read the
    // same root, so the caller pins it into `args` before either runs.
    let session = match transition_session {
        Some(session) => session,
        None => build_session(&selection, &cwd_str, resource_selection.as_ref()).await?,
    };
    crate::resource_selection::bind_session(&session, resource_selection.as_ref())
        .await
        .map_err(BuildError::SessionOpen)?;
    // Plugin tools now know which session they serve: `todo` and friends key
    // their per-session state off it. A session without an id (ephemeral) leaves
    // the field unset and a plugin is expected to fall back to project scope.
    // Plugins that are on: their bin/ on PATH for the shell tools.
    crate::plugins::reload();
    crate::plugins::apply_bin_path();
    // Hooks for this session (user settings, the project's when trusted, plugins').
    crate::hooks::init(cwd, project_trusted);
    if let Ok(metadata) = session.get_metadata().await {
        publish_session_identity(&tool_context, &metadata.id);
        crate::hooks::set_session_id(&metadata.id);
    }
    // `SessionStart` hooks, in the background: a saved session resumes.
    let resumed = matches!(session.get_leaf_id().await, Ok(Some(_)));
    crate::hooks::session_start(if resumed { "resume" } else { "startup" });
    // `--name`/`-n` sets the session display name durably (a `name` fact in the
    // log). It applies to whichever session this launch works in — a fresh one
    // or a restored one — and an empty value clears a previous name. This is the
    // only place the flag is applied: `SessionSelection::New` carries it, but
    // builds that do not create a session (restore/fork) must still honor it.
    if let Some(requested) = args.name.as_deref() {
        let name = requested.trim();
        let name = if name.is_empty() { None } else { Some(name) };
        if let Err(error) = session.set_name(name).await {
            if args.verbose {
                eprintln!("warning: could not set session name: {error}");
            }
        }
    }
    // ---- System prompt base (precedence: --system-prompt > SYSTEM.md > default) ----
    // Mirrors evo `discoverSystemPromptFile` (`resource-loader.ts:1022-1034`):
    // an explicit `--system-prompt` flag wins; otherwise a discovered
    // `<cwd>/.evo/SYSTEM.md` wins, then
    // `<agent_dir>/SYSTEM.md`.
    // (global); otherwise the built-in default. **Project-wins** — the same
    // direction as skills/prompts precedence.
    // Whether this model sees its own prior reasoning again decides how the
    // working-state rule is worded (see `default_system_prompt`).
    let prior_reasoning_replayed = evo_ai::model::prior_reasoning_is_replayed(&resolved.model);
    let prompt_tools = active.clone();
    let prompt_metadata = extension_tool_prompt_metadata(&extension_session);
    let default_prompt = || {
        default_system_prompt_with_tool_prompts(
            &cwd_str,
            prior_reasoning_replayed,
            &prompt_tools,
            &prompt_metadata,
        )
    };
    let mut context_paths = Vec::new();
    let base_prompt = match args.system_prompt.as_deref() {
        Some(explicit) => explicit.to_string(),
        None if project_trusted && resource_selection.is_none() => {
            match discover_system_prompt_file(cwd) {
                Some(path) => {
                    read_prompt_source(&path, &mut context_paths).unwrap_or_else(default_prompt)
                }
                None => default_prompt(),
            }
        }
        None => default_prompt(),
    };

    // ---- Append-text sources (precedence: --append-system-prompt > APPEND_SYSTEM.md) ----
    // Mirrors evo `appendSystemPrompt` (`resource-loader.ts:525-542`). Explicit
    // `--append-system-prompt` flags are joined together; when none are given, a
    // discovered `APPEND_SYSTEM.md` (project-wins over global) provides the
    // append text. `--append-system-prompt` takes a value that may be a literal
    // string OR a readable file path (mirrors TS `resolvePromptInput`).
    // Each appended text keeps a stable key, so a change to one reaches the
    // agent as an update note (docs/features/prompt-cache/spec.md, FR-3).
    let append_texts = startup_append_texts(
        args,
        cwd,
        project_trusted,
        resource_selection.as_ref(),
        &mut context_paths,
    );
    let append_join = joined_texts(&append_texts);

    // ---- Resource discovery (skills + prompt-templates + context-files) ----
    // The env is OS-backed, rooted at cwd. Each `--no-*` flag suppresses its
    // channel independently (evo parity). Skills/prompts load project→global,
    // explicit/plugin paths, then static packages; dedupe first-wins-by-name
    // keeps project and user resources ahead of packages. Context files walk
    // global→ancestor(cwd→root), deepest-last (evo parity).
    //
    // **Trust gate (v1 divergence):** evo gates project config discovery on
    // `isProjectTrusted()` (global resources are unconditional). evo v1 has no
    // trust prompt — project resources are discovered unconditionally (a copied
    // `.evo/` dir drops in and works). Full trust gating is deferred.
    let agent_dir = crate::config::agent_dir().ok();

    // ---- B5b: extension resources_discover ----
    // If any plugin registered a `resources_discover` handler, fan the event out
    // (reason "startup") and collect skill/prompt/theme paths. These plugin-
    // contributed paths merge WITH the static Part-A dirs (project
    // `.evo/skills` +
    // `agent_dir/skills`, etc.) and the loaders re-run over the union — the
    // coherence point: a plugin's discovered skills land through the SAME loaders
    // as static skills. Static dirs load FIRST so project skills keep winning name
    // collisions (a plugin must not shadow a project skill of the same name —
    // mirrors evo `extendResources` running AFTER the default load's first-wins
    // map). `load_skills` now accepts both dirs and individual `.md` files, so a
    // plugin returning bare `SKILL.md` paths loads them (the gap this closes).
    // Theme paths are available to the TUI through the package resource list;
    // skill/prompt loaders are the only resources needed by the harness here.
    // A `--no-*` flag suppresses its channel for BOTH static and discovered paths.
    let discovered = extension_session
        .snapshot_arc()
        .filter(|_| resource_selection.is_none())
        .map(|snap| emit_resources_discover(&cwd_str, "startup", &snap))
        .unwrap_or_default();

    let resources = load_startup_resources(
        args,
        cwd,
        project_trusted,
        resource_selection.as_ref(),
        &env_dyn,
        &discovered,
        agent_dir.as_deref(),
        &mut context_paths,
    )
    .await?;

    // ---- Compose the full system prompt ----
    // Order mirrors evo `buildSystemPrompt` (`system-prompt.ts:28-72`):
    // base → append → context → skills. The skills listing is the harness's own
    // section: `AgentHarness::compose_prompt` appends `<available_skills>` (gated
    // on the `read` tool + `disable_model_invocation`, applied inside
    // `format_skills_for_system_prompt`). So we pass None for skills here (the
    // harness adds the listing itself) and fold only base+append+context into
    // the prompt we hand the harness.
    let system_prompt = compose_system_prompt(
        Some(&base_prompt),
        &[], // skills: harness appends the listing itself
        if resources.context_block.is_empty() {
            None
        } else {
            Some(&resources.context_block)
        },
        append_join.as_deref(),
    );
    let initial_prompt_parts =
        prompt_parts(&base_prompt, &append_texts, &resources.context_files_loaded);

    // ---- Debug: dump the resolved system-prompt sections (verification) ----
    // A verification affordance for Part-A resource discovery: prints the
    // composed sections + resource counts to stderr so a smoke can confirm
    // `<available_skills>` + `<project_context>` + appended text reached the
    // prompt without parsing a provider round-trip. The harness composes the
    // final prompt (base → append → context → skills); here we print the
    // pre-harness sections (the harness adds the skills listing itself, gated
    // on `read` + `disable_model_invocation`).
    if args.debug_system_prompt {
        print_debug_system_prompt(
            args,
            cwd,
            &resources,
            &discovered,
            &base_prompt,
            append_join.as_deref(),
            &system_prompt,
        );
    }
    let StartupResources {
        skills,
        prompt_templates,
        ..
    } = resources;

    // ---- Options ----
    // Install a BroadcastEmitter so the caller (the interactive TUI) can drain
    // AgentEvents live as a run unfolds. The corresponding broadcast::Receiver
    // is returned alongside the harness; non-interactive modes simply drop it.
    let (broadcast, event_rx) = evo_agent::events::BroadcastEmitter::new(256);
    // Every finished response of the chat's own agent goes to the usage
    // history on its way out (a no-op unless the host started recording).
    // Files the chat's own `edit` / `write` changed owe no prompt update note
    // (docs/features/prompt-cache/spec.md, A-7).
    let broadcast_emitter: Arc<dyn evo_agent::AgentEmitter> =
        Arc::new(crate::prompt_cache::OwnChanges::new(
            Arc::new(crate::usage_log::UsageTap::new(Arc::new(broadcast))),
            cwd.to_path_buf(),
        ));
    // The broadcast half stays live for the whole session (the TUI's drain task
    // holds the receiver); reload re-wraps it in a fresh `TeeEmitter`, so keep
    // a clone for the `ReloadContext` before the tee match consumes the original.
    let broadcast_for_context: Arc<dyn evo_agent::AgentEmitter> = Arc::clone(&broadcast_emitter);

    // ---- Extensions emitter (Part B3a) ----
    // If extensions loaded + registered any `on()` handlers, wrap the
    // broadcast emitter in a `TeeEmitter` so every `AgentEvent` flows to BOTH
    // the TUI (via the broadcast receiver above) AND the plugin handlers (via
    // the `ExtensionEmitter`, which translates each `AgentEvent` →
    // `StablePluginEvent` and fans out to the handlers registered for its tag).
    // With no extensions the tee degrades to the bare broadcast emitter (a
    // one-child passthrough), so the TUI path is unchanged.
    let emitter: Arc<dyn evo_agent::AgentEmitter> = match extension_session.snapshot_arc() {
        Some(snapshot) => {
            let ext = ExtensionEmitter::new(snapshot, extension_session.keepalive());
            Arc::new(TeeEmitter::new(vec![broadcast_emitter, Arc::new(ext)]))
        }
        None => broadcast_emitter,
    };

    // Saved user defaults. Best-effort: a missing or malformed file must not stop
    // a session from starting, and every accessor falls back to the harness
    // default when its key is absent.
    let saved_settings = crate::settings::load_settings().unwrap_or_default();

    // `httpProxy` applies to evo's own HTTP clients. Setting the environment is how
    // they are configured (`evo-ai/src/http.rs`), and upstream does the same thing
    // with this key — an explicit environment variable still wins, so a shell-level
    // proxy override is not silently replaced by the setting.
    if let Some(proxy) = &saved_settings.http_proxy {
        for key in ["HTTP_PROXY", "HTTPS_PROXY"] {
            if std::env::var_os(key).is_none() {
                std::env::set_var(key, proxy);
            }
        }
    }

    // Share the live session cell with both /reload and the approval hook.
    // The hook is installed only when the current snapshot has a tool-call
    // handler; a later reload rebuilds the hook state together with the
    // extension session.
    let extension_session_cell = Arc::new(Mutex::new(extension_session.clone()));
    let before_tool_call = session_tool_call_gate(
        &extension_session,
        &extension_session_cell,
        &ui_dialog_mailbox,
    );
    // `ask_user` puts its questions through the same dialog channel.
    crate::tools::interaction::set_mailbox(ui_dialog_mailbox.clone());

    let options = AgentHarnessOptions {
        model: resolved.model.clone(),
        thinking_level: resolved.thinking_level,
        active_tool_names: active.clone(),
        tools,
        system_prompt: Some(system_prompt),
        resources: AgentHarnessResources {
            context_files: context_paths,
            skills: if skills.is_empty() {
                None
            } else {
                Some(skills)
            },
            prompt_templates: if prompt_templates.is_empty() {
                None
            } else {
                Some(prompt_templates)
            },
        },
        // A restored session (--continue/--resume/--session) already has
        // records — let the harness load it and keep appending.
        allow_existing_session: matches!(
            selection,
            SessionSelection::Latest { .. }
                | SessionSelection::ById { .. }
                | SessionSelection::ByExactId { .. }
                | SessionSelection::Fork { .. }
                | SessionSelection::Database { .. }
        ),
        stream_options: AgentHarnessStreamOptions {
            timeout: args.timeout,
            stream_idle_timeout: args.stream_idle_timeout.or_else(|| {
                saved_settings
                    .stream_idle_timeout
                    .map(std::time::Duration::from_secs)
            }),
            thinking_budgets: saved_settings.thinking_budgets,
            native_web: Some(saved_settings.web_native_search.unwrap_or(true)),
            ..Default::default()
        },
        // Settings-backed harness options: upstream lets users tune retry,
        // compaction and queue drain modes from settings.json. Global only,
        // matching how `defaultTools` and the other settings-backed options in
        // this file are read.
        retry: saved_settings.retry_policy(),
        compaction: compaction_from(&saved_settings, args.compaction_config.as_deref()),
        steering_mode: saved_settings.steering_mode(),
        follow_up_mode: saved_settings.follow_up_mode(),
        tool_execution: HarnessToolExecution::default(),
        drive: DrivingMode::default(),
        session,
        // B5c: inject the resolved gateway provider PLUS one `Arc<dyn Provider>`
        // per registered extension provider (`PluggableProvider` wraps a plugin's
        // sync `ProviderRequestFn`). The harness's `build_stream_fn` resolves a
        // provider lazily per call by `models.iter().find(|p| p.id() == model.provider)`,
        // so a catalog model whose `provider` matches an extension provider's id
        // routes to it. Extension providers land AFTER the gateway so the gateway
        // stays first-match for its own ids (first-wins on a `.find`).
        models: build_models_with_extensions(resolved, &extension_session, runtime.clone()),
        to_provider_messages: None,
        entry_projectors: Default::default(),
        agent_emitter: Some(emitter),
        // B3b loop hooks. `before_tool_call` dispatches the evo `on("tool_call")`
        // extension event and honors a veto (a permission gate can block a tool
        // before it runs). `after_tool_call`/`transform_context` remain `None`
        // (their host-side adapters are not wired yet).
        before_tool_call,
        // `PostToolUse` / `PostToolUseFailure` hooks (feedback into the result).
        after_tool_call: crate::hooks::after_tool_call(),
        transform_context: None,
        entry_transforms: Vec::new(),
        // Extension provider hooks (B4): plugins subscribing to the
        // BeforeProviderRequest / BeforeProviderHeaders / AfterProviderResponse
        // events observe every provider call (observer semantics — the handler
        // ABI has no patch channel in v1). A session without provider-hook
        // subscribers runs hook-free.
        provider_hooks: evo_extensions::ExtensionProviderHooks::from_session(&extension_session)
            .map(|h| Arc::new(h) as Arc<dyn evo_ai::ProviderHooks>),
    };

    let prompt_text = options.system_prompt.clone();
    let harness = AgentHarness::create(options)
        .await
        .map_err(|e| BuildError::HarnessCreate(e.to_string()))?;
    let _ = harness
        .set_system_prompt_parts(prompt_text, initial_prompt_parts)
        .await;
    // Each response's prompt cache outcome reaches the usage history
    // (docs/features/prompt-cache/spec.md, FR-6, FR-10).
    harness.set_prefix_observer(Some(crate::prompt_cache::observer()));
    // Manual skill commands read current bodies through the same environment
    // that discovered these host-owned resources, including after /reload.
    harness.set_skill_execution_env(env_dyn.clone());

    // Retain read leases even for resource-only/--no-extensions hosts.
    let harness_leases = resource_leases.clone();
    harness
        .events()
        .on_lifetime::<evo_harness::events::RunEndEvent, _>(move |_| {
            let _ = &harness_leases;
        });
    install_extension_settlement_bridge(harness.events(), extension_session_cell.clone());
    if let Some(selected) = &resource_selection {
        harness
            .seal_resources(active)
            .map_err(|e| BuildError::HarnessCreate(e.to_string()))?;
        crate::resource_selection::attach(
            &harness,
            serde_json::json!({
                "version": 1,
                "hostId": uuid::Uuid::new_v4().to_string(),
                "host": {"name": crate::APP_NAME, "version": crate::VERSION, "pid": std::process::id()},
                "selection": selected.selection,
                "package": selected.package,
                "selectedSkills": selected.skills,
                "skillDiagnostics": [],
                "loadedExtensions": extension_session.loaded_paths().iter().map(|p| serde_json::json!({"identity": p.file_stem().and_then(|s| s.to_str()), "path": p})).collect::<Vec<_>>(),
                "instructions": selected.provenance(),
                "baseSystemPrompt": "native-default",
                "projectContext": "disabled",
                "resourceDiscovery": "disabled",
                "changes": "restart-required"
            }),
        );
        let resource_observation = StartupSpan::start(Phase::ResourceObservation);
        crate::resource_selection::get_resource_state(&harness)
            .await
            .map_err(BuildError::HarnessCreate)?;
        resource_observation.finish();
        if selected.transition.is_some() {
            // Re-read persisted facts at commit, not merely the startup mirror.
            // The canonical OS writer claim acquired before registration is
            // retained by the host for the entire session lifetime.
            let meta = resolve_restore_target(&selection, &cwd_str)
                .await?
                .ok_or_else(|| {
                    BuildError::SessionOpen("transition session disappeared before commit".into())
                })?;
            let path = std::fs::canonicalize(&meta.path)
                .map_err(|e| BuildError::SessionOpen(e.to_string()))?;
            let lock_path = PathBuf::from(format!("{}.lock", path.display()));
            if !SESSION_LOCK_PATHS
                .get_or_init(|| Mutex::new(HashSet::new()))
                .lock()
                .unwrap()
                .contains(&lock_path)
            {
                return Err(BuildError::SessionOpen(
                    "resource transition lost canonical writer ownership".into(),
                ));
            }
            let facts =
                evo_harness::session::jsonl::JsonlSessionStorage::read_resource_transition_facts(
                    Arc::new(OsExecutionEnv::with_cwd(cwd.to_path_buf())),
                    &path.to_string_lossy(),
                    Arc::new(SystemClock),
                    Arc::new(DefaultIdGenerator::new()),
                )
                .await
                .map_err(|e| BuildError::SessionOpen(e.to_string()))?;
            crate::resource_selection::validate_session_binding(&facts.values, Some(selected))
                .map_err(BuildError::SessionOpen)?;
            let mirror = evo_harness::session::SessionValues::load(harness.session())
                .await
                .map_err(|e| BuildError::SessionOpen(e.to_string()))?;
            if crate::resource_selection::binding_state(&mirror)
                != crate::resource_selection::binding_state(&facts.values)
            {
                return Err(BuildError::SessionOpen(
                    "resource binding changed before commit".into(),
                ));
            }
        }
        let inventory_bind = StartupSpan::start(Phase::InventoryBind);
        crate::resource_selection::bind_inventory(&harness, selected)
            .await
            .map_err(BuildError::SessionOpen)?;
        inventory_bind.finish();
    }
    // Publish only after exact resources have been sealed and validated.
    crate::extensions_actions::HarnessActionHost::set_harness(
        &harness_cell,
        Arc::new(harness.clone()),
    );

    // ---- Durable operation recovery (runtime layer) ----
    // A previous process can die between `operation_started` and
    // `operation_finished`, leaving the lane with an orphaned operation. Sweep
    // every lane, surface what was found, and emit `run_start`/`run_end`
    // (aborted) pairs so a TUI that already attached sees the settle. This is
    // read-only: nothing is mutated here, so a failed sweep cannot corrupt the
    // log. A clean session (the common case) reports no findings.
    {
        let runtime = evo_harness::runtime::SessionRuntime::new(harness.session().clone());
        match evo_harness::runtime::recover_all_lanes(&runtime).await {
            Ok(reports) => {
                for (lane, report) in reports {
                    if report.is_clean() {
                        continue;
                    }
                    if report.is_corrupt() {
                        eprintln!(
                            "warning: session lane '{lane}' is corrupt ({} open operations); \
                             refusing to auto-repair — inspect the session file",
                            report.open_operations.len()
                        );
                        continue;
                    }
                    for decision in runtime.reconcile(&report) {
                        if let evo_harness::runtime::RecoveryDecision::Abort { run_id } = decision {
                            if args.verbose {
                                eprintln!(
                                    "recovered interrupted run {run_id} on lane '{lane}' (aborted)"
                                );
                            }
                        }
                    }
                    runtime.emit_recovery_events(harness.events(), &report);
                }
            }
            Err(e) => {
                if args.verbose {
                    eprintln!("warning: session recovery sweep failed: {e}");
                }
            }
        }
    }

    // ---- B5d: assemble the ReloadContext the TUI holds ----
    // Every field is cheap to clone (Arc / Vec / args Clone). The cells own the
    // live session + bridge so `/reload` can swap them; the harness itself is
    // NOT held here (the TUI already owns a `&AgentHarness` / clone at the call
    // site — passing it into `reload_extension_resources` keeps this structfree
    // of a harness back-reference so it can be `Clone` into the reload callback).
    // Retain the resolved root in the existing args snapshot so reload never
    // reselects it from mutable settings or environment variables.
    let mut reload_args = args.clone();
    reload_args.session_dir = Some(session_dir);
    let reload_context = ReloadContext {
        resource_leases,
        extension_session: extension_session_cell,
        action_bridge: Arc::new(Mutex::new(Some(Arc::clone(&action_bridge)))),
        tool_context,
        catalog: Arc::new(std::sync::RwLock::new(catalog)),
        providers: Arc::new(std::sync::RwLock::new(resolved.providers.clone())),
        runtime: runtime.clone(),
        cwd: cwd.to_path_buf(),
        project_trusted,
        discovered_theme_paths: Arc::new(std::sync::Mutex::new(discovered.theme_paths.clone())),
        args: reload_args,
        resolved_model: resolved.model.clone(),
        broadcast: broadcast_for_context,
        mailbox: reload_mailbox,
        ui_dialog: ui_dialog_mailbox,
        ext_status: ext_status_mailbox,
        editor_text: editor_text_mailbox,
        dev_extension: None,
        startup_notices: Vec::new(),
    };

    Ok((harness, event_rx, reload_context))
}

/// Project authoritative harness termination, not per-attempt AgentEnd, to
/// plugins. The bus owns this listener; its session cell follows reloads and
/// retains callback libraries, while the action host binds the harness weakly.
pub(super) fn install_extension_settlement_bridge(
    events: &evo_harness::events::HarnessEventBus,
    sessions: ExtensionSessionCell,
) {
    events.on_lifetime::<evo_harness::events::RunEndEvent, _>(move |event| {
        if event.lane != "main" {
            return;
        }
        let session = sessions.lock().unwrap().clone();
        if let Some(snapshot) = session.snapshot_arc() {
            evo_extensions::dispatch_empty_event(&snapshot, evo_plugin_sdk::EventTag::AgentSettled);
        }
    });
}

/// Resolve the current plugin session for each call rather than keeping a
/// startup snapshot. A clone retains its libraries while approval is pending.
pub(super) fn extension_tool_call_hook(
    sessions: ExtensionSessionCell,
    ui_dialog: evo_extensions::UiDialogMailbox,
) -> evo_agent::BeforeToolCall {
    Arc::new(move |ctx: evo_agent::BeforeToolCallContext<'_>, signal| {
        let session = sessions
            .lock()
            .map(|session| session.clone())
            .map_err(|_| ());
        let ui_dialog = ui_dialog.clone();
        let tool_call_id = ctx.tool_call.id.clone();
        let tool_name = ctx.tool_call.name.clone();
        let params = ctx.args.clone();
        Box::pin(async move {
            let reason = match session {
                Ok(session) => {
                    evo_extensions::dispatch_tool_call_event(
                        &session,
                        &tool_call_id,
                        &tool_name,
                        &params,
                        &signal,
                        &ui_dialog,
                    )
                    .await
                }
                Err(_) => Some("extension approval session is unavailable".to_string()),
            };
            reason.map(|reason| evo_agent::BeforeToolCallResult {
                block: true,
                reason: Some(reason),
                terminate: false,
                args: None,
            })
        })
    })
}

// ===========================================================================
// B5d — `/reload`: re-run extension + resource discovery into a LIVE harness
// ===========================================================================
//
// `/reload` (interactive TUI command, or a plugin's `runtime_action(Reload)`)
// re-runs everything `build` did around resources/extensions WITHOUT rebuilding
// the `AgentHarness` itself (rebuilding would tear down the session/lane/event
// wiring + the broadcast drain task the TUI owns). Instead it:
//
//  1. Builds a fresh `ExtensionSession` (re-load the cdylibs) over the same
//     dir set, with a FRESH `ActionBridge` (the old one is `invalidate`d so
//     in-flight plugin→host calls on the old bridge fail fast).
//  2. Fans `resources_discover(_, "reload")` over the fresh snapshot.
//  3. Re-runs the Part-A loaders (skills/prompts/context/SYSTEM.md/
//     APPEND_SYSTEM.md) with the discovered paths merged in — same precedence
//     + `--no-*` gates as startup.
//  4. Rebuilds the harness's live state via the B5d setters
//     (`set_system_prompt`/`set_resources`/`set_agent_emitter`/`set_models`/
//     `set_provider_hooks`/`set_tools`) so the NEXT run observes the reloaded
//     config (in-flight runs finish on the old `ConfigSnapshot`).
//  5. Swaps the cells (`ExtensionSession`, `ActionBridge`, harness action
//     host's harness cell stays — the harness is the same object) and drops
//     the old session + bridge (their keepalives unmap the old cdylibs; the
//     new session's keepalive holds the fresh mappings).
//
// The reload is a `evo-cli` concern (NOT a harness op): `evo-extensions`
// carries only the `ActionBridge` staleness flag + a `ReloadMailbox` `()` signal
// (no evo-cli `TuiMessage` type — leaf DAG preserved). The TUI owns the mailbox
// receiver + the actual reload routine; a plugin's
// `runtime_action(Reload)` signals the mailbox and returns `Ok(null)`
// immediately so the calling plugin's cdylib is NOT unmapped while its
// `runtime_action` frame is still on the stack (the self-unmapping race a
// synchronous plugin-initiated reload would have).
//
// `reload_extension_resources` is the shared routine both `/reload` (TUI) and
// a plugin's `runtime_action(Reload)` (via the mailbox) drive. It is `pub` so
// the TUI's main-loop handler + the mailbox-driven path call the same code.

/// The compaction settings a session starts with: `settings.json`, then the
/// desktop's `--compaction-config` over it (auto-compact-threshold FR-3, FR-6).
pub(super) fn compaction_from(
    saved: &crate::settings::Settings,
    config: Option<&str>,
) -> evo_harness::types::CompactionSettings {
    let settings = saved.compaction_settings();
    let Some(json) = config else {
        return settings;
    };
    match serde_json::from_str::<serde_json::Value>(json)
        .map_err(|error| error.to_string())
        .and_then(|change| crate::settings::apply_compaction_change(settings, &change))
    {
        Ok(applied) => applied,
        Err(error) => {
            eprintln!("warning: --compaction-config: ignored ({error})");
            settings
        }
    }
}

/// The texts appended to the system prompt at startup, each under a stable
/// key: `--append-system-prompt` values (a literal or a readable file),
/// the selection's instructions, else a discovered `APPEND_SYSTEM.md`, then
/// the session role and memory blocks. Files read are added to
/// `context_paths`.
fn startup_append_texts(
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
    resource_selection: Option<&crate::resource_selection::ResolvedSelection>,
    context_paths: &mut Vec<String>,
) -> Vec<(String, String)> {
    let mut append_texts: Vec<(String, String)> = Vec::new();
    for (index, extra) in args.append_system_prompt.iter().enumerate() {
        let text = read_append_target(extra, context_paths).unwrap_or_else(|| extra.clone());
        append_texts.push((format!("append:{index}"), text));
    }
    if let Some(selected) = resource_selection {
        append_texts.extend(
            selected
                .instructions
                .iter()
                .enumerate()
                .map(|(index, (_, _, text))| (format!("instructions:{index}"), text.clone())),
        );
    }
    if args.append_system_prompt.is_empty() && resource_selection.is_none() {
        if let Some(path) = project_trusted
            .then(|| discover_append_system_prompt_file(cwd))
            .flatten()
        {
            if let Some(text) = read_prompt_source(&path, context_paths) {
                append_texts.push(("append:file".into(), text));
            }
        }
    }
    // Memory across chats: how to use it and its index (`memory.rs`). A chat
    // started without memory gets no section (`--no-memory`).
    // The role a nested session runs as (session_roles.rs, FR-1).
    append_texts.extend(crate::session_roles::prompt_block().map(|text| ("role".into(), text)));
    if resource_selection.is_none() && !args.no_memory {
        append_texts.extend(crate::memory::prompt_block(cwd).map(|text| ("memory".into(), text)));
    }
    append_texts
}

/// What a session's prompt is built from: skills, prompt templates and the
/// project context files.
pub(super) struct StartupResources {
    pub skills: Vec<evo_harness::types::Skill>,
    pub prompt_templates: Vec<evo_harness::types::PromptTemplate>,
    pub context_files_loaded: Vec<evo_harness::context_files::ContextFile>,
    pub context_block: String,
}

/// Load the skills, prompt templates and context files a session starts
/// with: from the resource selection when there is one, else from project
/// (when trusted), global, explicit and plugin-discovered paths. Context
/// files read are added to `context_paths`; with `--verbose`, discovery
/// diagnostics go to stderr.
#[allow(clippy::too_many_arguments)]
async fn load_startup_resources(
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
    resource_selection: Option<&crate::resource_selection::ResolvedSelection>,
    env_dyn: &Arc<dyn evo_tools::ExecutionEnv>,
    discovered: &evo_extensions::DiscoveredResources,
    agent_dir: Option<&Path>,
    context_paths: &mut Vec<String>,
) -> Result<StartupResources, BuildError> {
    let mut skills: Vec<evo_harness::types::Skill> = Vec::new();
    let mut skill_diags: Vec<evo_harness::skills::SkillDiagnostic> = Vec::new();
    let mut resource_diags: Vec<evo_harness::diagnostics::ResourceDiagnostic> = Vec::new();
    if let Some(selected) = resource_selection {
        // Consume the preflight's parsed resources, never rediscover or reread
        // selected Skills after executable registration / writer opening.
        skills = selected
            .validated_skills()
            .map_err(BuildError::HarnessCreate)?
            .skills
            .clone();
    } else if !args.no_skills {
        let mut dirs = if args.dev_local_only || args.project_only {
            project_skill_dirs(cwd)
        } else if project_trusted {
            skill_dirs(cwd)
        } else {
            global_skill_dirs()
        };
        dirs.extend(args.skill.iter().cloned());
        dirs.extend(discovered.skill_paths.iter().map(PathBuf::from));
        let mut result = load_skills_with_precedence(env_dyn, &dirs).await;
        // Enabled plugins' skills, named `plugin:skill`.
        result.skills.extend(crate::plugins::skills(env_dyn).await);
        skills = crate::customize::finish_skills(
            cwd,
            project_trusted && !(args.dev_local_only || args.project_only),
            result.skills,
        );
        skill_diags = result.diagnostics;
        resource_diags.extend(result.resource_diagnostics);
    }

    let mut prompt_templates: Vec<evo_harness::types::PromptTemplate> = Vec::new();
    let mut prompt_diags: Vec<evo_harness::prompt_templates::PromptTemplateDiagnostic> = Vec::new();
    if !args.no_prompt_templates && resource_selection.is_none() {
        let mut dirs = if args.dev_local_only || args.project_only {
            project_prompt_template_dirs(cwd)
        } else if project_trusted {
            prompt_template_dirs(cwd)
        } else {
            global_prompt_template_dirs()
        };
        dirs.extend(args.prompt_template.iter().cloned());
        dirs.extend(discovered.prompt_paths.iter().map(PathBuf::from));
        let result = load_prompt_templates_with_precedence(env_dyn, &dirs).await;
        prompt_templates = result.prompt_templates;
        prompt_diags = result.diagnostics;
        resource_diags.extend(result.resource_diagnostics);
    }

    let mut context_files_loaded = Vec::new();
    let context_block = if args.no_context_files || !project_trusted || resource_selection.is_some()
    {
        String::new()
    } else {
        // `load_project_context_files` walks the global agentDir first then
        // ancestor-walks cwd→root (deepest last). It needs a real agent_dir; if
        // none is resolvable, pass the cwd dir so only the ancestor-walk runs
        // (the global step returns None anyway).
        let agent_dir_path = agent_dir.map_or_else(|| cwd.to_path_buf(), Path::to_path_buf);
        let files = load_project_context_files(env_dyn, cwd, &agent_dir_path).await;
        context_paths.extend(
            files
                .iter()
                .map(|file| file.path.to_string_lossy().into_owned()),
        );
        let block = format_project_context(&files);
        context_files_loaded = files;
        block
    };

    // Surface resource-discovery diagnostics as startup warnings (verbose-only).
    if args.verbose {
        for d in &skill_diags {
            eprintln!(
                "warning: skill {} ({}): {}",
                d.path,
                d.code.as_str(),
                d.message
            );
        }
        for d in &prompt_diags {
            eprintln!(
                "warning: prompt template {} ({}): {}",
                d.path,
                d.code.as_str(),
                d.message
            );
        }
        // Structured collisions: make the winner/loser explicit.
        for d in &resource_diags {
            if let evo_harness::diagnostics::ResourceDiagnostic::Collision(c) = d {
                eprintln!(
                    "warning: {} name \"{}\" collision: keeping {} (shadowed {})",
                    c.resource_type.as_str(),
                    c.name,
                    c.winner_path,
                    c.loser_path
                );
            }
        }
    }

    Ok(StartupResources {
        skills,
        prompt_templates,
        context_files_loaded,
        context_block,
    })
}

/// `--debug-system-prompt`: print the prompt's sections and resource counts
/// to stderr, so a smoke test can see what reached the prompt without a
/// provider round-trip. The harness adds the skills listing itself.
fn print_debug_system_prompt(
    args: &Args,
    cwd: &Path,
    resources: &StartupResources,
    discovered: &evo_extensions::DiscoveredResources,
    base_prompt: &str,
    append: Option<&str>,
    system_prompt: &str,
) {
    eprintln!("=== --debug-system-prompt ===");
    let base_src = if args.system_prompt.is_some() {
        "--system-prompt"
    } else if discover_system_prompt_file(cwd).is_some() {
        "SYSTEM.md"
    } else {
        "default"
    };
    eprintln!("[base source: {base_src}]");
    eprintln!("--- base ---\n{base_prompt}");
    if let Some(append) = append {
        eprintln!("--- append ---\n{append}");
    } else {
        eprintln!("--- append: (none) ---");
    }
    if resources.context_block.is_empty() {
        eprintln!("--- context: (none) ---");
    } else {
        eprintln!("--- context ---{}", resources.context_block);
    }
    let visible_skills = resources
        .skills
        .iter()
        .filter(|s| s.disable_model_invocation != Some(true))
        .count();
    eprintln!(
        "--- skills: {} loaded ({} model-visible, {} hidden) ---",
        resources.skills.len(),
        visible_skills,
        resources.skills.len() - visible_skills
    );
    for s in &resources.skills {
        let hidden = if s.disable_model_invocation == Some(true) {
            " [hidden]"
        } else {
            ""
        };
        eprintln!("    {}{hidden} — {}", s.name, s.description);
    }
    eprintln!(
        "--- prompt templates: {} ---",
        resources.prompt_templates.len()
    );
    for t in &resources.prompt_templates {
        eprintln!("    /{}", t.name);
    }
    // B5b: surface plugin-contributed discovery paths so a smoke can confirm
    // the resources_discover round-trip fed the loaders; package themes are
    // selected by the TUI rather than injected into the harness prompt.
    eprintln!(
        "--- discovered via resources_discover: {} skill(s), {} prompt(s), {} theme(s) ---",
        discovered.skill_paths.len(),
        discovered.prompt_paths.len(),
        discovered.theme_paths.len(),
    );
    for p in &discovered.skill_paths {
        eprintln!("    skill: {p}");
    }
    for p in &discovered.prompt_paths {
        eprintln!("    prompt: {p}");
    }
    eprintln!(
        "--- final composed base+append+context (skills listing added by harness) ---\n{system_prompt}"
    );
    eprintln!("=== end --debug-system-prompt ===");
}

/// The chain every tool call of the session's own agent passes before it
/// runs, outermost first: the read-only role check, the turn's start
/// checkpoint, the approval mode, the self-kill guard, `PreToolUse` hooks and
/// plugins' `tool_call` handlers.
fn session_tool_call_gate(
    extension_session: &ExtensionSession,
    extension_session_cell: &ExtensionSessionCell,
    ui_dialog_mailbox: &evo_extensions::UiDialogMailbox,
) -> Option<evo_agent::BeforeToolCall> {
    // Only install the approval hook when a plugin actually registered a
    // tool-call handler. An extension session may contain flags/resources but
    // no handler; dispatching through that empty session needlessly crosses
    // the plugin bridge and can leave a headless RPC tool call waiting.
    let before_tool_call = extension_session
        .snapshot()
        .filter(|snapshot| {
            !snapshot
                .handlers_for(evo_plugin_sdk::EventTag::ToolCall)
                .is_empty()
        })
        .map(|_| {
            extension_tool_call_hook(
                Arc::clone(extension_session_cell),
                ui_dialog_mailbox.clone(),
            )
        });
    // `PreToolUse` hooks run in front of it (block, ask, allow, rewrite).
    let before_tool_call =
        crate::hooks::before_tool_call(before_tool_call, ui_dialog_mailbox.clone());
    // Before anything else: ask before a shell command stops this app or engine.
    let before_tool_call =
        crate::self_kill::before_tool_call(before_tool_call, ui_dialog_mailbox.clone());
    // Last of all: the approval mode asks for edits and commands the links
    // above let through (docs/features/approval-modes, FR-13).
    let before_tool_call = crate::approval::before_tool_call(
        before_tool_call,
        ui_dialog_mailbox.clone(),
        crate::approval::global().clone(),
    );
    // After the approval gate: a file-changing call waits for its turn's
    // start checkpoint (docs/features/source-control, FR-9; `checkpoints.rs`).
    let before_tool_call = crate::checkpoints::before_tool_call(
        before_tool_call,
        crate::checkpoints::global().clone(),
    );
    // A read-only session (session_roles.rs, FR-13): its checker comes first,
    // and a refused call reaches no hook and no approval prompt.
    crate::session_roles::before_tool_call(before_tool_call)
}
