//! The command line of `evo-keelgate`. What is fixed is no argument.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// What `--version` says: the release it came with, which the release
/// workflow sets while building, or the engine's own for any other build.
pub const VERSION: &str = match option_env!("EVO_RELEASE_VERSION") {
    Some(version) => version,
    None => evo_engine::VERSION,
};

#[derive(Parser, Debug)]
#[command(
    name = "evo-keelgate",
    version = VERSION,
    about = "The Evo agent as keelgate runs it, over the Agent Client Protocol.",
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Be the agent of a client, on standard input and output
    Acp(AcpArgs),
    /// The tools the agent has, without the client's MCP servers
    Tools {
        /// Print one JSON value
        #[arg(long)]
        json: bool,
    },
    /// The system prompt the agent gets here, without a client's additions
    Prompt,
}

#[derive(Args, Debug)]
pub struct AcpArgs {
    /// The model: a provider of models.json and one of its models
    #[arg(long, value_name = "PROVIDER/MODEL")]
    pub model: String,
    /// How much the model thinks (off, minimal, low, medium, high, …)
    #[arg(long, value_name = "LEVEL")]
    pub thinking: Option<String>,
    /// Add this file to the system prompt
    #[arg(long, value_name = "FILE")]
    pub append_system_prompt: Option<PathBuf>,
}

/// What the shared files read; `evo` has an argument for each.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    pub fallback: Option<String>,
    pub provider: Option<String>,
    pub thinking: Option<String>,
    pub approval: Approval,
    pub resume: Option<String>,
    pub continue_last: bool,
    pub worktree: Option<String>,
    pub ephemeral: bool,
    pub fork: Option<String>,
    pub no_memory: bool,
    pub tools: Option<String>,
    pub exclude_tools: Option<String>,
    pub append_system_prompt: Option<String>,
    pub no_mcp: bool,
    pub json: bool,
}

impl Options {
    /// What every start has: no memories, and only the client's MCP servers.
    pub fn fixed() -> Self {
        Self {
            no_memory: true,
            no_mcp: true,
            // No backup models.
            fallback: Some(String::new()),
            ..Self::default()
        }
    }
}

impl From<AcpArgs> for Options {
    fn from(args: AcpArgs) -> Self {
        Self {
            model: Some(args.model),
            thinking: args.thinking,
            append_system_prompt: args
                .append_system_prompt
                .map(|file| file.display().to_string()),
            ..Self::fixed()
        }
    }
}

/// Only [`Approval::Auto`] is ever in use: the engine refuses the others.
#[derive(ValueEnum, Debug, Clone, Copy, Default, PartialEq)]
pub enum Approval {
    Ask,
    AutoEdits,
    #[default]
    Auto,
}

impl Approval {
    pub fn as_str(self) -> &'static str {
        match self {
            Approval::Ask => "ask",
            Approval::AutoEdits => "auto-edits",
            Approval::Auto => "auto",
        }
    }
}
