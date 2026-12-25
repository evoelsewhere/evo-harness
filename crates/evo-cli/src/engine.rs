//! The engine process: started from this same program, spoken to in JSONL.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::agents::Agents;
use crate::cli::{Approval, Options};
use crate::connectors::{Connectors, Sent};
use crate::fallback::Backups;
use crate::{info, settings, ui, worktree, Failure};

const ENGINE_ENV: &str = "EVO_CLI_ENGINE";
const PARENT_ENV: &str = "EVO_CLI_PARENT";
const DEBUG_ENV: &str = "EVO_CLI_DEBUG";
/// What the engine says on standard error when it has no model.
const NO_MODEL: &str = "no model provider is connected";
/// Standard error lines kept for messages about an engine that ended.
const KEPT_LINES: usize = 20_000;

/// The client's process id, when this process is to be the engine. Both
/// variables are removed, or an `evo` that one of the engine's tools runs
/// would inherit them and be an engine too.
pub fn take_engine_half() -> Option<u32> {
    let engine = std::env::var(ENGINE_ENV).is_ok_and(|value| value == "1");
    let client = std::env::var(PARENT_ENV).ok();
    std::env::remove_var(ENGINE_ENV);
    std::env::remove_var(PARENT_ENV);
    if engine {
        client.and_then(|id| id.parse().ok())
    } else {
        None
    }
}

/// End this process when `client` ends, however it ends: the engine finishes
/// an accepted prompt even when its input closes, so a killed `evo` would
/// leave an agent working that nobody sees.
pub fn end_with(client: u32) {
    std::thread::spawn(move || {
        wait_for_exit(client);
        std::process::exit(1);
    });
}

#[cfg(windows)]
fn wait_for_exit(pid: u32) {
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
    };
    // SAFETY: plain calls with no pointers; the handle lives as long as this
    // process, which ends right after the wait. A null handle: already gone.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            WaitForSingleObject(process, INFINITE);
        }
    }
}

#[cfg(unix)]
fn wait_for_exit(pid: u32) {
    while std::os::unix::process::parent_id() == pid {
        std::thread::sleep(Duration::from_millis(500));
    }
}

const READY_WITHIN: Duration = Duration::from_secs(120);

/// Which session the engine opens.
pub enum Session {
    None,
    /// This id: opened, or made when there is none.
    Id(String),
}

pub struct Engine {
    child: Child,
    input: Option<ChildStdin>,
    messages: mpsc::UnboundedReceiver<Value>,
    /// Events that came while a request waited for its answer.
    waiting: VecDeque<Value>,
    errors: Arc<Mutex<VecDeque<String>>>,
    error_reader: JoinHandle<()>,
    next_id: u64,
    has_session: bool,
    /// A run was sent, and its end not heard of.
    running: bool,
    /// What the engine's subagents do, as [`crate::turn`] saw it.
    pub agents: Agents,
    /// What runs without asking, now.
    pub approval: Approval,
    pub connectors: Option<Connectors>,
    /// The models that take over when this one's usage is used up.
    pub backups: Backups,
    results: mpsc::WeakUnboundedSender<Value>,
}

pub fn agent_dir() -> Result<PathBuf, String> {
    evo_store::agent_dir().map_err(|error| error.to_string())
}

/// Where command line sessions are, apart from the app's chats.
pub fn sessions_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("EVO_CODING_AGENT_SESSION_DIR") {
        return std::path::absolute(dir).map_err(|error| error.to_string());
    }
    Ok(agent_dir()?.join("sessions"))
}

/// The folder to work in, checked.
pub fn work_dir(options: &Options) -> Result<PathBuf, Failure> {
    let dir = match &options.cwd {
        Some(dir) => std::path::absolute(dir),
        None => std::env::current_dir(),
    }
    .map_err(|error| Failure::Failed(format!("no working folder: {error}")))?;
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(Failure::Usage(format!("not a folder: {}", dir.display())))
    }
}

