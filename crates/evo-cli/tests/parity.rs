//! `evo` has the engine's own tools and system prompt (FR-1): it reports, and
//! sends to the model, what `evo-engine` does with the same options.
//! Needs `cargo build -p evo-engine` first.

mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::Stdio;

use serde_json::{json, Value};
use support::World;

fn engine_binary() -> PathBuf {
    let name = format!("evo-engine{}", std::env::consts::EXE_SUFFIX);
    let path = PathBuf::from(env!("CARGO_BIN_EXE_evo")).with_file_name(name);
    assert!(path.exists(), "run `cargo build -p evo-engine` first");
    path
}

/// Ask `evo-engine` itself one thing; its answer and standard error.
fn ask_engine(world: &World, args: &[&str], command: Value, until: &str) -> (Value, String) {
    let mut child = world
        .command(&engine_binary())
        .args(["--mode", "rpc"])
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut found = Value::Null;
    while let Some(Ok(line)) = lines.next() {
        let value: Value = serde_json::from_str(&line).unwrap();
        if value["type"] == "ready" {
            writeln!(stdin, "{command}").unwrap();
        } else if value["type"] == until {
            found = value;
            break;
        }
    }
    writeln!(stdin, "{}", json!({"id": "s", "type": "stop"})).unwrap();
    drop(stdin);
    // The engine answers `stop` but does not exit.
    if found["type"] != "agent_settled" {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    (found, err)
}

/// The saved defaults `evo` passes, as the desktop shell does.
const SANDBOX: &str = r#"{"inheritEnv":true,"loadProfile":false,"maxTimeoutSecs":600,"maxOutputKib":50,"deniedPatterns":["**/.env","**/.env.*"],"worktreeLocation":"userData","maxRunningSubagents":4}"#;

#[test]
fn tools_are_the_engines() {
    let world = World::new();
    let args = ["--no-session", "--sandbox-config", SANDBOX];
    let (state, _) = ask_engine(
        &world,
        &args,
        json!({"id": 1, "type": "get_state"}),
        "response",
    );
    let expected = &state["data"]["activeTools"];
    assert!(expected.as_array().unwrap().len() > 10, "{state}");
    assert_eq!(&world.run(&["tools", "--json"]).json()["tools"], expected);
}

#[test]
fn the_reported_prompt_is_the_engines() {
    let world = World::new();
    std::fs::write(world.work().join("AGENTS.md"), "Project rule 42.").unwrap();
    let args = [
        "--no-session",
        "--debug-system-prompt",
        "--sandbox-config",
        SANDBOX,
    ];
    let (_, err) = ask_engine(&world, &args, json!({"id": 1, "type": "ping"}), "response");
    let marker = "=== --debug-system-prompt ===";
    let last = "=== end --debug-system-prompt ===";
    let end = err.find(last).unwrap() + last.len();
    let expected = err[err.find(marker).unwrap()..end].replace('\r', "");
    assert!(expected.contains("Project rule 42."));
    let shown = world.run(&["prompt"]);
    assert_eq!(shown.out.trim().replace('\r', ""), expected);
}

/// The strongest form: what reaches the model is the same request.
#[test]
fn the_model_gets_the_same_prompt_and_tools() {
    let world = World::new();
    std::fs::write(world.work().join("AGENTS.md"), "Project rule 42.").unwrap();
    let args = [
        "--session-id",
        "direct",
        "--approval-mode",
        "ask",
        "--sandbox-config",
        SANDBOX,
    ];
    let prompt = json!({"id": 1, "type": "prompt", "message": "hello"});
    ask_engine(&world, &args, prompt, "agent_settled");
    world.run(&["run", "hello"]);
    let requests = world.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["tools"], requests[1]["tools"]);
    assert_eq!(requests[0]["messages"][0], requests[1]["messages"][0]);
    assert!(requests[1]["messages"][0]
        .to_string()
        .contains("Project rule 42."));
}
