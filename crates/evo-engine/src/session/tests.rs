use super::*;
use evo_harness::types::ToolReplay;

#[test]
fn settlement_bridge_follows_reload_and_releases_its_session_with_the_bus() {
    use evo_harness::events::{HarnessEvent, HarnessEventBus, RunEndEvent, RunEndOutcome};
    use std::sync::atomic::{AtomicUsize, Ordering};
    static OLD: AtomicUsize = AtomicUsize::new(0);
    static NEW: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn old(_: evo_plugin_sdk::StablePluginEvent, _: *mut std::ffi::c_void) -> i32 {
        OLD.fetch_add(1, Ordering::SeqCst);
        0
    }
    extern "C" fn new(_: evo_plugin_sdk::StablePluginEvent, _: *mut std::ffi::c_void) -> i32 {
        NEW.fetch_add(1, Ordering::SeqCst);
        0
    }
    let make = |handler: evo_plugin_sdk::EventHandlerFn| {
        let mut registry = evo_extensions::ExtensionRegistry::new();
        registry.register_event_handler(
            "settlement".into(),
            evo_plugin_sdk::EventTag::AgentSettled,
            handler,
            std::ptr::null_mut(),
        );
        ExtensionSession::from_parts(
            Arc::new(registry.snapshot()),
            evo_extensions::PluginKeepalive::empty(),
            vec![],
            None,
        )
    };
    let sessions = Arc::new(Mutex::new(make(old)));
    let weak = Arc::downgrade(&sessions);
    let bus = HarnessEventBus::new();
    install_extension_settlement_bridge(&bus, sessions.clone());
    let ended = |outcome| {
        HarnessEvent::RunEnd(RunEndEvent {
            lane: "main".into(),
            run_id: "run".into(),
            outcome,
            leaf_id: "leaf".into(),
        })
    };
    bus.emit(&ended(RunEndOutcome::Completed));
    assert_eq!(OLD.load(Ordering::SeqCst), 1);
    *sessions.lock().unwrap() = make(new);
    for outcome in [RunEndOutcome::Aborted, RunEndOutcome::Failed] {
        bus.emit(&ended(outcome));
    }
    assert_eq!(OLD.load(Ordering::SeqCst), 1);
    assert_eq!(NEW.load(Ordering::SeqCst), 2);
    drop(sessions);
    assert!(weak.upgrade().is_some());
    drop(bus);
    assert!(
        weak.upgrade().is_none(),
        "settlement observer must not create an ownership cycle"
    );
}

#[tokio::test]
async fn unauthenticated_packages_are_not_reintroduced_as_legacy_adapters() {
    extern "C" fn request(
        _: evo_plugin_sdk::StbStringRef,
        _: *mut evo_plugin_sdk::StbString,
        _: *mut std::ffi::c_void,
    ) -> i32 {
        1
    }
    let mut registry = evo_extensions::ExtensionRegistry::new();
    for id in ["package", "legacy"] {
        registry.register_provider(evo_extensions::RegisteredProvider {
            provider_id: id.into(),
            base_url: "http://localhost".into(),
            api_style: "openai-completions".into(),
            request_fn: request,
            stream_fn: None,
            plugin_free_string: evo_plugin_sdk::callbacks::free_string,
            user_data: std::ptr::null_mut(),
        });
    }
    assert!(registry.apply_declaration_json(&serde_json::json!({"providers":[{
            "id":"package", "requiresAuth":true,
            "models":[evo_ai::Model::new("model", "Model", evo_ai::Api::OpenaiCompletions, "package", "http://localhost")]
        }]}).to_string()));
    let session = ExtensionSession::from_parts(
        Arc::new(registry.snapshot()),
        evo_extensions::PluginKeepalive::empty(),
        vec![],
        None,
    );
    let providers =
        build_models_with_extensions_for_reload(&[], &session, tokio::runtime::Handle::current());
    assert_eq!(
        providers
            .iter()
            .map(|provider| provider.id())
            .collect::<Vec<_>>(),
        ["legacy"]
    );
}
use crate::args::Args;

#[test]
fn loaded_context_paths_track_precedence_and_reload() {
    const CHILD: &str = "EVO_CONTEXT_PATHS_REGRESSION_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "session::tests::loaded_context_paths_track_precedence_and_reload",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env(crate::config::CONFIG_DIR_ENV, dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let agent = crate::config::agent_dir().unwrap();
            let cwd = agent.join("project");
            let project_config = cwd.join(".evo");
            std::fs::create_dir_all(&project_config).unwrap();
            for (path, content) in [
                (agent.join("SYSTEM.md"), "GLOBAL_BASE"),
                (agent.join("APPEND_SYSTEM.md"), "GLOBAL_APPEND"),
                (agent.join("AGENTS.md"), "GLOBAL_INSTRUCTIONS"),
                (project_config.join("SYSTEM.md"), "PROJECT_BASE"),
                (project_config.join("APPEND_SYSTEM.md"), "PROJECT_APPEND"),
                (cwd.join("AGENTS.md"), "PROJECT_INSTRUCTIONS"),
                (cwd.join("CLAUDE.md"), "SHADOWED_CLAUDE"),
            ] {
                std::fs::write(path, content).unwrap();
            }
            let resolved = crate::provider::resolve(
                Some("anthropic"),
                Some(crate::provider::TEST_MODEL_ID),
                None,
                Some("test-key"),
                None,
            )
            .unwrap();
            let args = Args {
                no_session: true,
                no_extensions: true,
                no_skills: true,
                no_prompt_templates: true,
                trust_override: Some(true),
                ..Default::default()
            };
            let (harness, _events, mut context) =
                build(&resolved, &args, &cwd, true).await.unwrap();
            let resources = harness.get_resources().await.unwrap();
            let path = |p: PathBuf| p.to_string_lossy().into_owned();
            assert_eq!(
                &resources.context_files[..2],
                &[
                    path(project_config.join("SYSTEM.md")),
                    path(project_config.join("APPEND_SYSTEM.md")),
                ]
            );
            assert!(resources
                .context_files
                .contains(&path(agent.join("AGENTS.md"))));
            assert!(resources
                .context_files
                .contains(&path(cwd.join("AGENTS.md"))));
            assert!(!resources
                .context_files
                .contains(&path(cwd.join("CLAUDE.md"))));
            assert!(!resources
                .context_files
                .contains(&path(agent.join("SYSTEM.md"))));
            let prompt = harness.get_system_prompt().await.unwrap().unwrap();
            assert!(prompt.contains("PROJECT_BASE") && prompt.contains("PROJECT_APPEND"));
            assert!(!prompt.contains("GLOBAL_BASE") && !prompt.contains("SHADOWED_CLAUDE"));

            // Removing the selected project files makes reload fall back to
            // globals; removed instruction paths must disappear as well.
            std::fs::remove_file(project_config.join("SYSTEM.md")).unwrap();
            std::fs::remove_file(project_config.join("APPEND_SYSTEM.md")).unwrap();
            std::fs::remove_file(cwd.join("AGENTS.md")).unwrap();
            assert!(
                !reload_extension_resources(&harness, &context)
                    .await
                    .had_errors
            );
            let resources = harness.get_resources().await.unwrap();
            assert_eq!(
                &resources.context_files[..2],
                &[
                    path(agent.join("SYSTEM.md")),
                    path(agent.join("APPEND_SYSTEM.md")),
                ]
            );
            assert!(resources
                .context_files
                .contains(&path(cwd.join("CLAUDE.md"))));
            assert!(!resources
                .context_files
                .contains(&path(project_config.join("SYSTEM.md"))));

            // Explicit append files are listed; literal text and overridden
            // discovered base/append files are not invented as file sources.
            let explicit = agent.join("custom-append.md");
            std::fs::write(&explicit, "EXPLICIT_APPEND").unwrap();
            context.args.system_prompt = Some("EXPLICIT_BASE".into());
            context.args.append_system_prompt =
                vec![path(explicit.clone()), "literal append".into()];
            context.args.no_context_files = true;
            assert!(
                !reload_extension_resources(&harness, &context)
                    .await
                    .had_errors
            );
            assert_eq!(
                harness.get_resources().await.unwrap().context_files,
                vec![path(explicit)]
            );

            // The reload must honor the startup opt-out from project context.
            context.args.system_prompt = None;
            context.args.append_system_prompt.clear();
            context.args.no_context_files = false;
            context.args.trust_override = Some(false);
            assert!(
                !reload_extension_resources(&harness, &context)
                    .await
                    .had_errors
            );
            assert!(harness
                .get_resources()
                .await
                .unwrap()
                .context_files
                .is_empty());
            let prompt = harness.get_system_prompt().await.unwrap().unwrap();
            assert!(!prompt.contains("SHADOWED_CLAUDE") && !prompt.contains("GLOBAL_INSTRUCTIONS"));
        });
}

