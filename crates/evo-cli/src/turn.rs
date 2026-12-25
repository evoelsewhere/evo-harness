//! One turn: from a prompt to the engine's `agent_settled`.

use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::agents::{self, MAX_WAKES};
use crate::cli::{Approval, Options};
use crate::connectors::{self, Call};
use crate::dialog::{self, Lines};
use crate::engine::{self, Engine};
use crate::fallback::{self, Backups};
use crate::markdown::{self, Markdown};
use crate::ui::{self, Style};
use crate::{
    images, login, pane, say, say_part, text, worktree, Failure, EXIT_FAILED, EXIT_REFUSED,
    EXIT_STOPPED,
};

pub struct Turn {
    /// completed · failed · aborted · suspended; of a `compact`: compacted ·
    /// declined
    pub outcome: String,
    pub reply: String,
    pub error: Option<String>,
    /// The tools that were refused because nobody could be asked.
    pub refused: Vec<String>,
    /// What the turn used, as the engine counts it.
    pub usage: Value,
    /// The models that ran out of usage, each with the one that took over.
    pub switched: Vec<(String, String)>,
}

/// What to show while a turn runs.
#[derive(Clone, Copy, PartialEq)]
pub enum Show {
    /// The reply as it is written, on standard output, and progress.
    Stream,
    /// Only progress, on standard error.
    Progress,
    Nothing,
}

/// Shows the engine's messages and answers its questions.
struct Watch<'a> {
    lines: Option<&'a mut Lines>,
    show: Show,
    refused: Vec<String>,
    stopping: bool,
    /// The turn was ended here because the model's usage is used up.
    gave_up: bool,
    line_open: bool,
    look: Look,
}

/// What a terminal shows beyond the plain lines (FR-23, FR-24).
#[derive(Default)]
struct Look {
    /// The reply so far, when standard output takes styles.
    markdown: Option<Markdown>,
    since: Option<Instant>,
    /// Whether the last thing shown was part of the reply.
    in_text: bool,
    /// The arguments of the calls that have not ended.
    calls: HashMap<String, Value>,
    /// The calls whose change a question showed already.
    seen: HashSet<String>,
    /// Calls run side by side now: a result says whose it is.
    several: bool,
}

/// So many lines of a change are shown in a question, and after a call.
const PREVIEW_LINES: usize = 40;
const RESULT_LINES: usize = 5;
/// So much of a line that is still written is shown.
const PREVIEW_ROWS: usize = 6;

/// Run `command` (`prompt` or `compact`) to its end. `lines` is the person
/// who answers the engine's questions; without one they are refused.
pub async fn run(
    engine: &mut Engine,
    command: Value,
    lines: Option<&mut Lines>,
    show: Show,
) -> Result<Turn, String> {
    let mut watch = Watch::new(lines, show);
    watch.finish(engine, command).await
}

/// Handle a message that came between turns.
pub async fn between_turns(
    engine: &mut Engine,
    message: &Value,
    lines: &mut Lines,
) -> Result<(), String> {
    let mut watch = Watch::new(Some(lines), Show::Nothing);
    watch.handle(engine, message).await
}

/// Run `prompt`, wait for the agents it left working in the background, and
/// let the session read their reports. The last turn, with what all used.
async fn run_all(
    engine: &mut Engine,
    prompt: Value,
    lines: Option<&mut Lines>,
    show: Show,
) -> Result<Turn, String> {
    let mut watch = Watch::new(lines, show);
    let mut turn = watch.finish(engine, prompt).await?;
    for _ in 0..MAX_WAKES {
        if turn.outcome != "completed" || !watch.reports(engine).await? {
            break;
        }
        let Some(wake) = engine.agents.take_wake() else {
            break;
        };
        let before = turn;
        turn = watch.finish(engine, wake).await?;
        turn.refused.splice(0..0, before.refused);
        turn.switched.splice(0..0, before.switched);
        add_usage(&mut turn.usage, &before.usage);
    }
    if turn.outcome == "completed" {
        // Past the limit agents still finish their work.
        watch.wait_for_agents(engine).await?;
    }
    watch.end_line();
    if watch.stopping {
        turn.outcome = "aborted".into();
    }
    // Refused while no turn ran.
    turn.refused.append(&mut watch.refused);
    if show != Show::Nothing {
        let (left, unread) = (engine.agents.at_work(), engine.agents.reports());
        if left > 0 {
            ui::warn(&format!(
                "{left} background agent(s) had not finished and were stopped"
            ));
        }
        if unread > 0 {
            ui::warn(&format!(
                "{unread} reports were not read: too many in a row. Resume the session to go on"
            ));
        }
    }
    Ok(turn)
}