impl Engine {
    /// Start the engine and wait until it is ready.
    pub async fn start(
        options: &Options,
        session: &Session,
        more: &[&str],
    ) -> Result<Engine, Failure> {
        let program = std::env::current_exe().map_err(|error| error.to_string())?;
        let work_dir = work_dir(options)?;
        let mut command = Command::new(&program);
        command
            .args([
                "--mode",
                "rpc",
                "--approval-mode",
                options.approval.as_str(),
            ])
            .args(settings::engine_args(&agent_dir()?)?)
            .args(more)
            .current_dir(&work_dir)
            .env(ENGINE_ENV, "1")
            .env(PARENT_ENV, std::process::id().to_string())
            // The engine asks before a shell command that would stop these.
            .env("EVO_HOST_PID", std::process::id().to_string())
            .env("EVO_HOST_EXE", program.file_name().unwrap_or_default())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (flag, value) in [
            ("--model", &options.model),
            ("--provider", &options.provider),
            ("--thinking", &options.thinking),
            ("--tools", &options.tools),
            ("--exclude-tools", &options.exclude_tools),
            ("--append-system-prompt", &options.append_system_prompt),
        ] {
            if let Some(value) = value {
                command.args([flag, value]);
            }
        }
        if options.no_memory {
            command.arg("--no-memory");
        }
        if worktree::of_distrusted(&work_dir, &agent_dir()?) {
            command.arg("--no-approve");
        }
        if let Some(home) = home_repository(&work_dir) {
            let more = std::env::var_os("GIT_CEILING_DIRECTORIES");
            let folders =
                std::iter::once(home.clone()).chain(more.iter().flat_map(std::env::split_paths));
            if let Ok(folders) = std::env::join_paths(folders) {
                command.env("GIT_CEILING_DIRECTORIES", folders);
            }
            eprintln!(
                "evo: your home folder {} is a Git repository; it is not used for this project",
                home.display()
            );
        }
        let has_session = matches!(session, Session::Id(_));
        match session {
            Session::None => command.arg("--no-session"),
            Session::Id(id) => command
                .arg("--session-dir")
                .arg(sessions_dir()?)
                .args(["--session-id", id]),
        };
        // A group of its own: Ctrl+C reaches only the client, which stops the
        // turn in order.
        #[cfg(windows)]
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP);
        #[cfg(unix)]
        command.process_group(0);

        let mut child = command
            .spawn()
            .map_err(|error| format!("could not start the engine: {error}"))?;
        if std::env::var_os(DEBUG_ENV).is_some() {
            eprintln!("engine process {}", child.id().unwrap_or_default());
        }
        let (Some(input), Some(output), Some(error_output)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(Failure::Failed("the engine has no pipes".into()));
        };

