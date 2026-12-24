//! The command line's arguments.

use std::path::PathBuf;

use clap::builder::styling::{Ansi256Color, Style, Styles};
use clap::{Args, Parser, Subcommand, ValueEnum};

/// What `evo --version` says: the release it came with, which the release
/// workflow sets while building, or the engine's own for any other build.
pub const VERSION: &str = match option_env!("EVO_RELEASE_VERSION") {
    Some(version) => version,
    None => evo_engine::VERSION,
};

/// `--help` in the colours of the chat.
const STYLES: Styles = {
    let accent = Ansi256Color(75).on_default();
    Styles::styled()
        .header(accent.bold())
        .usage(accent.bold())
        .literal(Style::new().bold())
        .placeholder(Ansi256Color(245).on_default())
};

#[derive(Parser, Debug)]
#[command(
    styles = STYLES,
    name = "evo",
    version = VERSION,
    about = "Use Evo from the command line. Without a command it starts a chat.",
    after_help = "Exit codes: 0 done, 1 failed, 2 wrong usage, 3 done but something was \
                  refused because nobody could be asked, 130 stopped."
)]
pub struct Cli {
    #[command(flatten)]
    pub options: Options,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Args, Debug, Clone, Default)]
pub struct Options {
    /// Print one JSON value on standard output (not for the chat)
    #[arg(long, global = true)]
    pub json: bool,
    /// Work in this folder instead of the current one
    #[arg(long, short = 'C', global = true, value_name = "FOLDER")]
    pub cwd: Option<PathBuf>,
    /// The model, as `evo models` lists it: provider/model or model
    #[arg(long, short, global = true)]
    pub model: Option<String>,
    /// Models that take over, in this order, when the model's usage is used
    /// up, with commas. "" for none
    #[arg(long, global = true, value_name = "MODELS")]
    pub fallback: Option<String>,
    /// The model's provider
    #[arg(long, global = true)]
    pub provider: Option<String>,
    /// How much the model thinks (off, minimal, low, medium, high, …)
    #[arg(long, global = true, value_name = "LEVEL")]
    pub thinking: Option<String>,
    /// Which edits and commands run without asking. With nobody to ask,
    /// what would be asked is refused
    #[arg(long, global = true, value_enum, default_value_t)]
    pub approval: Approval,
    /// Go on with this session: its id or the start of it
    #[arg(long, short, global = true, value_name = "ID", conflicts_with_all = ["continue_last", "ephemeral", "cwd"])]
    pub resume: Option<String>,
    /// Go on with the last session of this folder
    #[arg(long = "continue", short, global = true, conflicts_with = "ephemeral")]
    pub continue_last: bool,
    /// For the chat and `run`: work in a new Git worktree of this repository,
    /// on the branch evo/NAME when a name is given
    #[arg(long, short, global = true, value_name = "NAME", num_args = 0..=1, require_equals = true,
          default_missing_value = "", conflicts_with_all = ["resume", "continue_last"])]
    pub worktree: Option<String>,
    /// Keep no session
    #[arg(long, global = true)]
    pub ephemeral: bool,
    /// Go on with a copy of this session; the first stays as it is
    #[arg(long, global = true, value_name = "ID",
          conflicts_with_all = ["resume", "continue_last", "ephemeral", "cwd", "worktree"])]
    pub fork: Option<String>,
    /// Neither use nor save memories
    #[arg(long, global = true)]
    pub no_memory: bool,
    /// Offer only these tools, with commas: read,grep
    #[arg(long, global = true, value_name = "NAMES")]
    pub tools: Option<String>,
    /// Leave out these tools, with commas
    #[arg(long, global = true, value_name = "NAMES")]
    pub exclude_tools: Option<String>,
    /// Add this to the system prompt
    #[arg(long, global = true, value_name = "TEXT")]
    pub append_system_prompt: Option<String>,
    /// Leave out the connectors (MCP servers)
    #[arg(long, global = true)]
    pub no_mcp: bool,
    /// Treat standard input as a person who answers, even if it is a pipe
    #[arg(long, global = true, conflicts_with = "json")]
    pub interactive: bool,
}

