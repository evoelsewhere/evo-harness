//! `evo acp`: Evo as the agent of an editor or another app, over the Agent
//! Client Protocol version 1 (docs/features/acp).
//!
//! Standard output belongs to the protocol: nothing here may print to it.

mod content;
mod history;
mod permission;
mod session;
mod translate;
mod work;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, AuthMethod, AuthMethodTerminal, CancelNotification, CloseSessionRequest,
    CloseSessionResponse, ContentBlock, Implementation, InitializeRequest, InitializeResponse,
    LoadSessionRequest, LoadSessionResponse, McpCapabilities, McpServer, Meta, NewSessionRequest,
    NewSessionResponse, PromptCapabilities, PromptRequest, PromptResponse, ResumeSessionRequest,
    ResumeSessionResponse, SessionCapabilities, SessionCloseCapabilities, SessionConfigOption,
    SessionConfigOptionValue, SessionId, SessionModeState, SessionNotification,
    SessionResumeCapabilities, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse,
    SetSessionModeRequest, SetSessionModeResponse, StopReason,
};
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::{
    on_receive_notification, on_receive_request, Agent, Client, Error, JsonRpcMessage,
    JsonRpcRequest, Stdio, UntypedMessage,
};
use evo_mcp::{AppServer, ServerConfig};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::cli::{Options, VERSION};
use crate::connectors::Sent;
use crate::engine::{self, Engine};
use crate::fallback::Backups;
use crate::{agents, info, login, pane, ui, Failure};
use session::{Ask, Steered, Worker};

const ENDED: &str = "the session has ended";

/// After this the process ends, whatever is still closing: engines end with
/// it by themselves.
const CLOSE_WITHIN: Duration = Duration::from_secs(5);

/// How long an earlier process may still hold a session. Its engine ends half a
/// second after a client that was killed.
const FREE_WITHIN: Duration = Duration::from_secs(10);

const STEERING: &str = "_session/steering";

/// A message for the turn that runs (spec FR-14). Not part of the protocol yet:
/// the name and the answers are those other agents already use.
#[derive(Debug, Clone)]
struct SteerRequest {
    session_id: SessionId,
    prompt: Vec<ContentBlock>,
}

impl JsonRpcMessage for SteerRequest {
    fn matches_method(method: &str) -> bool {
        method == STEERING
    }

    fn method(&self) -> &str {
        STEERING
    }

    fn to_untyped_message(&self) -> Result<UntypedMessage, Error> {
        let params = json!({ "sessionId": self.session_id, "prompt": self.prompt });
        UntypedMessage::new(STEERING, params)
    }

    fn parse_message(method: &str, params: &Value) -> Result<Self, Error> {
        if !Self::matches_method(method) {
            return Err(Error::method_not_found());
        }
        let wrong = |error: serde_json::Error| invalid(error.to_string());
        Ok(Self {
            session_id: serde_json::from_value(params["sessionId"].clone()).map_err(wrong)?,
            prompt: serde_json::from_value(params["prompt"].clone()).map_err(wrong)?,
        })
    }
}

impl JsonRpcRequest for SteerRequest {
    type Response = Value;
}

/// What a client gets of a session it opens.
struct Opened {
    id: SessionId,
    modes: SessionModeState,
    choices: Vec<SessionConfigOption>,
}

/// How a session is opened.
enum Open {
    New,
    /// An earlier one; `show`: with its messages.
    Again {
        id: SessionId,
        show: bool,
    },
}

struct Session {
    asks: mpsc::UnboundedSender<Ask>,
    cwd: PathBuf,
    /// Stops the turn that runs.
    turn: Option<CancellationToken>,
}

struct Server {
    options: Options,
    sessions: Mutex<HashMap<SessionId, Session>>,
}

