//! A session of the client: its engine, and the turns it runs. One task owns
//! both, so a turn never holds up another session or a stop.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_client_protocol::v1::schema::{
    ConfigOptionUpdate, ContentBlock, ContentChunk, CurrentModeUpdate, RequestPermissionOutcome,
    SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption, SessionId,
    SessionMode, SessionModeState, SessionNotification, SessionUpdate, StopReason, TextContent,
    ToolCallUpdate, ToolCallUpdateFields,
};
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::Client;
use clap::ValueEnum;
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::content::Prompt;
use super::permission;
use super::translate::Translator;
use super::work::{self, Work};
use crate::agents::MAX_WAKES;
use crate::cli::Approval;
use crate::connectors::{self, Call, Tool};
use crate::engine::{self, Engine};
use crate::{dialog, fallback, images, text, ui};

/// Reports of several agents that end together are read in one turn.
const QUIET: Duration = Duration::from_secs(2);

/// What the client wants of a session.
pub enum Ask {
    Prompt(
        Prompt,
        CancellationToken,
        oneshot::Sender<Result<StopReason, String>>,
    ),
    SetOption {
        id: String,
        value: String,
        done: oneshot::Sender<Result<Vec<SessionConfigOption>, String>>,
    },
    /// A message for the turn that runs.
    Steer(Prompt, oneshot::Sender<Steered>),
    Close(oneshot::Sender<()>),
}

/// What became of a message that came during a turn (spec FR-14).
#[derive(Debug, Clone, Copy)]
pub enum Steered {
    /// The agent reads it, in this turn unless that is stopped.
    Injected,
    /// No turn runs: the client has to send it as a prompt. Nothing was kept.
    PromptRequired,
    /// The engine did not take it. Nothing was kept.
    Failed,
}

impl Steered {
    pub fn as_str(self) -> &'static str {
        match self {
            Steered::Injected => "injected",
            Steered::PromptRequired => "promptRequired",
            Steered::Failed => "failed",
        }
    }
}

/// How a reply of the model ended (spec FR-22).
#[derive(Clone, Copy, PartialEq)]
enum LastReply {
    Whole,
    /// At its limit of output.
    Cut,
    /// The provider or the model refused to answer.
    Refused,
}

impl LastReply {
    fn of(message: &Value) -> Self {
        let raw = message["rawStopReason"].as_str().unwrap_or_default();
        let error = message["errorMessage"].as_str().unwrap_or_default();
        // As the providers name it; the Responses API only in the error.
        const REFUSED: [&str; 7] = [
            "refusal",
            "sensitive",
            "content_filter",
            "content_filtered",
            "guardrail_intervened",
            "SAFETY",
            "PROHIBITED_CONTENT",
        ];
        match message["stopReason"].as_str() {
            Some("length") => Self::Cut,
            Some("error") if REFUSED.contains(&raw) || error.contains("content_filter") => {
                Self::Refused
            }
            _ => Self::Whole,
        }
    }
}

/// The messages that came during a turn, each as the `prompt` command it would
/// be. The engine's queue takes one also when its run has just ended, and then
/// nobody would read it: whatever is unread at the end of a run is taken back
/// and run from here, so it is read exactly once.
#[derive(Default)]
struct Steers {
    /// On their way to the engine, by the id of the command.
    sent: HashMap<String, (Value, oneshot::Sender<Steered>)>,
    /// In the engine's queue, by the id of the entry; perhaps read by now.
    queued: Vec<(String, Value)>,
    /// To be run once the engine is free.
    waiting: VecDeque<Value>,
    /// `abort` commands without an answer yet. The answer, or the end of the
    /// run, gives back what was unread.
    aborts: HashSet<String>,
    /// How many of `queued`, from the end, an `abort` gave back.
    given_back: usize,
}

/// A question the client has not answered yet, by its `requestId`.
enum Open {
    Engine(Value),
    Connector(Tool, Map<String, Value>),
}

type Outcome = Option<RequestPermissionOutcome>;
/// The `requestId` of a question, and what the client said.
type Answer = (String, Outcome);

enum Event {
    Stop,
    Ask(Option<Ask>),
    Answer(String, Outcome),
    Message(Value),
    /// The subagents still work: time to say so.
    Report,
}

