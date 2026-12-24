//! `evo`: use the Evo engine from a terminal, a script or another agent.
//!
//! One program, two halves. The client (this crate) starts the same program
//! again as the engine (`evo_engine::host::run`) and talks to it over the
//! engine's JSONL protocol, as the desktop app does. Tools, prompts, models
//! and permission rules are the engine's; none are kept here
//! (docs/features/command-line, ADR 0031).

mod acp;
mod agents;
mod chat;
mod cli;
mod commit;
mod connectors;
mod dialog;
mod editor;
mod engine;
mod fallback;
mod highlight;
mod images;
mod info;
mod login;
mod manage;
mod markdown;
mod mcp;
mod pane;
mod plugins;
mod prefs;
mod session;
mod settings;
mod text;
mod theme;
mod turn;
mod ui;
mod worktree;

use std::process::ExitCode;

use clap::Parser;

/// How a command ends without its result.
#[derive(Debug)]
pub enum Failure {
    /// The command line is wrong: exit code 2.
    Usage(String),
    /// It could not be done: exit code 1.
    Failed(String),
    /// The person stopped it: exit code 130.
    Stopped,
}

impl Failure {
    pub fn message(self) -> String {
        match self {
            Failure::Usage(message) | Failure::Failed(message) => message,
            Failure::Stopped => STOPPED.into(),
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        if message == STOPPED {
            Failure::Stopped
        } else {
            Failure::Failed(message)
        }
    }
}

/// The error of a request that Ctrl+C ended.
pub const STOPPED: &str = "stopped";

pub const EXIT_FAILED: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
/// Done, but something was refused because nobody could be asked.
pub const EXIT_REFUSED: u8 = 3;
pub const EXIT_STOPPED: u8 = 130;

fn main() -> ExitCode {
    // Before any thread starts: this changes the environment.
    let engine_half = engine::take_engine_half();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("evo: could not start: {error}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    if let Some(client) = engine_half {
        engine::end_with(client);
        return ExitCode::from(runtime.block_on(evo_engine::host::run()) as u8);
    }
    let code = runtime.block_on(client());
    // The thread that reads the terminal may still wait for a line, which
    // would keep the runtime from closing.
    std::process::exit(code.into());
}

async fn client() -> u8 {
    let args = match cli::Cli::try_parse() {
        Ok(args) => args,
        Err(error) => {
            let shown = !error.use_stderr();
            if !shown && std::env::args().any(|arg| arg == "--json") {
                print_error_json(error.to_string().trim());
            } else {
                let _ = error.print();
            }
            return if shown { 0 } else { EXIT_USAGE };
        }
    };
    let json = args.options.json;
    if let Ok(agent_dir) = engine::agent_dir() {
        theme::load(&agent_dir);
    }
    match run(args).await {
        Ok(code) => code,
        Err(failure) => {
            let code = match failure {
                Failure::Usage(_) => EXIT_USAGE,
                Failure::Failed(_) => EXIT_FAILED,
                Failure::Stopped => EXIT_STOPPED,
            };
            let message = failure.message();
            if json {
                print_error_json(&message);
            } else {
                ui::error(&message);
            }
            code
        }
    }
}

fn print_error_json(message: &str) {
    text::print_json(&serde_json::json!({ "ok": false, "error": message }));
}

async fn run(args: cli::Cli) -> Result<u8, Failure> {
    use cli::{Command, SessionsCommand, WorktreesCommand};
    let options = args.options;
    match args.command {
        None | Some(Command::Chat) => chat::chat(&options).await,
        Some(Command::Run { task, image }) => turn::run_task(&options, task, &image).await,
        Some(Command::Acp { login: true }) => {
            login::login(&options, cli::LoginArgs::default()).await
        }
        Some(Command::Acp { login: false }) => acp::serve(&options).await,
        Some(Command::Sessions { command }) => match command {
            SessionsCommand::List => info::list_sessions(&options).await,
            SessionsCommand::Show { id } => info::show_session(&options, &id).await,
            SessionsCommand::Delete { id, force } => {
                info::delete_session(&options, &id, force).await
            }
        },
        Some(Command::Mcp { command }) => mcp::mcp(&options, command).await,
        Some(Command::Models {
            save_fallback: Some(models),
            ..
        }) => fallback::save(&options, &models).await,
        Some(Command::Models { default: None, .. }) => info::models(&options).await,
        Some(Command::Models {
            default: Some(name),
            ..
        }) => info::set_default_model(&options, &name).await,
        Some(Command::Providers) => info::providers(&options).await,
        Some(Command::Tools) => info::tools(&options).await,
        Some(Command::Prompt) => info::prompt(&options).await,
        Some(Command::Agents) => info::agents(&options).await,
        Some(Command::Skills { on, off }) => match (on, off) {
            (Some(name), _) => manage::switch_skill(&options, &name, true).await,
            (_, Some(name)) => manage::switch_skill(&options, &name, false).await,
            _ => info::skills(&options).await,
        },
        Some(Command::Hooks { on, off }) => match on || off {
            true => manage::switch_hooks(&options, on).await,
            false => info::hooks(&options).await,
        },
        Some(Command::Memory { command }) => manage::memory(&options, command).await,
        Some(Command::Instructions { command }) => manage::instructions(&options, command).await,
        Some(Command::Lsp { command }) => manage::language_servers(&options, command).await,
        Some(Command::Plugins { command }) => plugins::plugins(&options, command).await,
        Some(Command::Usage(args)) => manage::usage(&options, args).await,
        Some(Command::Commit(args)) => commit::commit(&options, args).await,
        Some(Command::Login(args)) => login::login(&options, args).await,
        Some(Command::Logout { provider }) => login::logout(&options, &provider).await,
        Some(Command::Worktrees { command }) => match command {
            WorktreesCommand::List => worktree::list(&options),
            WorktreesCommand::Show { name } => worktree::show(&options, &name),
            WorktreesCommand::Apply { name, force } => {
                worktree::apply(&options, &name, force).await
            }
            WorktreesCommand::Discard { name, force } => {
                worktree::discard(&options, &name, force).await
            }
        },
        Some(Command::Doctor) => info::doctor(&options).await,
    }
}