        let (sender, messages) = mpsc::unbounded_channel();
        let results = sender.downgrade();
        tokio::spawn(async move {
            let mut lines = BufReader::new(output).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                // Other output of a plugin is not a message.
                if let Ok(message) = serde_json::from_str(&line) {
                    if sender.send(message).is_err() {
                        break;
                    }
                }
            }
        });
        let errors = Arc::new(Mutex::new(VecDeque::new()));
        let kept = errors.clone();
        let error_reader = tokio::spawn(async move {
            let mut lines = BufReader::new(error_output).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                if kept.len() == KEPT_LINES {
                    kept.pop_front();
                }
                kept.push_back(line);
            }
        });
        let mut engine = Engine {
            child,
            input: Some(input),
            messages,
            waiting: VecDeque::new(),
            running: false,
            errors,
            error_reader,
            next_id: 0,
            has_session,
            agents: Agents::default(),
            approval: options.approval,
            connectors: None,
            backups: Backups::default(),
            results,
        };
        // A plugin that takes the engine's input and output keeps it from ever
        // being ready.
        let ready = async {
            while engine.next().await?["type"] != "ready" {}
            Ok::<(), String>(())
        };
        let ready = tokio::select! {
            ready = tokio::time::timeout(READY_WITHIN, ready) => ready,
            () = crate::pane::stopped() => return Err(Failure::Stopped),
        };
        match ready {
            Ok(ready) => ready?,
            Err(_) => {
                let said = engine.error_lines().join("\n");
                return Err(Failure::Failed(format!("the engine did not start: {said}")));
            }
        }
        Ok(engine)
    }

    /// Whether the engine found no model to use.
    pub fn has_no_model(&self) -> bool {
        self.error_lines()
            .iter()
            .any(|line| line.contains(NO_MODEL))
    }

    fn error_lines(&self) -> Vec<String> {
        let errors = self.errors.lock().unwrap_or_else(|e| e.into_inner());
        errors.iter().cloned().collect()
    }

    /// Send a command; its id.
    pub async fn send(&mut self, mut command: Value) -> Result<String, String> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        command["id"] = json!(id);
        self.running |= command["type"] == "prompt" || command["type"] == "compact";
        let line = format!("{command}\n");
        let sent = match &mut self.input {
            Some(input) => match input.write_all(line.as_bytes()).await {
                Ok(()) => input.flush().await.is_ok(),
                Err(_) => false,
            },
            None => false,
        };
        if sent {
            Ok(id)
        } else {
            Err(self.ended().await)
        }
    }

    /// Send a command and wait for its answer. Events go to [`Engine::next`].
    pub async fn request(&mut self, command: Value) -> Result<Value, String> {
        let mut id = self.send(command.clone()).await?;
        let mut again = 0;
        loop {
            // Once anything listened for Ctrl+C it no longer ends the process.
            let message = tokio::select! {
                message = self.receive() => message?,
                () = crate::pane::stopped() => return Err(crate::STOPPED.into()),
            };
            if message["type"] == "response" && message["id"] == id.as_str() {
                if !self.running && still_ending(&message) && again < SEND_AGAIN {
                    again += 1;
                    tokio::time::sleep(SEND_PAUSE).await;
                    id = self.send(command.clone()).await?;
                    continue;
                }
                return answer(message);
            }
            self.waiting.push_back(message);
        }
    }

    /// Start with the person's connectors, for a session that works (FR-19),
    /// and with those the client sent for this session only.
    pub async fn start_with_connectors(
        options: &Options,
        session: &Session,
        sent: impl Into<Sent>,
    ) -> Result<Engine, Failure> {
        let sent = sent.into();
        if options.no_mcp && sent.servers.is_empty() {
            return Engine::start(options, session, &[]).await;
        }
        let agent_dir = agent_dir()?;
        // They connect while the engine starts.
        let mut connectors =
            Connectors::start(&agent_dir, work_dir(options)?, !options.no_mcp).await;
        if let Err(error) = connectors.add(sent) {
            ui::warn(&format!("the client's connectors are left out: {error}"));
        }
        let mut engine = match Engine::start(options, session, &[]).await {
            Ok(engine) => engine,
            Err(failure) => {
                connectors.stop().await;
                return Err(failure);
            }
        };
        let stopped = tokio::select! {
            () = connectors.ready() => false,
            () = crate::pane::stopped() => true,
        };
        if stopped {
            connectors.stop().await;
            return Err(Failure::Stopped);
        }
        let exposures = match settings::connector_exposures(&agent_dir) {
            Ok(exposures) => exposures,
            Err(error) => {
                engine.stop().await;
                connectors.stop().await;
                return Err(error.into());
            }
        };
        let tools = connectors.definitions(exposures.as_ref());
        if !tools.is_empty() {
            let command = json!({ "type": "configure_external_tools", "tools": tools });
            if let Err(error) = engine.request(command).await {
                ui::warn(&format!("connectors are left out: {error}"));
            }
        }
        connectors.report_to(engine.results.clone());
        engine.connectors = Some(connectors);
        Ok(engine)
    }

    /// Whether the engine closed `request_id` while a question about it was
    /// open: then the answer comes too late.
    pub fn is_closed(&mut self, request_id: &str) -> bool {
        while let Ok(message) = self.messages.try_recv() {
            self.waiting.push_back(message);
        }
        self.waiting.iter().any(|message| {
            message["type"] == "external_tool_request_closed" && message["requestId"] == request_id
        })
    }

    /// The start of the tool call that `is_meant` picks, when it comes only
    /// after the question about the call. Other messages keep their order.
    pub async fn late_call(&mut self, is_meant: impl Fn(&Value) -> bool) -> Option<Value> {
        late_call(&mut self.waiting, &mut self.messages, is_meant).await
    }

    /// The engine's next message. Can be dropped while it waits.
    pub async fn next(&mut self) -> Result<Value, String> {
        match self.waiting.pop_front() {
            Some(message) => Ok(message),
            None => self.receive().await,
        }
    }

    async fn receive(&mut self) -> Result<Value, String> {
        match self.messages.recv().await {
            Some(message) => {
                self.running &= message["type"] != "agent_settled";
                Ok(message)
            }
            None => Err(self.ended().await),
        }
    }

    /// Wait a moment for the last lines of standard error.
    async fn read_errors(&mut self) {
        if !self.error_reader.is_finished() {
            let _ = tokio::time::timeout(Duration::from_secs(1), &mut self.error_reader).await;
        }
    }

    /// Why the engine is gone, in its own last words.
    async fn ended(&mut self) -> String {
        let status = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
        self.read_errors().await;
        let lines = self.error_lines();
        let last = lines[lines.len().saturating_sub(8)..].join("\n");
        match (last.trim(), status) {
            ("", Ok(Ok(status))) => format!("the engine ended early ({status})"),
            ("", _) => "the engine ended early".to_string(),
            (last, _) => format!("the engine ended early: {last}"),
        }
    }

    /// Stop the engine; everything it wrote to standard error.
    ///
    /// The engine answers `stop` but does not exit afterwards (as of v4.20.2
    /// one of its tasks never ends), and the app kills its engines. So this
    /// kills it too, after the answer. A turn's transcript is saved before
    /// `agent_settled`; the time left is for the last usage row and
    /// `SessionEnd` hooks.
    pub async fn stop(mut self) -> Vec<String> {
        let stop = self.request(json!({ "type": "stop" }));
        let _ = tokio::time::timeout(Duration::from_secs(5), stop).await;
        self.input = None;
        let time_left = Duration::from_millis(if self.has_session { 1000 } else { 0 });
        if tokio::time::timeout(time_left, self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
        if let Some(connectors) = self.connectors.take() {
            connectors.stop().await;
        }
        self.read_errors().await;
        self.error_lines()
    }
}

