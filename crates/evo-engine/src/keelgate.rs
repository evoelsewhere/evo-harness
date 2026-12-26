//! What is fixed in the engine keelgate runs (ADR 0033,
//! docs/features/keelgate-build): its tools, and the start options nobody can
//! change. keelgate runs an agent for people it does not trust, in folders it
//! does not trust, with nobody there to answer a question.
//!
//! Compiled only without the feature `full`.

use std::path::Path;
use std::sync::Arc;

use evo_harness::types::{HarnessTool, ToolReplay};
use evo_tools::{
    create_bash_tool, create_edit_tool, create_read_tool, create_write_tool, ExecutionToolContext,
    OsExecutionEnv,
};

use crate::args::{Args, Mode};
use crate::tools::{agent, bash_options, interaction, skill};

/// Whether this process is the interpreter of a `run_code` program: then its
/// exit code, after that program. `main` asks before it does anything else.
pub fn run_as_interpreter() -> Option<i32> {
    use crate::tools::code::process;
    process::is_half().then(process::serve)
}

/// The start options with what is fixed; an error when they ask for a mode
/// this build does not have.
pub fn fix(args: &mut Args) -> Result<(), String> {
    if args.mode != Mode::Rpc {
        return Err("this build of the engine only runs with --mode rpc".into());
    }
    // The workspace's `.evo` folder, `AGENTS.md` and settings count for nothing.
    args.trust_override = Some(false);
    args.dev_local_only = false;
    args.project_only = false;
    args.no_extensions = true;
    args.extension.clear();
    args.extensions_dir.clear();
    args.no_memory = true;
    // Always there, next to the other tools (FR-15). No setting has a word on it.
    args.code_mode = true;
    args.code_mode_style = None;
    args.code_inline_budget = None;
    // Nobody answers: policy is enforced around the harness.
    args.approval_mode = Some("auto".into());
    Ok(())
}

fn files_and_shell(ctx: &ExecutionToolContext) -> Vec<(&'static str, HarnessTool)> {
    let read = evo_tools::tools::read::ReadToolOptions {
        image_processor: Some(Arc::new(evo_tools::image_processing::InlineImageProcessor)),
        ..Default::default()
    };
    vec![
        (
            "read",
            HarnessTool::new(create_read_tool(ctx, Some(read))).with_replay(ToolReplay::Safe),
        ),
        (
            "bash",
            HarnessTool::new(create_bash_tool(ctx, Some(bash_options()))),
        ),
        ("edit", HarnessTool::new(create_edit_tool(ctx))),
        ("write", HarnessTool::new(create_write_tool(ctx))),
    ]
}

/// Every tool of this build but `run_code`, which `code_mode::shape` makes of
/// them; only the tools of the client's MCP servers come on top. `crates/evo-cli/tests/keelgate.rs` compares the exact list.
pub fn register_all(
    ctx: &ExecutionToolContext,
    harness: &agent::HarnessCell,
) -> Vec<(&'static str, HarnessTool)> {
    let cwd = ctx.env().cwd().to_path_buf();
    let mut all = files_and_shell(ctx);
    all.extend([
        (
            "agent",
            HarnessTool::new(agent::create_agent_tool(harness.clone(), cwd)),
        ),
        (
            "message_agent",
            HarnessTool::new(agent::create_message_agent_tool(harness.clone())),
        ),
        (
            "skill",
            HarnessTool::new(skill::create_skill_tool(harness.clone()))
                .with_replay(ToolReplay::Safe),
        ),
        (
            "update_todos",
            HarnessTool::new(interaction::create_update_todos_tool()),
        ),
    ]);
    all
}

/// The file and shell tools in another folder.
pub fn builtin_tools_in(cwd: &Path) -> Vec<HarnessTool> {
    let env = Arc::new(OsExecutionEnv::with_cwd(cwd.to_path_buf()));
    let ctx = ExecutionToolContext::new(env.clone(), Some(env));
    files_and_shell(&ctx).into_iter().map(|(_, t)| t).collect()
}
