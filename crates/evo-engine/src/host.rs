//! The `evo-engine` binary's start. The Evo app launches the engine in one of
//! four modes: `rpc` (a chat's JSONL command loop, [`crate::modes::rpc`]),
//! `index` (memory indexing), `learn` (a learning step) and `plugin-ai`
//! (plugins' model calls). For `rpc`, [`run`] parses argv, picks the session
//! and its directory, prepares extensions, resolves the model, builds the
//! harness and hands it to the loop.

use crate::args::{parse_args, print_help, print_version, Args};
use crate::provider::{resolve_with_extensions, ResolveError};
use crate::session::{build_prepared, prepare_extensions, BuildError};
use crate::startup_diagnostics::{Phase, StartupSpan};

/// The exit code for a usage/parse error. (TS `main.ts` uses `process.exit(1)`
/// for most error paths; v1 distinguishes usage errors with the conventional
/// `2` so scripts can tell "bad invocation" from "run failed".)
pub const EXIT_USAGE: i32 = 2;
/// The exit code for a runtime failure (model-resolution, harness-build, or
/// run failure). Mirrors TS `process.exitCode` set from `runPrintMode`.
pub const EXIT_RUNTIME: i32 = 1;
/// The exit code when an extension **vetoes** startup at a lifecycle event
/// (e.g. a `BeforeTuiStart` handler returns [`evo_plugin_sdk::EVENT_HANDLER_ABORT`]).
/// Distinct from [`EXIT_RUNTIME`] so scripts can tell "an extension refused to
/// start" from "the run itself failed".
pub const EXIT_VETOED: i32 = 3;

/// The v1 CLI entry point. Mirrors TS `export async function main(args)`.
///
/// Returns the process exit code (0 = success). The binary wrapper
/// ([`crate::bin`] / `src/bin/evo.rs`) calls this under a tokio runtime and
/// `std::process::exit`s with the returned code.
pub async fn run() -> i32 {
    // Startup profiling wrapper: EVO_TIMING=1 records namespace timings and
    // flushes them to stderr once the run completes, regardless of exit path.
    crate::timings::reset(crate::timings::TimingNamespace::Main);
    let code = run_inner().await;
    crate::timings::print_timings();
    code
}

