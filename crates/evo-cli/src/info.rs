//! What Evo has and whether it works: sessions, models, providers, tools, the
//! system prompt and `doctor`. All but the list of sessions is asked from the
//! engine.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::Arc;

use evo_harness::session::jsonl::{
    JsonlSessionCreateOptions, JsonlSessionListOptions, JsonlSessionMetadata, JsonlSessionRepo,
    JsonlSessionRepoOptions,
};
use evo_harness::session::types::ForkOptions;
use serde_json::{json, Value};

use crate::cli::Options;
use crate::engine::{self, Engine, Session};
use crate::ui::{self, Style};
use crate::{settings, text, Failure, EXIT_FAILED};

/// Ask a new engine without a session one thing.
async fn ask(options: &Options, command: Value) -> Result<Value, Failure> {
    let mut engine = Engine::start(options, &Session::None, &[]).await?;
    let answer = engine.request(command).await;
    engine.stop().await;
    Ok(answer?)
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

// ── sessions ─────────────────────────────────────────────────────────────────

fn repo() -> Result<JsonlSessionRepo, Failure> {
    let dir = engine::sessions_dir()?;
    Ok(JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs: Arc::new(evo_tools::OsExecutionEnv::with_cwd(dir.clone())),
        sessions_root: dir.to_string_lossy().into_owned(),
        clock: Arc::new(evo_harness::session::memory::SystemClock),
        ids: Arc::new(evo_harness::session::session::DefaultIdGenerator),
    }))
}

/// A copy of `session` with all its messages, for `--fork`.
pub async fn copy_session(session: &JsonlSessionMetadata) -> Result<JsonlSessionMetadata, Failure> {
    use evo_harness::session::types::IdGenerator;
    let id = evo_harness::session::session::DefaultIdGenerator.next();
    let to = JsonlSessionCreateOptions {
        id: Some(id.clone()),
        parent_session_id: Some(session.id.clone()),
        cwd: session.cwd.clone(),
        metadata: None,
    };
    repo()?
        .fork_typed(session, &to, &ForkOptions::Tree)
        .await
        .map_err(|error| format!("could not copy the session: {error}"))?;
    find_session(&id).await
}

pub async fn delete_session(options: &Options, id: &str, force: bool) -> Result<u8, Failure> {
    let session = find_session(id).await?;
    let title = title(Path::new(&session.path));
    let what = format!("Delete the session {} ({title})?", session.id);
    crate::manage::agreed(options, force, &text::clean(&what)).await?;
    repo()?
        .delete_by_jsonl_metadata(&session)
        .await
        .map_err(|error| format!("could not delete the session: {error}"))?;
    if options.json {
        text::print_json(&json!({ "ok": true, "id": session.id }));
    } else {
        text::print(&format!("Deleted {}\n", text::clean(&session.id)));
    }
    Ok(0)
}

/// The command line's sessions, the last used first.
pub async fn sessions() -> Result<Vec<JsonlSessionMetadata>, Failure> {
    if !engine::sessions_dir()?.is_dir() {
        return Ok(Vec::new());
    }
    let mut sessions = repo()?
        .list_typed(&JsonlSessionListOptions::default())
        .await
        .map_err(|error| format!("could not list the sessions: {error}"))?;
    sessions.sort_by_key(|session| std::cmp::Reverse(session.modified_at));
    Ok(sessions)
}

/// The one session whose id is or starts with `part`.
pub async fn find_session(part: &str) -> Result<JsonlSessionMetadata, Failure> {
    let part = part.trim();
    let mut sessions = sessions().await?;
    if let Some(at) = sessions.iter().position(|session| session.id == part) {
        return Ok(sessions.swap_remove(at));
    }
    sessions.retain(|session| !part.is_empty() && session.id.starts_with(part));
    match sessions.len() {
        1 => Ok(sessions.remove(0)),
        0 => Err(Failure::Usage(format!(
            "no session {part:?}. `evo sessions list` shows them"
        ))),
        _ => {
            let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).take(10).collect();
            Err(Failure::Usage(format!(
                "several sessions start with {part:?}: {}",
                ids.join(", ")
            )))
        }
    }
}