pub struct Worker {
    engine: Engine,
    client: ConnectionTo<Client>,
    id: SessionId,
    translator: Translator,
    work: Work,
    asks: mpsc::UnboundedReceiver<Ask>,
    open: HashMap<String, Open>,
    answers: (
        mpsc::UnboundedSender<Answer>,
        mpsc::UnboundedReceiver<Answer>,
    ),
    prompts: VecDeque<Ask>,
    steers: Steers,
    /// A turn of the client's runs; between the engine's runs, too.
    in_turn: bool,
    /// The engine has a run.
    running: bool,
    /// How the model's last reply ended.
    last_reply: LastReply,
    /// The turn is being stopped.
    stopping: bool,
    /// The turn was ended so that a backup model takes over.
    gave_up: bool,
    closing: bool,
    closed: Vec<oneshot::Sender<()>>,
}

impl Worker {
    pub fn new(
        engine: Engine,
        client: ConnectionTo<Client>,
        id: SessionId,
        cwd: PathBuf,
        asks: mpsc::UnboundedReceiver<Ask>,
    ) -> Self {
        Self {
            engine,
            client,
            id,
            translator: Translator::new(cwd.clone(), old_text),
            work: Work::new(cwd, old_text),
            asks,
            open: HashMap::new(),
            answers: mpsc::unbounded_channel(),
            prompts: VecDeque::new(),
            steers: Steers::default(),
            in_turn: false,
            running: false,
            last_reply: LastReply::Whole,
            stopping: false,
            gave_up: false,
            closing: false,
            closed: Vec::new(),
        }
    }

    /// Until the client closes the session, or its engine ends.
    pub async fn run(mut self) {
        let never = CancellationToken::new();
        while !self.closing {
            if let Some(Ask::Prompt(prompt, stop, done)) = self.prompts.pop_front() {
                let ended = self.prompt(prompt, &stop).await;
                let _ = done.send(if stop.is_cancelled() {
                    Ok(StopReason::Cancelled)
                } else {
                    ended
                });
                self.stopping = false;
                continue;
            }
            let done = match self.next(&never).await {
                Ok(event) => self.take(event).await.map(|_| ()),
                Err(error) => Err(error),
            };
            if let Err(error) = done {
                ui::warn(&format!("a session ended: {error}"));
                break;
            }
        }
        let connectors = self.engine.connectors.take();
        tokio::join!(self.engine.stop(), async {
            if let Some(connectors) = connectors {
                connectors.stop().await;
            }
        });
        for closed in self.closed {
            let _ = closed.send(());
        }
    }

    // ── events ───────────────────────────────────────────────────────────────