async fn run_inner() -> i32 {
    let startup = StartupSpan::start(Phase::StartupToHarness);
    // argv[0] is the program name; skip it (TS `main(args)` receives the same,
    // already sliced by the Node CLI entry).
    let argv: Vec<String> = std::env::args().skip(1).collect();

    // The keelgate build has neither of the two.
    #[cfg(feature = "full")]
    if let Some(code) = special_run(&argv).await {
        return code;
    }

    // Normalize the CLI flag into EVO_OFFLINE so early-dispatch subcommands and
    // the regular parsed path all observe the same process-wide gate.
    crate::args::normalize_offline_mode(&argv);

    let mut parsed = parse_args(&argv);
    crate::timings::time("args parsed", crate::timings::TimingNamespace::Main);

    // ---- Parsed startup stages ----
    if let Some(code) = handle_parse_short_circuits(&parsed) {
        return code;
    }
    #[cfg(not(feature = "full"))]
    if let Err(error) = crate::keelgate::fix(&mut parsed) {
        eprintln!("error: {error}");
        return EXIT_USAGE;
    }
    // The engine runs inside the Evo app, which starts it in one of these
    // modes; it has no command-line chat of its own.
    if !matches!(
        parsed.mode,
        crate::args::Mode::Rpc
            | crate::args::Mode::Index
            | crate::args::Mode::Learn
            | crate::args::Mode::PluginAi
    ) {
        eprintln!("error: evo-engine runs inside the Evo app: start it with --mode rpc, index, learn or plugin-ai");
        return EXIT_USAGE;
    }
    // A memory index run is not a chat: no session, no tools but its two
    // (memory_index.rs).
    #[cfg(feature = "full")]
    if parsed.mode == crate::args::Mode::Index {
        return crate::memory_index::main(&parsed).await;
    }
    // A learning step is not a chat either: one tool-free model call
    // (learning/run.rs).
    #[cfg(feature = "full")]
    if parsed.mode == crate::args::Mode::Learn {
        return crate::learning::run::main(&parsed).await;
    }
    // The plugin-AI engine is not a chat either: plugins' model calls only
    // (plugin_ai/, ADR 0023).
    #[cfg(feature = "full")]
    if parsed.mode == crate::args::Mode::PluginAi {
        return crate::plugin_ai::main().await;
    }
    // Process security for this engine's shell and file tools.
    if let Some(json) = &parsed.sandbox_config {
        let applied = serde_json::from_str::<evo_tools::sandbox::SandboxConfig>(json)
            .map_err(|e| e.to_string())
            .and_then(|config| {
                // How many subagents run at once (session-roles-and-mail FR-5).
                if let Some(limit) = config.max_running_subagents {
                    crate::tools::agent::set_running_limit(limit);
                }
                evo_tools::sandbox::configure(config)
            });
        match applied {
            Ok(invalid) => {
                for error in invalid {
                    eprintln!("warning: --sandbox-config: skipped {error}");
                }
            }
            Err(error) => {
                eprintln!("error: --sandbox-config: {error}");
                return EXIT_USAGE;
            }
        }
    }

    // The role a nested session runs as (session_roles.rs). A role that
    // cannot be read stops the start: a read-only session must never run
    // without its restrictions.
    if let Some(path) = parsed.role_file.clone() {
        match crate::session_roles::load_file(&path) {
            Ok(role) => crate::session_roles::apply(role, &mut parsed),
            Err(error) => {
                eprintln!("error: --role-file: {error}");
                return EXIT_USAGE;
            }
        }
    }

    // Code mode, before the session builds its tools
    // (docs/features/code-mode/spec.md, FR-1).
    #[cfg(feature = "full")]
    crate::code_mode::set(parsed.code_mode);
    #[cfg(feature = "full")]
    if let Some(style) = parsed
        .code_mode_style
        .as_deref()
        .and_then(crate::code_mode::Style::parse)
    {
        crate::code_mode::set_style(style);
    }
    #[cfg(feature = "full")]
    if let Some(tokens) = parsed
        .code_inline_budget
        .as_deref()
        .and_then(|t| t.parse().ok())
    {
        crate::code_mode::set_inline_budget(tokens);
    }

    // When to ask before edits and commands (docs/features/approval-modes).
    match crate::approval::initial_mode(parsed.approval_mode.as_deref(), parsed.mode) {
        Ok(mode) => crate::approval::global().set_mode(mode),
        Err(error) => {
            eprintln!("error: {error}");
            return EXIT_USAGE;
        }
    }

    let cwd = match resolve_cwd() {
        Ok(cwd) => cwd,
        Err(code) => return code,
    };

    // ---- Legacy-layout migration (flat ~/.evo → ~/.evo/agent/) ----
    // Best-effort; never blocks startup. Skipped when EVO_CODING_AGENT_DIR is
    // set (an explicit override is its own layout).
    #[cfg(feature = "full")]
    let _ = crate::config::migrate_legacy_layout();
    crate::timings::time("config migrated", crate::timings::TimingNamespace::Main);

    emit_startup_warnings(&parsed);

    // ---- restored-session working directory (adopted before any resource load) ----
    // A session records the cwd it was created in; restoring one must return
    // the agent to that directory, because every tool resolves relative paths
    // against the run's cwd. Adopting it here — before trust resolution,
    // extension preparation, and the harness build — makes the whole run (tool
    // env, system prompt, context files, extensions, footer) agree on one
    // working directory. `@file` args above intentionally stay launch-cwd.
    //
    // The session ROOT is frozen first, for the same reason: settings and
    // `EVO_CODING_AGENT_SESSION_DIR` may change while extensions load, and the
    // adopted cwd belongs to another project's tree. Pinning the resolved root
    // into `args` makes `prepare_extensions` and the build below read one root.
    let session_root = crate::session::configured_session_dir(&parsed, &cwd);
    parsed.session_dir = Some(session_root.clone());
    let mut startup_notices: Vec<String> = Vec::new();
    // The peek and the build both derive their selection from this frozen root,
    // so they can never inspect one session and open another.
    let selection = crate::session::select_session_in_dir(&parsed, session_root);
    let cwd_lookup = StartupSpan::start(Phase::CwdLookup);
    let restored_cwd = crate::session::peek_restored_session_cwd(&selection, &cwd).await;
    cwd_lookup.finish();
    // Pin the session the peek resolved: `-c` re-lists the directory when the
    // build runs, and another `evo` may have written a newer session in
    // between. Adopting one session's directory while opening another would
    // put the tools in a directory the opened conversation never used, which is
    // the failure this adoption exists to prevent.
    if let Some(restored) = &restored_cwd {
        crate::session::pin_restored_selection(&mut parsed, restored);
    }
    let launch_cwd = cwd;
    let cwd = match &restored_cwd {
        Some(restored) => match &restored.adopted {
            Some(adopted) => {
                // Adopting a directory is a behaviour change the user must see:
                // tools, context files, and extensions all switch projects.
                startup_notices.push(crate::session_cwd::adopted_session_cwd_note(
                    &launch_cwd,
                    adopted,
                ));
                adopted.clone()
            }
            None => {
                startup_notices.push(crate::session_cwd::missing_session_cwd_note(
                    &restored.recorded,
                    &launch_cwd,
                ));
                launch_cwd.clone()
            }
        },
        None => launch_cwd.clone(),
    };

    // ---- provider + model resolution ----
    // Trust is resolved against the (possibly adopted) cwd: a session recorded
    // in another project must not inherit the launch directory's trust decision.
    let project_trusted = crate::session::resolve_project_trust(&parsed, &cwd);
    if !project_trusted && cwd != launch_cwd {
        startup_notices.push(crate::session_cwd::untrusted_session_cwd_note(&cwd));
    }
    let extension_prepare = StartupSpan::start(Phase::ExtensionPrepare);
    let prepared = match prepare_extensions(&parsed, &cwd, project_trusted) {
        Ok(prepared) => prepared,
        Err(error) => {
            print_build_error(&error);
            return EXIT_RUNTIME;
        }
    };
    extension_prepare.finish();
    let model_resolve = StartupSpan::start(Phase::ModelResolve);
    let resolved = match resolve_with_extensions(
        &parsed,
        &cwd,
        project_trusted,
        &prepared.extension_session,
    ) {
        Ok(r) => r,
        // A desktop host connects providers from inside the app, so the
        // engine must come up without one. It starts on the placeholder and
        // swaps in real runtimes when a credential is saved.
        Err(ResolveError::NoApiKey { .. } | ResolveError::NoMatch { .. })
            if parsed.mode == crate::args::Mode::Rpc
                && parsed.provider.is_none()
                && parsed.model.is_none() =>
        {
            eprintln!("[evo] no model provider is connected; waiting for one to be added");
            crate::provider::ResolvedModel::unconfigured(None)
        }
        Err(e) => {
            print_resolve_error(&e);
            return match e {
                ResolveError::NoApiKey { .. } | ResolveError::Config(_) => EXIT_USAGE,
                _ => EXIT_RUNTIME,
            };
        }
    };

    model_resolve.finish();
    for warning in &resolved.compat_warnings {
        eprintln!("warning: models.json: {warning}");
    }

    // The full authenticated catalog (read-only) for the TUI's `/model`
    // selector, derived from the built provider runtimes so auth headers and
    // base-url overrides survive.
    let model_catalog = crate::provider::authenticated_catalog(&resolved);

    // ---- harness build ----
    let harness_build = StartupSpan::start(Phase::HarnessBuild);
    let (harness, event_rx, reload_context) =
        match build_prepared(&resolved, &parsed, &cwd, project_trusted, prepared).await {
            Ok(triple) => triple,
            Err(e) => {
                print_build_error(&e);
                return EXIT_RUNTIME;
            }
        };
    harness_build.finish();
    startup.finish();

    // ---- post-load stdin claim + initial message ----
    // Extensions are loaded by `build()` (above). A plugin may have declared
    // `{"ownsStdio":true}`: this process's stdio belongs to it (an ACP/MCP stdio
    // server), so the host must neither drain stdin nor run a prompt/TUI mode
    // that writes to stdout. Only now — after load — do we know. `--mode
    // rpc`/`--server` already skipped the drain via `wants_rpc_channel`.
    let stdio_claimed = reload_context
        .extension_session
        .lock()
        .map(|session| session.owns_stdio())
        .unwrap_or(false);
    let stdio_lifecycle = reload_context
        .extension_session
        .lock()
        .ok()
        .and_then(|session| session.action_bridge())
        .map(|bridge| bridge.stdio_lifecycle());
    if let Some(lifecycle) = &stdio_lifecycle {
        if let Err(error) = lifecycle.validate() {
            eprintln!("error: {error}");
            return EXIT_RUNTIME;
        }
    }
    for notice in &startup_notices {
        eprintln!("warning: {notice}");
    }

    let exit_code = {
        // A chat's engine (the desktop passes the chat id) keeps the
        // chat's usage and cost history in evo.db.
        // An incognito chat's usage is counted without its id
        // (docs/features/memory-topics-and-chat-recall/spec.md, FR-23).
        #[cfg(feature = "full")]
        if let Some(chat_id) = parsed.session_id.clone() {
            crate::usage_log::start((!parsed.incognito).then_some(chat_id));
        }
        // Headless lifecycle (P0): no TUI, but a session still starts/ends —
        // extensions (e.g. evo-server) auto-start on SessionStart and clean
        // up on SessionShutdown, exactly as in interactive mode. This is why
        // `evo --server` works headless: the SessionStart hook fires and the
        // extension brings up the TCP server.
        let before_start = StartupSpan::start(Phase::BeforeStartHooks);
        let veto = crate::session::dispatch_session_event_async(
            &reload_context,
            evo_plugin_sdk::EventTag::BeforeTuiStart,
        )
        .await;
        before_start.finish();
        if let Some(reason) = veto {
            eprintln!("[evo] startup vetoed by extension: {reason}");
            EXIT_VETOED
        } else {
            let session_start = StartupSpan::start(Phase::SessionStartHooks);
            if let Some(reason) = crate::session::dispatch_session_event_async(
                &reload_context,
                evo_plugin_sdk::EventTag::SessionStart,
            )
            .await
            {
                tracing::warn!(
                    "[evo] extension vetoed SessionStart (headless, advisory): {reason}"
                );
            }
            session_start.finish();

            let code = if stdio_claimed {
                // A plugin-claimed stdio server: the extension owns the
                // process's I/O. Wait for its completion or Ctrl+C, then
                // dispatch SessionShutdown before unloading plugins.
                eprintln!("[evo] an extension owns stdio; Ctrl+C to stop");
                let lifecycle = stdio_lifecycle
                    .as_ref()
                    .expect("stdio owner requires an action bridge");
                tokio::select! {
                    code = lifecycle.wait() => code,
                    _ = tokio::signal::ctrl_c() => 0,
                }
            } else {
                // `--mode rpc`: the JSONL command loop over stdio. The
                // extension `UiDialog` mailbox is bridged over the same
                // channel so a permission gate can ask the client mid-run.
                // Release the extension session lock before the RPC loop awaits.
                // ToolCall hooks need the same lock to dispatch approvals.
                let oauth_snapshot = {
                    let session = reload_context.extension_session.lock().unwrap();
                    session.snapshot_arc()
                };
                // The RPC session shares the reload context's catalog, so
                // a provider hot-swap is visible to `get_available_models`.
                *reload_context
                    .catalog
                    .write()
                    .unwrap_or_else(|error| error.into_inner()) = model_catalog;
                crate::modes::rpc(
                    &harness,
                    Some(event_rx),
                    crate::modes::RpcProviders {
                        catalog: reload_context.catalog.clone(),
                        reload: Some(&reload_context),
                        #[cfg(not(feature = "full"))]
                        checkpoints: None,
                        #[cfg(feature = "full")]
                        checkpoints: Some(crate::checkpoints::Checkpoints::new(
                            crate::checkpoints::global().clone(),
                            reload_context.cwd.clone(),
                        )),
                    },
                    reload_context.ui_dialog.clone(),
                    oauth_snapshot,
                    parsed.rpc_message_updates,
                )
                .await
            };

            if let Some(reason) = crate::session::dispatch_session_event_async(
                &reload_context,
                evo_plugin_sdk::EventTag::SessionShutdown,
            )
            .await
            {
                tracing::warn!(
                    "[evo] extension vetoed SessionShutdown (ignored, closing): {reason}"
                );
            }
            crate::usage_log::flush(std::time::Duration::from_secs(3));
            code
        }
    };

    drop(reload_context);
    drop(harness);
    exit_code
}