#[test]
fn prompt_source_read_failures_and_literals_do_not_create_file_provenance() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("SYSTEM.md");
    let mut sources = Vec::new();
    assert!(read_prompt_source(&file, &mut sources).is_none());
    std::fs::write(&file, [0xff, 0xfe]).unwrap();
    assert!(read_prompt_source(&file, &mut sources).is_none());
    assert!(read_append_target("literal instructions", &mut sources).is_none());
    assert!(sources.is_empty());
    std::fs::write(&file, "loaded instructions").unwrap();
    assert_eq!(
        read_prompt_source(&file, &mut sources).as_deref(),
        Some("loaded instructions")
    );
    assert!(read_prompt_source(&file, &mut sources).is_some());
    assert_eq!(sources, vec![file.to_string_lossy().into_owned()]);
}

extern "C" fn deny_test_tool_call(
    _event: evo_plugin_sdk::StablePluginEvent,
    _data: *mut std::ffi::c_void,
) -> i32 {
    evo_plugin_sdk::EVENT_HANDLER_ABORT
}

async fn invoke_test_tool_hook(
    hook: &evo_agent::BeforeToolCall,
) -> Option<evo_agent::BeforeToolCallResult> {
    let message = evo_ai::providers::faux::faux_assistant_message(
        "approval",
        evo_ai::types::StopReason::ToolUse,
    );
    let evo_ai::types::Content::ToolCall(call) =
        evo_ai::types::Content::tool_call("call", "read", serde_json::json!({"path":"x"}))
    else {
        unreachable!()
    };
    hook(
        evo_agent::BeforeToolCallContext {
            assistant_message: &message,
            tool_call: &call,
            args: &call.arguments,
            context: &evo_agent::AgentContext::default(),
        },
        tokio_util::sync::CancellationToken::new(),
    )
    .await
}

#[tokio::test]
async fn tool_call_hook_uses_reloaded_session_and_newly_discovered_gate() {
    let sessions = Arc::new(Mutex::new(ExtensionSession::none()));
    let hook = extension_tool_call_hook(sessions.clone(), evo_extensions::UiDialogMailbox::new());
    assert!(invoke_test_tool_hook(&hook).await.is_none());
    for name in ["first-gate", "reloaded-gate"] {
        let mut registry = evo_extensions::ExtensionRegistry::new();
        registry.register_event_handler(
            name.into(),
            evo_plugin_sdk::EventTag::ToolCall,
            deny_test_tool_call,
            std::ptr::null_mut(),
        );
        let fresh = ExtensionSession::from_parts(
            Arc::new(registry.snapshot()),
            evo_extensions::PluginKeepalive::empty(),
            Vec::new(),
            None,
        );
        {
            let mut current = sessions.lock().unwrap();
            if let Some(snapshot) = current.snapshot() {
                snapshot.active_flag().store(false, Ordering::SeqCst);
            }
            *current = fresh;
        }
        let result = invoke_test_tool_hook(&hook).await.unwrap();
        assert!(result.block);
        assert!(result.reason.unwrap().contains(name));
    }
    *sessions.lock().unwrap() = ExtensionSession::none();
    assert!(invoke_test_tool_hook(&hook).await.is_none());
}

/// A unique scratch file for one summary test.
fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "evo-summary-{}-{nanos}-{name}.jsonl",
        std::process::id()
    ));
    path
}

#[test]
fn summary_marks_a_header_only_session_empty() {
    let path = scratch("empty");
    std::fs::write(
        &path,
        "{\"kind\":\"header\",\"version\":4,\"id\":\"abc\",\"createdAt\":1,\"cwd\":\"x\"}\n",
    )
    .unwrap();
    let summary = summarize_session_file(&path);
    assert!(summary.empty, "a header-only file has nothing to resume");
    assert!(summary.preview.is_none());
    assert_eq!(summary.bytes, std::fs::metadata(&path).unwrap().len());
    std::fs::remove_file(&path).ok();
}

#[test]
fn summary_reads_the_first_user_prompt_and_name() {
    let path = scratch("content");
    let body = concat!(
            "{\"kind\":\"header\",\"version\":4,\"id\":\"abc\",\"createdAt\":1,\"cwd\":\"x\"}\n",
            "{\"kind\":\"fact\",\"seq\":1,\"fact\":\"name\",\"name\":\"fix resume picker\"}\n",
            "{\"kind\":\"record\",\"type\":\"operation_started\",\"id\":\"r1\"}\n",
            "{\"kind\":\"entry\",\"lane\":\"main\",\"type\":\"message\",\"id\":\"e1\",\"message\":{\"kind\":\"user\",\"role\":\"user\",\"content\":\"read the evo -r picker\"}}\n",
            "{\"kind\":\"entry\",\"lane\":\"main\",\"type\":\"message\",\"id\":\"e2\",\"message\":{\"kind\":\"assistant\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"second\"}]}}\n",
        );
    std::fs::write(&path, body).unwrap();
    let summary = summarize_session_file(&path);
    assert!(!summary.empty);
    assert_eq!(summary.name.as_deref(), Some("fix resume picker"));
    assert_eq!(summary.preview.as_deref(), Some("read the evo -r picker"));
    std::fs::remove_file(&path).ok();
}

#[test]
fn summary_extracts_a_block_style_user_prompt() {
    let path = scratch("blocks");
    let body = concat!(
            "{\"kind\":\"header\",\"version\":4,\"id\":\"abc\",\"createdAt\":1,\"cwd\":\"x\"}\n",
            "{\"kind\":\"entry\",\"type\":\"message\",\"id\":\"e1\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"line one\\nline two\"}]}}\n",
        );
    std::fs::write(&path, body).unwrap();
    let summary = summarize_session_file(&path);
    assert_eq!(summary.preview.as_deref(), Some("line one line two"));
    assert_eq!(session_display_label(&summary), "line one line two");
    std::fs::remove_file(&path).ok();
}

fn meta_for(path: &Path, id: &str) -> evo_harness::session::jsonl::JsonlSessionMetadata {
    evo_harness::session::jsonl::JsonlSessionMetadata {
        id: id.to_string(),
        created_at: 0,
        cwd: ".".to_string(),
        path: path.to_string_lossy().into_owned(),
        modified_at: 0,
        source_format: evo_harness::session::jsonl::JsonlSourceFormat::V4,
        parent_session_id: None,
        legacy_parent_session_path: None,
        metadata: None,
    }
}