#[derive(ValueEnum, Debug, Clone, Copy, Default, PartialEq)]
pub enum Approval {
    /// Ask before every edit and command
    #[default]
    Ask,
    /// Edit files without asking; ask before commands
    AutoEdits,
    /// Ask nothing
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

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Chat in this terminal (the default)
    Chat,
    /// Do one task and print the reply
    Run {
        /// The task. `-` adds standard input; without a task it is all of it
        task: Vec<String>,
        /// Send this picture with it. Can be given up to four times
        #[arg(long, value_name = "FILE")]
        image: Vec<PathBuf>,
    },
    /// Be the agent of an editor or another app, over the Agent Client Protocol
    Acp {
        /// Sign in to a provider instead, in this terminal
        #[arg(long)]
        login: bool,
    },
    /// Sessions started from the command line
    Sessions {
        #[command(subcommand)]
        command: SessionsCommand,
    },
    /// The connectors (MCP servers) of the app and of this project
    Mcp {
        #[command(subcommand)]
        command: McpCommand,
    },
    /// The models that can be used now
    Models {
        /// Save the model new sessions start with, here and in the app
        #[arg(long, value_name = "MODEL")]
        default: Option<String>,
        /// Save the models that take over when a model's usage is used up,
        /// with commas. "" for none
        #[arg(long, value_name = "MODELS", conflicts_with = "default")]
        save_fallback: Option<String>,
    },
    /// The providers and whether they are connected
    Providers,
    /// Connect a provider: sign in with the browser, or save an API key
    Login(LoginArgs),
    /// Disconnect a provider: forget its key or sign-in, here and in the app
    Logout {
        /// Its id, as `evo providers` lists it
        #[arg(id = "disconnect", value_name = "PROVIDER")]
        provider: String,
    },
    /// The kinds of subagent the agent can start here
    Agents,
    /// The skills, commands and prompt templates here
    Skills {
        /// Let the agent use this skill, here and in the app
        #[arg(long, value_name = "NAME", conflicts_with = "off")]
        on: Option<String>,
        /// Keep this skill from the agent, here and in the app
        #[arg(long, value_name = "NAME")]
        off: Option<String>,
    },
    /// The hooks in effect here
    Hooks {
        /// Run hooks, here and in the app
        #[arg(long, conflicts_with = "off")]
        on: bool,
        /// Run no hooks at all, here and in the app
        #[arg(long)]
        off: bool,
    },
    /// What Evo remembers, for you and for this project
    Memory {
        #[command(subcommand)]
        command: MemoryCommand,
    },
    /// The instructions (AGENTS.md) the agent gets here
    Instructions {
        #[command(subcommand)]
        command: Option<InstructionsCommand>,
    },
    /// Language servers, which find errors in code as it is edited
    Lsp {
        #[command(subcommand)]
        command: LspCommand,
    },
    /// Plugins and the marketplaces they come from
    Plugins {
        #[command(subcommand)]
        command: PluginsCommand,
    },
    /// Tokens and cost, of the app and `evo` together
    Usage(UsageArgs),
    /// Write a commit message for what is staged, and commit it
    Commit(CommitArgs),
    /// Changes made with --worktree
    Worktrees {
        #[command(subcommand)]
        command: WorktreesCommand,
    },
    /// The tools the agent has here
    Tools,
    /// The system prompt the agent gets here
    Prompt,
    /// Check that everything needed works
    Doctor,
}

#[derive(Args, Debug, Default)]
pub struct LoginArgs {
    /// Its id, as `evo providers` lists it. Without one: choose from a list
    // An id of its own: `--provider` is another argument.
    #[arg(id = "connect", value_name = "PROVIDER")]
    pub provider: Option<String>,
    /// Read the API key from standard input
    #[arg(long)]
    pub key_stdin: bool,
    /// A setting that is no secret, such as baseUrl or region
    #[arg(long, value_name = "NAME=VALUE")]
    pub set: Vec<String>,
    /// Only print the sign-in page's link
    #[arg(long)]
    pub no_browser: bool,
}

#[derive(Subcommand, Debug)]
pub enum WorktreesCommand {
    /// The worktrees of this repository
    List,
    /// What one changed
    Show { name: String },
    /// Bring its changes into this folder, uncommitted, and remove it
    Apply {
        name: String,
        /// Also when files Git ignores would be deleted with it
        #[arg(long)]
        force: bool,
    },
    /// Delete it and its changes
    Discard {
        name: String,
        /// Delete changes without asking
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum SessionsCommand {
    /// All sessions, the latest first
    List,
    /// One session's messages
    Show {
        /// Its id or the start of it
        id: String,
    },
    /// Delete one for good
    Delete {
        /// Its id or the start of it
        id: String,
        /// Without asking
        #[arg(long)]
        force: bool,
    },
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq)]
pub enum Scope {
    /// For you, in every folder
    Personal,
    /// For this folder
    Project,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Personal => "personal",
            Scope::Project => "project",
        }
    }
}

#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum MemoryKind {
    /// About you
    User,
    /// How you like the work done
    Feedback,
    /// About the project
    Project,
    /// Where to find something
    Reference,
}