/// The person's first message in a session file.
pub fn title(path: &Path) -> String {
    const LOOK_AT_MOST: u64 = 256 * 1024;
    let Ok(file) = std::fs::File::open(path) else {
        return String::new();
    };
    BufReader::new(file.take(LOOK_AT_MOST))
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .find(|line| line["kind"] == "entry" && line["message"]["role"] == "user")
        .map(|line| text::short(&text::of_message(&line["message"]), 80))
        .unwrap_or_default()
}

pub async fn list_sessions(options: &Options) -> Result<u8, Failure> {
    let sessions = sessions().await?;
    if options.json {
        let rows: Vec<Value> = sessions
            .iter()
            .map(|session| {
                json!({
                    "id": session.id,
                    "title": title(Path::new(&session.path)),
                    "cwd": session.cwd,
                    "createdAt": session.created_at,
                    "modifiedAt": session.modified_at,
                })
            })
            .collect();
        text::print_json(&json!({ "sessions": rows }));
    } else if sessions.is_empty() {
        eprintln!("No sessions yet.");
    } else {
        for session in &sessions {
            let title = title(Path::new(&session.path));
            text::print(&format!("{}  {title}\n", text::clean(&session.id)));
            let folder = format!("    {}\n", text::clean(&session.cwd));
            text::print(&ui::paint_if(ui::on_output(), Style::Dim, &folder));
        }
    }
    Ok(0)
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
        let older = list(&page, "messages").to_vec();
        let more = page["hasMore"] == true && !older.is_empty();
        messages.splice(0..0, older);
        if !more {
            return Ok(messages);
        }
    }
}

pub async fn show_session(options: &Options, id: &str) -> Result<u8, Failure> {
    let session = find_session(id).await?;
    let mut engine = Engine::start(options, &Session::Id(session.id.clone()), &[]).await?;
    let messages = messages(&mut engine).await?;
    engine.stop().await;
    if options.json {
        text::print_json(&json!({
            "id": session.id, "cwd": session.cwd, "messages": messages,
        }));
        return Ok(0);
    }
    for message in &messages {
        let who = match string(message, "role") {
            "user" => "You",
            "assistant" => "Evo",
            _ => continue,
        };
        let said = text::of_message(message);
        if !said.trim().is_empty() {
            text::print(&format!("{who}:\n{}\n\n", text::clean(said.trim())));
        }
        for call in list(message, "content") {
            if call["type"] == "toolCall" {
                text::print(&format!("· {}\n\n", text::short(string(call, "name"), 80)));
            }
        }
    }
    Ok(0)
}

// ── what the engine has ──────────────────────────────────────────────────────

pub async fn models(options: &Options) -> Result<u8, Failure> {
    let answer = ask(options, json!({ "type": "get_available_models" })).await?;
    if options.json {
        text::print_json(&answer);
        return Ok(0);
    }
    if list(&answer, "models").is_empty() {
        eprintln!("No models. {}.", crate::login::HOW_TO_CONNECT);
    }
    for model in list(&answer, "models") {
        let line = format!("{}/{}", string(model, "provider"), string(model, "id"));
        text::print(&format!("{}\n", text::clean(&line)));
    }
    Ok(0)
}

/// Whether a provider's models only make decisions (`modelKind` of its row).
pub fn cannot_chat(provider: &Value) -> bool {
    provider["modelKind"] == "decision"
}

pub async fn providers(options: &Options) -> Result<u8, Failure> {
    let answer = ask(options, json!({ "type": "get_providers" })).await?;
    let rows: Vec<Value> = list(&answer, "providers")
        .iter()
        .map(|provider| {
            json!({
                "id": provider["id"],
                "label": provider["label"],
                "connected": provider["connected"],
                "modelCount": provider["modelCount"],
                "modelKind": provider["modelKind"],
            })
        })
        .collect();
    if options.json {
        text::print_json(&json!({ "providers": rows }));
        return Ok(0);
    }
    for on in [true, false] {
        for provider in rows.iter().filter(|row| (row["connected"] == true) == on) {
            let mark = if on { "connected" } else { "-" };
            let line = format!(
                "{mark:<10} {:<24} {}{}",
                string(provider, "id"),
                string(provider, "label"),
                if cannot_chat(provider) {
                    " (decision models only)"
                } else {
                    ""
                }
            );
            text::print(&format!("{}\n", text::clean(&line)));
        }
    }
    Ok(0)
}

