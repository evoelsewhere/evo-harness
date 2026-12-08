use super::*;
use crate::args::Args;
use evo_harness::types::ToolReplay;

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
