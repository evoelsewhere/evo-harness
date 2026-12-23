//! What the app's Customize, Memory and Usage pages manage: memories,
//! instructions, language servers, skills, hooks, what was spent. The engine
//! saves; `evo` and the app see the same.

use std::path::Path;

use std::io::{IsTerminal, Read};
use std::time::Duration;

use serde_json::{json, Value};

use crate::cli::{InstructionsCommand, LspCommand, MemoryCommand, Options, Scope, UsageArgs};
use crate::dialog::Lines;
use crate::engine::{Engine, Session};
use crate::{session, text, ui, Failure};

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

async fn ask(options: &Options, command: Value) -> Result<Value, Failure> {
    let mut engine = Engine::start(options, &Session::None, &[]).await?;
    let answer = engine.request(command).await;
    engine.stop().await;
    Ok(answer?)
}

/// Say what was done, or `{ok, …}`.
fn done(options: &Options, message: &str, more: Value) -> Result<u8, Failure> {
    if options.json {
        let mut value = json!({ "ok": true });
        if let (Some(value), Value::Object(more)) = (value.as_object_mut(), more) {
            value.extend(more);
        }
        text::print_json(&value);
    } else {
        text::print(&format!("{}\n", text::clean(message)));
    }
    Ok(0)
}

fn row(name: &str, about: &str) {
    text::print(&text::clean(&format!(
        "{name:<28} {}\n",
        text::short(about, 100)
    )));
}

/// Whether a person who is there agrees to something that cannot be undone.
pub async fn agreed(options: &Options, force: bool, what: &str) -> Result<(), Failure> {
    if force {
        return Ok(());
    }
    if options.json || !(options.interactive || std::io::stdin().is_terminal()) {
        return Err(Failure::Usage(format!("{what} Use --force")));
    }
    eprint!("{what} This cannot be undone. (yes/no) ");
    let answer = Lines::read().next().await.unwrap_or_default();
    match answer.trim() {
        "y" | "yes" => Ok(()),
        _ => Err(Failure::Failed("nothing was changed".into())),
    }
}

/// All of standard input, for a text that is saved.
fn input() -> Result<String, Failure> {
    let mut input = std::io::stdin();
    if input.is_terminal() {
        eprintln!("Write the text. End with Ctrl+Z and Enter on Windows, Ctrl+D elsewhere.");
    }
    let mut bytes = Vec::new();
    input
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8(bytes)
        .map_err(|_| Failure::Usage("standard input is not UTF-8 text".into()))?;
    if text.trim().is_empty() {
        return Err(Failure::Usage("standard input has no text".into()));
    }
    Ok(text)
}

// ── memory ───────────────────────────────────────────────────────────────────