pub async fn tools(options: &Options) -> Result<u8, Failure> {
    let state = ask(options, json!({ "type": "get_state" })).await?;
    if options.json {
        text::print_json(&json!({ "tools": state["activeTools"] }));
        return Ok(0);
    }
    for tool in list(&state, "activeTools").iter().filter_map(Value::as_str) {
        text::print(&format!("{}\n", text::clean(tool)));
    }
    Ok(0)
}

/// The engine's own report of its prompt (`--debug-system-prompt`).
pub async fn prompt(options: &Options) -> Result<u8, Failure> {
    let engine = Engine::start(options, &Session::None, &["--debug-system-prompt"]).await?;
    let lines = engine.stop().await;
    let from = lines
        .iter()
        .position(|line| line.starts_with("=== --debug-system-prompt"))
        .ok_or_else(|| "the engine did not report its prompt".to_string())?;
    let end = lines[from..]
        .iter()
        .position(|line| line.starts_with("=== end --debug-system-prompt"))
        .map_or(lines.len(), |length| from + length + 1);
    let prompt = lines[from..end].join("\n");
    if options.json {
        text::print_json(&json!({ "prompt": prompt }));
    } else {
        text::print(&format!("{}\n", text::clean(&prompt)));
    }
    Ok(0)
}

/// `name  description` for each row.
fn print_rows(rows: &[Value], more: impl Fn(&Value) -> String) {
    for row in rows {
        let about = text::short(string(row, "description"), 100);
        let line = format!("{:<28} {}{about}\n", string(row, "name"), more(row));
        text::print(&text::clean(&line));
    }
}

/// `rows` with only `keys`: without the whole prompts.
fn only(rows: &[Value], keys: &[&str]) -> Vec<Value> {
    rows.iter()
        .map(|row| {
            let kept = keys.iter().map(|key| (key.to_string(), row[key].clone()));
            Value::Object(kept.collect())
        })
        .collect()
}

pub async fn agents(options: &Options) -> Result<u8, Failure> {
    let answer = ask(options, json!({ "type": "list_customizations" })).await?;
    let keys = [
        "name",
        "description",
        "tools",
        "model",
        "thinking",
        "maxTurns",
        "readOnly",
        "worktree",
        "scope",
        "path",
    ];
    let rows = only(list(&answer, "agents"), &keys);
    if options.json {
        text::print_json(&json!({ "agents": rows }));
    } else {
        print_rows(&rows, |row| match row["readOnly"] == true {
            true => "(read only) ".into(),
            false => String::new(),
        });
    }
    Ok(0)
}

pub async fn skills(options: &Options) -> Result<u8, Failure> {
    let answer = ask(options, json!({ "type": "list_customizations" })).await?;
    let keys = [
        "name",
        "kind",
        "description",
        "state",
        "argumentHint",
        "scope",
        "path",
    ];
    let mut rows = only(list(&answer, "skills"), &keys);
    rows.extend(only(list(&answer, "templates"), &keys));
    if options.json {
        text::print_json(&json!({ "skills": rows }));
        return Ok(0);
    }
    if rows.is_empty() {
        eprintln!("No skills here.");
    }
    print_rows(&rows, |row| match row["state"].as_str() {
        None | Some("on") => String::new(),
        Some(state) => format!("({state}) "),
    });
    Ok(0)
}

