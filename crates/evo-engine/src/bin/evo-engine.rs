//! The `evo-engine` binary: the headless engine a front end runs as a child
//! process. The desktop app starts it with `--mode rpc` and speaks the JSONL
//! protocol from `evo-protocol` over its stdin/stdout.
//!
//! The harness drives provider streams with `block_in_place`, which requires
//! the multi-thread runtime.

use std::process::ExitCode;

fn main() -> ExitCode {
    // The interpreter of a program that the agent wrote is this program too, and
    // has none of the rest.
    if let Some(code) = evo_engine::run_as_interpreter() {
        return ExitCode::from(code as u8);
    }
    ExitCode::from(run() as u8)
}

#[tokio::main(flavor = "multi_thread")]
async fn run() -> i32 {
    evo_engine::host::run().await
}