/// `--resource-capabilities` and `--resource-session-read`: runs that are no
/// session.
#[cfg(feature = "full")]
async fn special_run(argv: &[String]) -> Option<i32> {
    // Safe old-host negotiation: callers discover this flag through --help
    // first. Never fall through to prompts, remote clients, resource commands,
    // trust, migration, leases, credentials, providers or DLL startup.
    if argv
        .iter()
        .any(|a| a == "--resource-capabilities" || a.starts_with("--resource-capabilities="))
    {
        if argv.len() != 1 || argv[0] != "--resource-capabilities" {
            println!(
                "{}",
                serde_json::json!({"version":1,"success":false,"error":"--resource-capabilities must be used alone"})
            );
            return Some(EXIT_USAGE);
        }
        match serde_json::to_string(&crate::resource_selection::capabilities()) {
            Ok(profile) if profile.len() < crate::resource_selection::MAX_CAPABILITIES_BYTES => {
                println!("{profile}");
                return Some(0);
            }
            _ => {
                println!(
                    "{}",
                    serde_json::json!({"version":1,"success":false,"error":"capability profile exceeds bound"})
                );
                return Some(EXIT_RUNTIME);
            }
        }
    }

    if argv
        .iter()
        .any(|arg| arg == "--resource-session-read" || arg.starts_with("--resource-session-read="))
    {
        return Some(crate::saved_session_read::run(argv).await);
    }
    None
}

