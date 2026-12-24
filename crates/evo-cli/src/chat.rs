//! `evo`: a chat in the terminal.

use std::io::IsTerminal;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};

use crate::cli::{Approval, Options};
use crate::dialog::{self, Lines};
use crate::engine::{self, Engine};
use crate::fallback::{self, Backups};
use crate::turn::{self, Show};
use crate::ui::{self, Style};
use crate::{
    agents, images, info, login, pane, say, say_part, session, text, theme, worktree, Failure,
};

const HELP: [(&str, &str); 26] = [
    (
        "/model [name]",
        "use another model, or pick one from a list",
    ),
    (
        "/approval [mode]",
        "what runs without asking: ask, auto-edits or auto",
    ),
    ("/thinking [level]", "how much the model thinks"),
    ("/speed [mode]", "a faster or cheaper mode of the model"),
    ("/new", "start a new session"),
    ("/resume [id]", "go on with another session of this folder"),
    ("/rewind", "go on from before an earlier message"),
    ("/undo [force]", "put back the files the last turn changed"),
    ("/redo [force]", "change them again"),
    (
        "/btw <question>",
        "ask on the side, without adding to the conversation",
    ),
    ("/context", "what fills the conversation"),
    ("/usage", "how much of the provider's plan is used"),
    ("/memory", "what Evo remembers here"),
    ("/skills", "the skills, each a command too"),
    ("/agents", "the kinds of subagent"),
    (
        "/code-mode [on|off]",
        "let the agent call tools from a program",
    ),
    ("@file", "name a file; a picture is sent with the message"),
    (
        "/status",
        "model, approval, connectors and how full the conversation is",
    ),
    ("/mcp", "the connectors of this chat"),
    ("/tools", "the tools the agent has"),
    (
        "/login <provider>",
        "sign in to a provider with the browser",
    ),
    ("/compact", "shorten the conversation so far"),
    ("/theme [name]", "colours: auto, dark or light"),
    ("/quit", "leave (also Ctrl+D)"),
    ("Ctrl+C", "stop the reply"),
    ("other lines", "go to the agent, also with a /"),
];

/// More models than this are not listed at once.
const MAX_ROWS: usize = 30;

pub async fn chat(options: &Options) -> Result<u8, Failure> {
    if options.json || !(options.interactive || std::io::stdin().is_terminal()) {
        return Err(Failure::Usage(
            "a chat needs a terminal. For scripts use: evo run \"what to do\"".into(),
        ));
    }
    let (options, place) = worktree::enter(options)?;
    let done = talk(&options).await;
    if let Some(place) = place {
        place.leave().await;
    }
    done
}

async fn talk(options: &Options) -> Result<u8, Failure> {
    let mut options = options.clone();
    let mut lines = Lines::none();
    loop {
        let (used, session, id) = engine::pick_session(&options).await?;
        let mut engine = Engine::start_with_connectors(&used, &session, Vec::new()).await?;
        engine.backups = match Backups::chosen(&mut engine, &used).await {
            Ok(backups) => backups,
            Err(failure) => {
                engine.stop().await;
                return Err(failure);
            }
        };
        engine.send(agents::subscribe()).await?;
        let state = engine.request(json!({ "type": "get_state" })).await?;
        let done = converse(&used, &mut engine, &state, &mut lines).await;
        // The next session goes on as this one was.
        options.approval = engine.approval;
        engine.stop().await;
        let next = done?;
        if let Some(id) = id {
            let hint = format!("(session {id}; go on with: evo --resume {id})");
            say!("{}", ui::paint(Style::Dim, &hint));
        }
        (options.continue_last, options.fork) = (false, None);
        options.cwd = used.cwd;
        options.resume = match next {
            Next::Leave => return Ok(0),
            Next::New => None,
            Next::Session(id) => Some(id),
        };
    }
}

/// What comes after a session.
enum Next {
    Leave,
    New,
    Session(String),
}

/// `/resume`: another session, by its id or from a list of this folder's.
async fn other_session(
    engine: &mut Engine,
    folder: &Path,
    part: &str,
    lines: &mut Lines,
) -> Result<Option<String>, String> {
    if !part.is_empty() {
        let found = info::find_session(part).await.map_err(Failure::message)?;
        return Ok(Some(found.id));
    }
    let state = engine.request(json!({ "type": "get_state" })).await?;
    let mut sessions = info::sessions().await.map_err(Failure::message)?;
    sessions.retain(|session| {
        state["sessionId"] != session.id.as_str()
            && engine::same_folder(Path::new(&session.cwd), folder)
    });
    sessions.truncate(MAX_ROWS);
    if sessions.is_empty() {
        return Err("no other session in this folder".into());
    }
    let rows: Vec<String> = sessions
        .iter()
        .map(|session| {
            let title = info::title(Path::new(&session.path)).replace(" — ", " - ");
            let title = if title.is_empty() { "(empty)" } else { &title };
            format!("{title} — {}", session.id)
        })
        .collect();
    let pick = dialog::pick("Go on with which session?", &rows, lines).await;
    Ok(pick.map(|at| sessions.swap_remove(at).id))
}

