//! `evo-keelgate`: Evo as keelgate runs it, over ACP and nothing else
//! (ADR 0033, docs/features/keelgate-build).
//!
//! A second root of this crate. The ACP server, the engine process and the
//! connectors are the same files as in `evo`; what they call of the terminal,
//! the app's settings and the sign-ins is replaced by the small modules in
//! `keelgate/`. The engine is built without its feature `full`.

// Parts of the shared files that only `evo` calls.
#![allow(dead_code)]

#[cfg(feature = "full")]
compile_error!(
    "evo-keelgate must not carry the whole engine: build it with --no-default-features --features keelgate"
);

mod acp;
mod agents;
mod connectors;
mod engine;
mod failure;
mod fallback;
mod images;
mod prefs;
mod text;

#[path = "keelgate/cli.rs"]
mod cli;
#[path = "keelgate/dialog.rs"]
mod dialog;
#[path = "keelgate/info.rs"]
mod info;
#[path = "keelgate/login.rs"]
mod login;
#[path = "keelgate/pane.rs"]
mod pane;
#[path = "keelgate/settings.rs"]
mod settings;
#[path = "keelgate/ui.rs"]
mod ui;
#[path = "keelgate/worktree.rs"]
mod worktree;

use std::process::ExitCode;

use clap::Parser;

pub use failure::{Failure, EXIT_FAILED, EXIT_STOPPED, EXIT_USAGE, STOPPED};

fn main() -> ExitCode {
    // The third thing this program can be: the interpreter of a program that the
    // agent wrote. It has none of the rest.
    if let Some(code) = evo_engine::keelgate::run_as_interpreter() {
        return ExitCode::from(code as u8);
    }
    // No command may ever reach the machine's own shell (spec FR-6). First, for
    // both halves of this program.
    evo_tools::require_shell_path();
    // Before any thread starts: this changes the environment.
    let engine_half = engine::take_engine_half();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("evo-keelgate: could not start: {error}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    if let Some(client) = engine_half {
        engine::end_with(client);
        return ExitCode::from(runtime.block_on(evo_engine::host::run()) as u8);
    }
    let code = runtime.block_on(client());
    std::process::exit(code.into());
}

async fn client() -> u8 {
    let args = match cli::Cli::try_parse() {
        Ok(args) => args,
        Err(error) => {
            let _ = error.print();
            return if error.use_stderr() { EXIT_USAGE } else { 0 };
        }
    };
    let done = match args.command {
        cli::Command::Acp(args) => acp::serve(&args.into()).await,
        cli::Command::Tools { json } => info::tools(json).await,
        cli::Command::Prompt => info::prompt().await,
    };
    match done {
        Ok(code) => code,
        Err(failure) => {
            let code = match failure {
                Failure::Usage(_) => EXIT_USAGE,
                Failure::Failed(_) => EXIT_FAILED,
                Failure::Stopped => EXIT_STOPPED,
            };
            ui::error(&failure.message());
            code
        }
    }
}