pub async fn memory(options: &Options, command: MemoryCommand) -> Result<u8, Failure> {
    let memories = json!({ "type": "list_memories" });
    match command {
        MemoryCommand::List => {
            let state = ask(options, memories).await?;
            if options.json {
                text::print_json(&state);
                return Ok(0);
            }
            if state["enabled"] == false {
                eprintln!("Memory is paused: evo memory on");
            }
            for scope in ["personal", "project"] {
                for topic in list(&state[scope], "items") {
                    let about = format!("({scope}) {}", string(topic, "description"));
                    row(string(topic, "name"), &about);
                }
            }
            if list(&state["personal"], "items").is_empty()
                && list(&state["project"], "items").is_empty()
            {
                eprintln!("No memories here.");
            }
            Ok(0)
        }
        MemoryCommand::Show { name } => {
            let state = ask(options, memories).await?;
            let topic = find_topic(&state, &name, None)?;
            if options.json {
                text::print_json(topic);
            } else {
                text::print(&format!(
                    "{}\n",
                    text::clean(string(topic, "content").trim_end())
                ));
            }
            Ok(0)
        }
        MemoryCommand::Add {
            name,
            about,
            scope,
            kind,
        } => {
            let content = input()?;
            let mut engine = Engine::start(options, &Session::None, &[]).await?;
            let saved = async {
                let state = engine.request(memories).await?;
                if find_topic(&state, &name, Some(scope)).is_ok() {
                    return Err(format!("there is a memory {name:?} already"));
                }
                let save = json!({ "type": "save_memory", "scope": scope.as_str(), "name": name,
                    "description": about, "kind": kind.as_str(), "content": content });
                engine.request(save).await
            }
            .await;
            engine.stop().await;
            saved?;
            done(options, &format!("Saved {name}"), json!({ "name": name }))
        }
        MemoryCommand::Forget { name, force } => {
            let state = ask(options, memories).await?;
            let topic = find_topic(&state, &name, None)?;
            agreed(options, force, &format!("Delete the memory {name}?")).await?;
            let delete = json!({ "type": "delete_memory", "scope": topic["scope"],
                "name": topic["name"] });
            ask(options, delete).await?;
            done(options, &format!("Forgot {name}"), json!({ "name": name }))
        }
        MemoryCommand::On | MemoryCommand::Off => {
            let on = matches!(command, MemoryCommand::On);
            ask(
                options,
                json!({ "type": "set_memory_enabled", "enabled": on }),
            )
            .await?;
            let word = if on { "on" } else { "paused" };
            done(
                options,
                &format!("Memory is {word}"),
                json!({ "enabled": on }),
            )
        }
        MemoryCommand::History => {
            let answer = ask(options, json!({ "type": "list_memory_changes" })).await?;
            if options.json {
                text::print_json(&answer);
                return Ok(0);
            }
            for change in list(&answer, "changes") {
                let undone = if change["undone"] == true {
                    ", undone"
                } else {
                    ""
                };
                let id = change["id"].as_i64().unwrap_or_default();
                let about = format!(
                    "{} by {}{undone}",
                    string(change, "action"),
                    string(change, "by")
                );
                row(&format!("{id:<6} {}", string(change, "name")), &about);
            }
            Ok(0)
        }
        MemoryCommand::Undo { change } => {
            ask(
                options,
                json!({ "type": "undo_memory_change", "change": change }),
            )
            .await?;
            done(
                options,
                &format!("Undid change {change}"),
                json!({ "change": change }),
            )
        }
    }
}

fn find_topic<'a>(state: &'a Value, name: &str, only: Option<Scope>) -> Result<&'a Value, Failure> {
    let scopes = match only {
        Some(scope) => vec![scope.as_str()],
        None => vec!["project", "personal"],
    };
    scopes
        .into_iter()
        .flat_map(|scope| list(&state[scope], "items"))
        .find(|topic| topic["name"] == name)
        .ok_or_else(|| Failure::Usage(format!("no memory {name:?}. `evo memory list` shows them")))
}

// ── instructions ─────────────────────────────────────────────────────────────

/// The instructions file for `scope`, when this folder has one.
fn there(state: &Value, scope: Scope) -> Result<&Value, Failure> {
    let file = &state[scope.as_str()];
    let folder = |file: &Value| {
        Path::new(string(file, "path"))
            .parent()
            .map(Path::to_path_buf)
    };
    // The agent's own folder under another name, which the engine takes for a
    // project: its file is the person's.
    let personal = scope == Scope::Project
        && matches!((folder(file), folder(&state["personal"])),
            (Some(a), Some(b)) if crate::engine::same_folder(&a, &b));
    let there = file.is_object() && !personal;
    there.then_some(file).ok_or_else(|| {
        Failure::Usage(format!(
            "this folder has no {} instructions",
            scope.as_str()
        ))
    })
}