async fn converse(
    options: &Options,
    engine: &mut Engine,
    state: &Value,
    lines: &mut Lines,
) -> Result<Next, Failure> {
    greet(options, engine, state)?;
    if let Some(notice) = engine.unchosen_model(options).await {
        ui::warn(&notice);
    }
    say!(
        "{}",
        ui::paint(Style::Dim, "/help for commands, /quit to leave")
    );

    let chat = pane::Chat {
        commands: commands(engine).await,
        files: Vec::new(),
    };
    // Standard input cannot even be asked what it is while a thread reads it
    // (on Windows that waits for the next line).
    let area = match lines {
        Lines::Typed(_) => None,
        _ => pane::open(Some(chat), true),
    };
    let work_dir = engine::work_dir(options)?;
    let folder = short_place(&work_dir, &place(options)?);
    lines.start();
    loop {
        if area.is_some() {
            show_footer(engine, &folder).await?;
            let work_dir = work_dir.clone();
            // One look at a time: in a large repository it takes a while.
            static LOOKING: AtomicBool = AtomicBool::new(false);
            if !LOOKING.swap(true, Ordering::Relaxed) {
                tokio::task::spawn_blocking(move || {
                    pane::files(files_of(&work_dir));
                    LOOKING.store(false, Ordering::Relaxed);
                });
            }
            pane::forget_stop().await;
        }
        ui::prompt();
        let line = wait_for_line(engine, lines).await?;
        let Some(line) = line else {
            say!();
            break;
        };
        let line = line.trim();
        if area.is_some() && !line.is_empty() && !line.starts_with("/approval ") {
            say_part!("{}", ui::mine(line));
        }
        let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        // The engine outlives a refused command, not an error of its own;
        // the next request tells them apart.
        let done = match command {
            // Go on with the reports of background agents.
            "" => match engine.agents.take_wake() {
                Some(wake) => take_turn(engine, wake, lines).await,
                None => continue,
            },
            "/quit" | "/exit" => break,
            "/new" | "/clear" => return Ok(Next::New),
            "/resume" => match other_session(engine, &work_dir, rest, lines).await {
                Ok(Some(id)) => return Ok(Next::Session(id)),
                Ok(None) => Ok(()),
                Err(error) => Err(error),
            },
            "/undo" | "/redo" if matches!(rest, "" | "force") => {
                session::undo(engine, rest == "force", command == "/redo", lines).await
            }
            "/rewind" => session::rewind(engine, lines).await,
            "/btw" => session::aside(engine, rest).await,
            "/context" => session::context(engine).await,
            "/usage" => session::limits(engine).await,
            "/speed" => session::speed(engine, rest, lines).await,
            "/code-mode" => session::code_mode(engine, rest).await,
            "/memory" | "/skills" | "/agents" => customizations(engine, command).await,
            "/help" => {
                help();
                Ok(())
            }
            "/model" => set_model(engine, rest, lines).await,
            "/approval" => set_approval(engine, rest, lines).await,
            "/thinking" => set_thinking(engine, rest, lines).await,
            "/status" => show_status(options, engine).await,
            "/mcp" => {
                show_connectors(engine);
                Ok(())
            }
            "/tools" => show_tools(engine).await,
            "/theme" => set_theme(rest),
            "/login" => login::in_chat(engine, rest).await,
            "/compact" => take_turn(engine, json!({ "type": "compact" }), lines).await,
            _ => match images::prompt(engine, line, &work_dir, &[]).await {
                Ok(prompt) => take_turn(engine, prompt, lines).await,
                Err(error) => Err(error),
            },
        };
        if let Err(error) = done {
            ui::error(&error);
            // Leave when the engine itself is gone.
            engine.request(json!({ "type": "ping" })).await?;
        }
    }
    Ok(Next::Leave)
}

