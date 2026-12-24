//! `evo acp`: Evo as the agent of an editor or another app, over the Agent
//! Client Protocol version 1 (docs/features/acp).
//!
//! Standard output belongs to the protocol: nothing here may print to it.

mod content;
mod permission;
mod session;
mod translate;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, AuthMethod, AuthMethodTerminal, CancelNotification, CloseSessionRequest,
    CloseSessionResponse, Implementation, InitializeRequest, InitializeResponse, McpCapabilities,
    McpServer, NewSessionRequest, NewSessionResponse, PromptCapabilities, PromptRequest,
    PromptResponse, SessionCapabilities, SessionCloseCapabilities, SessionConfigOption,
    SessionConfigOptionValue, SessionId, SetSessionConfigOptionRequest,
    SetSessionConfigOptionResponse, SetSessionModeRequest, SetSessionModeResponse, StopReason,
};
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::{
    on_receive_notification, on_receive_request, Agent, Client, Error, Stdio,
};
use evo_mcp::{AppServer, ServerConfig};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::cli::{Options, VERSION};
use crate::engine::{self, Engine};
use crate::fallback::Backups;
use crate::{agents, login, pane, ui, Failure};
use session::{Ask, Worker};

/// After this the process ends, whatever is still closing: engines end with
/// it by themselves.
const CLOSE_WITHIN: Duration = Duration::from_secs(5);

struct Session {
    asks: mpsc::UnboundedSender<Ask>,
    cwd: std::path::PathBuf,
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
    let (new, prompt, cancel, mode, option, close) = (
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
                    let _ = responder.respond_with_result(server.open(request, client).await);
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
                        Ok(Err(error)) => Err(failed(error)),
                        Err(_) => Err(failed("the session has ended")),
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
                .prompt_capabilities(PromptCapabilities::new().image(true).embedded_context(true))
                .mcp_capabilities(McpCapabilities::new().http(true).sse(true))
                .session_capabilities(
                    SessionCapabilities::new().close(SessionCloseCapabilities::new()),
                ),
        )
        .auth_methods(vec![AuthMethod::Terminal(login)])
        .agent_info(Implementation::new("evo", VERSION).title("Evo".to_string()))
}

impl Server {
    fn sessions(&self) -> MutexGuard<'_, HashMap<SessionId, Session>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn open(
        &self,
        request: NewSessionRequest,
        client: ConnectionTo<Client>,
    ) -> Result<NewSessionResponse, Error> {
        let cwd = request.cwd;
        if !cwd.is_absolute() || !cwd.is_dir() {
            let shown = cwd.display();
            return Err(invalid(format!(
                "cwd must be an absolute path to a folder: {shown}"
            )));
        }
        let servers = request
            .mcp_servers
            .into_iter()
            .map(|server| app_server(server, &cwd))
            .collect::<Result<Vec<_>, _>>()?;
        let mut options = self.options.clone();
        options.cwd = Some(cwd.clone());
        // Its answers are not a choice of one: the agent asks in its reply.
        let without = options.exclude_tools.take();
        options.exclude_tools =
            Some(without.map_or("ask_user".into(), |w| format!("{w},ask_user")));

        let (options, session, id) = engine::pick_session(&options).await.map_err(from)?;
        let id = SessionId::new(id.unwrap_or_else(|| {
            use evo_harness::session::types::IdGenerator;
            evo_harness::session::session::DefaultIdGenerator.next()
        }));
        let mut engine = Engine::start_with_connectors(&options, &session, servers)
            .await
            .map_err(from)?;
        if engine.has_no_model() {
            engine.stop().await;
            return Err(sign_in());
        }
        let made = async {
            engine.backups = Backups::chosen(&mut engine, &options).await?;
            engine.send(agents::subscribe()).await?;
            Ok::<_, Failure>(session::options(&mut engine).await?)
        };
        let choices = match made.await {
            Ok(choices) => choices,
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
        let modes = session::modes(engine.approval);
        let (asks, wanted) = mpsc::unbounded_channel();
        let session = Session {
            asks,
            cwd: cwd.clone(),
            turn: None,
        };
        self.sessions().insert(id.clone(), session);
        tokio::spawn(Worker::new(engine, client, id.clone(), cwd, wanted).run());
        Ok(NewSessionResponse::new(id)
            .modes(modes)
            .config_options(choices))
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
            .map_err(|_| failed("the session has ended"))?;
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
                .map_err(|_| failed("the session has ended")),
            None => Err(unknown(session)),
        };
        async move {
            sent?;
            match changed.await {
                Ok(options) => options.map_err(invalid),
                Err(_) => Err(failed("the session has ended")),
            }
        }
    }
}

/// A server the client sends, as `evo-mcp` connects one.
fn app_server(server: McpServer, cwd: &std::path::Path) -> Result<AppServer, Error> {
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
