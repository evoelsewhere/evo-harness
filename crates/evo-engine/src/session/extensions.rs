//! Loading extensions and assembling the tool set and model list they contribute.

use super::*;

/// A harness-build error.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("Could not create the session directory: {0}")]
    SessionDir(String),
    #[error("Could not open the saved session: {0}")]
    SessionOpen(String),
    #[error("No session found for {requested} in {dir}. Start a fresh session instead (drop --continue/--resume/--session).")]
    SessionNotFound { requested: String, dir: String },
    #[error("Could not build the harness: {0}")]
    HarnessCreate(String),
}

/// Keep configured factories (including package-specific auth and catalogs)
/// first, then append legacy plugin registrations that have no runtime yet.
pub(super) fn build_models_with_extensions(
    resolved: &ResolvedModel,
    extension_session: &ExtensionSession,
    runtime: tokio::runtime::Handle,
) -> Vec<Arc<dyn Provider>> {
    build_models_with_extensions_for_reload(&resolved.providers, extension_session, runtime)
}

/// Resolve project resource loading without prompting. Explicit CLI overrides
/// win, then a stored decision; projects with no decision load by default.
pub(crate) fn resolve_project_trust(args: &Args, cwd: &Path) -> bool {
    if cfg!(not(feature = "full")) {
        return false;
    }
    if let Some(override_value) = args.trust_override {
        return override_value;
    }
    crate::config::project_trust_decision(cwd)
        .ok()
        .flatten()
        .unwrap_or(true)
}

/// Resolve the extension dirs to scan and load the cdylib plugins, returning
/// the loaded session guard (keeps the `Library` handles alive for the harness
/// lifetime). Scan order: configured project paths, project `.evo/extensions`,
/// configured/global conventional paths, then any
/// `--extensions-dir` flags (scanned after the defaults — `args.rs`).
/// Diagnostics are a no-op sink for now; load skips/ABI mismatches surface via
/// the `--verbose` summary.
pub(crate) fn load_extensions(
    args: &Args,
    cwd: &Path,
    project_trusted: bool,
    action_bridge: Option<Arc<evo_extensions::ActionBridge>>,
) -> ExtensionSession {
    if args.no_extensions {
        return ExtensionSession::none();
    }
    let mut dirs = if args.dev_local_only {
        Vec::new()
    } else if args.project_only {
        project_extension_dirs(cwd)
    } else if project_trusted {
        extension_dirs(cwd)
    } else {
        global_extension_dirs()
    };
    dirs.extend(args.extensions_dir.iter().cloned());
    let leases = match crate::resource_management::host_leases(cwd) {
        Ok(leases) => leases,
        Err(error) => {
            eprintln!("warning: refusing extension loading: {error}");
            return ExtensionSession::none();
        }
    };
    load_extensions_from_dirs(args, &dirs, action_bridge, Some(leases))
}

pub(super) fn load_extensions_from_dirs(
    args: &Args,
    dirs: &[PathBuf],
    action_bridge: Option<Arc<evo_extensions::ActionBridge>>,
    host_guard: Option<Arc<dyn Send + Sync>>,
) -> ExtensionSession {
    let diagnostics: Arc<dyn PluginDiagnostics> = Arc::new(NullDiagnostics);
    // B5a: the action bridge is cloned into every loaded plugin's vtable
    // `user_data` so post-register `runtime_action` calls recover the harness
    // host from any thread. The call site already gates `load_extensions` behind
    // `!no_extensions` and threads `Some(bridge)`; `None` is only passed by the
    // `--no-extensions` branch (which calls `ExtensionSession::none()` directly)
    // and tests. Explicit `--extension`/`-e` files load after the dirs.
    evo_extensions::load_session_mixed_guarded(
        dirs,
        &args.extension,
        diagnostics,
        action_bridge,
        host_guard,
    )
}

/// Merge the loaded extension tools into the built-in set. An extension tool
/// overrides a same-named built-in; first-extension-wins across plugins is
/// already guaranteed by the registry (`register_tool` keeps the prior). The
/// explicit `--tools` allowlist / `--exclude-tools` denylist apply to the
/// merged set (the built-ins were already filtered in [`build_tools`]).
pub(super) fn merge_extension_tools(
    tools: &mut Vec<HarnessTool>,
    session: &ExtensionSession,
    args: &Args,
    tool_context: &evo_extensions::ToolCallContext,
) {
    let Some(snapshot) = session.snapshot() else {
        return;
    };
    for et in snapshot.tools() {
        let name = &et.tool.name;
        if !tool_name_allowed(name, args) {
            continue;
        }
        let adapter = PluginToolAdapter::new(et.tool.clone(), et.handle(), session.keepalive())
            .with_context(tool_context.clone());
        let harness_tool = HarnessTool::new(Arc::new(adapter));
        match tools.iter_mut().find(|t| t.tool.schema().name == *name) {
            Some(slot) => *slot = harness_tool,
            None => tools.push(harness_tool),
        }
    }
}