/// Add the numbers of `more` to `usage`.
fn add_usage(usage: &mut Value, more: &Value) {
    let (Some(usage), Some(more)) = (usage.as_object_mut(), more.as_object()) else {
        return;
    };
    for (key, more) in more {
        let sum = match (usage.get(key), more) {
            (Some(Value::Number(a)), Value::Number(b)) => match (a.as_u64(), b.as_u64()) {
                (Some(a), Some(b)) => json!(a + b),
                _ => json!(a.as_f64().unwrap_or(0.0) + b.as_f64().unwrap_or(0.0)),
            },
            _ => continue,
        };
        usage.insert(key.clone(), sum);
    }
}

impl<'a> Watch<'a> {
    fn new(lines: Option<&'a mut Lines>, show: Show) -> Self {
        Watch {
            lines,
            show,
            refused: Vec::new(),
            stopping: false,
            gave_up: false,
            line_open: false,
            look: Look {
                markdown: (show == Show::Stream && ui::on_output()).then(Markdown::default),
                ..Look::default()
            },
        }
    }

    /// The engine's next message; `None` after a Ctrl+C.
    async fn next(&mut self, engine: &mut Engine) -> Result<Option<Value>, String> {
        tokio::select! {
            message = engine.next() => message.map(Some),
            line = pane::steered() => {
                // The agent reads it before its next step.
                self.end_line();
                say_part!("{}", ui::mine(&line));
                let steer = json!({ "type": "queue_message", "message": line,
                    "deliverAs": "steer" });
                engine.send(steer).await?;
                Ok(None)
            }
            () = pane::stopped() => {
                self.stop_or_leave(engine).await?;
                Ok(None)
            }
        }
    }

    /// Whether the progress has its terminal look.
    fn styled(&self) -> bool {
        self.show != Show::Nothing && ui::on()
    }

    fn doing(&mut self, what: &str) {
        if self.styled() {
            pane::activity(Some(what));
        }
    }

    /// Print a piece of the reply; an empty line sets it apart from progress.
    fn show_reply(&mut self, shown: &str) {
        if shown.trim().is_empty() && !self.look.in_text {
            return;
        }
        if !std::mem::replace(&mut self.look.in_text, true) && ui::on() {
            say!();
        }
        text::print(shown);
    }