/// `/memory`, `/skills`, `/agents`: names and what they are for.
async fn customizations(engine: &mut Engine, command: &str) -> Result<(), String> {
    let (ask, keys): (&str, &[&str]) = match command {
        "/memory" => ("list_memories", &["/personal/items", "/project/items"]),
        "/skills" => ("list_customizations", &["/skills"]),
        _ => ("list_customizations", &["/agents"]),
    };
    let answer = engine.request(json!({ "type": ask })).await?;
    let rows: Vec<(String, String)> = keys
        .iter()
        .filter_map(|key| answer.pointer(key)?.as_array())
        .flatten()
        .map(|row| {
            let about = row["description"].as_str().unwrap_or_default();
            let off = row["state"].as_str().is_some_and(|state| state != "on");
            let mark = if off { "(off) " } else { "" };
            let name = text::clean(word(&row["name"]));
            (name, format!("{mark}{}", text::short(about, 100)))
        })
        .collect();
    if rows.is_empty() {
        say!("None here.");
    }
    let rows: Vec<(&str, String)> = rows
        .iter()
        .map(|(name, about)| (name.as_str(), about.clone()))
        .collect();
    print_rows(&rows);
    Ok(())
}

/// What `/` offers: the chat's own commands, then the skills.
async fn commands(engine: &mut Engine) -> Vec<(String, String)> {
    let own = HELP.iter().filter(|(name, _)| name.starts_with('/'));
    let mut all: Vec<(String, String)> = own
        .map(|(name, does)| (first_word(name).to_string(), does.to_string()))
        .collect();
    let list = json!({ "type": "list_customizations" });
    let answer = engine.request(list).await.unwrap_or_default();
    for kind in ["skills", "templates"] {
        for skill in answer[kind].as_array().into_iter().flatten() {
            let on = skill["state"].as_str().is_none_or(|state| state == "on");
            let name = format!("/{}", text::clean(word(&skill["name"])));
            if on && all.iter().all(|(known, _)| *known != name) {
                let about = skill["description"].as_str().unwrap_or_default();
                all.push((name, text::short(about, 200)));
            }
        }
    }
    all
}

fn first_word(text: &str) -> &str {
    text.split(' ').next().unwrap_or(text)
}

/// The files `@` offers: what Git knows and does not ignore, or else what is
/// near.
fn files_of(folder: &Path) -> Vec<String> {
    const MOST: usize = 20_000;
    let mut git = std::process::Command::new("git");
    git.args([
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ])
    .current_dir(folder)
    .stdin(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    // A repository of the whole home folder is not this project's.
    if engine::home_repository(folder).is_none() {
        if let Some(git) = git.output().ok().filter(|git| git.status.success()) {
            let names = String::from_utf8_lossy(&git.stdout);
            let names = names.split('\0').filter(|name| !name.is_empty());
            return names.take(MOST).map(text::clean).collect();
        }
    }
    let mut files = Vec::new();
    let mut folders = std::collections::VecDeque::from([(folder.to_path_buf(), String::new(), 0)]);
    while let Some((folder, before, depth)) = folders.pop_front() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = entry.file_type();
            let skipped = name.starts_with('.') || matches!(&*name, "node_modules" | "target");
            if kind.as_ref().is_ok_and(|kind| kind.is_file()) {
                files.push(text::clean(&format!("{before}{name}")));
            } else if kind.is_ok_and(|kind| kind.is_dir()) && !skipped && depth < 4 {
                folders.push_back((entry.path(), format!("{before}{name}/"), depth + 1));
            }
            if files.len() >= 2_000 {
                return files;
            }
        }
    }
    files
}

/// `shop (main)`: the folder's name and its branch.
fn short_place(folder: &Path, place: &str) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    let branch = place.rfind(" (").map_or("", |at| &place[at..]);
    format!("{}{branch}", name.to_string_lossy())
}

/// Under the input box: the model, how full the conversation is, the folder.
async fn show_footer(engine: &mut Engine, folder: &str) -> Result<(), String> {
    let state = engine.request(json!({ "type": "get_state" })).await?;
    let mut parts = Vec::new();
    if !engine.has_no_model() {
        parts.push(word(&state["model"]).to_string());
    }
    if let Some(level) = state["thinkingLevel"]
        .as_str()
        .filter(|level| *level != "off")
    {
        parts.push(level.to_string());
    }
    if let Some(percent) = state["context"]["percent"].as_f64() {
        parts.push(format!("{percent:.0}% full"));
    }
    parts.push(folder.to_string());
    pane::footer(text::clean(&parts.join(" · ")), engine.approval.as_str());
    Ok(())
}