/// What the engine says to a run, `set_model` and `revert_turn` while a run
/// has its place.
const RUN_ACTIVE: [&str; 3] = [
    "a run is already active",
    "cannot set model while a run or prompt validation is active",
    "busy",
];
/// How often a command is sent again after `still_ending`, and the pause before.
pub const SEND_AGAIN: usize = 100;
pub const SEND_PAUSE: Duration = Duration::from_millis(20);

/// Whether a command was refused because of a run. After `agent_settled` that
/// run is just ending: the engine tells it a moment before it is free.
pub fn still_ending(response: &Value) -> bool {
    response["success"] == false && RUN_ACTIVE.iter().any(|error| response["error"] == *error)
}

/// A response's data, or its error.
pub fn answer(mut message: Value) -> Result<Value, String> {
    if message["success"] == true {
        return Ok(message["data"].take());
    }
    Err(match &message["error"] {
        Value::String(error) => error.clone(),
        Value::Null => "the engine refused the command".to_string(),
        error => error["message"]
            .as_str()
            .map_or_else(|| error.to_string(), str::to_string),
    })
}

impl Engine {
    /// A command about the model `name`: `provider/model`, or its id alone.
    pub async fn request_for_model(&mut self, command: &str, name: &str) -> Result<Value, String> {
        let direct = self
            .request(json!({ "type": command, "modelId": name }))
            .await;
        // The whole name first: some ids have a `/`.
        match (&direct, name.split_once('/')) {
            (Err(_), Some((provider, model))) => {
                self.request(json!({ "type": command, "provider": provider, "modelId": model }))
                    .await
            }
            _ => direct,
        }
    }

    /// What to tell when nobody chose the model. The engine then takes the
    /// first of the list, which may not even be one for chats.
    pub async fn unchosen_model(&mut self, options: &Options) -> Option<String> {
        let chosen = options.model.is_some()
            || options.provider.is_some()
            || options.resume.is_some()
            || options.fork.is_some()
            || options.continue_last;
        if chosen || self.has_no_model() {
            return None;
        }
        let saved = self.request(json!({ "type": "get_default_model" })).await;
        if !saved.ok()?["modelId"].is_null() {
            return None;
        }
        let state = self.request(json!({ "type": "get_state" })).await.ok()?;
        let models = self
            .request(json!({ "type": "get_available_models" }))
            .await
            .ok()?;
        let models = models["models"].as_array()?;
        let first = models.first()?;
        // Another one comes from the project's settings.
        if models.len() < 2
            || first["provider"] != state["provider"]
            || first["id"] != state["model"]
        {
            return None;
        }
        Some(format!(
            "no model was chosen: using {}/{}, the first of {}. Choose with --model, or save one: evo models --default <model>",
            state["provider"].as_str()?,
            state["model"].as_str()?,
            models.len()
        ))
    }
}