    /// A tool starts: `● Read cart.py`.
    fn show_call(&mut self, message: &Value) {
        let (name, args) = (
            message["toolName"].as_str().unwrap_or("tool"),
            &message["args"],
        );
        let (label, subject) = call_title(name, args);
        self.doing(&format!("{label} {subject}"));
        self.look.in_text = false;
        // Calls that run side by side stay together.
        if self.look.calls.is_empty() {
            say!();
        }
        let room = ui::width().saturating_sub(label.chars().count() + 3);
        say!(
            "{} {} {}",
            ui::paint(Style::Accent, "●"),
            ui::paint(Style::Bold, &label),
            ui::fit(&subject, room)
        );
        let id = message["toolCallId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        self.look.several |= !self.look.calls.is_empty();
        self.look.calls.insert(id, args.clone());
    }

    /// A tool ended: a few lines of what came out.
    fn show_result(&mut self, message: &Value) {
        let id = message["toolCallId"].as_str().unwrap_or_default();
        let name = message["toolName"].as_str().unwrap_or("tool");
        let args = self.look.calls.remove(id).unwrap_or_default();
        let several = self.look.several;
        self.look.several &= !self.look.calls.is_empty();
        self.doing("Thinking");
        if several {
            let (label, subject) = call_title(name, &args);
            let whose = ui::fit(&format!("{label} {subject}"), ui::width() - 4);
            say!("{}", ui::paint(Style::Dim, &format!("  {whose}")));
        }
        let result = &message["result"];
        let output = text::clean(&text::of_message(result));
        let failed = message["isError"] == true;
        let output = output.strip_prefix("tool error: ").unwrap_or(&output);
        if let (false, Some(diff)) = (failed, result["details"]["diff"].as_str()) {
            if !self.look.seen.remove(id) {
                say_part!("{}", ui::diff(&first_lines(diff, PREVIEW_LINES), "    "));
            }
            return;
        }
        if let (false, "update_todos", Some(todos)) =
            (failed, name, result["details"]["todos"].as_array())
        {
            say_part!("{}", markdown::todos(todos));
            return;
        }
        let lines: Vec<&str> = output
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        let command = matches!(name, "bash" | "powershell");
        let style = if failed { Style::Bad } else { Style::Dim };
        if lines.len() > 1 {
            let (label, subject) = call_title(name, &args);
            pane::keep_output(ui::fit(&format!("{label} {subject}"), ui::width()), output);
        }
        let all = if pane::has_keyboard() {
            " (ctrl+o shows all)"
        } else {
            ""
        };
        // What a command says last matters most; of a file, only its length.
        let shown: Vec<String> = if (command || failed) && !lines.is_empty() {
            let skipped = lines.len().saturating_sub(RESULT_LINES);
            let above = (skipped > 0).then(|| format!("… {skipped} more lines{all}"));
            let last = lines[skipped..].iter().map(|line| line.to_string());
            above.into_iter().chain(last).collect()
        } else if lines.len() > 1 {
            vec![format!("{} lines{all}", lines.len())]
        } else {
            lines.iter().map(|line| line.to_string()).collect()
        };
        let room = ui::width().saturating_sub(4);
        for (at, line) in shown.iter().enumerate() {
            let mark = if at == 0 { "  └ " } else { "    " };
            let line = ui::fit_spaced(line, room);
            say!("{}{}", ui::paint(Style::Dim, mark), ui::paint(style, &line));
        }
    }

    /// Under a reply: how long it took, what it used and what it changed.
    fn show_end(&mut self, message: &Value) {
        let used = &message["turn"];
        let number = |key: &str| used[key].as_f64().unwrap_or(0.0);
        let mut parts = Vec::new();
        if let Some(since) = self.look.since {
            parts.push(ui::seconds(since.elapsed()));
        }
        let input = number("input") + number("cacheRead") + number("cacheWrite");
        if input > 0.0 {
            parts.push(format!("{} in", ui::count(input)));
            parts.push(format!("{} out", ui::count(number("output"))));
        }
        let cost = number("costUsd") + number("childCostUsd");
        if cost > 0.0 {
            parts.push(format!("${cost:.4}"));
        }
        let files = message["checkpoint"]["files"].as_array();
        if let Some(files) = files.filter(|files| !files.is_empty()) {
            let sum = |key: &str| {
                files
                    .iter()
                    .filter_map(|file| file[key].as_u64())
                    .sum::<u64>()
            };
            let word = if files.len() == 1 { "file" } else { "files" };
            parts.push(format!(
                "{} {word} changed (+{} −{})",
                files.len(),
                sum("added"),
                sum("removed")
            ));
        }
        say!("\n{}", ui::paint(Style::Dim, &parts.join(" · ")));
    }

    /// Run a turn to its end, on the next model whenever one's usage is used
    /// up (FR-40).
    async fn finish(&mut self, engine: &mut Engine, command: Value) -> Result<Turn, String> {
        let mut turn = self.turn(engine, command.clone()).await?;
        loop {
            let limited = std::mem::take(&mut self.gave_up)
                || turn.outcome == "failed"
                    && turn.error.as_deref().is_some_and(fallback::is_limited);
            if !limited || self.stopping || turn.outcome == "completed" {
                return Ok(turn);
            }
            let Some((from, to)) = fallback::switch(engine).await? else {
                return Ok(turn);
            };
            if self.show != Show::Nothing {
                ui::warn(&format!("{from} is out of usage. {to} takes over"));
            }
            let next = if command["type"] == "prompt" {
                json!({ "type": "prompt", "message": fallback::TAKE_OVER })
            } else {
                command.clone()
            };
            let before = turn;
            turn = self.turn(engine, next).await?;
            turn.refused.splice(0..0, before.refused);
            turn.switched = before.switched;
            turn.switched.push((from, to));
            add_usage(&mut turn.usage, &before.usage);
        }
    }

    async fn turn(&mut self, engine: &mut Engine, command: Value) -> Result<Turn, String> {
        let mut id = engine.send(command.clone()).await?;
        let mut again = 0;
        self.look.since = Some(Instant::now());
        self.look.in_text = false;
        self.doing("Thinking");
        loop {
            let Some(message) = self.next(engine).await? else {
                continue;
            };
            if message["type"] == "response" && message["id"] == id.as_str() {
                if engine::still_ending(&message) && again < engine::SEND_AGAIN && !self.stopping {
                    again += 1;
                    tokio::time::sleep(engine::SEND_PAUSE).await;
                    id = engine.send(command.clone()).await?;
                } else {
                    engine::answer(message)?;
                }
            } else if message["type"] == "agent_settled" {
                self.end_line();
                pane::activity(None);
                let told = message["compact"] != true && message["outcome"] != "aborted";
                if self.styled() && told {
                    self.show_end(&message);
                }
                engine.agents.turn_ended();
                let string = |key: &str| message[key].as_str().map(str::to_string);
                return Ok(Turn {
                    outcome: string("outcome").unwrap_or_else(|| "failed".into()),
                    reply: string("finalText").unwrap_or_default(),
                    error: string("error").map(|error| text::plain_error(&error)),
                    refused: std::mem::take(&mut self.refused),
                    usage: message["turn"].clone(),
                    switched: Vec::new(),
                });
            } else {
                self.handle(engine, &message).await?;
            }
        }
    }

    /// Wait until no agent works in the background; whether reports wait to
    /// be read. Quiet for a moment first: a report comes just after its
    /// agent's end, and several should be read in one turn.
    async fn reports(&mut self, engine: &mut Engine) -> Result<bool, String> {
        const QUIET: std::time::Duration = std::time::Duration::from_secs(2);
        let mut said = false;
        while engine.agents.any_background() && !self.stopping {
            match tokio::time::timeout(QUIET, self.next(engine)).await {
                Ok(message) => {
                    if let Some(message) = message? {
                        self.handle(engine, &message).await?;
                    }
                }
                Err(_) if engine.agents.reports() > 0 => return Ok(true),
                Err(_) if engine.agents.at_work() == 0 => return Ok(false),
                Err(_) => {
                    if self.show != Show::Nothing && !std::mem::replace(&mut said, true) {
                        let count = engine.agents.at_work();
                        self.end_line();
                        say!("· waiting for {count} background agent(s)");
                        self.doing("Waiting for background agents");
                    }
                }
            }
        }
        Ok(false)
    }

    /// Wait until no agent works in the background, and for its report.
    async fn wait_for_agents(&mut self, engine: &mut Engine) -> Result<(), String> {
        let mut waited = false;
        while !self.stopping && (engine.agents.at_work() > 0 || waited) {
            waited = engine.agents.at_work() > 0;
            let quiet = std::time::Duration::from_secs(2);
            if let Ok(message) = tokio::time::timeout(quiet, self.next(engine)).await {
                if let Some(message) = message? {
                    self.handle(engine, &message).await?;
                    waited = true;
                }
            }
        }
        Ok(())
    }

    async fn handle(&mut self, engine: &mut Engine, message: &Value) -> Result<(), String> {
        let progress = self.show != Show::Nothing;
        if let Some(line) = engine.agents.observe(message) {
            // In a terminal the reply goes on below: its line stays open.
            if self.look.markdown.is_none() && progress {
                self.end_line();
            }
            if progress {
                say!("{}", ui::paint(Style::Dim, &line));
            }
        }
        match message["type"].as_str().unwrap_or_default() {
            "message_update"
                if message["eventType"] == "text_delta" && self.show == Show::Stream =>
            {
                let delta = text::clean(message["delta"].as_str().unwrap_or_default());
                if let Some(markdown) = &mut self.look.markdown {
                    let shown = markdown.push(&delta);
                    let open = markdown.preview(PREVIEW_ROWS);
                    pane::live(Vec::new());
                    if !shown.is_empty() {
                        self.show_reply(&shown);
                    }
                    pane::live(open);
                    self.doing("Writing");
                } else if !delta.is_empty() {
                    self.line_open = !delta.ends_with('\n');
                    text::print(&delta);
                }
            }
            "tool_execution_start" if progress => {
                self.end_line();
                if self.styled() {
                    self.show_call(message);
                    return Ok(());
                }
                self.remember(message);
                let name = message["toolName"].as_str().unwrap_or("tool");
                say!("· {}", text::tool_line(name, &message["args"]));
            }
            // `--json` asks nobody, but a chat between turns does.
            "tool_execution_start" => self.remember(message),
            "tool_execution_end" if self.styled() => {
                self.end_line();
                self.show_result(message);
            }
            "tool_execution_end" if progress && message["isError"] == true => {
                let error = text::of_message(&message["result"]);
                say!("  ! {}", text::short(&error, 160));
            }
            "retry_scheduled" => {
                let error = text::plain_error(message["error"].as_str().unwrap_or_default());
                // The engine would go on for minutes.
                let enough = fallback::is_used_up(&error)
                    || fallback::is_limited(&error)
                        && message["attempt"].as_u64() >= Some(fallback::PATIENCE);
                if enough && !engine.backups.is_empty() && !self.stopping {
                    if !std::mem::replace(&mut self.gave_up, true) {
                        engine.send(json!({ "type": "abort" })).await?;
                    }
                } else if progress {
                    self.end_line();
                    say!("· trying again: {}", text::short(&error, 160));
                }
            }
            "response" if message["command"] == "queue_message" && message["success"] != true => {
                self.end_line();
                let error = message["error"].as_str().unwrap_or("the engine refused it");
                ui::warn(&format!("the agent did not get the message: {error}"));
            }
            // What was told but not read yet when the turn was stopped.
            "response" if message["command"] == "abort" => {
                for told in message["data"]["steer"].as_array().into_iter().flatten() {
                    let told = text::clean(told["text"].as_str().unwrap_or_default());
                    if !told.trim().is_empty() && !pane::set_input(&told) {
                        ui::warn(&format!("the agent did not read: {told}"));
                    }
                }
            }
            "ui_dialog_request" => {
                self.end_line();
                let id = message["toolCallId"].as_str().unwrap_or_default();
                if !id.is_empty() && !self.look.calls.contains_key(id) {
                    if let Some(call) = engine.late_call(|start| start["toolCallId"] == id).await {
                        Box::pin(self.handle(engine, &call)).await?;
                    }
                }
                let question = self.with_change(message);
                let answer = self.ask(engine, &question).await?;
                let reply = answer.unwrap_or_else(|| {
                    self.refused.extend(dialog::approval_of(message));
                    dialog::refuse(message)
                });
                engine.send(reply).await?;
            }
            "external_tool_request" => {
                self.end_line();
                self.connector_call(engine, message).await?;
            }
            "external_tool_request_closed" => {
                let id = message["requestId"].as_str().unwrap_or_default();
                if let Some(connectors) = &mut engine.connectors {
                    connectors.end(id);
                }
            }
            connectors::RESULT => {
                let id = message["requestId"].as_str().unwrap_or_default();
                if let Some(connectors) = &mut engine.connectors {
                    connectors.end(id);
                }
                give(engine, id, message["result"].clone()).await?;
            }
            _ => {}
        }
        Ok(())
    }

    /// The person's answer to `question`; `None` when there is nobody, or
    /// Ctrl+C came instead.
    async fn ask(
        &mut self,
        engine: &mut Engine,
        question: &Value,
    ) -> Result<Option<Value>, String> {
        let Some(lines) = &mut self.lines else {
            return Ok(None);
        };
        self.look.in_text = false;
        tokio::select! {
            answer = dialog::ask(question, lines) => return Ok(answer),
            () = pane::stopped() => {}
        }
        self.stop_or_leave(engine).await?;
        Ok(None)
    }

    /// The agent calls a connector's tool: by its permission it runs, is
    /// asked about or is refused (FR-20).
    async fn connector_call(&mut self, engine: &mut Engine, message: &Value) -> Result<(), String> {
        let id = message["requestId"].as_str().unwrap_or_default();
        let name = message["toolName"].as_str().unwrap_or_default();
        let call = match &engine.connectors {
            Some(connectors) => connectors.call(name, &message["arguments"]),
            None => Call::Answer(connectors::failed(&format!("{name} is not available."))),
        };
        let (tool, arguments) = match call {
            Call::Answer(result) => return give(engine, id, result).await,
            Call::Run(tool, arguments) => (tool, arguments),
        };
        if engine.is_closed(id) {
            return Ok(());
        }
        if tool.asks() && engine.approval != Approval::Auto {
            // The engine's time limit rests while the person decides.
            let waiting = |on: bool| json!({ "type": "external_tool_waiting", "requestId": id, "waiting": on });
            engine.send(waiting(true)).await?;
            let question = tool.question(id, &arguments);
            let answer = self.ask(engine, &question).await?;
            // A closed request must not run, nor be allowed for good.
            if engine.is_closed(id) {
                return Ok(());
            }
            engine.send(waiting(false)).await?;
            match answer.and_then(|answer| answer["answer"]["index"].as_u64()) {
                Some(0) => {}
                Some(1) => {
                    if let Some(Err(error)) =
                        engine.connectors.as_ref().map(|c| c.always_allow(&tool))
                    {
                        ui::warn(&format!("not saved: {error}"));
                    }
                }
                Some(_) => {
                    let result = connectors::failed("The user declined this tool call.");
                    return give(engine, id, result).await;
                }
                None => {
                    self.refused.push(tool.name().to_string());
                    let result = connectors::failed("Refused: nobody could be asked.");
                    return give(engine, id, result).await;
                }
            }
        }
        if let Some(connectors) = &mut engine.connectors {
            connectors.run(id, &tool, arguments);
        }
        Ok(())
    }

    /// The first Ctrl+C stops the turn, the second ends `evo` (FR-10).
    async fn stop_or_leave(&mut self, engine: &mut Engine) -> Result<(), String> {
        if self.stopping {
            if self.show == Show::Nothing && self.lines.is_none() {
                // `--json`: still one value (FR-8).
                crate::print_error_json("stopped");
            }
            pane::close();
            if let Some(connectors) = engine.connectors.take() {
                let _ = tokio::time::timeout(Duration::from_secs(1), connectors.stop()).await;
            }
            // The engine ends with this process.
            std::process::exit(EXIT_STOPPED.into());
        }
        self.stopping = true;
        if self.line_open {
            say!();
        }
        if pane::has_keyboard() {
            self.doing("Stopping, ctrl+c again leaves now");
        } else {
            say!("Stopping… (Ctrl+C again to leave now)");
            self.doing("Stopping");
        }
        engine.send(json!({ "type": "abort" })).await.map(|_| ())
    }

    fn remember(&mut self, message: &Value) {
        let id = message["toolCallId"].as_str().unwrap_or_default();
        self.look
            .calls
            .insert(id.to_string(), message["args"].clone());
    }

    /// An approval with the change it is about: the engine only counts its
    /// lines, and a person should not have to agree to what they cannot see.
    fn with_change(&mut self, request: &Value) -> Value {
        let mut request = request.clone();
        let id = request["toolCallId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let args = self.look.calls.get(&id);
        // The line above names the call: not twice, unless it was cut.
        if let (Some(args), Some(about)) = (args, request["ui"]["description"].as_str()) {
            let tool = request["ui"]["approval"]["tool"].as_str().unwrap_or("bash");
            let (label, subject) = call_title(tool, args);
            let command = args["command"].as_str().unwrap_or(&subject).trim();
            let known = subject == command
                && subject == about.trim()
                && subject.len() + label.len() + 3 < ui::width();
            let command = command.to_string();
            // Of several calls a question must say which it means.
            let only = self.look.calls.len() == 1;
            if known && only && pane::has_keyboard() {
                request["ui"]["description"] = Value::Null;
            } else if matches!(tool, "bash" | "powershell") {
                // The engine cuts a long one.
                request["ui"]["description"] = json!(first_lines(&command, PREVIEW_LINES));
                if command.lines().count() > PREVIEW_LINES {
                    pane::keep_output("The whole command".into(), &text::clean(&command));
                }
            }
        }
        if let Some(change) = args.and_then(change_of) {
            request["ui"]["change"] = json!(first_lines(&change, PREVIEW_LINES));
            if change.lines().count() > PREVIEW_LINES {
                pane::keep_output("The whole change".into(), &text::clean(&change));
            }
            self.look.seen.insert(id);
        }
        request
    }

    /// Finish what is on the last line, before something else is shown.
    fn end_line(&mut self) {
        pane::live(Vec::new());
        if let Some(markdown) = &mut self.look.markdown {
            let shown = markdown.finish();
            if !shown.is_empty() {
                self.show_reply(&shown);
            }
        }
        if std::mem::take(&mut self.line_open) {
            text::print("\n");
        }
    }
}

/// A tool and what it works on, as people say it.
fn call_title(name: &str, args: &Value) -> (String, String) {
    if let Some((server, tool)) = name
        .strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
    {
        let args = if args.is_object() {
            args.to_string()
        } else {
            String::new()
        };
        return (
            text::short(&format!("{server} · {tool}"), 60),
            text::clean(&args),
        );
    }
    let label = match name {
        "bash" | "powershell" => "Run".to_string(),
        "read" => "Read".to_string(),
        "edit" => "Edit".to_string(),
        "write" => "Write".to_string(),
        "web_search" => "Search the web".to_string(),
        "web_fetch" => "Fetch".to_string(),
        "agent" => "Agent".to_string(),
        "skill" => "Skill".to_string(),
        "update_todos" => "Tasks".to_string(),
        other => text::short(other, 60),
    };
    // On one line a comment would seem to cover what follows it.
    if let (true, Some(command)) = (label == "Run", args["command"].as_str()) {
        return (label, text::clean(command.trim()).replace('\n', " ⏎ "));
    }
    let line = text::tool_line(name, args);
    let subject = line.strip_prefix(name).unwrap_or(&line).trim();
    (label, subject.to_string())
}

/// What an `edit` or a `write` changes, as `-` and `+` lines.
fn change_of(args: &Value) -> Option<String> {
    let lines = |mark: char, value: &Value| -> String {
        let text = value.as_str().unwrap_or_default();
        text.lines()
            .map(|line| format!("{mark} {line}\n"))
            .collect()
    };
    // The engine also takes one edit without a list, and the list as text.
    let as_text = args["edits"]
        .as_str()
        .and_then(|edits| serde_json::from_str(edits).ok());
    let edits = as_text.as_ref().unwrap_or(&args["edits"]);
    if args["oldText"].is_string() {
        return Some(lines('-', &args["oldText"]) + &lines('+', &args["newText"]));
    }
    if let Some(edits) = edits.as_array() {
        let edits: Vec<String> = edits
            .iter()
            .map(|edit| lines('-', &edit["oldText"]) + &lines('+', &edit["newText"]))
            .collect();
        return Some(edits.join("  …\n"));
    }
    args["path"].as_str()?;
    args["content"]
        .as_str()
        .map(|_| lines('+', &args["content"]))
}

/// The first `max` lines, and how many are left out.
fn first_lines(text: &str, max: usize) -> String {
    let count = text.lines().count();
    let mut shown: String = text
        .lines()
        .take(max)
        .map(|line| format!("{line}\n"))
        .collect();
    if count > max {
        let keys = if pane::has_keyboard() {
            " (ctrl+o shows all)"
        } else {
            ""
        };
        shown.push_str(&format!("… {} more lines{keys}\n", count - max));
    }
    shown
}

/// Nothing that comes after, an error as well, lands on the line that moves.
impl Drop for Watch<'_> {
    fn drop(&mut self) {
        pane::live(Vec::new());
        pane::activity(None);
    }
}

/// The result of a connector's tool, for the engine.
async fn give(engine: &mut Engine, request_id: &str, result: Value) -> Result<(), String> {
    let reply =
        json!({ "type": "external_tool_response", "requestId": request_id, "result": result });
    engine.send(reply).await.map(|_| ())
}

/// `evo run`.
pub async fn run_task(
    options: &Options,
    words: Vec<String>,
    pictures: &[PathBuf],
) -> Result<u8, Failure> {
    let mut images = Vec::new();
    for path in pictures {
        // Not from the folder of a session or a worktree.
        let path = std::path::absolute(path).map_err(|error| error.to_string())?;
        if !path.is_file() {
            return Err(Failure::Usage(format!("no file {}", path.display())));
        }
        images.push(path);
    }
    let input = std::io::stdin();
    let (task, used_input) = task_text(words, input.is_terminal(), || {
        let mut bytes = Vec::new();
        input
            .lock()
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        String::from_utf8(bytes).map_err(|_| "standard input is not UTF-8 text".to_string())
    })?;
    let person = !options.json && !used_input && (input.is_terminal() || options.interactive);

    let show = match (options.json, std::io::stdout().is_terminal()) {
        (true, _) => Show::Nothing,
        (false, true) => Show::Stream,
        (false, false) => Show::Progress,
    };
    let (options, place) = &mut worktree::enter(options)?;
    let done = do_task(options, task, &images, person, show).await;
    let worktree = match place.take() {
        Some(place) => place.leave().await,
        None => Value::Null,
    };
    let (turn, id) = done?;
    Ok(report(options, &turn, show, id.as_deref(), &worktree))
}

async fn do_task(
    options: &Options,
    task: String,
    pictures: &[PathBuf],
    person: bool,
    show: Show,
) -> Result<(Turn, Option<String>), Failure> {
    let (options, session, id) = engine::pick_session(options).await?;
    let mut engine = Engine::start_with_connectors(&options, &session, Vec::new()).await?;
    if engine.has_no_model() {
        engine.stop().await;
        return Err(Failure::Failed(format!(
            "no model is connected. {}",
            login::HOW_TO_CONNECT
        )));
    }
    if let Some(notice) = engine.unchosen_model(&options).await {
        ui::warn(&notice);
    }
    engine.backups = match Backups::chosen(&mut engine, &options).await {
        Ok(backups) => backups,
        Err(failure) => {
            engine.stop().await;
            return Err(failure);
        }
    };
    engine.send(agents::subscribe()).await?;
    let keyboard = person && std::io::stdin().is_terminal();
    let area = (show != Show::Nothing)
        .then(|| pane::open(None, keyboard))
        .flatten();
    let mut lines = person.then(Lines::read);
    let folder = engine::work_dir(&options)?;
    let turn = match images::prompt(&mut engine, &task, &folder, pictures).await {
        Ok(prompt) => run_all(&mut engine, prompt, lines.as_mut(), show).await,
        Err(error) => Err(error),
    };
    drop(area);
    engine.stop().await;
    Ok((turn?, id))
}

/// Print how the turn ended; the exit code.
fn report(options: &Options, turn: &Turn, show: Show, id: Option<&str>, worktree: &Value) -> u8 {
    let code = exit_code(turn);
    if options.json {
        text::print_json(&json!({
            "ok": code == 0,
            "outcome": turn.outcome,
            "reply": turn.reply,
            "error": turn.error,
            "sessionId": id,
            "refused": turn.refused,
            "usage": turn.usage,
            "switched": turn.switched.iter()
                .map(|(from, to)| json!({ "from": from, "to": to })).collect::<Vec<_>>(),
            "worktree": worktree,
        }));
        return code;
    }
    if show == Show::Progress && !turn.reply.is_empty() {
        text::print(&format!("{}\n", text::clean(&turn.reply)));
    }
    if let Some(error) = &turn.error {
        ui::error(error);
        if fallback::is_limited(error) {
            ui::warn(fallback::HOW_TO_GO_ON);
        }
    }
    if !turn.refused.is_empty() {
        ui::warn(&format!(
            "refused because nobody could be asked: {}. Use --approval to allow it.",
            turn.refused.join(", ")
        ));
    }
    if let Some(id) = id {
        say!("{}", ui::paint(Style::Dim, &format!("(session {id})")));
    }
    code
}

fn exit_code(turn: &Turn) -> u8 {
    match turn.outcome.as_str() {
        "completed" if turn.refused.is_empty() => 0,
        "completed" => EXIT_REFUSED,
        "aborted" => EXIT_STOPPED,
        _ => EXIT_FAILED,
    }
}

/// The task from the arguments and standard input, and whether the input was
/// used. `-` stands for the input; no words means all of it.
fn task_text(
    mut words: Vec<String>,
    terminal: bool,
    read: impl FnOnce() -> Result<String, String>,
) -> Result<(String, bool), Failure> {
    let dash = words.last().is_some_and(|word| word == "-");
    if dash {
        words.pop();
    }
    let use_input = dash || (words.is_empty() && !terminal);
    let mut task = words.join(" ").trim().to_string();
    if use_input {
        let input = read()?;
        let input = input.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        if !task.is_empty() {
            task.push_str("\n\n");
        }
        task.push_str(input.trim());
    }
    if task.trim().is_empty() {
        return Err(Failure::Usage(
            "no task. Give one: evo run \"what to do\"".into(),
        ));
    }
    Ok((task, use_input))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(outcome: &str, refused: &[&str]) -> Turn {
        Turn {
            outcome: outcome.into(),
            reply: String::new(),
            error: None,
            refused: refused.iter().map(|s| s.to_string()).collect(),
            usage: Value::Null,
            switched: Vec::new(),
        }
    }

    #[test]
    fn every_end_has_its_exit_code() {
        assert_eq!(exit_code(&turn("completed", &[])), 0);
        assert_eq!(exit_code(&turn("completed", &["write"])), 3);
        assert_eq!(exit_code(&turn("aborted", &[])), 130);
        assert_eq!(exit_code(&turn("failed", &["write"])), 1);
        assert_eq!(exit_code(&turn("suspended", &[])), 1);
    }

    #[test]
    fn input_is_read_only_when_it_is_the_task() {
        let words = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
        let never = || -> Result<String, String> { panic!("read the input") };
        let (task, used) = task_text(words(&["fix", "it"]), false, never).unwrap();
        assert_eq!((task.as_str(), used), ("fix it", false));
        assert!(task_text(words(&[]), true, never).is_err());
    }

    #[test]
    fn a_question_shows_the_change() {
        let edit = json!({"path": "a", "edits": [{"oldText": "x\ny", "newText": "z"}]});
        assert_eq!(change_of(&edit).unwrap(), "- x\n- y\n+ z\n");
        let one = json!({"path": "a", "oldText": "x", "newText": "z"});
        assert_eq!(change_of(&one).unwrap(), "- x\n+ z\n");
        let text = json!({"path": "a", "edits": r#"[{"oldText": "x", "newText": "z"}]"#});
        assert_eq!(change_of(&text).unwrap(), "- x\n+ z\n");
        let write = json!({"path": "a", "content": "one\ntwo"});
        assert_eq!(change_of(&write).unwrap(), "+ one\n+ two\n");
        assert_eq!(change_of(&json!({"command": "ls"})), None);
        assert_eq!(first_lines("a\nb\nc", 2), "a\nb\n… 1 more lines\n");
    }

    #[test]
    fn usage_adds_up_over_turns() {
        let mut usage = json!({"model": "m", "input": 3, "costUsd": 0.5});
        add_usage(
            &mut usage,
            &json!({"model": "n", "input": 4, "costUsd": 0.25}),
        );
        assert_eq!(usage, json!({"model": "m", "input": 7, "costUsd": 0.75}));
        add_usage(&mut usage, &Value::Null);
        assert_eq!(usage["input"], 7);
    }
}