fn set_theme(name: &str) -> Result<(), String> {
    if name.is_empty() {
        say!(
            "{} (choose one: /theme {})",
            theme::chosen(),
            theme::NAMES.join(" | ")
        );
        return Ok(());
    }
    if !theme::choose(name) {
        return Err(format!("choose {}", theme::NAMES.join(", ")));
    }
    theme::save(&engine::agent_dir()?)?;
    ui::done(&format!("Theme: {name}"));
    Ok(())
}

/// The person's next line; `None` to leave. Background agents work on
/// meanwhile: their questions are asked, and an end is told.
async fn wait_for_line(engine: &mut Engine, lines: &mut Lines) -> Result<Option<String>, String> {
    let mut told = false;
    loop {
        let message = tokio::select! {
            line = lines.next() => return Ok(line),
            () = pane::stopped() => return Ok(None),
            message = engine.next() => message?,
        };
        turn::between_turns(engine, &message, lines).await?;
        if matches!(
            message["type"].as_str(),
            Some("ui_dialog_request" | "external_tool_request")
        ) {
            ui::prompt();
        }
        if engine.agents.reports() > 0 && !std::mem::replace(&mut told, true) {
            say!("\n(a background agent is done: Enter goes on with its report)");
            ui::prompt();
        }
    }
}

async fn take_turn(engine: &mut Engine, command: Value, lines: &mut Lines) -> Result<(), String> {
    let turn = turn::run(engine, command, Some(lines), Show::Stream).await?;
    match turn.outcome.as_str() {
        "completed" => Ok(()),
        "compacted" => {
            say!("(conversation compacted)");
            Ok(())
        }
        "declined" => {
            say!("(nothing to compact yet)");
            Ok(())
        }
        "aborted" => {
            say!("(stopped)");
            Ok(())
        }
        outcome => {
            let error = turn
                .error
                .unwrap_or_else(|| format!("the turn ended: {outcome}"));
            if !fallback::is_limited(&error) {
                return Err(error);
            }
            ui::error(&error);
            ui::warn(fallback::HOW_TO_GO_ON);
            Ok(())
        }
    }
}

async fn set_model(engine: &mut Engine, name: &str, lines: &mut Lines) -> Result<(), String> {
    let mut chosen = name.to_string();
    let known = match name {
        "" => Err("which model? evo models lists them".to_string()),
        name => engine.request_for_model("set_model", name).await,
    };
    if let Err(error) = known {
        // Part of a name, or none: offer those that fit.
        let answer = engine
            .request(json!({ "type": "get_available_models" }))
            .await?;
        let models = answer["models"].as_array().into_iter().flatten();
        let part = name.to_lowercase();
        let found: Vec<String> = models
            .map(|model| format!("{}/{}", word(&model["provider"]), word(&model["id"])))
            .filter(|model| model.to_lowercase().contains(&part))
            .collect();
        if found.is_empty() {
            return Err(error);
        }
        if found.len() > MAX_ROWS {
            return Err(format!(
                "{} models fit. Type a part of the name: /model deepseek",
                found.len()
            ));
        }
        let Some(pick) = dialog::pick("Which model?", &found, lines).await else {
            return Ok(());
        };
        chosen.clone_from(&found[pick]);
        engine.request_for_model("set_model", &chosen).await?;
    }
    ui::done(&format!("Model: {chosen}"));
    Ok(())
}

async fn set_approval(engine: &mut Engine, mode: &str, lines: &mut Lines) -> Result<(), String> {
    let modes = <Approval as clap::ValueEnum>::value_variants();
    let approval = if mode.is_empty() {
        let rows: Vec<String> = modes
            .iter()
            .map(|mode| format!("{} — {}", mode.as_str(), meaning(*mode)))
            .collect();
        match dialog::pick("What may run without asking?", &rows, lines).await {
            Some(pick) => modes[pick],
            None => return Ok(()),
        }
    } else {
        <Approval as clap::ValueEnum>::from_str(mode, false)
            .map_err(|_| "choose ask, auto-edits or auto")?
    };
    let mode = approval.as_str();
    engine
        .request(json!({ "type": "set_approval_mode", "mode": mode }))
        .await?;
    engine.approval = approval;
    ui::done(&format!("Approval: {mode}"));
    Ok(())
}

fn meaning(approval: Approval) -> &'static str {
    match approval {
        Approval::Ask => "asks before edits and commands",
        Approval::AutoEdits => "edits files, asks before commands",
        Approval::Auto => "runs everything without asking",
    }
}