pub async fn serve(options: &Options) -> Result<u8, Failure> {
    if options.resume.is_some()
        || options.fork.is_some()
        || options.continue_last
        || options.worktree.is_some()
        || options.cwd.is_some()
    {
        return Err(Failure::Usage(
            "the client chooses the folder and the session: leave out --cwd, --resume, --continue, --fork and --worktree".into(),
        ));
    }
    let server = Arc::new(Server {
        options: options.clone(),
        sessions: Mutex::default(),
    });
    let (new, resume, load, prompt, steer, cancel, mode, option, close) = (
        server.clone(),
        server.clone(),
        server.clone(),
        server.clone(),
        server.clone(),
        server.clone(),
        server.clone(),
        server.clone(),
        server.clone(),
    );
    // Handlers run one after the other: what takes time goes on in a task.
    let connection = Agent
        .v1()
        .name("evo")
        .on_receive_request(
            async move |_: InitializeRequest, responder, _| responder.respond(hello()),
            on_receive_request!(),
        )
        .on_receive_request(
            async move |request: NewSessionRequest, responder, client: ConnectionTo<Client>| {
                let server = new.clone();
                tokio::spawn(async move {
                    let direct = direct(request.meta.as_ref());
                    let (cwd, servers) = (request.cwd, (request.mcp_servers, direct));
                    let opened = server.open(Open::New, cwd, servers, client).await;
                    let _ = responder.respond_with_result(opened.map(|opened| {
                        NewSessionResponse::new(opened.id)
                            .modes(opened.modes)
                            .config_options(opened.choices)
                    }));
                });
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |request: ResumeSessionRequest, responder, client: ConnectionTo<Client>| {
                let server = resume.clone();
                tokio::spawn(async move {
                    let direct = direct(request.meta.as_ref());
                    let (cwd, servers) = (request.cwd, (request.mcp_servers, direct));
                    let again = Open::Again {
                        id: request.session_id,
                        show: false,
                    };
                    let opened = server.open(again, cwd, servers, client).await;
                    let _ = responder.respond_with_result(opened.map(|opened| {
                        ResumeSessionResponse::new()
                            .modes(opened.modes)
                            .config_options(opened.choices)
                    }));
                });
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |request: LoadSessionRequest, responder, client: ConnectionTo<Client>| {
                let server = load.clone();
                tokio::spawn(async move {
                    let direct = direct(request.meta.as_ref());
                    let (cwd, servers) = (request.cwd, (request.mcp_servers, direct));
                    let again = Open::Again {
                        id: request.session_id,
                        show: true,
                    };
                    let opened = server.open(again, cwd, servers, client).await;
                    let _ = responder.respond_with_result(opened.map(|opened| {
                        LoadSessionResponse::new()
                            .modes(opened.modes)
                            .config_options(opened.choices)
                    }));
                });
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |request: SteerRequest, responder, _| {
                let answer = steer.steer(request);
                tokio::spawn(async move {
                    let outcome = match answer {
                        Ok(answer) => answer.await.map_err(|_| failed(ENDED)),
                        Err(error) => Err(error),
                    };
                    let answer = outcome.map(|outcome| json!({ "outcome": outcome.as_str() }));
                    let _ = responder.respond_with_result(answer);
                });
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |request: PromptRequest, responder, _| {
                let id = request.session_id.clone();
                let ended = match prompt.start_turn(request) {
                    Ok(ended) => ended,
                    Err(error) => return responder.respond_with_error(error),
                };
                let server = prompt.clone();
                tokio::spawn(async move {
                    let ended = ended.await;
                    if let Some(session) = server.sessions().get_mut(&id) {
                        session.turn = None;
                    }
                    let _ = responder.respond_with_result(match ended {
                        Ok(Ok(reason)) => Ok(PromptResponse::new(reason)),
                        Ok(Err(error)) => Err(turn_failed(error)),
                        Err(_) => Err(failed(ENDED)),
                    });
                });
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_notification(
            async move |notice: CancelNotification, _| {
                if let Some(session) = cancel.sessions().get(&notice.session_id) {
                    session.turn.iter().for_each(CancellationToken::cancel);
                }
                Ok(())
            },
            on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: SetSessionModeRequest, responder, _| {
                let done = mode.set(&request.session_id, "mode", &request.mode_id.to_string());
                tokio::spawn(async move {
                    let done = done.await.map(|_| SetSessionModeResponse::new());
                    let _ = responder.respond_with_result(done);
                });
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |request: SetSessionConfigOptionRequest, responder, _| {
                let value = match &request.value {
                    SessionConfigOptionValue::ValueId { value } => value.to_string(),
                    _ => return responder.respond_with_error(invalid("the value must be a text")),
                };
                let done = option.set(&request.session_id, &request.config_id.to_string(), &value);
                tokio::spawn(async move {
                    let done = done.await.map(SetSessionConfigOptionResponse::new);
                    let _ = responder.respond_with_result(done);
                });
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |request: CloseSessionRequest, responder, _| {
                let session = close.sessions().remove(&request.session_id);
                let Some(session) = session else {
                    return responder.respond_with_error(unknown(&request.session_id));
                };
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(CLOSE_WITHIN, end(session)).await;
                    let _ = responder.respond(CloseSessionResponse::new());
                });
                Ok(())
            },
            on_receive_request!(),
        )
        .connect_to(Stdio::new());
    let ended = tokio::select! {
        ended = connection => ended.map_err(|error| Failure::Failed(error.to_string())),
        () = pane::stopped() => Err(Failure::Stopped),
    };
    let sessions = std::mem::take(&mut *server.sessions());
    let closing: Vec<_> = sessions
        .into_values()
        .map(|session| tokio::spawn(end(session)))
        .collect();
    let _ = tokio::time::timeout(CLOSE_WITHIN, async {
        for session in closing {
            let _ = session.await;
        }
    })
    .await;
    ended.map(|()| 0)
}

async fn end(session: Session) {
    let (done, closed) = oneshot::channel();
    if session.asks.send(Ask::Close(done)).is_ok() {
        let _ = closed.await;
    }
}

fn hello() -> InitializeResponse {
    let login = AuthMethodTerminal::new("evo-login", "Connect a model provider")
        .description("Sign in or enter an API key in a terminal".to_string())
        .args(vec!["acp".into(), "--login".into()]);
    InitializeResponse::new(ProtocolVersion::V1)
        .agent_capabilities(
            AgentCapabilities::new()
                .load_session(true)
                .prompt_capabilities(PromptCapabilities::new().image(true).embedded_context(true))
                .mcp_capabilities(McpCapabilities::new().http(true).sse(true))
                .session_capabilities(
                    SessionCapabilities::new()
                        .resume(SessionResumeCapabilities::new())
                        .close(SessionCloseCapabilities::new()),
                ),
        )
        .auth_methods(match cfg!(feature = "full") {
            true => vec![AuthMethod::Terminal(login)],
            // The keelgate build has no sign-ins.
            false => Vec::new(),
        })
        .agent_info(Implementation::new("evo", VERSION).title("Evo".to_string()))
        .meta(Meta::from_iter([(
            "steering".to_string(),
            json!({ "supported": true }),
        )]))
}

impl Server {
    fn sessions(&self) -> MutexGuard<'_, HashMap<SessionId, Session>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn open(
        &self,
        which: Open,
        cwd: PathBuf,
        (servers, direct): (Vec<McpServer>, Vec<String>),
        client: ConnectionTo<Client>,
    ) -> Result<Opened, Error> {
        if !cwd.is_absolute() || !cwd.is_dir() {
            let shown = cwd.display();
            return Err(invalid(format!(
                "cwd must be an absolute path to a folder: {shown}"
            )));
        }
        let servers = servers
            .into_iter()
            .map(|server| app_server(server, &cwd))
            .collect::<Result<Vec<_>, _>>()?;
        let mut options = self.options.clone();
        options.cwd = Some(cwd.clone());
        // Its answers are not a choice of one: the agent asks in its reply.
        let without = options.exclude_tools.take();
        options.exclude_tools =
            Some(without.map_or("ask_user".into(), |w| format!("{w},ask_user")));

        let (options, session, id) = match &which {
            Open::New => engine::pick_session(&options).await.map_err(from)?,
            Open::Again { id, .. } => {
                self.earlier(id, &cwd).await?;
                let id = id.to_string();
                (options, engine::Session::Id(id.clone()), Some(id))
            }
        };
        let id = SessionId::new(id.unwrap_or_else(|| {
            use evo_harness::session::types::IdGenerator;
            evo_harness::session::session::DefaultIdGenerator.next()
        }));
        let mut engine =
            Engine::start_with_connectors(&options, &session, Sent { servers, direct })
                .await
                .map_err(from)?;
        if engine.has_no_model() {
            engine.stop().await;
            return Err(sign_in());
        }
        let made = async {
            engine.backups = Backups::chosen(&mut engine, &options).await?;
            // With every event of the subagents: the client sees their calls.
            let mut subscribe = agents::subscribe();
            subscribe["body"]["level"] = json!("full");
            engine.send(subscribe).await?;
            let earlier = match which {
                Open::Again { show: true, .. } => info::messages(&mut engine).await?,
                _ => Vec::new(),
            };
            Ok::<_, Failure>((session::options(&mut engine).await?, earlier))
        };
        let (choices, earlier) = match made.await {
            Ok(made) => made,
            Err(failure) => {
                engine.stop().await;
                return Err(from(failure));
            }
        };
        // It says so on another pipe, which can be read later.
        if engine.has_no_model() {
            engine.stop().await;
            return Err(sign_in());
        }
        // What a file held before an earlier `write` is not known any more.
        let translator = translate::Translator::new(cwd.clone(), |_| None);
        for update in history::updates(&earlier, translator) {
            let _ = client.send_notification(SessionNotification::new(id.clone(), update));
        }
        let modes = session::modes(engine.approval);
        let (asks, wanted) = mpsc::unbounded_channel();
        let session = Session {
            asks,
            cwd: cwd.clone(),
            turn: None,
        };
        self.sessions().insert(id.clone(), session);
        tokio::spawn(Worker::new(engine, client, id.clone(), cwd, wanted).run());
        Ok(Opened { id, modes, choices })
    }

    /// Check that the session `id` of the folder `cwd` can be opened again, and
    /// wait until an earlier process has let it go.
    async fn earlier(&self, id: &SessionId, cwd: &Path) -> Result<(), Error> {
        if self.sessions().contains_key(id) {
            return Err(invalid(format!("the session {id} is already open")));
        }
        let all = info::sessions().await.map_err(from)?;
        // The whole id: the start of one is for people.
        let Some(session) = all.into_iter().find(|s| s.id == id.to_string()) else {
            return Err(unknown(id));
        };
        if !engine::same_folder(Path::new(&session.cwd), cwd) {
            let folder = session.cwd;
            return Err(invalid(format!(
                "the session belongs to another folder: {folder}"
            )));
        }
        let end = tokio::time::Instant::now() + FREE_WITHIN;
        while in_use(Path::new(&session.path)) {
            if tokio::time::Instant::now() > end {
                return Err(failed(format!("the session {id} is open in another evo")));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }

    /// Hand a message to the turn that runs. Whether one does is for the
    /// session to say: only it knows when a turn is over.
    fn steer(&self, request: SteerRequest) -> Result<oneshot::Receiver<Steered>, Error> {
        let sessions = self.sessions();
        let session = sessions
            .get(&request.session_id)
            .ok_or_else(|| unknown(&request.session_id))?;
        let prompt = content::prompt(&request.prompt, &session.cwd).map_err(invalid)?;
        let (done, outcome) = oneshot::channel();
        session
            .asks
            .send(Ask::Steer(prompt, done))
            .map_err(|_| failed(ENDED))?;
        Ok(outcome)
    }

    /// Hand the prompt to its session; how the turn ends comes later.
    fn start_turn(
        &self,
        request: PromptRequest,
    ) -> Result<oneshot::Receiver<Result<StopReason, String>>, Error> {
        let mut sessions = self.sessions();
        let session = sessions
            .get_mut(&request.session_id)
            .ok_or_else(|| unknown(&request.session_id))?;
        if session.turn.is_some() {
            return Err(invalid("the session still works on the message before"));
        }
        let prompt = content::prompt(&request.prompt, &session.cwd).map_err(invalid)?;
        let (stop, (done, ended)) = (CancellationToken::new(), oneshot::channel());
        session
            .asks
            .send(Ask::Prompt(prompt, stop.clone(), done))
            .map_err(|_| failed(ENDED))?;
        session.turn = Some(stop);
        Ok(ended)
    }

    /// Change an option of a session. The order of calls is kept.
    fn set(
        &self,
        session: &SessionId,
        id: &str,
        value: &str,
    ) -> impl std::future::Future<Output = Result<Vec<SessionConfigOption>, Error>> + Send + 'static
    {
        let (done, changed) = oneshot::channel();
        let sent = match self.sessions().get(session) {
            Some(session) => session
                .asks
                .send(Ask::SetOption {
                    id: id.to_string(),
                    value: value.to_string(),
                    done,
                })
                .map_err(|_| failed(ENDED)),
            None => Err(unknown(session)),
        };
        async move {
            sent?;
            match changed.await {
                Ok(options) => options.map_err(invalid),
                Err(_) => Err(failed(ENDED)),
            }
        }
    }
}

/// Whether an engine has the session at `path` open: it holds a lock beside it
/// for as long as it lives (`claim_session_lock` in `evo-engine`).
fn in_use(path: &Path) -> bool {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let lock = PathBuf::from(format!("{}.lock", path.display()));
    let Ok(file) = std::fs::File::options().write(true).open(lock) else {
        return false; // Never locked, or the engine tells what is wrong.
    };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

/// The servers whose tools the client wants offered themselves, however many
/// tools there are (spec FR-23).
fn direct(meta: Option<&Meta>) -> Vec<String> {
    let names = meta.and_then(|meta| meta.get("evo")?["directMcpServers"].as_array());
    let names = names.into_iter().flatten();
    names
        .filter_map(|name| Some(name.as_str()?.to_string()))
        .collect()
}

/// A server the client sends, as `evo-mcp` connects one.
fn app_server(server: McpServer, cwd: &Path) -> Result<AppServer, Error> {
    let mut config = ServerConfig::default();
    let name = match server {
        McpServer::Stdio(server) => {
            config.command = Some(server.command.display().to_string());
            config.args = server.args;
            config.env = server.env.into_iter().map(|v| (v.name, v.value)).collect();
            config.cwd = Some(cwd.display().to_string());
            server.name
        }
        McpServer::Http(server) => {
            config.kind = Some("http".into());
            config.url = Some(server.url);
            config.headers = pairs(server.headers.into_iter().map(|h| (h.name, h.value)));
            server.name
        }
        McpServer::Sse(server) => {
            config.kind = Some("sse".into());
            config.url = Some(server.url);
            config.headers = pairs(server.headers.into_iter().map(|h| (h.name, h.value)));
            server.name
        }
        _ => return Err(invalid("evo cannot use this kind of MCP server")),
    };
    Ok(AppServer {
        name,
        config,
        defaults: BTreeMap::new(),
        tools: None,
        ask_by_default: Vec::new(),
    })
}

fn pairs(all: impl Iterator<Item = (String, String)>) -> BTreeMap<String, String> {
    all.collect()
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(-32602, message)
}

fn failed(message: impl Into<String>) -> Error {
    Error::new(-32603, message)
}

/// Why a turn failed. An answer of the provider keeps its text, and its status
/// is in the data as well (spec FR-18).
fn turn_failed(message: String) -> Error {
    let status = http_status(&message);
    let error = failed(message);
    match status {
        Some(status) => error.data(json!({ "evo": { "httpStatus": status } })),
        None => error,
    }
}

/// The status in the engine's `http error 403: …` (`AiError` in `evo-ai`).
fn http_status(message: &str) -> Option<u16> {
    let (status, _) = message.strip_prefix("http error ")?.split_once(':')?;
    status.parse().ok()
}

fn sign_in() -> Error {
    let message = format!("No model is connected. {}", login::HOW_TO_CONNECT);
    Error::new(-32000, message)
}

fn unknown(session: &SessionId) -> Error {
    invalid(format!("no session {session}"))
}

fn from(failure: Failure) -> Error {
    let message = failure.message();
    ui::warn(&message);
    failed(message)
}
