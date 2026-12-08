use super::*;
use crate::args::Args;
use evo_harness::types::ToolReplay;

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