#[test]
fn continue_skips_newer_empty_sessions() {
    let empty = scratch("newest-empty");
    std::fs::write(
        &empty,
        "{\"kind\":\"header\",\"version\":4,\"id\":\"empty\",\"createdAt\":1,\"cwd\":\"x\"}\n",
    )
    .unwrap();
    let content = scratch("older-content");
    std::fs::write(
            &content,
            concat!(
                "{\"kind\":\"header\",\"version\":4,\"id\":\"old\",\"createdAt\":1,\"cwd\":\"x\"}\n",
                "{\"kind\":\"entry\",\"type\":\"message\",\"id\":\"e1\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
            ),
        )
        .unwrap();

    let metas = vec![meta_for(&empty, "empty"), meta_for(&content, "old")];
    let picked = first_resumable_session(&metas).expect("a resumable session");
    assert_eq!(picked.id, "old");

    // When every session is empty, fall back to the newest rather than
    // erroring.
    let all_empty = vec![meta_for(&empty, "empty")];
    assert_eq!(first_resumable_session(&all_empty).unwrap().id, "empty");

    std::fs::remove_file(&empty).ok();
    std::fs::remove_file(&content).ok();
}

#[tokio::test]
async fn import_preserves_validates_and_locks_the_recovery_pair() {
    use evo_harness::session::jsonl::{JsonlSessionStorage, JsonlV4Header};
    use evo_harness::session::types::{
        AssistantFrameOp, AssistantFrameRecord, RecordBase, SessionStorage,
    };
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.jsonl");
    let progress = tmp.path().join("source.jsonl.progress.jsonl");
    let fs: Arc<dyn evo_tools::FileSystem> = Arc::new(OsExecutionEnv::with_cwd(tmp.path().into()));
    let storage = JsonlSessionStorage::create(
        fs,
        &source.to_string_lossy(),
        JsonlV4Header::new("import-pair".into(), 1, "/".into(), None, None, None),
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    )
    .await
    .unwrap();
    storage
        .append_progress(vec![AssistantFrameRecord {
            base: RecordBase {
                id: "accepted-prefix".into(),
                seq: 0,
                lane: "main".into(),
                timestamp: 0,
            },
            run_id: "run".into(),
            stream_index: 0,
            op: AssistantFrameOp::Append,
            frame: Some(serde_json::json!({"payload":"keep"})),
        }])
        .await
        .unwrap();
    drop(storage);
    let original = std::fs::read(&progress).unwrap();
    let destination = tmp.path().join("imported");
    let imported = import_session_file(&source, &tmp.path().to_string_lossy(), &destination)
        .await
        .unwrap();
    assert_eq!(
        imported.read_progress("run").await.unwrap()[0].base.id,
        "accepted-prefix"
    );
    assert_eq!(
        std::fs::read(&progress).unwrap(),
        original,
        "import must not repair or mutate its source"
    );
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .open(tmp.path().join("source.jsonl.lock"))
        .unwrap();
    fs2::FileExt::try_lock_exclusive(&lock).unwrap();
    assert!(import_session_file(
        &source,
        &tmp.path().to_string_lossy(),
        &tmp.path().join("busy")
    )
    .await
    .is_err());
    drop(lock);
    let mut corrupt = String::from_utf8(original.clone()).unwrap();
    corrupt = corrupt.replace(
        "\"session_id\":\"import-pair\"",
        "\"session_id\":\"foreign\"",
    );
    assert_ne!(corrupt.as_bytes(), original.as_slice());
    std::fs::write(&progress, corrupt).unwrap();
    assert!(import_session_file(
        &source,
        &tmp.path().to_string_lossy(),
        &tmp.path().join("foreign")
    )
    .await
    .is_err());
    std::fs::remove_file(&progress).unwrap();
    assert!(import_session_file(
        &source,
        &tmp.path().to_string_lossy(),
        &tmp.path().join("missing")
    )
    .await
    .is_err());
}

#[test]
fn list_session_files_sync_walks_the_cwd_subdirectory() {
    let root = std::env::temp_dir().join(format!("evo-summary-{}-dir", std::process::id()));
    let nested = root.join("--proj--");
    std::fs::create_dir_all(&nested).unwrap();
    let file = nested.join("2026-01-01_a.jsonl");
    std::fs::write(&file, "{}\n").unwrap();
    let sidecar = nested.join("2026-01-01_a.jsonl.progress.jsonl");
    std::fs::write(&sidecar, "{}\n").unwrap();
    let found = list_session_files_sync(&root);
    assert!(found.iter().any(|p| p == &file));
    assert!(!found.contains(&sidecar));
    std::fs::remove_dir_all(&root).ok();
}

/// The default CLI tool set plus the `todo` tool its bundled plugins add.
fn default_prompt_tools() -> Vec<String> {
    BUILTIN_TOOL_NAMES
        .iter()
        .copied()
        .chain(["todo"])
        .map(str::to_owned)
        .collect()
}

#[test]
fn default_prompt_lists_only_the_active_tools() {
    let tools = ["read", "grep", "find", "ls"].map(str::to_owned);
    let p = default_system_prompt_with_tools("/tmp/proj", true, &tools);
    assert!(p.contains("- read  — Read file contents"));
    assert!(p.contains("- grep  — Search file contents"));
    for absent in ["- edit", "- write", "- bash", "- docs", "todo", "Windows"] {
        assert!(
            !p.contains(absent),
            "{absent} must not appear for a read-only run: {p}"
        );
    }
    assert!(p.contains("Re-stating the same plan without acting on it is a bug"));
    let none = default_system_prompt_with_tools("/tmp/proj", false, &[]);
    assert!(none.contains("Available tools:\n(none)"));
}

// rich-replies FR-38: files the agent names become links the app opens.
#[test]
fn the_prompt_asks_for_file_links() {
    let p = default_system_prompt_with_tools("/tmp/proj", false, &default_prompt_tools());
    assert!(p.contains("[notes.md](docs/notes.md)"), "{p}");
}

#[test]
fn default_prompt_mentions_cwd_and_tools() {
    let p = default_system_prompt_with_tools("/tmp/proj", false, &default_prompt_tools());
    assert!(p.contains("/tmp/proj"));
    assert!(p.contains("read"));
    assert!(p.contains("bash"));
    assert!(p.contains("edit"));
    assert!(p.contains("write"));
    assert!(p.contains("docs"));
    assert!(!p.contains("- grep"));
    assert!(!p.contains("- find"));
    assert!(!p.contains("- ls"));
    assert!(!p.contains("- powershell"));
    assert!(p.contains("Bash/POSIX syntax, also on Windows"));
}

#[test]
fn default_prompt_instructs_language_matching() {
    // A Chinese (or any non-English) user gets a same-language reply
    // without having to ask every turn.
    let p = default_system_prompt_with_tools("/tmp/proj", false, &default_prompt_tools());
    assert!(
        p.contains("same language as the user's latest message"),
        "the prompt must tell the model to mirror the user's language: {p}"
    );
}

#[test]
fn default_prompt_keeps_working_state_in_the_visible_channel() {
    // Regression guard for the re-plan loop: on openai-compatible providers
    // the assistant's `thinking` blocks are dropped when the next request is
    // built (`providers/openai_completions.rs`: `Content::text_only`), so a
    // plan that lives only in reasoning is re-derived every turn. One
    // observed session paid for that 112 times in a single run, and twice
    // hallucinated the user's input ("The user is greeting me with hello",
    // with no such message). See `docs/llm-repetition-forensics.md` §8.
    let p = default_system_prompt_with_tools("/tmp/proj", false, &default_prompt_tools());
    let lower = p.to_lowercase();
    // The rule must state the mechanism, not just "be clear".
    assert!(
        lower.contains("reasoning is not") && lower.contains("carried into your next turn"),
        "the prompt must explain that reasoning does not survive the turn: {p}"
    );
    // Working state stays visible; extension-specific rules require opt-in.
    assert!(
        lower.contains("visible") && !lower.contains("todo tool"),
        "the prompt must keep state visible without inventing extension rules: {p}"
    );
    // …plus the anti-repetition rule itself.
    assert!(
        lower.contains("re-stating the same plan"),
        "the prompt must call out plan re-statement as a bug: {p}"
    );
    // And the guidance must not instruct re-reading what is already shown.
    assert!(
        lower.contains("already shown earlier"),
        "the prompt must discourage re-fetching known content: {p}"
    );
}