    /// What happens next. Can be dropped while it waits.
    async fn next(&mut self, stop: &CancellationToken) -> Result<Event, String> {
        let due = self.work.due();
        let report = async {
            match due {
                Some(due) => tokio::time::sleep_until(due.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            // A stop before an answer that is there at the same time.
            biased;
            () = stop.cancelled(), if !self.stopping => Ok(Event::Stop),
            ask = self.asks.recv(), if !self.closing => Ok(Event::Ask(ask)),
            Some((id, outcome)) = self.answers.1.recv() => Ok(Event::Answer(id, outcome)),
            () = report => Ok(Event::Report),
            message = self.engine.next() => message.map(Event::Message),
        }
    }

    /// Act on `event`; gives back what tells of the turn itself.
    async fn take(&mut self, event: Event) -> Result<Option<Value>, String> {
        match event {
            Event::Stop => self.stop_turn().await?,
            Event::Ask(None) => {
                self.closing = true;
                self.stop_turn().await?;
            }
            Event::Ask(Some(Ask::Close(done))) => {
                self.closed.push(done);
                self.closing = true;
                self.stop_turn().await?;
            }
            Event::Ask(Some(Ask::SetOption { id, value, done })) => {
                let _ = done.send(self.set_option(&id, &value).await);
            }
            Event::Ask(Some(Ask::Steer(prompt, done))) => self.steer(prompt, done).await?,
            Event::Ask(Some(prompt)) => self.prompts.push_back(prompt),
            Event::Answer(id, outcome) => self.answered(&id, outcome.as_ref()).await?,
            Event::Report => {
                let report = self.work.report();
                self.tell(report);
            }
            Event::Message(message) => return self.handle(message).await,
        }
        Ok(None)
    }

    async fn stop_turn(&mut self) -> Result<(), String> {
        if std::mem::replace(&mut self.stopping, true) {
            return Ok(());
        }
        let open: Vec<String> = self.open.keys().cloned().collect();
        for id in open {
            self.answered(&id, None).await?;
        }
        self.abort().await
    }

    async fn abort(&mut self) -> Result<(), String> {
        let id = self.engine.send(json!({ "type": "abort" })).await?;
        self.steers.aborts.insert(id);
        Ok(())
    }

    async fn handle(&mut self, message: Value) -> Result<Option<Value>, String> {
        self.engine.agents.observe(&message);
        let mut updates = self.translator.updates(&message);
        updates.extend(self.work.updates(&message));
        updates.extend(work::retry(&message).map(|retry| work::fact("retry", retry)));
        for update in updates {
            self.tell(update);
        }
        let request = message["requestId"].as_str().unwrap_or_default();
        match message["type"].as_str().unwrap_or_default() {
            "response" => {
                return Ok(match self.steer_answered(&message) {
                    true => None,
                    false => Some(message),
                })
            }
            "agent_settled" => {
                self.steers.given_back += count(&message["reclaimed"]["steer"]);
                return Ok(Some(message));
            }
            "message_end" if message["message"]["role"] == "assistant" => {
                self.last_reply = LastReply::of(&message["message"]);
            }
            "retry_scheduled" => {
                let error = text::plain_error(message["error"].as_str().unwrap_or_default());
                // The engine would go on for minutes.
                let enough = fallback::is_used_up(&error)
                    || fallback::is_limited(&error)
                        && message["attempt"].as_u64() >= Some(fallback::PATIENCE);
                if enough
                    && !self.engine.backups.is_empty()
                    && !self.stopping
                    && !std::mem::replace(&mut self.gave_up, true)
                {
                    self.abort().await?;
                }
            }
            "ui_dialog_request" => self.question(message).await?,
            "ui_dialog_closed" => {
                self.open.remove(request);
            }
            "external_tool_request" => self.connector_call(&message).await?,
            "external_tool_request_closed" => {
                self.open.remove(request);
                if let Some(connectors) = &mut self.engine.connectors {
                    connectors.end(request);
                }
            }
            connectors::RESULT => {
                if let Some(connectors) = &mut self.engine.connectors {
                    connectors.end(request);
                }
                self.give(request, message["result"].clone()).await?;
            }
            _ => {}
        }
        Ok(None)
    }

    fn tell(&self, update: SessionUpdate) {
        // Fails only when the client is gone, which ends the session anyway.
        let _ = self
            .client
            .send_notification(SessionNotification::new(self.id.clone(), update));
    }

    /// Something to know that the agent did not say.
    fn note(&self, text: String) {
        let text = ContentBlock::Text(TextContent::new(text));
        self.tell(SessionUpdate::AgentThoughtChunk(ContentChunk::new(text)));
    }

    // ── questions ────────────────────────────────────────────────────────────

    async fn question(&mut self, message: Value) -> Result<(), String> {
        let call = message["toolCallId"].as_str().filter(|id| !id.is_empty());
        if let Some(id) = call {
            if self.translator.call(Some(id), "", &Value::Null).is_none() {
                self.late_call(|start| start["toolCallId"] == id).await;
            }
        }
        let about = call.and_then(|id| self.translator.call(Some(id), "", &Value::Null));
        let id = message["requestId"].as_str().unwrap_or_default();
        if self.stopping || !self.ask(id, about, &message) {
            return self.engine.send(dialog::refuse(&message)).await.map(|_| ());
        }
        self.open.insert(id.to_string(), Open::Engine(message));
        Ok(())
    }

    /// Show the client a call that the engine asks about before it tells of it:
    /// a question must not come before its call.
    async fn late_call(&mut self, is_meant: impl Fn(&Value) -> bool) {
        if let Some(start) = self.engine.late_call(is_meant).await {
            for update in self.translator.updates(&start) {
                self.tell(update);
            }
        }
    }

    /// Put `question` to the person, in a task of its own; `false` when it has
    /// no choices.
    fn ask(&self, id: &str, about: Option<ToolCallUpdate>, question: &Value) -> bool {
        let about = about
            .unwrap_or_else(|| ToolCallUpdate::new(id.to_string(), ToolCallUpdateFields::new()));
        let Some(request) = permission::request(&self.id, about, question) else {
            return false;
        };
        let sent = self.client.send_request(request);
        let (answers, id) = (self.answers.0.clone(), id.to_string());
        tokio::spawn(async move {
            let outcome = sent.block_task().await.ok().map(|answer| answer.outcome);
            let _ = answers.send((id, outcome));
        });
        true
    }

    /// The answer to the open question `id`; one that is closed is ignored.
    async fn answered(
        &mut self,
        id: &str,
        outcome: Option<&RequestPermissionOutcome>,
    ) -> Result<(), String> {
        match self.open.remove(id) {
            None => Ok(()),
            Some(Open::Engine(question)) => {
                if permission::allows(&question, outcome) {
                    self.started(&question["toolCallId"]);
                }
                let reply = permission::reply(&question, outcome);
                self.engine.send(reply).await.map(|_| ())
            }
            Some(Open::Connector(tool, arguments)) => {
                if self.engine.is_closed(id) {
                    return Ok(());
                }
                let question = tool.question(id, &arguments);
                match permission::choice(&question, outcome) {
                    Some(0) => {}
                    Some(1) => {
                        let connectors = self.engine.connectors.as_ref();
                        if let Some(Err(error)) = connectors.map(|all| all.always_allow(&tool)) {
                            ui::warn(&format!("not saved: {error}"));
                        }
                    }
                    _ => {
                        let result = connectors::failed("The user declined this tool call.");
                        return self.give(id, result).await;
                    }
                }
                self.run_connector(id, &tool, arguments).await
            }
        }
    }

    /// The person allowed the call: it runs from now on.
    fn started(&mut self, call: &Value) {
        let started = json!({ "type": "tool_execution_update", "toolCallId": call });
        for update in self.translator.updates(&started) {
            self.tell(update);
        }
    }

    // ── connectors ───────────────────────────────────────────────────────────

    async fn connector_call(&mut self, message: &Value) -> Result<(), String> {
        let id = message["requestId"].as_str().unwrap_or_default();
        let name = message["toolName"].as_str().unwrap_or_default();
        let call = match &self.engine.connectors {
            Some(connectors) => connectors.call(name, &message["arguments"]),
            None => Call::Answer(connectors::failed(&format!("{name} is not available."))),
        };
        let (tool, arguments) = match call {
            Call::Answer(result) => return self.give(id, result).await,
            Call::Run(tool, arguments) => (tool, arguments),
        };
        if self.stopping {
            return self.give(id, connectors::failed("Stopped.")).await;
        }
        let args = &message["arguments"];
        let asks = tool.asks() && self.engine.approval != Approval::Auto;
        if asks && self.translator.call(None, name, args).is_none() {
            self.late_call(|start| start["toolName"] == name && start["args"] == *args)
                .await;
        }
        if self.engine.is_closed(id) {
            return Ok(());
        }
        let about = self.translator.call(None, name, args);
        if asks {
            self.rest(id).await?;
            self.ask(id, about, &tool.question(id, &arguments));
            self.open
                .insert(id.to_string(), Open::Connector(tool, arguments));
            return Ok(());
        }
        if let Some(about) = about {
            self.started(&json!(about.tool_call_id));
        }
        self.run_connector(id, &tool, arguments).await
    }

    async fn run_connector(
        &mut self,
        id: &str,
        tool: &Tool,
        arguments: Map<String, Value>,
    ) -> Result<(), String> {
        self.rest(id).await?;
        if let Some(connectors) = &mut self.engine.connectors {
            connectors.run(id, tool, arguments);
        }
        Ok(())
    }

    /// Let the engine's time limit of a minute rest, while the person decides
    /// and while the tool works: some start a machine first (spec FR-19).
    async fn rest(&mut self, id: &str) -> Result<(), String> {
        let command = json!({ "type": "external_tool_waiting", "requestId": id, "waiting": true });
        self.engine.send(command).await.map(|_| ())
    }

    async fn give(&mut self, id: &str, result: Value) -> Result<(), String> {
        let reply = json!({ "type": "external_tool_response", "requestId": id, "result": result });
        self.engine.send(reply).await.map(|_| ())
    }

    // ── messages during a turn ───────────────────────────────────────────────

    async fn steer(
        &mut self,
        prompt: Prompt,
        done: oneshot::Sender<Steered>,
    ) -> Result<(), String> {
        if !self.in_turn || self.stopping {
            let _ = done.send(Steered::PromptRequired);
            return Ok(());
        }
        let command = images::prompt_with(&mut self.engine, &prompt.message, prompt.images).await;
        let command = match command {
            Ok(command) => command,
            Err(error) => {
                ui::warn(&format!("a message was not taken: {error}"));
                let _ = done.send(Steered::Failed);
                return Ok(());
            }
        };
        // Those before it first.
        if !self.running || !self.steers.waiting.is_empty() {
            self.steers.waiting.push_back(command);
            let _ = done.send(Steered::Injected);
            return Ok(());
        }
        let id = self.engine.send(queued(&command, "steer")).await?;
        self.steers.sent.insert(id, (command, done));
        Ok(())
    }

    /// Whether `response` answers a command about these messages.
    fn steer_answered(&mut self, response: &Value) -> bool {
        let id = response["id"].as_str().unwrap_or_default();
        if self.steers.aborts.remove(id) {
            self.steers.given_back += count(&response["data"]["steer"]);
            return true;
        }
        let Some((command, done)) = self.steers.sent.remove(id) else {
            return false;
        };
        let _ = done.send(match engine::answer(response.clone()) {
            Ok(data) => {
                let entry = data["entryId"].as_str().unwrap_or_default();
                self.steers.queued.push((entry.to_string(), command));
                Steered::Injected
            }
            Err(error) => {
                ui::warn(&format!("a message was not taken: {error}"));
                Steered::Failed
            }
        });
        true
    }

    /// After a run of the engine: take back what it did not read.
    async fn take_back(&mut self) -> Result<(), String> {
        while !self.steers.sent.is_empty() || !self.steers.aborts.is_empty() {
            let message = self.engine.next().await?;
            self.handle(message).await?;
        }
        let mut queued = std::mem::take(&mut self.steers.queued);
        // The engine reads them in order, so the last ones were unread.
        let read = queued.len() - std::mem::take(&mut self.steers.given_back).min(queued.len());
        let given_back = queued.split_off(read);
        let mut unread = Vec::new();
        for (entry, command) in queued {
            let cancel = json!({ "type": "cancel_queued", "entryId": entry });
            if self.engine.request(cancel).await?["outcome"] == "cancelled" {
                unread.push(command);
            }
        }
        unread.extend(given_back.into_iter().map(|(_, command)| command));
        for command in unread.into_iter().rev() {
            self.steers.waiting.push_front(command);
        }
        Ok(())
    }

    /// The turn is over with messages nobody read, because it was stopped or
    /// failed: the agent reads them with the client's next prompt.
    async fn keep_unread(&mut self) {
        for command in std::mem::take(&mut self.steers.waiting) {
            if let Err(error) = self.engine.request(queued(&command, "nextTurn")).await {
                ui::warn(&format!("a message was lost: {error}"));
            }
        }
    }

    // ── turns ────────────────────────────────────────────────────────────────

    /// A message of the person's, and what the agents it started report.
    async fn prompt(
        &mut self,
        prompt: Prompt,
        stop: &CancellationToken,
    ) -> Result<StopReason, String> {
        self.gave_up = false;
        let command = images::prompt_with(&mut self.engine, &prompt.message, prompt.images).await?;
        if stop.is_cancelled() {
            self.stopping = true;
            return Ok(StopReason::Cancelled);
        }
        self.in_turn = true;
        self.last_reply = LastReply::Whole;
        let done = self.whole_turn(command, stop).await;
        self.in_turn = false;
        self.keep_unread().await;
        match done {
            Ok(true) if !self.stopping => Ok(match self.last_reply {
                LastReply::Cut => StopReason::MaxTokens,
                _ => StopReason::EndTurn,
            }),
            Err(error) if !self.stopping && self.last_reply == LastReply::Refused => {
                self.note(format!("{error}\n"));
                Ok(StopReason::Refusal)
            }
            Err(error) if !self.stopping => Err(error),
            _ => Ok(StopReason::Cancelled),
        }
    }

    /// Run `command`, and then what else there is to read: messages that came
    /// too late for a run, and the reports of agents. Whether all completed.
    async fn whole_turn(
        &mut self,
        command: Value,
        stop: &CancellationToken,
    ) -> Result<bool, String> {
        let mut done = self.finish(command, stop).await?;
        let mut wakes = 0;
        while done && !self.stopping {
            if stop.is_cancelled() {
                self.stopping = true;
            } else if let Some(command) = self.steers.waiting.pop_front() {
                let ended = self.finish(command.clone(), stop).await;
                if ended.is_err() && self.stopping {
                    // Refused, because of the stop: it was not read.
                    self.steers.waiting.push_front(command);
                }
                done = ended?;
            } else if wakes < MAX_WAKES && self.reports(stop).await? {
                let Some(wake) = self.engine.agents.take_wake() else {
                    break;
                };
                wakes += 1;
                done = self.finish(wake, stop).await?;
            } else if self.engine.agents.at_work() > 0 {
                // Past the limit agents still finish their work.
                let event = self.next(stop).await?;
                self.take(event).await?;
            } else if self.steers.waiting.is_empty() {
                break;
            }
        }
        Ok(done)
    }

    /// Run a turn to its end, on the next model whenever one's usage is used
    /// up; whether it completed or was stopped.
    async fn finish(&mut self, command: Value, stop: &CancellationToken) -> Result<bool, String> {
        let mut command = command;
        loop {
            let ended = self.turn(command, stop).await?;
            if self.stopping {
                return Ok(false);
            }
            let error = text::plain_error(ended["error"].as_str().unwrap_or_default());
            let gave_up = std::mem::take(&mut self.gave_up);
            match ended["outcome"].as_str() {
                Some("completed") => return Ok(true),
                Some("aborted") if !gave_up => return Ok(false),
                _ => {}
            }
            let limited = gave_up || fallback::is_limited(&error);
            let next = match limited {
                true => fallback::switch(&mut self.engine).await?,
                false => None,
            };
            let Some((from, to)) = next else {
                return Err(if error.is_empty() {
                    "the turn failed".to_string()
                } else if limited {
                    format!("{error} Choose another model to go on.")
                } else {
                    error
                });
            };
            self.note(format!("{from} is out of usage. {to} takes over.\n"));
            self.tell_options().await?;
            if stop.is_cancelled() {
                self.stopping = true;
                return Ok(false);
            }
            command = json!({ "type": "prompt", "message": fallback::TAKE_OVER });
        }
    }

    /// One run of the engine; its `agent_settled`.
    async fn turn(&mut self, command: Value, stop: &CancellationToken) -> Result<Value, String> {
        self.running = true;
        let ended = self.settled(command, stop).await;
        self.running = false;
        self.take_back().await?;
        ended
    }

    async fn settled(&mut self, command: Value, stop: &CancellationToken) -> Result<Value, String> {
        let mut id = self.engine.send(command.clone()).await?;
        let mut again = 0;
        loop {
            let event = self.next(stop).await?;
            let Some(message) = self.take(event).await? else {
                continue;
            };
            if message["type"] == "agent_settled" {
                self.engine.agents.turn_ended();
                if let Some(report) = self.work.turn_ended() {
                    self.tell(report);
                }
                return Ok(message);
            }
            if message["id"] == id.as_str() {
                if !engine::still_ending(&message) || again == engine::SEND_AGAIN {
                    engine::answer(message)?;
                } else if self.stopping {
                    return Err("stopped before it ran".into());
                } else {
                    again += 1;
                    tokio::time::sleep(engine::SEND_PAUSE).await;
                    id = self.engine.send(command.clone()).await?;
                }
            }
        }
    }

    /// Wait until no agent works in the background, or a message comes; whether
    /// reports wait to be read.
    async fn reports(&mut self, stop: &CancellationToken) -> Result<bool, String> {
        while self.engine.agents.any_background()
            && !self.stopping
            && self.steers.waiting.is_empty()
        {
            match tokio::time::timeout(QUIET, self.next(stop)).await {
                Ok(event) => {
                    self.take(event?).await?;
                }
                Err(_) if self.engine.agents.reports() > 0 => return Ok(true),
                Err(_) if self.engine.agents.at_work() == 0 => return Ok(false),
                Err(_) => {}
            }
        }
        Ok(false)
    }

    // ── options ──────────────────────────────────────────────────────────────

    async fn set_option(
        &mut self,
        id: &str,
        value: &str,
    ) -> Result<Vec<SessionConfigOption>, String> {
        match id {
            "mode" => {
                let mode = <Approval as ValueEnum>::from_str(value, false)
                    .map_err(|_| format!("no mode {value:?}"))?;
                self.engine
                    .request(json!({ "type": "set_approval_mode", "mode": mode.as_str() }))
                    .await?;
                self.engine.approval = mode;
                self.tell(SessionUpdate::CurrentModeUpdate(CurrentModeUpdate::new(
                    mode.as_str(),
                )));
            }
            "model" => {
                self.engine.request_for_model("set_model", value).await?;
            }
            "thinking" => {
                self.engine
                    .request(json!({ "type": "set_thinking_level", "level": value }))
                    .await?;
            }
            _ => return Err(format!("no option {id:?}")),
        }
        self.tell_options().await
    }

    async fn tell_options(&mut self) -> Result<Vec<SessionConfigOption>, String> {
        let options = options(&mut self.engine).await?;
        self.tell(SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(
            options.clone(),
        )));
        Ok(options)
    }
}

const MODES: [(Approval, &str, &str); 3] = [
    (Approval::Ask, "Ask", "Asks before edits and commands"),
    (
        Approval::AutoEdits,
        "Auto edits",
        "Edits files, asks before commands",
    ),
    (Approval::Auto, "Auto", "Asks nothing"),
];

/// The modes to choose from. The keelgate build asks nothing, so it has one.
fn offered() -> impl Iterator<Item = &'static (Approval, &'static str, &'static str)> {
    MODES
        .iter()
        .filter(|(mode, ..)| cfg!(feature = "full") || *mode == Approval::Auto)
}