pub async fn instructions(
    options: &Options,
    command: Option<InstructionsCommand>,
) -> Result<u8, Failure> {
    if let Some(InstructionsCommand::Save { scope }) = command {
        // In the agent's own folder both files are one: the person's.
        let state = ask(options, json!({ "type": "list_instructions" })).await?;
        there(&state, scope)?;
        let content = input()?;
        let save = json!({ "type": "save_instructions", "scope": scope.as_str(),
            "content": content });
        let state = ask(options, save).await?;
        let path = string(&state[scope.as_str()], "path");
        return done(options, &format!("Saved {path}"), json!({ "path": path }));
    }
    let state = ask(options, json!({ "type": "list_instructions" })).await?;
    if let Some(InstructionsCommand::Show { scope }) = command {
        let file = there(&state, scope)?;
        if options.json {
            text::print_json(file);
        } else if file["exists"] == true {
            text::print(&format!(
                "{}\n",
                text::clean(string(file, "content").trim_end())
            ));
        } else {
            eprintln!("None yet: {}", string(file, "path"));
        }
        return Ok(0);
    }
    if options.json {
        text::print_json(&state);
        return Ok(0);
    }
    for (scope, file) in [
        ("personal", &state["personal"]),
        ("project", &state["project"]),
    ] {
        if file.is_object() {
            let mark = if file["exists"] == true {
                ""
            } else {
                " (none yet)"
            };
            row(scope, &format!("{}{mark}", string(file, "path")));
        }
    }
    for file in list(&state, "parents") {
        row("folder above", string(file, "path"));
    }
    if state["trusted"] == false {
        eprintln!("This project is not trusted: its instructions are not used.");
    }
    Ok(0)
}

// ── language servers ─────────────────────────────────────────────────────────

pub async fn language_servers(options: &Options, command: LspCommand) -> Result<u8, Failure> {
    let (kind, id, on) = match command {
        LspCommand::List => {
            let state = ask(options, json!({ "type": "list_language_servers" })).await?;
            return show_servers(options, &state);
        }
        LspCommand::Install { server } => return install(options, &server).await,
        LspCommand::Uninstall { server } => ("uninstall_language_server", server, None),
        LspCommand::Enable { server } => ("set_language_server_enabled", server, Some(true)),
        LspCommand::Disable { server } => ("set_language_server_enabled", server, Some(false)),
    };
    ask(
        options,
        json!({ "type": kind, "server": id, "enabled": on }),
    )
    .await?;
    let word = match on {
        Some(true) => "is on",
        Some(false) => "is off",
        None => "was uninstalled",
    };
    done(options, &format!("{id} {word}"), json!({ "server": id }))
}

fn server<'a>(state: &'a Value, id: &str) -> Option<&'a Value> {
    list(state, "servers")
        .iter()
        .find(|server| server["id"] == id)
}

fn show_servers(options: &Options, state: &Value) -> Result<u8, Failure> {
    if options.json {
        text::print_json(state);
        return Ok(0);
    }
    // Those that are there first.
    for there in [true, false] {
        let rows = list(state, "servers").iter();
        for one in rows.filter(|one| one["installed"].is_null() != there) {
            let mark = match (there, one["enabled"] == false) {
                (_, true) => "off",
                (true, _) => "installed",
                (false, _) => "-",
            };
            let line = format!(
                "{mark:<10} {:<24} {}",
                string(one, "id"),
                string(one, "language")
            );
            text::print(&text::clean(&format!("{line}\n")));
        }
    }
    Ok(0)
}

/// The engine installs in the background and dies with `evo`: wait for it.
async fn install(options: &Options, id: &str) -> Result<u8, Failure> {
    let mut engine = Engine::start(options, &Session::None, &[]).await?;
    let installed = async {
        let mut command = json!({ "type": "install_language_server", "server": id });
        loop {
            let state = engine.request(command).await?;
            let one = server(&state, id).ok_or_else(|| format!("no language server {id:?}"))?;
            if one["installing"] != true {
                let problem = one["error"].as_str();
                return match (problem, one["installed"].is_null()) {
                    (None, false) => Ok(()),
                    (problem, _) => Err(problem.unwrap_or("it was not installed").to_string()),
                };
            }
            tokio::select! {
                () = tokio::time::sleep(Duration::from_millis(500)) => {}
                () = crate::pane::stopped() => return Err(crate::STOPPED.to_string()),
            }
            command = json!({ "type": "list_language_servers" });
        }
    };
    if !options.json {
        eprintln!("Installing {id}…");
    }
    let installed = installed.await;
    engine.stop().await;
    installed?;
    done(
        options,
        &format!("{id} is installed"),
        json!({ "server": id }),
    )
}