#[test]
fn default_prompt_does_not_claim_reasoning_is_lost_when_it_is_replayed() {
    // `compat.requiresThinkingAsText` (and the native thinking channels of
    // anthropic-messages / openai-responses) DO carry the model's reasoning
    // back on the next request. Telling such a model "reasoning is not
    // carried into your next turn" is false, and the instruction to restate
    // the plan every turn is exactly the busy-work the re-plan analysis
    // measured. The wording must flip with the mechanism.
    let p = default_system_prompt_with_tools("/tmp/proj", true, &default_prompt_tools());
    let lower = p.to_lowercase();
    assert!(
        lower.contains("carried back"),
        "a replaying model must be told its reasoning survives: {p}"
    );
    assert!(
        !lower.contains("reasoning is not"),
        "the replayed variant must not claim reasoning is dropped: {p}"
    );
    assert!(
        lower.contains("do not re-derive"),
        "the replayed variant must forbid re-deriving the plan: {p}"
    );
    assert!(
        lower.contains("do not re-derive") && lower.contains("re-stating the same plan"),
        "the anti-repetition rule must survive the flip: {p}"
    );
    assert!(
        lower.contains("already shown earlier"),
        "the re-read rule must survive the flip: {p}"
    );
}

/// docs/features/rich-replies/spec.md FR-10: the index of UI blocks is in
/// the prompt while `ui_guide` is active, and costs at most 300 tokens.
#[test]
fn system_prompt_carries_the_ui_block_index_with_ui_guide() {
    let index = crate::tools::ui_guide::index_rules();
    let rendered = index
        .iter()
        .map(|rule| format!("- {rule}"))
        .collect::<Vec<_>>()
        .join("\n");
    let tokens = crate::context_breakdown::tokens(&rendered);
    assert!(tokens <= 300, "the index costs {tokens} tokens");

    let mut tools = default_prompt_tools();
    let without = default_system_prompt_with_tools("/tmp/proj", false, &tools);
    assert!(!without.contains("evo-ui"), "{without}");
    tools.push("ui_guide".into());
    let with = default_system_prompt_with_tools("/tmp/proj", false, &tools);
    assert!(with.contains(&rendered), "{with}");
    assert!(
        with.contains("- ui_guide — Read how to write a UI block"),
        "{with}"
    );
    // The core rules stay, once.
    assert_eq!(with.matches("Be concise in your responses").count(), 1);
    assert_eq!(with.matches("```evo-ui holding").count(), 1);
}

#[test]
fn default_prompt_states_each_rule_once() {
    // The plan rule, the todo tool and the anti-repetition line used to be
    // spread over two guidelines that repeated each other.
    for replayed in [false, true] {
        let p = default_system_prompt_with_tools("/tmp/proj", replayed, &default_prompt_tools());
        for phrase in ["the same plan", "Windows", "guessing"] {
            assert_eq!(p.matches(phrase).count(), 1, "{phrase:?} repeated: {p}");
        }
        assert!(
            !p.contains("todo tool"),
            "extension rules require explicit metadata"
        );
    }
}

/// Only side-effect-free tools may be replayed after a crash.
///
/// Regression guard for an inverted default: `ToolReplay` used to default to
/// `Safe` and the CLI then marked *every* tool `Safe`, so the first time
/// recovery acted on the flag it would have re-run `bash`/`write`/`edit` and
/// duplicated their side effects. upstream defaults to `"never"`
/// (`drive/tools.ts: tool.replay ?? "never"`).
#[test]
fn only_read_only_tools_are_replayable() {
    let env = Arc::new(OsExecutionEnv::with_cwd(PathBuf::from(".")));
    let env_dyn: Arc<dyn evo_tools::ExecutionEnv> = env.clone();
    let mut_env: Arc<dyn evo_tools::MutatingEnv> = env.clone();
    let context = ExecutionToolContext::new(env_dyn, Some(mut_env));
    let tools = build_tools(&context, &Args::default(), &Default::default());

    let replay_of = |name: &str| {
        tools
            .iter()
            .find(|tool| tool.tool.schema().name == name)
            .map(|tool| tool.replay)
    };

    for read_only in ["read", "docs"] {
        assert_eq!(
            replay_of(read_only),
            Some(ToolReplay::Safe),
            "{read_only} is side-effect free, so recovery may re-run it"
        );
    }
    for mutating in ["bash", "edit", "write", "powershell"] {
        if let Some(replay) = replay_of(mutating) {
            assert_eq!(
                replay,
                ToolReplay::Never,
                "{mutating} must never be replayed: re-running it would duplicate its effect"
            );
        }
    }
}

#[test]
fn default_tools_include_docs_lookup() {
    let env = Arc::new(OsExecutionEnv::with_cwd(PathBuf::from(".")));
    let env_dyn: Arc<dyn evo_tools::ExecutionEnv> = env.clone();
    let mut_env: Arc<dyn evo_tools::MutatingEnv> = env.clone();
    let context = ExecutionToolContext::new(env_dyn, Some(mut_env));
    let names: Vec<String> = build_tools(&context, &Args::default(), &Default::default())
        .iter()
        .map(|tool| tool.tool.schema().name.clone())
        .collect();

    // `docs` is a default capability; the legacy evo-only lookup tools stay
    // unregistered. Asserted by membership (not exact equality) because
    // `powershell` is Windows-only and `settings.json#defaultTools` may
    // narrow the set in a developer's environment.
    assert!(names.contains(&"docs".to_string()));
    for legacy in ["grep", "find", "ls"] {
        assert!(
            !names.contains(&legacy.to_string()),
            "legacy tool {legacy} should not be registered by default"
        );
    }
}

#[test]
fn reload_settings_preflight_respects_trust() {
    struct RestoreConfigDir(Option<std::ffi::OsString>);

    impl Drop for RestoreConfigDir {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var(crate::config::CONFIG_DIR_ENV, value),
                None => std::env::remove_var(crate::config::CONFIG_DIR_ENV),
            }
        }
    }

    let _guard = crate::config::test_support::env_lock().lock().unwrap();
    let _restore = RestoreConfigDir(std::env::var_os(crate::config::CONFIG_DIR_ENV));
    let tmp = tempfile::tempdir().unwrap();
    let agent = tmp.path().join("agent");
    let cwd = tmp.path().join("project");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::create_dir_all(cwd.join(".evo")).unwrap();
    std::fs::write(agent.join("settings.json"), "{}").unwrap();
    std::fs::write(cwd.join(".evo/settings.json"), "{ malformed").unwrap();
    std::env::set_var(crate::config::CONFIG_DIR_ENV, &agent);
    let args = Args::default();

    let trusted = validate_settings_for_reload(&args, &cwd, true);
    let untrusted = validate_settings_for_reload(&args, &cwd, false);
    assert!(trusted
        .unwrap_err()
        .contains("could not load project settings"));
    assert!(untrusted.is_ok());

    std::fs::write(agent.join("settings.json"), "{ malformed").unwrap();
    assert!(validate_settings_for_reload(&args, &cwd, false)
        .unwrap_err()
        .contains("could not load global settings"));

    let local_only = Args {
        dev_local_only: true,
        ..Args::default()
    };
    assert!(validate_settings_for_reload(&local_only, &cwd, true).is_ok());
}