/// The session `options` ask for and its id, and the options to open it with:
/// an earlier session goes on in its own folder. A new one gets its id here,
/// so the engine also puts its cost on the app's Usage page.
pub async fn pick_session(
    options: &Options,
) -> Result<(Options, Session, Option<String>), Failure> {
    let mut options = options.clone();
    if options.ephemeral {
        return Ok((options, Session::None, None));
    }
    let earlier = if let Some(part) = &options.resume {
        Some(info::find_session(part).await?)
    } else if let Some(part) = &options.fork {
        let session = info::find_session(part).await?;
        Some(info::copy_session(&session).await?)
    } else if options.continue_last {
        let here = work_dir(&options)?;
        let mut sessions = info::sessions().await?.into_iter();
        let last = sessions.find(|session| same_folder(Path::new(&session.cwd), &here));
        Some(last.ok_or_else(|| Failure::Usage("no session in this folder to continue".into()))?)
    } else {
        None
    };
    let id = match earlier {
        Some(session) => {
            if !Path::new(&session.cwd).is_dir() {
                return Err(Failure::Failed(format!(
                    "the session's folder is gone: {}. Read it with: evo sessions show {}",
                    session.cwd, session.id
                )));
            }
            options.cwd = Some(session.cwd.into());
            session.id
        }
        None => {
            use evo_harness::session::types::IdGenerator;
            evo_harness::session::session::DefaultIdGenerator.next()
        }
    };
    Ok((options, Session::Id(id.clone()), Some(id)))
}

/// The home folder, when it is the repository `dir` would belong to. Someone
/// ran `git init` there; the engine's turn checkpoints would then read the
/// whole home folder at every turn.
pub fn home_repository(dir: &Path) -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let nearest = dir
        .ancestors()
        .find(|folder| folder.join(".git").exists())?;
    (same_folder(nearest, &home) && !same_folder(dir, &home)).then_some(home)
}

pub fn same_folder(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

async fn late_call(
    waiting: &mut VecDeque<Value>,
    messages: &mut mpsc::UnboundedReceiver<Value>,
    is_meant: impl Fn(&Value) -> bool,
) -> Option<Value> {
    const WITHIN: Duration = Duration::from_millis(500);
    let tells = |message: &Value| message["type"] == "tool_execution_start" && is_meant(message);
    let end = tokio::time::Instant::now() + WITHIN;
    loop {
        if let Some(at) = waiting.iter().position(&tells) {
            return waiting.remove(at);
        }
        let message = tokio::time::timeout_at(end, messages.recv()).await;
        waiting.push_back(message.ok().flatten()?);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(id: &str, args: Value) -> Value {
        json!({"type":"tool_execution_start", "toolCallId":id, "toolName":"mcp__a__b", "args":args})
    }

    #[tokio::test]
    async fn a_late_call_is_found_and_the_other_messages_keep_their_order() {
        let (sender, mut messages) = mpsc::unbounded_channel();
        let mut waiting = VecDeque::from([json!({"n": 1})]);
        let other = start("x", json!({"text": "tea"}));
        let meant = start("y", json!({"text": "milk"}));
        for message in [
            json!({"n": 2}),
            other.clone(),
            meant.clone(),
            json!({"n": 3}),
        ] {
            sender.send(message).unwrap();
        }
        let is_meant = |call: &Value| call["args"] == json!({"text": "milk"});
        let found = late_call(&mut waiting, &mut messages, is_meant).await;
        assert_eq!(found, Some(meant));
        assert_eq!(waiting, [json!({"n": 1}), json!({"n": 2}), other]);
        assert_eq!(messages.recv().await, Some(json!({"n": 3})));
    }

    #[tokio::test]
    async fn a_call_nobody_tells_of_is_not_waited_for_long() {
        let (sender, mut messages) = mpsc::unbounded_channel();
        let mut waiting = VecDeque::new();
        sender.send(json!({"n": 1})).unwrap();
        let wait = late_call(&mut waiting, &mut messages, |_| true);
        let found = tokio::time::timeout(Duration::from_secs(5), wait).await;
        assert_eq!(found, Ok(None));
        assert_eq!(waiting, [json!({"n": 1})]);
    }
}