async fn set_thinking(engine: &mut Engine, level: &str, lines: &mut Lines) -> Result<(), String> {
    let mut level = level.to_string();
    if level.is_empty() {
        let answer = engine
            .request(json!({ "type": "get_available_thinking_levels" }))
            .await?;
        let levels: Vec<String> = words(&answer["levels"])
            .iter()
            .map(|l| l.to_string())
            .collect();
        if levels.is_empty() {
            return Err("this model has no thinking levels".into());
        }
        match dialog::pick("How much may the model think?", &levels, lines).await {
            Some(pick) => level.clone_from(&levels[pick]),
            None => return Ok(()),
        }
    }
    engine
        .request(json!({ "type": "set_thinking_level", "level": level }))
        .await?;
    ui::done(&format!("Thinking: {level}"));
    Ok(())
}

/// The first lines of a chat.
fn greet(options: &Options, engine: &Engine, state: &Value) -> Result<(), Failure> {
    let model = if engine.has_no_model() {
        "none connected (evo login, or the Evo app: Settings → Providers)".to_string()
    } else {
        format!("{}/{}", word(&state["provider"]), word(&state["model"]))
    };
    if !ui::on() {
        let model = text::clean(&model);
        say!("Evo · {model} · approval: {}", options.approval.as_str());
        return Ok(());
    }
    let mut rows = vec![("model", model), ("folder", place(options)?)];
    rows.push(("approval", approval_row(engine.approval)));
    if let Some(connectors) = connectors_row(engine) {
        rows.push(("connectors", connectors));
    }
    say_part!("\n{}", ui::boxed("Evo", &rows));
    Ok(())
}

fn approval_row(approval: Approval) -> String {
    format!("{} — {}", approval.as_str(), meaning(approval))
}

/// The folder, and the branch it is on.
fn place(options: &Options) -> Result<String, Failure> {
    let folder = engine::work_dir(options)?;
    let mut shown = folder.display().to_string();
    // The end says more than the start.
    let count = shown.chars().count();
    if count > 60 {
        shown = format!("…{}", shown.chars().skip(count - 59).collect::<String>());
    }
    let git = std::process::Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&folder)
        .stderr(std::process::Stdio::null())
        .output();
    let branch = git.map(|git| String::from_utf8_lossy(&git.stdout).trim().to_string());
    if let Some(branch) = branch.ok().filter(|branch| !branch.is_empty()) {
        shown.push_str(&format!(" ({branch})"));
    }
    Ok(shown)
}

fn connectors_row(engine: &Engine) -> Option<String> {
    let connected = engine.connectors.as_ref()?.connected();
    let names: Vec<String> = connected
        .iter()
        .map(|(name, tools)| format!("{name} ({tools} tools)"))
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

async fn show_status(options: &Options, engine: &mut Engine) -> Result<(), String> {
    let state = engine.request(json!({ "type": "get_state" })).await?;
    let number = |value: &Value| value.as_f64().unwrap_or(0.0);
    let context = &state["context"];
    let mut rows = vec![
        (
            "model",
            format!("{}/{}", word(&state["provider"]), word(&state["model"])),
        ),
        ("thinking", word(&state["thinkingLevel"]).to_string()),
        ("approval", approval_row(engine.approval)),
        ("folder", place(options).map_err(Failure::message)?),
        (
            "context",
            format!(
                "{} of {} tokens ({:.1}%)",
                ui::count(number(&context["tokens"])),
                ui::count(number(&context["window"])),
                number(&context["percent"])
            ),
        ),
    ];
    if let Some(connectors) = connectors_row(engine) {
        rows.push(("connectors", connectors));
    }
    print_rows(&rows);
    Ok(())
}

fn show_connectors(engine: &Engine) {
    match connectors_row(engine) {
        Some(connectors) => say!("{connectors}"),
        None => say!("No connectors. Add one with: evo mcp add <name> <URL or command>"),
    }
}

fn help() {
    let rows: Vec<(&str, String)> = HELP
        .iter()
        .map(|(name, does)| (*name, does.to_string()))
        .collect();
    print_rows(&rows);
}

fn print_rows(rows: &[(&str, String)]) {
    let widest = rows.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    for (name, value) in rows {
        let name = ui::paint(Style::Accent, &format!("{name:<widest$}"));
        say!("  {name}  {}", text::clean(value));
    }
}

async fn show_tools(engine: &mut Engine) -> Result<(), String> {
    let state = engine.request(json!({ "type": "get_state" })).await?;
    say!("{}", text::clean(&words(&state["activeTools"]).join(", ")));
    Ok(())
}

fn word(value: &Value) -> &str {
    value.as_str().unwrap_or("?")
}

fn words(list: &Value) -> Vec<&str> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(Value::as_str).collect()
}