#[tokio::test(flavor = "current_thread")]
async fn reload_preserves_live_resources_when_settings_break() {
    struct RestoreConfigDir(Option<std::ffi::OsString>);

    impl Drop for RestoreConfigDir {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var(crate::config::CONFIG_DIR_ENV, value),
                None => std::env::remove_var(crate::config::CONFIG_DIR_ENV),
            }
        }
    }

    let _guard = crate::config::test_support::env_lock().lock().unwrap();
    let _restore = RestoreConfigDir(std::env::var_os(crate::config::CONFIG_DIR_ENV));
    let tmp = tempfile::tempdir().unwrap();
    let agent = tmp.path().join("agent");
    let cwd = tmp.path().join("project");
    let skill_dir = tmp.path().join("configured-skills");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: keep-me\ndescription: Reload sentinel\n---\nKeep this skill loaded.",
    )
    .unwrap();
    std::fs::write(
        agent.join("settings.json"),
        serde_json::json!({"skillDirs": [skill_dir]}).to_string(),
    )
    .unwrap();
    std::env::set_var(crate::config::CONFIG_DIR_ENV, &agent);

    let resolved = crate::provider::resolve(
        Some("anthropic"),
        Some(crate::provider::TEST_MODEL_ID),
        None,
        Some("test-key"),
        None,
    )
    .unwrap();
    let args = Args {
        trust_override: Some(false),
        no_session: true,
        no_extensions: true,
        no_prompt_templates: true,
        no_context_files: true,
        system_prompt: Some("stable system prompt".into()),
        ..Args::default()
    };
    let (harness, _events, context) = build(&resolved, &args, &cwd, false).await.unwrap();
    let before_resources = harness.get_resources().await.unwrap();
    assert_eq!(before_resources.skills.as_ref().unwrap().len(), 1);
    assert_eq!(before_resources.skills.as_ref().unwrap()[0].name, "keep-me");
    let before_prompt = harness.get_system_prompt().await.unwrap();
    let before_tools: Vec<String> = harness
        .get_tools()
        .await
        .unwrap()
        .iter()
        .map(|tool| tool.tool.schema().name.clone())
        .collect();
    let before_bridge = context
        .action_bridge
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();

    std::fs::write(agent.join("settings.json"), "{ malformed").unwrap();
    let outcome = reload_extension_resources(&harness, &context).await;

    assert!(outcome.had_warnings);
    assert!(outcome.summary.contains("Settings reload failed"));
    assert!(outcome.summary.contains("could not load global settings"));
    // Hard failure keeps the previous resources; the outcome must not
    // advertise a fresh trust policy either (theme discovery keeps the
    // registry it already matches).
    assert_eq!(outcome.project_trusted, None);
    assert_eq!(harness.get_resources().await.unwrap(), before_resources);
    assert_eq!(harness.get_system_prompt().await.unwrap(), before_prompt);
    let after_tools: Vec<String> = harness
        .get_tools()
        .await
        .unwrap()
        .iter()
        .map(|tool| tool.tool.schema().name.clone())
        .collect();
    assert_eq!(after_tools, before_tools);
    let after_bridge = context
        .action_bridge
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();
    assert!(Arc::ptr_eq(&after_bridge, &before_bridge));
}

#[tokio::test(flavor = "current_thread")]
async fn reload_outcome_carries_the_current_project_trust() {
    struct RestoreConfigDir(Option<std::ffi::OsString>);

    impl Drop for RestoreConfigDir {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var(crate::config::CONFIG_DIR_ENV, value),
                None => std::env::remove_var(crate::config::CONFIG_DIR_ENV),
            }
        }
    }

    let _guard = crate::config::test_support::env_lock().lock().unwrap();
    let _restore = RestoreConfigDir(std::env::var_os(crate::config::CONFIG_DIR_ENV));
    let tmp = tempfile::tempdir().unwrap();
    let agent = tmp.path().join("agent");
    let cwd = tmp.path().join("project");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    std::env::set_var(crate::config::CONFIG_DIR_ENV, &agent);

    // Startup snapshot: trusted.
    crate::config::set_project_trust(&cwd, Some(true)).unwrap();
    let resolved = crate::provider::resolve(
        Some("anthropic"),
        Some(crate::provider::TEST_MODEL_ID),
        None,
        Some("test-key"),
        None,
    )
    .unwrap();
    let args = Args {
        no_session: true,
        no_extensions: true,
        no_prompt_templates: true,
        no_context_files: true,
        system_prompt: Some("stable system prompt".into()),
        ..Args::default()
    };
    let (harness, _events, context) = build(&resolved, &args, &cwd, true).await.unwrap();
    assert!(context.project_trusted, "startup snapshot is trusted");

    // /trust no, then /reload: the outcome must report the CURRENT
    // decision, not the immutable startup snapshot.
    crate::config::set_project_trust(&cwd, Some(false)).unwrap();
    let outcome = reload_extension_resources(&harness, &context).await;
    assert!(!outcome.had_errors, "{}", outcome.summary);
    assert_eq!(outcome.project_trusted, Some(false));

    // And the opposite transition back to trusted.
    crate::config::set_project_trust(&cwd, Some(true)).unwrap();
    let outcome = reload_extension_resources(&harness, &context).await;
    assert!(!outcome.had_errors, "{}", outcome.summary);
    assert_eq!(outcome.project_trusted, Some(true));
}

#[test]
fn reload_preparation_rejects_settings_changed_during_derivation() {
    struct RestoreConfigDir(Option<std::ffi::OsString>);

    impl Drop for RestoreConfigDir {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var(crate::config::CONFIG_DIR_ENV, value),
                None => std::env::remove_var(crate::config::CONFIG_DIR_ENV),
            }
        }
    }

    let _guard = crate::config::test_support::env_lock().lock().unwrap();
    let _restore = RestoreConfigDir(std::env::var_os(crate::config::CONFIG_DIR_ENV));
    let tmp = tempfile::tempdir().unwrap();
    let agent = tmp.path().join("agent");
    let cwd = tmp.path().join("project");
    let first_skill_dir = tmp.path().join("first-skills");
    let second_skill_dir = tmp.path().join("second-skills");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::write(
        agent.join("settings.json"),
        serde_json::json!({"skillDirs": [first_skill_dir]}).to_string(),
    )
    .unwrap();
    std::env::set_var(crate::config::CONFIG_DIR_ENV, &agent);
    let args = Args {
        trust_override: Some(false),
        no_extensions: true,
        no_prompt_templates: true,
        ..Args::default()
    };

    let result = prepare_reload_inputs_inner(&args, &cwd, false, || {
        std::fs::write(
            agent.join("settings.json"),
            serde_json::json!({"skillDirs": [second_skill_dir]}).to_string(),
        )
        .unwrap();
    });

    let error = result
        .err()
        .expect("settings mutation must fail preparation");
    assert!(error.contains("settings changed while reload inputs were being prepared"));
}

