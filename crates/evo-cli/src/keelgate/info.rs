//! What the agent has here, and the saved sessions.

use std::sync::Arc;

use evo_harness::session::jsonl::{
    JsonlSessionListOptions, JsonlSessionMetadata, JsonlSessionRepo, JsonlSessionRepoOptions,
};
use serde_json::{json, Value};

use crate::cli::Options;
use crate::engine::{self, Engine, Session};
use crate::{text, Failure};

/// `evo-keelgate tools`: the engine's own answer, without a session.
pub async fn tools(as_json: bool) -> Result<u8, Failure> {
    let mut engine = Engine::start(&Options::fixed(), &Session::None, &[]).await?;
    let state = engine.request(json!({ "type": "get_state" })).await;
    engine.stop().await;
    let tools = state?["activeTools"].take();
    if as_json {
        text::print_json(&json!({ "tools": tools }));
        return Ok(0);
    }
    for tool in tools.as_array().into_iter().flatten() {
        text::print(&format!("{}\n", tool.as_str().unwrap_or_default()));
    }
    Ok(0)
}

/// `evo-keelgate prompt`: the engine's report of its prompt.
pub async fn prompt() -> Result<u8, Failure> {
    let options = Options::fixed();
    let engine = Engine::start(&options, &Session::None, &["--debug-system-prompt"]).await?;
    let lines = engine.stop().await;
    let mark = |mark: &str| lines.iter().position(|line| line.starts_with(mark));
    match (
        mark("=== --debug-system-prompt"),
        mark("=== end --debug-system-prompt"),
    ) {
        (Some(from), Some(end)) if from < end => {
            text::print(&format!("{}\n", text::clean(&lines[from..=end].join("\n"))));
            Ok(0)
        }
        _ => Err(Failure::Failed(
            "the engine did not report its prompt".into(),
        )),
    }
}

/// The saved sessions, the last used first.
pub async fn sessions() -> Result<Vec<JsonlSessionMetadata>, Failure> {
    let dir = engine::sessions_dir()?;
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs: Arc::new(evo_tools::OsExecutionEnv::with_cwd(dir.clone())),
        sessions_root: dir.to_string_lossy().into_owned(),
        clock: Arc::new(evo_harness::session::memory::SystemClock),
        ids: Arc::new(evo_harness::session::session::DefaultIdGenerator),
    });
    let mut sessions = repo
        .list_typed(&JsonlSessionListOptions::default())
        .await
        .map_err(|error| format!("could not list the sessions: {error}"))?;
    sessions.sort_by_key(|session| std::cmp::Reverse(session.modified_at));
    Ok(sessions)
}

/// The session with this id, which must be the whole one.
pub async fn find_session(id: &str) -> Result<JsonlSessionMetadata, Failure> {
    let found = sessions().await?.into_iter().find(|s| s.id == id);
    found.ok_or_else(|| Failure::Usage(format!("no session {id}")))
}

/// Nothing here copies a session.
pub async fn copy_session(_: &JsonlSessionMetadata) -> Result<JsonlSessionMetadata, Failure> {
    Err(Failure::Usage("sessions are not copied here".into()))
}

/// All messages of the session `engine` has open, the oldest first.
pub async fn messages(engine: &mut Engine) -> Result<Vec<Value>, String> {
    let mut messages: Vec<Value> = Vec::new();
    // The engine gives the latest page first.
    loop {
        let before = messages.first().map(|message| message["entryId"].clone());
        let page = engine
            .request(json!({ "type": "get_messages", "limit": 200, "beforeId": before }))
            .await?;
        let older = page["messages"].as_array().cloned().unwrap_or_default();
        let more = page["hasMore"] == true && !older.is_empty();
        messages.splice(0..0, older);
        if !more {
            return Ok(messages);
        }
    }
}