/// `tools` and `active` with the registry's external tools added: the tools
/// the app configured that a rebuilt tool list does not have, each active if
/// it was active before.
pub(super) async fn keep_external_tools(
    harness: &AgentHarness,
    mut tools: Vec<HarnessTool>,
    mut active: Vec<String>,
) -> (Vec<HarnessTool>, Vec<String>) {
    let approval = crate::approval::global();
    let Ok(current) = harness.get_tools().await else {
        return (tools, active);
    };
    let was_active = harness
        .lane("main")
        .get_active_tools()
        .await
        .unwrap_or_default();
    for tool in current {
        let name = tool.tool.schema().name.clone();
        if !approval.is_external(&name)
            || tools.iter().any(|built| built.tool.schema().name == name)
        {
            continue;
        }
        if was_active.contains(&name) && !active.contains(&name) {
            active.push(name);
        }
        tools.push(tool);
    }
    (tools, active)
}

/// Build the tool list per `--tools`/`--exclude-tools`/`--no-tools`/
/// `--no-builtin-tools`. Mirrors the TS `tools`/`excludeTools`/`noTools`
/// resolution in `createAgentSession`. The tools themselves come from
/// [`crate::tools::register_all`]; this applies the person's selection.
pub(crate) fn build_tools(
    ctx: &ExecutionToolContext,
    args: &Args,
    harness: &crate::tools::agent::HarnessCell,
) -> Vec<HarnessTool> {
    if args.no_tools {
        return Vec::new();
    }
    let mut all = crate::tools::register_all(ctx, harness);

    // Apply default_tools from settings (if no CLI override)
    if args.tools.is_none() && args.resource_config.is_none() && args.resource_transition.is_none()
    {
        if let Ok(settings) = crate::settings::load_settings() {
            if let Some(default_tools) = &settings.default_tools {
                // Code mode is its own switch (docs/features/code-mode/spec.md, FR-1).
                all.retain(|(name, _)| {
                    *name == "run_code" || default_tools.iter().any(|t| t == name)
                });
            }
        }
    }

    // `--no-builtin-tools` disables the built-in set but would keep
    // extension/custom tools — v1 has none, so it's equivalent to `--no-tools`
    // here. We honor it by clearing the built-ins.
    if args.no_builtin_tools {
        all.clear();
    }

    // Allowlist (`--tools`): keep only named built-ins.
    if let Some(allow) = &args.tools {
        all.retain(|(name, _)| allow.iter().any(|a| a == name));
    }
    // Denylist (`--exclude-tools`): drop named tools.
    if let Some(deny) = &args.exclude_tools {
        all.retain(|(name, _)| !deny.iter().any(|d| d == name));
    }
    // A chat started without memory has no `memory` tool (`--no-memory`).
    if args.no_memory {
        all.retain(|(name, _)| *name != "memory");
    }

    all.into_iter().map(|(_, t)| t).collect()
}

/// Resolve the active tool names from the constructed tools when no explicit
/// `--tools` allowlist was given. Mirrors the TS default: all registered tools
/// active.
pub(super) fn active_tool_names(tools: &[HarnessTool], args: &Args) -> Vec<String> {
    filter_active_tool_names(
        tools.iter().map(|tool| tool.tool.schema().name.clone()),
        args,
    )
}

/// Whether a tool name survives the command-line tool policy. Keep this check
/// centralized so extension-provided tools honor the same policy as built-ins.
pub(crate) fn tool_name_allowed(name: &str, args: &Args) -> bool {
    if args.no_tools {
        return false;
    }
    if args
        .tools
        .as_ref()
        .is_some_and(|allow| !allow.iter().any(|value| value == name))
    {
        return false;
    }
    if args
        .exclude_tools
        .as_ref()
        .is_some_and(|deny| deny.iter().any(|value| value == name))
    {
        return false;
    }
    true
}

pub(crate) fn filter_active_tool_names<I>(names: I, args: &Args) -> Vec<String>
where
    I: IntoIterator<Item = String>,
{
    names
        .into_iter()
        .filter(|name| tool_name_allowed(name, args))
        .collect()
}