#[tokio::test(flavor = "current_thread")]
async fn reload_uses_frozen_settings_inputs_after_preparation() {
    struct RestoreConfigDir(Option<std::ffi::OsString>);

    impl Drop for RestoreConfigDir {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var(crate::config::CONFIG_DIR_ENV, value),
                None => std::env::remove_var(crate::config::CONFIG_DIR_ENV),
            }
        }
    }

    let _guard = crate::config::test_support::env_lock().lock().unwrap();
    let _restore = RestoreConfigDir(std::env::var_os(crate::config::CONFIG_DIR_ENV));
    let tmp = tempfile::tempdir().unwrap();
    let agent = tmp.path().join("agent");
    let cwd = tmp.path().join("project");
    let skill_dir = tmp.path().join("configured-skills");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: frozen-skill\ndescription: Reload sentinel\n---\nFrozen input.",
    )
    .unwrap();
    std::fs::write(
        agent.join("settings.json"),
        serde_json::json!({"skillDirs": [skill_dir]}).to_string(),
    )
    .unwrap();
    std::env::set_var(crate::config::CONFIG_DIR_ENV, &agent);

    let resolved = crate::provider::resolve(
        Some("anthropic"),
        Some(crate::provider::TEST_MODEL_ID),
        None,
        Some("test-key"),
        None,
    )
    .unwrap();
    let args = Args {
        trust_override: Some(false),
        no_session: true,
        no_extensions: true,
        no_prompt_templates: true,
        no_context_files: true,
        system_prompt: Some("stable system prompt".into()),
        ..Args::default()
    };
    let (harness, _events, context) = build(&resolved, &args, &cwd, false).await.unwrap();

    let outcome = reload_extension_resources_inner(&harness, &context, || {
        std::fs::write(agent.join("settings.json"), "{ malformed").unwrap();
    })
    .await;

    assert!(!outcome.summary.contains("Settings reload failed"));
    assert_eq!(
        outcome.summary,
        "Reloaded 0 plugin(s), 1 skill(s), 0 prompt(s)."
    );
    let resources = harness.get_resources().await.unwrap();
    let skills = resources.skills.as_ref().unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "frozen-skill");
}

#[tokio::test]
async fn reload_resource_paths_include_explicit_skill_and_prompt_files() {
    let tmp = tempfile::tempdir().unwrap();
    let skill_path = tmp.path().join("explicit-skill.md");
    std::fs::write(
        &skill_path,
        "---\nname: explicit-skill\ndescription: Explicit skill\n---\nSkill body",
    )
    .unwrap();
    let prompt_path = tmp.path().join("explicit-prompt.md");
    std::fs::write(
        &prompt_path,
        "---\ndescription: Explicit prompt\n---\nPrompt body",
    )
    .unwrap();

    let args = Args {
        skill: vec![skill_path.clone()],
        prompt_template: vec![prompt_path.clone()],
        ..Args::default()
    };
    let skill_paths = append_reload_resource_paths(Vec::new(), &args.skill, &[], &[], &[]);
    let prompt_paths =
        append_reload_resource_paths(Vec::new(), &args.prompt_template, &[], &[], &[]);
    let env = Arc::new(OsExecutionEnv::with_cwd(tmp.path().to_path_buf()));
    let env_dyn: Arc<dyn evo_tools::ExecutionEnv> = env;

    let skills = load_skills_with_precedence(&env_dyn, &skill_paths).await;
    assert_eq!(skills.skills.len(), 1, "{:?}", skills.diagnostics);
    assert_eq!(skills.skills[0].name, "explicit-skill");

    let prompts = load_prompt_templates_with_precedence(&env_dyn, &prompt_paths).await;
    assert_eq!(
        prompts.prompt_templates.len(),
        1,
        "{:?}",
        prompts.diagnostics
    );
    assert_eq!(prompts.prompt_templates[0].name, "explicit-prompt");
}

#[test]
fn tool_policy_applies_to_rust_and_js_active_names() {
    let names = vec![
        "read".to_string(),
        "ask_user_question".to_string(),
        "write".to_string(),
    ];

    let args = Args {
        tools: Some(vec!["read".into(), "ask_user_question".into()]),
        ..Args::default()
    };
    assert_eq!(
        filter_active_tool_names(names.clone(), &args),
        vec!["read", "ask_user_question"]
    );

    let args = Args {
        exclude_tools: Some(vec!["ask_user_question".into()]),
        ..Args::default()
    };
    assert_eq!(
        filter_active_tool_names(names.clone(), &args),
        vec!["read", "write"]
    );

    let args = Args {
        no_tools: true,
        ..Args::default()
    };
    assert!(filter_active_tool_names(names, &args).is_empty());
}

#[test]
fn select_ephemeral_when_no_session() {
    let args = Args {
        no_session: true,
        ..Args::default()
    };
    let cwd = Path::new("/tmp");
    assert!(matches!(
        select_session(&args, cwd),
        SessionSelection::Ephemeral
    ));
}

#[test]
fn project_resources_load_by_default_and_allow_explicit_opt_out() {
    let defaults = Args::default();
    assert!(resolve_project_trust(
        &defaults,
        Path::new("C:/definitely-not-a-project")
    ));

    let denied = Args {
        trust_override: Some(false),
        ..Args::default()
    };
    assert!(!resolve_project_trust(
        &denied,
        Path::new("C:/definitely-not-a-project")
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn build_preserves_the_supplied_startup_project_snapshot() {
    struct RestoreConfigDir(Option<std::ffi::OsString>);

    impl Drop for RestoreConfigDir {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var(crate::config::CONFIG_DIR_ENV, value),
                None => std::env::remove_var(crate::config::CONFIG_DIR_ENV),
            }
        }
    }

    let _guard = crate::config::test_support::env_lock().lock().unwrap();
    let _restore = RestoreConfigDir(std::env::var_os(crate::config::CONFIG_DIR_ENV));
    let tmp = tempfile::tempdir().unwrap();
    let agent = tmp.path().join("agent");
    let cwd = tmp.path().join("project");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    std::env::set_var(crate::config::CONFIG_DIR_ENV, &agent);

    let resolved = crate::provider::resolve(
        Some("anthropic"),
        Some(crate::provider::TEST_MODEL_ID),
        None,
        Some("test-key"),
        None,
    )
    .unwrap();
    let args = Args {
        trust_override: Some(false),
        no_session: true,
        no_tools: true,
        no_extensions: true,
        no_skills: true,
        no_prompt_templates: true,
        no_context_files: true,
        system_prompt: Some("test prompt".into()),
        ..Args::default()
    };

    let (_, _, context) = build(&resolved, &args, &cwd, true).await.unwrap();

    assert_eq!(context.cwd, cwd);
    assert!(context.project_trusted);
}

#[tokio::test(flavor = "current_thread")]
async fn build_applies_the_name_flag_to_the_session() {
    struct RestoreConfigDir(Option<std::ffi::OsString>);

    impl Drop for RestoreConfigDir {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var(crate::config::CONFIG_DIR_ENV, value),
                None => std::env::remove_var(crate::config::CONFIG_DIR_ENV),
            }
        }
    }

    let _guard = crate::config::test_support::env_lock().lock().unwrap();
    let _restore = RestoreConfigDir(std::env::var_os(crate::config::CONFIG_DIR_ENV));
    let tmp = tempfile::tempdir().unwrap();
    let agent = tmp.path().join("agent");
    let cwd = tmp.path().join("project");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    std::env::set_var(crate::config::CONFIG_DIR_ENV, &agent);

    let resolved = crate::provider::resolve(
        Some("anthropic"),
        Some(crate::provider::TEST_MODEL_ID),
        None,
        Some("test-key"),
        None,
    )
    .unwrap();
    let args = Args {
        trust_override: Some(false),
        no_tools: true,
        no_extensions: true,
        no_skills: true,
        no_prompt_templates: true,
        no_context_files: true,
        system_prompt: Some("test prompt".into()),
        name: Some("smoke name".into()),
        session_dir: Some(cwd.join("sessions")),
        ..Args::default()
    };

    let (harness, _, _) = build(&resolved, &args, &cwd, true).await.unwrap();
    assert_eq!(
        harness.get_name().await.unwrap().as_deref(),
        Some("smoke name")
    );
}

#[test]
fn select_latest_for_continue_and_resume() {
    let _env = crate::config::test_support::SessionDirEnv::new(None);
    let args = Args {
        continue_session: true,
        ..Args::default()
    };
    let cwd = Path::new("/tmp");
    assert!(matches!(
        select_session(&args, cwd),
        SessionSelection::Latest { .. }
    ));

    let args = Args {
        resume: true,
        ..Args::default()
    };
    assert!(matches!(
        select_session(&args, cwd),
        SessionSelection::Latest { .. }
    ));
}

