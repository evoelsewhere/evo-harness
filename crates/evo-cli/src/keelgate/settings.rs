//! The engine's start arguments that `evo` reads from the app's database:
//! fixed here. The config folder holds no database.

use std::path::Path;

use serde_json::{json, Value};

/// The defaults of `evo` (its `settings.rs`), without what is not here.
pub fn engine_args(_agent_dir: &Path) -> Result<Vec<String>, String> {
    let sandbox = json!({
        "inheritEnv": true,
        "loadProfile": false,
        "maxTimeoutSecs": 600,
        "maxOutputKib": 50,
        "deniedPatterns": ["**/.env", "**/.env.*"],
        "maxRunningSubagents": 4,
    });
    Ok(vec!["--sandbox-config".into(), sandbox.to_string()])
}

/// Every tool is offered as it is; a program calls the same ones.
pub fn connector_exposures(_agent_dir: &Path) -> Result<Option<Value>, String> {
    Ok(None)
}