pub async fn hooks(options: &Options) -> Result<u8, Failure> {
    let answer = ask(options, json!({ "type": "list_hooks" })).await?;
    let mut entries = list(&answer, "entries").to_vec();
    for entry in &mut entries {
        // Often a token.
        if let Some(headers) = entry["handler"]["headers"].as_object_mut() {
            headers.values_mut().for_each(|value| *value = json!("…"));
        }
    }
    if options.json {
        text::print_json(&json!({
            "hooks": entries, "disabled": answer["disabled"], "problems": answer["problems"],
        }));
        return Ok(0);
    }
    if entries.is_empty() {
        eprintln!("No hooks here.");
    }
    if answer["disabled"] == true {
        eprintln!("All hooks are switched off.");
    }
    for entry in &entries {
        let handler = &entry["handler"];
        let what = handler["command"].as_str().or(handler["url"].as_str());
        let line = format!(
            "{:<18} {:<12} {:<8} {}\n",
            string(entry, "event"),
            entry["matcher"].as_str().unwrap_or("*"),
            string(entry, "source"),
            text::short(what.unwrap_or_default(), 100)
        );
        text::print(&text::clean(&line));
    }
    for problem in list(&answer, "problems").iter().filter_map(Value::as_str) {
        eprintln!("evo: {}", text::clean(problem));
    }
    Ok(0)
}

// ── doctor ───────────────────────────────────────────────────────────────────

/// `evo models --default`: the app's own setting.
pub async fn set_default_model(options: &Options, name: &str) -> Result<u8, Failure> {
    let mut engine = Engine::start(options, &Session::None, &[]).await?;
    let saved = engine.request_for_model("set_default_model", name).await;
    engine.stop().await;
    let saved = saved?;
    if options.json {
        text::print_json(&saved);
    } else {
        let name = format!(
            "{}/{}",
            string(&saved, "provider"),
            string(&saved, "modelId")
        );
        text::print(&format!("New sessions start with {}\n", text::clean(&name)));
    }
    Ok(0)
}

pub async fn doctor(options: &Options) -> Result<u8, Failure> {
    let mut checks: Vec<(&str, &str, String)> = Vec::new();
    let agent_dir = engine::agent_dir()?;
    checks.push(match settings::engine_args(&agent_dir) {
        Ok(_) => (
            "settings",
            "ok",
            format!("read from {}", agent_dir.display()),
        ),
        Err(error) => ("settings", "fail", error),
    });
    checks.push(match sessions().await {
        Ok(sessions) => ("sessions", "ok", format!("{} saved", sessions.len())),
        Err(error) => ("sessions", "warn", error.message()),
    });
    match Engine::start(options, &Session::None, &[]).await {
        Err(error) => checks.push(("engine", "fail", error.message())),
        Ok(mut engine) => {
            let state = engine.request(json!({ "type": "get_state" })).await;
            let no_model = engine.has_no_model();
            let unchosen = engine.unchosen_model(options).await;
            engine.stop().await;
            match state {
                Err(error) => checks.push(("engine", "fail", error)),
                Ok(state) => {
                    let count = list(&state, "activeTools").len();
                    let version = crate::cli::VERSION;
                    checks.push(("engine", "ok", format!("version {version}, {count} tools")));
                    checks.push(if no_model {
                        let how = format!("none connected. {}", crate::login::HOW_TO_CONNECT);
                        ("model", "fail", how)
                    } else if let Some(notice) = unchosen {
                        ("model", "warn", notice)
                    } else {
                        let name =
                            format!("{}/{}", string(&state, "provider"), string(&state, "model"));
                        ("model", "ok", format!("{name} (not called)"))
                    });
                }
            }
        }
    }
    if !options.no_mcp {
        let (status, detail) = crate::mcp::check(options).await?;
        checks.push(("connectors", status, detail));
    }
    let ok = checks.iter().all(|(_, status, _)| *status != "fail");
    if options.json {
        let checks: Vec<Value> = checks
            .iter()
            .map(|(name, status, detail)| {
                json!({ "name": name, "status": status, "detail": detail })
            })
            .collect();
        text::print_json(&json!({ "ok": ok, "checks": checks }));
    } else {
        for (name, status, detail) in &checks {
            let status = ui::status(status, 5);
            text::print(&format!("{status} {name:<10} {}\n", text::clean(detail)));
        }
    }
    Ok(if ok { 0 } else { EXIT_FAILED })
}