/// The modes, for clients that do not know the options yet.
pub fn modes(current: Approval) -> SessionModeState {
    let modes = offered()
        .map(|(mode, name, about)| {
            SessionMode::new(mode.as_str(), *name).description(about.to_string())
        })
        .collect();
    SessionModeState::new(current.as_str(), modes)
}

/// What the person can change, with its value now.
pub async fn options(engine: &mut Engine) -> Result<Vec<SessionConfigOption>, String> {
    let state = engine.request(json!({ "type": "get_state" })).await?;
    let models = engine
        .request(json!({ "type": "get_available_models" }))
        .await?;
    let levels = engine
        .request(json!({ "type": "get_available_thinking_levels" }))
        .await?;
    let word = |value: &Value| text::clean(value.as_str().unwrap_or_default());
    let modes = offered()
        .map(|(mode, name, about)| {
            SessionConfigSelectOption::new(mode.as_str(), *name).description(about.to_string())
        })
        .collect::<Vec<_>>();
    let mut all =
        vec![
            SessionConfigOption::select("mode", "Approval", engine.approval.as_str(), modes)
                .category(SessionConfigOptionCategory::Mode),
        ];
    let model = |row: &Value, id: &str| format!("{}/{}", word(&row["provider"]), word(&row[id]));
    let rows = models["models"].as_array().into_iter().flatten();
    let rows: Vec<_> = rows
        .map(|row| {
            let id = model(row, "id");
            SessionConfigSelectOption::new(id.clone(), id)
        })
        .collect();
    all.push(
        SessionConfigOption::select("model", "Model", model(&state, "modelId"), rows)
            .category(SessionConfigOptionCategory::Model),
    );
    let levels: Vec<_> = levels["levels"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|level| SessionConfigSelectOption::new(word(level), word(level)))
        .collect();
    let level = word(&state["thinkingLevel"]);
    if levels.len() > 1 && !level.is_empty() {
        all.push(
            SessionConfigOption::select("thinking", "Thinking", level, levels)
                .category(SessionConfigOptionCategory::ThoughtLevel),
        );
    }
    Ok(all)
}

/// A `prompt` command as one for the engine's queue.
fn queued(prompt: &Value, deliver_as: &str) -> Value {
    let mut command = prompt.clone();
    command["type"] = json!("queue_message");
    command["deliverAs"] = json!(deliver_as);
    command
}

fn count(messages: &Value) -> usize {
    messages.as_array().map_or(0, Vec::len)
}

/// The text a `write` replaces.
fn old_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}