// ── skills and hooks ─────────────────────────────────────────────────────────

pub async fn switch_skill(options: &Options, name: &str, on: bool) -> Result<u8, Failure> {
    let state = if on { "on" } else { "off" };
    let mut engine = Engine::start(options, &Session::None, &[]).await?;
    let switched = async {
        let known = engine
            .request(json!({ "type": "list_customizations" }))
            .await?;
        if !list(&known, "skills")
            .iter()
            .any(|skill| skill["name"] == name)
        {
            return Err(format!("no skill {name:?}. `evo skills` lists them"));
        }
        let command = json!({ "type": "set_skill_override", "name": name, "state": state });
        engine.request(command).await
    }
    .await;
    engine.stop().await;
    switched?;
    done(
        options,
        &format!("{name} is {state}"),
        json!({ "name": name, "state": state }),
    )
}

pub async fn switch_hooks(options: &Options, on: bool) -> Result<u8, Failure> {
    ask(
        options,
        json!({ "type": "set_hooks_disabled", "disabled": !on }),
    )
    .await?;
    let word = if on { "on" } else { "off" };
    done(
        options,
        &format!("Hooks are {word}"),
        json!({ "enabled": on }),
    )
}

// ── usage ────────────────────────────────────────────────────────────────────

/// What Evo spent on this computer, the app and `evo` together, or with
/// `--limits` how much of a provider's plan is used.
pub async fn usage(options: &Options, args: UsageArgs) -> Result<u8, Failure> {
    if let Some(provider) = args.limits {
        let ask_for = json!({ "type": "get_provider_usage", "provider": provider });
        let usage = ask(options, ask_for).await?;
        if options.json {
            text::print_json(&usage);
        } else {
            text::print(&session::limit_rows(&usage));
        }
        return Ok(0);
    }
    let file = crate::engine::agent_dir()?.join("evo.db");
    let summary = if file.is_file() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_millis() as i64);
        let query = evo_store::usage::UsageQuery {
            from_ms: Some(now - i64::from(args.days) * 24 * 60 * 60 * 1000),
            ..Default::default()
        };
        let flags = evo_store::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
        let summary = evo_store::rusqlite::Connection::open_with_flags(&file, flags)
            .map_err(|error| error.to_string())
            .and_then(|db| {
                evo_store::usage::summary(&db, &query).map_err(|error| error.to_string())
            })
            .map_err(|error| format!("could not read what was used: {error}"))?;
        serde_json::to_value(summary).map_err(|error| error.to_string())?
    } else {
        json!({ "totals": {}, "byModel": [] })
    };
    if options.json {
        text::print_json(&summary);
        return Ok(0);
    }
    let line = |name: &str, used: &Value| {
        let number = |key: &str| used[key].as_f64().unwrap_or(0.0);
        let input = number("input") + number("cacheRead") + number("cacheWrite");
        text::print(&text::clean(&format!(
            "{name:<40} {:>8} in {:>8} out {:>10}\n",
            ui::count(input),
            ui::count(number("output")),
            format!("${:.4}", number("costUsd"))
        )));
    };
    line(&format!("Last {} days", args.days), &summary["totals"]);
    for model in list(&summary, "byModel") {
        let name = format!(
            "  {}/{}",
            string(model, "providerId"),
            string(model, "modelId")
        );
        line(&name, model);
    }
    Ok(0)
}