fn handle_parse_short_circuits(parsed: &Args) -> Option<i32> {
    // ---- --help / --version short-circuit (before any heavy work) ----
    if parsed.help {
        print_help();
        return Some(0);
    }
    if parsed.version {
        print_version();
        return Some(0);
    }

    // ---- Parse errors → help + usage exit ----
    if !parsed.errors.is_empty() {
        for err in &parsed.errors {
            eprintln!("error: {err}");
        }
        eprintln!();
        print_help();
        return Some(EXIT_USAGE);
    }

    None
}

fn resolve_cwd() -> Result<std::path::PathBuf, i32> {
    std::env::current_dir().map_err(|error| {
        eprintln!("error: could not determine the current directory: {error}");
        EXIT_USAGE
    })
}

fn emit_startup_warnings(parsed: &Args) {
    // ---- Startup warnings (ignored-but-recognized flags) ----
    if parsed.verbose {
        for warn in &parsed.ignored {
            eprintln!("warning: {warn}");
        }
    }
    if parsed.no_themes && parsed.theme.is_some() {
        eprintln!("warning: --no-themes overrides --theme; using the built-in default theme");
    }
}

/// Print a model-resolution error with env-specific guidance. Mirrors the TS
/// auth-guidance / model-resolver error formatting (condensed to stderr lines).
fn print_resolve_error(e: &ResolveError) {
    match e {
        ResolveError::NoApiKey { hint } => {
            eprintln!("error: {e}");
            eprintln!();
            eprintln!("Provide credentials via one of: {hint}.");
        }
        ResolveError::Config(_) => {
            eprintln!("error: {e}");
            eprintln!();
            eprintln!("Check ~/.evo/auth.json / ~/.evo/models.json (set EVO_CODING_AGENT_DIR to relocate).");
        }
        _ => eprintln!("error: {e}"),
    }
}

/// Print a harness-build error with flag-specific guidance for restore requests.
fn print_build_error(e: &BuildError) {
    match e {
        BuildError::SessionNotFound { .. } => {
            eprintln!("error: {e}");
            eprintln!();
            eprintln!("List saved sessions with the /session command in interactive mode.");
        }
        _ => eprintln!("error: {e}"),
    }
}