impl MemoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryKind::User => "user",
            MemoryKind::Feedback => "feedback",
            MemoryKind::Project => "project",
            MemoryKind::Reference => "reference",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum MemoryCommand {
    /// All of them
    List,
    /// One memory's text
    Show { name: String },
    /// Save one; its text is read from standard input
    Add {
        /// A short name: letters, digits and dashes
        name: String,
        /// One line that says when it helps
        #[arg(long, value_name = "TEXT")]
        about: String,
        #[arg(long, value_enum, default_value = "project")]
        scope: Scope,
        #[arg(long, value_enum, default_value = "project")]
        kind: MemoryKind,
    },
    /// Delete one
    Forget {
        name: String,
        /// Without asking
        #[arg(long)]
        force: bool,
    },
    /// Use memories again, here and in the app
    On,
    /// Keep them, but use none and save none
    Off,
    /// What changed, the latest first
    History,
    /// Undo a change of the history
    Undo { change: i64 },
}

#[derive(Subcommand, Debug)]
pub enum InstructionsCommand {
    /// The text of one file
    Show {
        #[arg(value_enum)]
        scope: Scope,
    },
    /// Replace one file with standard input
    Save {
        #[arg(value_enum)]
        scope: Scope,
    },
}

#[derive(Subcommand, Debug)]
pub enum LspCommand {
    /// All of them, those that are installed first
    List,
    /// Download and install one
    Install { server: String },
    /// Remove one that Evo installed
    Uninstall { server: String },
    /// Use one again
    Enable { server: String },
    /// Do not use one
    Disable { server: String },
}

#[derive(Subcommand, Debug)]
pub enum PluginsCommand {
    /// The installed ones
    List,
    /// What the marketplaces offer
    Available {
        /// Only those with this in their name or description
        search: Option<String>,
    },
    /// Install name@marketplace, or a folder
    Install { plugin: String },
    /// Get the newest version
    Update { plugin: String },
    /// Allow what a plugin asks for, and turn it on
    Approve {
        plugin: String,
        /// Without asking
        #[arg(long)]
        force: bool,
    },
    /// Turn one on
    Enable { plugin: String },
    /// Turn one off, and keep it
    Disable { plugin: String },
    /// Remove one
    Uninstall {
        plugin: String,
        /// Without asking
        #[arg(long)]
        force: bool,
    },
    /// Where plugins come from
    Marketplaces {
        /// A Git URL, owner/repository or a folder
        #[arg(long, value_name = "SOURCE")]
        add: Option<String>,
        #[arg(long, value_name = "NAME")]
        remove: Option<String>,
    },
}

#[derive(Args, Debug)]
pub struct UsageArgs {
    /// So many days back
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=3650))]
    pub days: u32,
    /// Instead: how much of this provider's plan is used
    #[arg(long, value_name = "PROVIDER")]
    pub limits: Option<String>,
}

#[derive(Args, Debug)]
pub struct CommitArgs {
    /// Commit without asking
    #[arg(long, short, conflicts_with = "print")]
    pub yes: bool,
    /// Only print the message
    #[arg(long)]
    pub print: bool,
}

#[derive(Subcommand, Debug)]
pub enum McpCommand {
    /// Every connector and whether it connects
    List,
    /// One connector: its tools and what each may do
    Show { name: String },
    /// Add a connector: evo mcp add <name> <URL>, or <name> <command> [args]
    Add(AddArgs),
    /// Remove a connector and its sign-in
    Remove { name: String },
    /// Turn a connector on
    Enable { name: String },
    /// Turn a connector off, and keep it
    Disable { name: String },
    /// Choose whether a tool runs, asks or is blocked
    Permit {
        name: String,
        tool: String,
        #[arg(value_enum)]
        permission: Permit,
    },
    /// Use a connector of this project's .mcp.json. It runs its command
    Approve { name: String },
    /// Do not use a connector of this project's .mcp.json
    Deny { name: String },
    /// Sign in to a connector with the browser
    Login {
        name: String,
        /// Only print the link
        #[arg(long)]
        no_browser: bool,
    },
    /// Forget a connector's sign-in
    Logout { name: String },
}

#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum Permit {
    /// Runs without asking
    Allow,
    /// Asks each time
    Ask,
    /// Is never offered to the agent
    Block,
}

#[derive(Args, Debug)]
pub struct AddArgs {
    /// Letters, digits, - and _
    pub name: String,
    /// A variable for the command. To keep a key out of the file and the
    /// shell's history: --env 'KEY=${KEY}' reads it from the environment
    #[arg(long, value_name = "NAME=VALUE")]
    pub env: Vec<String>,
    /// A header for the URL; `${NAME}` works here too
    #[arg(long, value_name = "NAME: VALUE")]
    pub header: Vec<String>,
    /// The URL speaks the older SSE transport
    #[arg(long)]
    pub sse: bool,
    /// A URL, or a command and its arguments
    #[arg(
        required = true,
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "URL or COMMAND"
    )]
    pub target: Vec<String>,
}