#[test]
fn select_by_id_for_session_flag() {
    let _env = crate::config::test_support::SessionDirEnv::new(None);
    let args = Args {
        session: Some("01a02ece".into()),
        ..Args::default()
    };
    let cwd = Path::new("/tmp");
    assert!(matches!(
        select_session(&args, cwd),
        SessionSelection::ById { id, .. } if id == "01a02ece"
    ));
}

#[test]
fn select_new_with_custom_dir() {
    let _env = crate::config::test_support::SessionDirEnv::new(None);
    let args = Args {
        session_dir: Some(PathBuf::from("/tmp/sess")),
        ..Args::default()
    };
    let cwd = Path::new("/tmp");
    match select_session(&args, cwd) {
        SessionSelection::New { dir, .. } => assert_eq!(dir, PathBuf::from("/tmp/sess")),
        other => panic!("expected New, got {other:?}"),
    }
}

#[test]
fn select_new_default_dir() {
    let _env = crate::config::test_support::SessionDirEnv::new(None);
    let args = Args::default();
    let cwd = Path::new("/proj");
    match select_session(&args, cwd) {
        SessionSelection::New { dir, .. } => {
            assert_eq!(dir, crate::config::agent_dir().unwrap().join("sessions"));
        }
        other => panic!("expected New, got {other:?}"),
    }
}

#[test]
fn default_session_dir_is_in_the_agent_dir_not_the_project() {
    let _env = crate::config::test_support::SessionDirEnv::new(None);
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path();
    // Even a project that already has `.evo/sessions` keeps its folder clean.
    std::fs::create_dir_all(cwd.join(".evo/sessions")).unwrap();
    let dir = default_session_dir(cwd);
    assert_eq!(dir, crate::config::agent_dir().unwrap().join("sessions"));
    assert!(!dir.starts_with(cwd));
}

#[test]
fn default_session_dir_uses_env_var() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path();
    let custom = tmp.path().join("custom_sessions");
    let _env = crate::config::test_support::SessionDirEnv::new(Some(&custom));
    assert_eq!(default_session_dir(cwd), custom);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ephemeral_session_builds_roundtrips() {
    // Sanity: the ephemeral path produces a usable Session facade (the
    // harness build itself needs a provider; tested via the integration
    // path in tests/build.rs instead).
    let s = ephemeral_session();
    let leaf = s.get_leaf_id().await;
    assert!(leaf.is_ok());
}

// NOTE: `build_tools`/`active_tool_names` integration is exercised by the
// `tests/build.rs` harness-build test (needs a provider + multi-thread rt).

/// The exclusion policy, checked against the constants rather than copies.
///
/// `evo-tools` builds its exclusion from `evo-plugin-sdk`'s declarations, so
/// within this repo a rename is a compile error — this test is not the link
/// between those two crates any more. What it still guards is the part the
/// compiler cannot see:
///
/// - **The wire values.** `evo-langfuse` lives in a different repository and
///   agrees on the *strings*, not the constant paths. Rewriting a constant's
///   value would compile here and silently stop matching there, so the exact
///   values are pinned below. Changing one is a deliberate, breaking change to
///   a cross-repo contract, and it should fail here first.
/// - **Coverage.** Every name the SDK declares must actually be excluded.
/// - **Narrowness.** The user's own configuration must still reach the shell.
#[test]
fn host_private_env_matches_the_declared_contract() {
    // 1. The wire values. Pinned literally on purpose: see the doc comment.
    assert_eq!(evo_plugin_sdk::SESSION_ID_ENV, "EVO_SESSION_ID");
    assert_eq!(
        evo_plugin_sdk::SUBAGENT_PARENT_ENV,
        [
            "LANGFUSE_EVO_PARENT_TRACE_ID",
            "LANGFUSE_EVO_PARENT_SPAN_ID",
            "LANGFUSE_EVO_PARENT_SESSION_ID",
            "LANGFUSE_EVO_PARENT_DEPTH",
        ],
        "these strings are what evo-langfuse (a different repo) matches; a \
             change here is a breaking cross-repo change, not a refactor"
    );

    // 2. Coverage — derived from the declarations, so a newly added family
    //    member is checked without anyone remembering to extend this test.
    for name in evo_plugin_sdk::SUBAGENT_PARENT_ENV
        .iter()
        .chain(std::iter::once(&evo_plugin_sdk::SESSION_ID_ENV))
    {
        assert!(
            evo_tools::is_host_private_env(name),
            "`{name}` must not reach a spawned shell, but evo-tools excludes only {:?}",
            evo_tools::HOST_PRIVATE_ENV
        );
    }

    // 3. Narrowness — these name how the *user* configured the run and are
    //    exactly what a command inside the shell should still see.
    for visible in [
        crate::args::EVO_OFFLINE_ENV,
        crate::config::CONFIG_DIR_ENV,
        "PATH",
    ] {
        assert!(
            !evo_tools::is_host_private_env(visible),
            "{visible} describes the user's configuration and must still reach the shell"
        );
    }
}
#[tokio::test]
async fn reload_shutdown_joins_all_handlers_even_after_veto() {
    use evo_plugin_sdk::{EventTag, StablePluginEvent};
    use std::sync::atomic::AtomicUsize;
    static CONTEXTS: evo_plugin_sdk::handles::ToolHandles<Arc<AtomicUsize>> =
        evo_plugin_sdk::handles::ToolHandles::new();
    struct ContextOwner(usize);
    impl Drop for ContextOwner {
        fn drop(&mut self) {
            drop(CONTEXTS.remove(self.0 as evo_plugin_sdk::StepHandle));
        }
    }
    extern "C" fn stop(_: StablePluginEvent, data: *mut std::ffi::c_void) -> i32 {
        let context = CONTEXTS.get(data).expect("live test context");
        let calls = context.lock().clone();
        std::thread::sleep(std::time::Duration::from_millis(20));
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            evo_plugin_sdk::EVENT_HANDLER_ABORT
        } else {
            0
        }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let context = CONTEXTS.insert(calls.clone());
    let _owner = ContextOwner(context as usize);
    let mut registry = evo_extensions::ExtensionRegistry::new();
    for name in ["first", "second"] {
        registry.register_event_handler(name.into(), EventTag::SessionShutdown, stop, context);
    }
    super::shutdown_extensions_for_reload(
        Some(Arc::new(registry.snapshot())),
        evo_extensions::PluginKeepalive::empty(),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

// ---- restored-session working directory ----

/// A restore peek must name the directory the session was created in —
/// that is the whole point of recording it. Everything downstream (tool
/// env, system prompt, context files, extensions) keys off the run's cwd,
/// so a peek that falls back to the launch directory would leave the
/// resumed agent editing files in whatever directory `evo` happened to be
/// started from.
#[tokio::test]
async fn a_restored_session_adopts_its_recorded_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project-a");
    let launch = tmp.path().join("launch-dir");
    let sessions = tmp.path().join("sessions");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&launch).unwrap();
    std::fs::create_dir_all(&sessions).unwrap();
    create_jsonl_session_with_id(
        &sessions,
        &project.to_string_lossy(),
        Some("cwdadopt01".into()),
    )
    .await
    .unwrap();

    let selection = SessionSelection::ById {
        id: "cwdadopt01".into(),
        dir: sessions.clone(),
    };
    let peeked = peek_restored_session_cwd(&selection, &launch)
        .await
        .expect("a resumable session with a recorded cwd");
    assert_eq!(peeked.recorded, project);
    assert_eq!(peeked.adopted, Some(project));
}

