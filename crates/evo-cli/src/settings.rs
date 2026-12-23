//! The settings saved in the app, as the engine's start arguments.
//!
//! The engine does not read these itself: the desktop shell passes them
//! (`apps/desktop/src-tauri/src/engine.rs`), so a client that leaves them out
//! would drop the person's denied files (FR-9). Read only; settings that are
//! there but cannot be read stop the start (NFR-4).

use std::path::Path;

use evo_store::rusqlite::{Connection, OpenFlags};
use serde_json::{json, Map, Value};

/// The shell's `sandbox_defaults`, without what only its hub uses.
fn sandbox_defaults() -> Value {
    json!({
        "inheritEnv": true,
        "loadProfile": false,
        "maxTimeoutSecs": 600,
        "maxOutputKib": 50,
        "deniedPatterns": ["**/.env", "**/.env.*"],
        "worktreeLocation": "userData",
        "maxRunningSubagents": 4,
    })
}

/// The engine arguments for the settings saved in `agent_dir`.
pub fn engine_args(agent_dir: &Path) -> Result<Vec<String>, String> {
    Ok(to_args(&saved(&agent_dir.join("evo.db"))?))
}

/// With code mode on: how each connector tool is offered, as saved.
pub fn connector_exposures(agent_dir: &Path) -> Result<Option<Value>, String> {
    let mut saved = saved(&agent_dir.join("evo.db"))?;
    let on = saved.get("experimental.codeMode") == Some(&Value::Bool(true));
    let exposures = saved.remove("connectors.exposure").unwrap_or(Value::Null);
    Ok(on.then_some(exposures))
}

/// Settings → Sandbox → Managed worktrees.
pub fn worktree_location(agent_dir: &Path) -> Result<evo_worktrees::Location, String> {
    let saved = saved(&agent_dir.join("evo.db"))?;
    let location = saved.get("sandbox").map(|s| s["worktreeLocation"].clone());
    Ok(location
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default())
}

fn saved(db: &Path) -> Result<Map<String, Value>, String> {
    let unreadable =
        |error: String| format!("could not read the settings in {}: {error}", db.display());
    // No database: the app was never used, so nothing is saved.
    if !db
        .try_exists()
        .map_err(|error| unreadable(error.to_string()))?
    {
        return Ok(Map::new());
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection =
        Connection::open_with_flags(db, flags).map_err(|error| unreadable(error.to_string()))?;
    let _ = connection.busy_timeout(std::time::Duration::from_secs(5));
    evo_store::settings::all(&connection).map_err(|error| unreadable(error.to_string()))
}

fn to_args(saved: &Map<String, Value>) -> Vec<String> {
    let mut sandbox = sandbox_defaults();
    if let (Some(Value::Object(saved)), Value::Object(sandbox)) =
        (saved.get("sandbox"), &mut sandbox)
    {
        sandbox.extend(saved.clone());
    }
    let mut args = vec!["--sandbox-config".to_string(), sandbox.to_string()];
    if let Some(config) = saved.get("compaction").filter(|value| value.is_object()) {
        args.extend(["--compaction-config".to_string(), config.to_string()]);
    }
    if saved.get("experimental.codeMode") == Some(&Value::Bool(true)) {
        args.push("--code-mode".to_string());
    }
    if let Some(style) = saved
        .get("experimental.codeModeStyle")
        .and_then(Value::as_str)
        .filter(|style| matches!(*style, "on" | "only"))
    {
        args.extend(["--code-mode-style".to_string(), style.to_string()]);
    }
    if let Some(tokens) = saved
        .get("experimental.codeInlineBudget")
        .and_then(Value::as_u64)
    {
        args.extend(["--code-inline-budget".to_string(), tokens.to_string()]);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value_of<'a>(args: &'a [String], flag: &str) -> Option<&'a String> {
        args.iter()
            .position(|arg| arg == flag)
            .map(|at| &args[at + 1])
    }

    #[test]
    fn nothing_saved_gives_the_shells_defaults() {
        let args = to_args(&Map::new());
        assert_eq!(args.len(), 2);
        let sandbox: Value = serde_json::from_str(&args[1]).unwrap();
        assert_eq!(sandbox, sandbox_defaults());
    }

    #[test]
    fn saved_settings_become_arguments() {
        let Value::Object(saved) = json!({
            "sandbox": {"deniedPatterns": ["*.pem"], "loadProfile": true},
            "compaction": {"enabled": false},
            "experimental.codeMode": true,
            "experimental.codeModeStyle": "only",
            "experimental.codeInlineBudget": 1200,
            "approvalMode": "auto",
        }) else {
            unreachable!()
        };
        let args = to_args(&saved);
        let sandbox: Value =
            serde_json::from_str(value_of(&args, "--sandbox-config").unwrap()).unwrap();
        assert_eq!(sandbox["deniedPatterns"], json!(["*.pem"]));
        assert_eq!(sandbox["loadProfile"], true);
        assert_eq!(sandbox["maxTimeoutSecs"], 600);
        assert_eq!(
            value_of(&args, "--compaction-config").unwrap(),
            r#"{"enabled":false}"#
        );
        assert!(args.contains(&"--code-mode".to_string()));
        assert_eq!(value_of(&args, "--code-mode-style").unwrap(), "only");
        assert_eq!(value_of(&args, "--code-inline-budget").unwrap(), "1200");
        assert!(!args.iter().any(|arg| arg.contains("approval")));
    }

    /// The defaults are a copy of the shell's, which this crate cannot link.
    /// A change there must be made here too.
    #[test]
    fn the_defaults_are_still_the_shells() {
        let shell = include_str!("../../../apps/desktop/src-tauri/src/engine.rs");
        let body = shell
            .split("pub fn sandbox_defaults() -> Value {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("the shell's sandbox_defaults");
        let mut theirs: Vec<&str> = body
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with('"') && !line.contains("maxNestedSessions"))
            .collect();
        theirs.sort_unstable();
        let mut ours: Vec<String> = sandbox_defaults()
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| {
                format!("{key:?}: {},", value.to_string().replace("\",\"", "\", \""))
            })
            .collect();
        ours.sort_unstable();
        assert_eq!(ours, theirs);
    }

    #[test]
    fn every_engine_argument_the_shell_passes_is_known_here() {
        let shell = include_str!("../../../apps/desktop/src-tauri/src/engine.rs");
        let start = shell
            .split("let mut command = Command::new(&binary);")
            .nth(1)
            .and_then(|rest| rest.split(".stdin(Stdio::piped())").next())
            .expect("the shell's engine start");
        // The last three identify the app's chat; `evo` has sessions instead.
        let known = [
            "--mode",
            "--sandbox-config",
            "--approval-mode",
            "--code-mode",
            "--code-mode-style",
            "--code-inline-budget",
            "--compaction-config",
            "--session-id",
            "--session-db",
        ];
        for flag in start.split('"').filter(|part| part.starts_with("--")) {
            assert!(known.contains(&flag), "the shell now passes {flag}");
        }
    }
}