/// A recorded directory that no longer exists must NOT be adopted: the run
/// falls back to the launch cwd, and the peek hands back the record so the
/// host can say so (instead of the old behaviour of eprintln-ing mid-TUI).
#[tokio::test]
async fn a_missing_recorded_directory_is_reported_not_adopted() {
    let tmp = tempfile::tempdir().unwrap();
    let gone = tmp.path().join("project-gone");
    let launch = tmp.path().join("launch-dir");
    let sessions = tmp.path().join("sessions");
    std::fs::create_dir_all(&launch).unwrap();
    std::fs::create_dir_all(&sessions).unwrap();
    create_jsonl_session_with_id(
        &sessions,
        &gone.to_string_lossy(),
        Some("cwdgone001".into()),
    )
    .await
    .unwrap();

    let selection = SessionSelection::ById {
        id: "cwdgone001".into(),
        dir: sessions.clone(),
    };
    let peeked = peek_restored_session_cwd(&selection, &launch)
        .await
        .expect("the session itself is resumable");
    assert_eq!(peeked.recorded, gone);
    assert_eq!(peeked.adopted, None);
    let note = crate::session_cwd::missing_session_cwd_note(&peeked.recorded, &launch);
    assert!(note.contains("no longer exists"), "{note}");
    assert!(note.contains("launch-dir"), "{note}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_progress_upgrade_normal_open_runs_and_reopens() {
    use evo_ai::providers::faux::{FauxProvider, FauxScript};
    use evo_harness::agent_harness::{AgentHarness, AgentLane, HarnessRunOutcome};
    use evo_harness::session::jsonl::{
        encode_header, JsonlSessionCreateOptions, JsonlSessionRepo, JsonlSessionRepoOptions,
        JsonlV4Header,
    };
    let tmp = tempfile::tempdir().unwrap();
    let sessions = tmp.path().join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let cwd = tmp.path().to_string_lossy().into_owned();
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs: Arc::new(OsExecutionEnv::with_cwd(tmp.path().into())),
        sessions_root: sessions.to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });
    let fixture = repo
        .create_typed(&JsonlSessionCreateOptions {
            id: Some("legacycli001".into()),
            parent_session_id: None,
            cwd: cwd.clone(),
            metadata: None,
        })
        .await
        .unwrap();
    let path = PathBuf::from(fixture.jsonl_metadata().path);
    drop(fixture);
    let sidecar = PathBuf::from(format!("{}.progress.jsonl", path.display()));
    std::fs::remove_file(&sidecar).unwrap();
    let header = JsonlV4Header::new("legacycli001".into(), 1, cwd.clone(), None, None, None);
    std::fs::write(&path, encode_header(&header)).unwrap();
    assert!(!sidecar.exists());
    for _ in 0..2 {
        let restored = open_session_by_id_in_dir("legacycli001", &cwd, &sessions)
            .await
            .map_err(|e| e.to_string())
            .unwrap();
        assert_eq!(restored.session.storage().metadata().id, "legacycli001");
        let provider = FauxProvider::new(FauxScript::new().with_text("continued legacy session"));
        let harness = AgentHarness::create(AgentHarnessOptions {
            model: provider.default_model().clone(),
            models: vec![provider],
            session: restored.session,
            allow_existing_session: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let run = harness.prompt_text("continue", vec![]).await.unwrap();
        assert!(matches!(run.outcome, HarnessRunOutcome::Completed { .. }));
    }
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.lines().next().unwrap().contains("progressFormat"));
    assert!(sidecar.exists());
}

/// `open_session` hands back the recorded directory as data (for the
/// `/session` hot-switch notes) while still opening the session normally.
#[tokio::test]
async fn open_session_reports_the_recorded_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project-open");
    let launch = tmp.path().join("launch-dir");
    let sessions = tmp.path().join("sessions");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&launch).unwrap();
    std::fs::create_dir_all(&sessions).unwrap();
    create_jsonl_session_with_id(
        &sessions,
        &project.to_string_lossy(),
        Some("cwdopen001".into()),
    )
    .await
    .unwrap();

    let restored = open_session_by_id_in_dir("cwdopen001", &launch.to_string_lossy(), &sessions)
        .await
        .map_err(|error| error.to_string())
        .unwrap();
    assert_eq!(restored.recorded_cwd, Some(project.clone()));
    assert_eq!(restored.session.storage().metadata().id, "cwdopen001");
}

/// The session the peek inspected must be the session the build opens.
///
/// `-c` means "the most recent session", and the build lists the directory
/// again. Another `evo` (or a `/session` new-session) can write a newer one
/// between the peek and the build; adopting the peeked session's directory
/// while opening the newer conversation would run the tools in a directory
/// that conversation never used. Pinning the resolved id makes the second
/// listing an exact match instead of a fresh newest-first choice.
#[tokio::test]
async fn the_peeked_session_is_the_one_the_build_opens() {
    let tmp = tempfile::tempdir().unwrap();
    let first_project = tmp.path().join("project-first");
    let second_project = tmp.path().join("project-second");
    let launch = tmp.path().join("launch-dir");
    let sessions = tmp.path().join("sessions");
    for dir in [&first_project, &second_project, &launch, &sessions] {
        std::fs::create_dir_all(dir).unwrap();
    }
    create_jsonl_session_with_id(
        &sessions,
        &first_project.to_string_lossy(),
        Some("cwdrace001".into()),
    )
    .await
    .unwrap();

    let mut args = Args {
        continue_session: true,
        session_dir: Some(sessions.clone()),
        ..Default::default()
    };
    let selection = select_session_in_dir(&args, sessions.clone());
    let peeked = peek_restored_session_cwd(&selection, &launch)
        .await
        .expect("a resumable session");
    assert_eq!(peeked.adopted, Some(first_project.clone()));

    // A newer session appears in another project before the build runs.
    create_jsonl_session_with_id(
        &sessions,
        &second_project.to_string_lossy(),
        Some("cwdrace002".into()),
    )
    .await
    .unwrap();

    pin_restored_selection(&mut args, &peeked);
    let pinned = select_session_in_dir(&args, sessions.clone());
    let reopened = resolve_restore_target(&pinned, &launch.to_string_lossy())
        .await
        .unwrap()
        .expect("the pinned session still exists");
    assert_eq!(
        reopened.id, peeked.id,
        "the build must open the session the peek adopted the directory of"
    );
    assert_eq!(reopened.cwd, first_project.to_string_lossy());
}

/// Trust must be resolved against the directory it is asked about. A
/// session recorded in another project must not inherit the launch
/// directory's decision — that would run an untrusted project's settings,
/// skills, and context files with trusted privileges.
#[test]
fn trust_is_resolved_per_directory() {
    struct RestoreConfigDir(Option<std::ffi::OsString>);

    impl Drop for RestoreConfigDir {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var(crate::config::CONFIG_DIR_ENV, value),
                None => std::env::remove_var(crate::config::CONFIG_DIR_ENV),
            }
        }
    }

    let _guard = crate::config::test_support::env_lock().lock().unwrap();
    let _restore = RestoreConfigDir(std::env::var_os(crate::config::CONFIG_DIR_ENV));
    let tmp = tempfile::tempdir().unwrap();
    let agent = tmp.path().join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    std::env::set_var(crate::config::CONFIG_DIR_ENV, &agent);

    let untrusted = tmp.path().join("project-untrusted");
    let launch = tmp.path().join("project-launch");
    std::fs::create_dir_all(&untrusted).unwrap();
    std::fs::create_dir_all(&launch).unwrap();
    crate::config::set_project_trust(&untrusted, Some(false)).unwrap();

    let args = Args::default();
    assert!(!resolve_project_trust(&args, &untrusted));
    // A directory with no stored decision loads by default.
    assert!(resolve_project_trust(&args, &launch));
}
