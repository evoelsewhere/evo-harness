//! Output modes. Mirrors the v1-relevant slice of the TS
//! `packages/coding-agent/src/modes/{print-mode,json-event,rpc-mode}.ts` — the
//! three run shapes a harness-backed CLI needs:
//!
//! - [`print`] — single-shot: send the prompt(s), print the final assistant
//!   text (or the error) to stdout, exit. Mirrors TS `runPrintMode` (text mode).
//! - [`json`] — single-shot streaming: emit each harness event as a JSON line
//!   on stdout, then the final outcome. Mirrors TS `runPrintMode`
//!   (`mode === "json"`) + [`json_event::toJsonEvent`].
//! - [`interactive`] — a minimal line-oriented REPL: read prompts from stdin,
//!   run each, print the assistant text, loop until EOF / `/exit`. v1 does NOT
//!   port the TS `InteractiveMode` TUI (`modes/interactive/*` — a full terminal
//!   UI with Ink/React components); this is a deliberately minimal replacement,
//!   documented in the initial port notes (retired).
//!
//! All three drive the same `AgentHarness` via `AgentLane::prompt_text`.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::io::{BufRead, IsTerminal, Write};
use std::sync::{Arc, Mutex};

use evo_agent::events::AgentEvent;
use evo_ai::types::{AssistantMessage, Content, ImageContent, StopReason, UserMessage};
use evo_harness::agent_harness::{
    AgentHarness, AgentLane, CompactionOutcome, CompactionResult, HarnessRunOutcome,
};
use evo_harness::events::{HarnessEvent, RunEndOutcome};
use evo_harness::session::session::SessionEntryCommit;
use evo_harness::session::types::{
    BranchBounds, Entry, EntryCursor, EntryOrder, EntryQuery, LaneRecord, RecordQuery,
};

use crate::args::Args;
use crate::rpc::protocol as rpc_protocol;
use crate::rpc::writer::{start_rpc_writer, write_agent_event, write_line, RpcWriter};

/// `rpc` mode: a headless JSONL command loop (the server-side agent).
///
/// Reads one JSON command per line from stdin (`{id?, type, ...}`), drives the
/// `main` lane, and writes one JSON object per line to stdout:
/// - fine-grained `AgentEvent`s via [`agent_event_json`] (each carries `type`),
/// - a `{"type":"response","id":<id>,"status":"ok"|"error",...}` per command.
///
/// Commands: `prompt` and `compact` (drive the lane),
/// `abort`, `get_state`, `set_model`,
/// `set_thinking_level`, `ping`, `stop`. `stop` (or stdin
/// EOF) ends the loop. This is the process `evo-server` spawns and that
/// `evo --connect` talks to. Mirrors TS `runRpcMode` / `modes/rpc`.
///
/// The extension `UiDialog` mailbox is bridged over the same channel: the host
/// emits `{"type":"ui_dialog_request","requestId","toolCallId","ui"}`, and the
/// client answers with `{"type":"ui_dialog_response","requestId","answer"}` (or
/// `"cancelled":true`). A `prompt` runs in its own task so this loop keeps
/// reading — that is what lets `abort` and dialog answers arrive mid-run.
/// The model catalog an RPC session serves and, for a live engine, the
/// context that hot-swaps provider runtimes when credentials change.
pub struct RpcProviders<'a> {
    /// Shared with the reload context, so a reload is visible immediately.
    pub catalog: Arc<std::sync::RwLock<Vec<evo_ai::Model>>>,
    /// `None` (tests, embedded hosts): credential changes need a restart.
    pub reload: Option<&'a crate::session::ReloadContext>,
    /// Turn checkpoints of this chat's folder (`checkpoints.rs`,
    /// docs/features/source-control); `None` (tests, embedded hosts): none
    /// are taken.
    pub checkpoints: Option<Arc<crate::checkpoints::Checkpoints>>,
}

impl From<Vec<evo_ai::Model>> for RpcProviders<'static> {
    fn from(catalog: Vec<evo_ai::Model>) -> Self {
        Self {
            catalog: Arc::new(std::sync::RwLock::new(catalog)),
            reload: None,
            checkpoints: None,
        }
    }
}

impl RpcProviders<'_> {
    fn snapshot(&self) -> Vec<evo_ai::Model> {
        self.catalog
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

pub async fn rpc(
    harness: &AgentHarness,
    mut agent_events: Option<tokio::sync::broadcast::Receiver<AgentEvent>>,
    model_catalog: RpcProviders<'_>,
    ui_dialog: evo_extensions::UiDialogMailbox,
    oauth_snapshot: Option<Arc<evo_extensions::RegistrySnapshot>>,
    message_updates: crate::args::RpcMessageUpdates,
) -> i32 {
    rpc_with_io(
        harness,
        agent_events.take(),
        model_catalog,
        ui_dialog,
        oauth_snapshot,
        message_updates,
        tokio::io::BufReader::new(tokio::io::stdin()),
        std::io::stdout(),
    )
    .await
}

/// Opt-in, payload-free stage markers. An unmatched begin identifies an
/// unfinished await, not its cause. Enqueue completion is NOT pipe delivery.
struct RpcPhaseTiming {
    phase: &'static str,
    started: Option<std::time::Instant>,
}

impl RpcPhaseTiming {
    fn start(enabled: bool, phase: &'static str) -> Self {
        let started = enabled.then(std::time::Instant::now);
        if enabled {
            eprintln!("EVO_RPC_DIAGNOSTICS phase={phase} event=begin");
        }
        Self { phase, started }
    }

    fn finish(self) {
        if let Some(started) = self.started {
            eprintln!(
                "EVO_RPC_DIAGNOSTICS phase={} event=end elapsed_ns={}",
                self.phase,
                started.elapsed().as_nanos()
            );
        }
    }
}

/// Owner id of the host UI's side chat thread (plugin owners are their load ids).
const RPC_SIDE_CHAT_OWNER: u64 = u64::MAX;

async fn rpc_with_io<'p, R, W>(
    harness: &AgentHarness,
    mut agent_events: Option<tokio::sync::broadcast::Receiver<AgentEvent>>,
    model_catalog: impl Into<RpcProviders<'p>>,
    ui_dialog: evo_extensions::UiDialogMailbox,
    oauth_snapshot: Option<Arc<evo_extensions::RegistrySnapshot>>,
    message_updates: crate::args::RpcMessageUpdates,
    mut input: R,
    output: W,
) -> i32
where
    R: tokio::io::AsyncBufRead + Unpin,
    W: Write + Send + 'static,
{
    let phase_diagnostics =
        std::env::var_os("EVO_RPC_DIAGNOSTICS").is_some_and(|value| value != "0");
    let setup_timing = RpcPhaseTiming::start(phase_diagnostics, "setup_to_ready_enqueue");
    let rpc_providers: RpcProviders<'p> = model_catalog.into();
    let mut command_tasks: Vec<RetainedRpcTask<()>> = Vec::new();
    let lane: Arc<dyn AgentLane> = harness.lane("main");
    // An incognito chat's turns carry no preview (shell-hosted-engines FR-6).
    let incognito = rpc_providers.reload.is_some_and(|ctx| ctx.args.incognito);
    // The host UI's side chat (`side_question`): one tool-free thread that
    // reads this conversation and never writes it, run beside the main lane.
    let side_questions = crate::side_questions::SideQuestions::default();
    // One blocking writer owns stdout. Producers only enqueue bounded messages,
    // so pipe backpressure never blocks a Tokio worker on IO or a std mutex.
    let (stdout, writer_task, writer_failed) = start_rpc_writer(output, message_updates);
    let writer_task = RetainedRpcTask::new(writer_task, writer_failed.clone());
    let pump_stop = tokio_util::sync::CancellationToken::new();
    let external_tools =
        crate::rpc::external_tools::ExternalTools::new(stdout.clone(), Arc::downgrade(&lane));
    external_tools.set_role_source(role_source(harness, rpc_cwd(&rpc_providers)));
    // A channel's role: this engine coordinates the channel instead of
    // running a model (docs/features/evo-mates/spec.md, FR-14).
    crate::channel::coordinator::install(external_tools.clone(), stdout.clone());
    // Its model only routes `auto` messages: the person's choice, else the
    // cheapest connected fit model (FR-28).
    if let Some(channel) = crate::channel::coordinator::active() {
        let models: Vec<evo_ai::Model> = {
            let catalog = rpc_providers
                .catalog
                .read()
                .unwrap_or_else(|e| e.into_inner());
            crate::channel::router::router_models(&catalog, channel.router_choice())
                .into_iter()
                .cloned()
                .collect()
        };
        if let Some(model) = models.first().cloned() {
            let _ = lane.set_model(model).await;
        }
        channel.set_router_models(models);
    }
    let mut external_names = Vec::new();
    let mut owner = RpcOwner {
        harness,
        backend: external_tools.clone(),
        run_cancel: tokio_util::sync::CancellationToken::new(),
        pump_stop: pump_stop.clone(),
        failed: writer_failed.clone(),
        mailbox: ui_dialog.clone(),
        armed: true,
    };

    // Publish generic commit metadata after successful Session appends. The
    // event is intentionally not a durable-state payload: consumers reread
    // the canonical branch and use this only as an invalidation signal.
    let (commit_tx, mut commit_rx) = tokio::sync::broadcast::channel::<SessionEntryCommit>(256);
    harness
        .session()
        .set_entry_commit_publisher(Some(commit_tx.clone()));
    let commit_task = {
        let out = stdout.clone();
        tokio::spawn(async move {
            loop {
                let commit = match commit_rx.recv().await {
                    Ok(commit) => commit,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                let event = serde_json::json!({
                    "type": "session_entry_committed",
                    "entryId": commit.entry_id,
                    "entryType": commit.entry_type,
                    "customType": commit.custom_type,
                    "lane": commit.lane,
                });
                write_line(&out, &event).await;
            }
        })
    };

    let commit_task = RetainedRpcTask::new(commit_task, pump_stop.clone());

    // Session mesh: this session is the root node; mesh events go out as
    // `{"type":"mesh",…}` lines at the level the client subscribed to.
    let hub_session =
        crate::mesh::router().set_root(&harness.session().storage().metadata().id, "");
    let mesh_subscriber = crate::mesh::router().subscriber();
    // Mail and commands for nodes of other engines go to the client (the
    // shell's hub) whatever it subscribed to
    // (docs/features/session-roles-and-mail/spec.md, FR-6).
    let mut hub_outbox = crate::mesh::router().link_hub(&hub_session);
    let mesh_task = {
        let out = stdout.clone();
        let stop = pump_stop.clone();
        let mut feed = crate::mesh::router().feed();
        let level = mesh_subscriber.level_handle();
        tokio::spawn(async move {
            loop {
                let item = tokio::select! {
                    _ = stop.cancelled() => break,
                    Some(envelope) = hub_outbox.recv() => {
                        if let Ok(value) = serde_json::to_value(&envelope) {
                            write_line(&out, &value).await;
                        }
                        continue;
                    }
                    item = feed.recv() => item,
                };
                match item {
                    Ok((event_level, envelope)) => {
                        if crate::mesh::Subscriber::wants(&level, event_level) {
                            if let Ok(value) = serde_json::to_value(&envelope) {
                                write_line(&out, &value).await;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    };
    let mesh_task = RetainedRpcTask::new(mesh_task, pump_stop.clone());

    // A completion response is queued only after its final events, so a
    // subsequent prompt cannot overtake the previous run's agent_end.
    let (event_flush_tx, mut event_flush_rx) =
        tokio::sync::mpsc::unbounded_channel::<tokio::sync::oneshot::Sender<()>>();
    // Stream fine-grained AgentEvents as JSONL until the receiver closes.
    let event_task = agent_events.take().map(|mut rx| {
        let out = stdout.clone();
        let stop = pump_stop.clone();
        tokio::spawn(async move {
            loop {
                let received = tokio::select! {
                    _ = stop.cancelled() => {
                        drain_rpc_events(&out, &mut rx).await;
                        break;
                    }
                    Some(done) = event_flush_rx.recv() => {
                        drain_rpc_events(&out, &mut rx).await;
                        let _ = done.send(());
                        continue;
                    }
                    event = rx.recv() => event,
                };
                match received {
                    Ok(event) => write_agent_event(&out, &event).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    });

    let event_task = event_task.map(|task| RetainedRpcTask::new(task, pump_stop.clone()));
    let event_flush = event_task.as_ref().map(|_| event_flush_tx);

    // Bridge the extension `UiDialog` mailbox over the rpc channel so a
    // permission-gate extension can ask the client a question mid-run: we emit
    // `{"type":"ui_dialog_request",…}` and answer it from a
    // `{"type":"ui_dialog_response",…}` on stdin. Without this a headless run
    // leaves the mailbox detached and every `UiDialog` call fails.
    ui_dialog.attach();
    let dialog_task = {
        let mailbox = ui_dialog.clone();
        let out = stdout.clone();
        let stop = pump_stop.clone();
        tokio::spawn(async move {
            let mut shown = std::collections::HashSet::new();
            while !stop.is_cancelled() {
                // This **is** the external UI in `--remote` mode, so it claims
                // ownership: the local TUI must not also take from the queue.
                mailbox.set_external_takeover(true);
                // Skip plugin-reserved requests: a remote client takes those
                // through `RelayUiDialog`, and consuming them here would leave
                // the question unanswered on both ends.
                while let Some(request) =
                    mailbox.take_pending_filtered(|r| !mailbox.is_reserved(&r.request_id))
                {
                    let event = crate::remote::protocol::RemoteEvent::UiDialogRequest {
                        request_id: request.request_id.clone(),
                        tool_call_id: request.tool_call_id,
                        ui: request.ui,
                    };
                    write_line(&out, &serde_json::to_value(event).unwrap()).await;
                    shown.insert(request.request_id);
                }
                let closed: Vec<String> = shown
                    .iter()
                    .filter(|id| !mailbox.is_pending(id))
                    .cloned()
                    .collect();
                for request_id in closed {
                    shown.remove(&request_id);
                    let event = crate::remote::protocol::RemoteEvent::UiDialogClosed { request_id };
                    write_line(&out, &serde_json::to_value(event).unwrap()).await;
                }
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(30)) => {}
                }
            }
        })
    };

    let dialog_task = RetainedRpcTask::new(dialog_task, pump_stop.clone());

    // A `prompt` runs in a spawned task so this loop keeps reading stdin while
    // the run is active — otherwise `abort` and `ui_dialog_response` could not
    // be delivered mid-run. Only one prompt may be in flight at a time.
    let run_active = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut run_task: Option<OwnedRpcRun> = None;
    let mut run_cancel = tokio_util::sync::CancellationToken::new();
    let mut cancel_on_exit = false;

    // Background provider changes (a finished sign-in, a models.dev update)
    // hot-swap provider runtimes here and tell the client, without touching
    // the command loop. Only a live engine (with a reload context) does this.
    let provider_task = rpc_providers.reload.map(|ctx| {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        crate::provider_login::set_event_sink(tx);
        let harness = harness.clone();
        let ctx = ctx.clone();
        let out = stdout.clone();
        let stop = pump_stop.clone();
        tokio::spawn(async move {
            // models.dev is the model database; revalidate it in the background.
            tokio::spawn(async {
                match crate::models_dev::refresh(false).await {
                    Ok(true) => crate::provider_login::notify(None, "models_dev"),
                    Ok(false) => {}
                    Err(error) => eprintln!("[evo] models.dev refresh failed: {error}"),
                }
            });
            loop {
                let event = tokio::select! {
                    _ = stop.cancelled() => break,
                    event = rx.recv() => match event { Some(event) => event, None => break },
                };
                let reload = match crate::session::reload_providers(&harness, &ctx).await {
                    Ok(reloaded) => serde_json::to_value(reloaded).unwrap_or_default(),
                    Err(error) => serde_json::json!({"error": error}),
                };
                write_line(
                    &out,
                    &serde_json::json!({
                        "type": "providers_changed",
                        "provider": event.provider,
                        "reason": event.reason,
                        "reload": reload,
                    }),
                )
                .await;
            }
        })
    });
    let _provider_task = provider_task.map(|task| RetainedRpcTask::new(task, pump_stop.clone()));
    // Office documents (`office.rs`): previews and versions answer during a
    // run; a live engine also reports changed Office files in its folder.
    let office_chat = crate::office::OfficeChat {
        cwd: rpc_cwd(&rpc_providers),
        session_id: harness.session().storage().metadata().id.clone(),
        run_active: Arc::clone(&run_active),
    };
    crate::office::set_chat_id(&office_chat.session_id);
    let _office_watch = rpc_providers
        .reload
        .and_then(|_| crate::office::watch_office_files(office_chat.clone(), stdout.clone()));

    // Turn checkpoints (docs/features/source-control, FR-9 – FR-13): read the
    // turn numbers and close a turn an earlier engine left open, off the loop.
    let checkpoints = rpc_providers.checkpoints.clone();
    if let Some(checkpoints) = &checkpoints {
        let (checkpoints, harness) = (Arc::clone(checkpoints), harness.clone());
        command_tasks.push(RetainedRpcTask::new(
            tokio::spawn(async move { checkpoints.recover(&harness).await }),
            writer_failed.clone(),
        ));
    }

    // Background agents started by an earlier engine of this session ran in
    // that process and are gone: queue their missing reports for the next run.
    let lost_agents = rpc_report_lost_background_agents(harness).await;

    let mut ready = rpc_protocol::ready(message_updates);
    if !lost_agents.is_empty() {
        ready["lostBackgroundAgents"] = serde_json::json!(lost_agents);
    }
    write_line(&stdout, &ready).await;
    setup_timing.finish();

    loop {
        let incoming = tokio::select! {
            _ = writer_failed.cancelled() => {
                cancel_on_exit = true;
                break;
            }
            line = crate::rpc::framing::read_frame(&mut input) => line,
        };
        let line = match incoming {
            Ok(Some(line)) => line,
            Ok(None) => break, // EOF
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                // Oversized frame: reject it but keep the engine alive.
                eprintln!("[evo] rpc stdin error: {error}");
                if crate::rpc::framing::discard_frame(&mut input)
                    .await
                    .is_err()
                {
                    run_cancel.cancel();
                    let _ = lane.abort().await;
                    external_tools.shutdown();
                    writer_failed.cancel();
                    cancel_on_exit = true;
                    break;
                }
                write_line(
                    &stdout,
                    &rpc_protocol::response(
                        None,
                        "invalid_request",
                        Err(format!(
                            "request exceeds the {} byte frame limit; reduce attachments",
                            rpc_protocol::MAX_FRAME_BYTES
                        )),
                    ),
                )
                .await;
                continue;
            }
            Err(error) => {
                eprintln!("[evo] rpc stdin error: {error}");
                run_cancel.cancel();
                let _ = lane.abort().await;
                external_tools.shutdown();
                writer_failed.cancel();
                cancel_on_exit = true;
                break;
            }
        };
        let line = match std::str::from_utf8(&line) {
            Ok(line) => line.trim(),
            Err(_) => {
                run_cancel.cancel();
                let _ = lane.abort().await;
                external_tools.shutdown();
                writer_failed.cancel();
                cancel_on_exit = true;
                break;
            }
        };
        if line.is_empty() {
            continue;
        }
        let msg: serde_json::Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(error) => {
                write_line(
                    &stdout,
                    &rpc_protocol::response(
                        None,
                        "invalid_request",
                        Err(format!("invalid json: {error}")),
                    ),
                )
                .await;
                continue;
            }
        };
        let id = msg.get("id").cloned().unwrap_or(serde_json::Value::Null);
        let kind = msg
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // Every frame but a prompt must parse as a command of the table
        // (`rpc_protocol::Command`) before it is handled.
        let command = if kind == "prompt" {
            None
        } else {
            match serde_json::from_value::<rpc_protocol::Request>(msg.clone()) {
                Ok(request) => Some(request.command),
                Err(_) => {
                    let error = if rpc_protocol::SUPPORTED_COMMANDS.contains(&kind.as_str()) {
                        "invalid command payload".to_string()
                    } else {
                        format!("unknown command type: {kind}")
                    };
                    write_line(
                        &stdout,
                        &rpc_protocol::response(Some(id.clone()), &kind, Err(error)),
                    )
                    .await;
                    continue;
                }
            }
        };

        match kind.as_str() {
            "mesh" => {
                let reply = match serde_json::from_value::<crate::mesh::Envelope>(msg) {
                    // Mail for this session (from the hub: another session's note).
                    Ok(envelope) if envelope.kind == evo_protocol::mesh::Kind::Mail => {
                        // A channel takes its seats' turns and hand-offs itself.
                        let taken = match crate::channel::coordinator::active() {
                            Some(channel) => channel.on_mail(harness, &envelope).await,
                            None => None,
                        };
                        let response = match taken {
                            Some(answer) => crate::mesh::Envelope::response(
                                crate::mesh::router().next_id(),
                                &envelope,
                                Ok(answer),
                            ),
                            None => crate::mesh::receive_mail(harness, &envelope).await,
                        };
                        serde_json::to_value(response).into_iter().collect()
                    }
                    // The hub's answer to mail or `peers` this engine sent it
                    // (session-roles-and-mail FR-6): nothing to answer back.
                    Ok(envelope) if envelope.kind == evo_protocol::mesh::Kind::Res => {
                        crate::mesh::router().on_answer(&envelope);
                        Vec::new()
                    }
                    Ok(envelope) => {
                        let (response, replay) =
                            crate::mesh::router().handle(&envelope, &mesh_subscriber);
                        std::iter::once(response)
                            .chain(replay)
                            .filter_map(|e| serde_json::to_value(e).ok())
                            .collect()
                    }
                    Err(error) => vec![rpc_protocol::response(
                        Some(id),
                        "mesh",
                        Err(format!("invalid mesh envelope: {error}")),
                    )],
                };
                for line in reply {
                    write_line(&stdout, &line).await;
                }
                continue;
            }
            "ui_dialog_response" => {
                let request_id = msg
                    .get("requestId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let result = if msg
                    .get("cancelled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    ui_dialog.cancel(&request_id)
                } else {
                    let answer = msg
                        .get("answer")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    ui_dialog.respond(&request_id, answer)
                };
                if msg.get("id").is_some() {
                    let response = match result {
                        Ok(()) => rpc_protocol::response(
                            Some(id),
                            "ui_dialog_response",
                            Ok(Some(
                                serde_json::json!({"accepted":true,"requestId":request_id}),
                            )),
                        ),
                        Err(error) => {
                            rpc_protocol::response(Some(id), "ui_dialog_response", Err(error))
                        }
                    };
                    write_line(&stdout, &response).await;
                } else if let Err(error) = result {
                    eprintln!("[evo] ui_dialog_response: {error}");
                }
                continue;
            }
            // Office preview and versions (`office.rs`): off the reader loop,
            // since an exact conversion can take seconds.
            "office_preview" | "document_versions_get" | "document_versions_act" => {
                command_tasks.retain(|task| !task.is_finished());
                let (out, chat, request, kind) = (
                    stdout.clone(),
                    office_chat.clone(),
                    msg.clone(),
                    kind.clone(),
                );
                command_tasks.push(RetainedRpcTask::new(
                    tokio::spawn(async move {
                        let result = crate::office::rpc(&kind, &request, &chat).await;
                        write_line(
                            &out,
                            &rpc_protocol::response(Some(id), &kind, result.map(Some)),
                        )
                        .await;
                    }),
                    writer_failed.clone(),
                ));
                continue;
            }
            // A commit message drafted on the chat's model (commit_message.rs):
            // off the reader loop, since the model takes seconds.
            "draft_commit_message" => {
                command_tasks.retain(|task| !task.is_finished());
                let (out, harness, request) = (stdout.clone(), harness.clone(), msg.clone());
                command_tasks.push(RetainedRpcTask::new(
                    tokio::spawn(async move {
                        let result = crate::commit_message::draft(&harness, &request).await;
                        write_line(
                            &out,
                            &rpc_protocol::response(
                                Some(id),
                                "draft_commit_message",
                                result.map(Some),
                            ),
                        )
                        .await;
                    }),
                    writer_failed.clone(),
                ));
                continue;
            }
            "stop" => {
                cancel_on_exit = true;
                run_cancel.cancel();
                let _ = lane.abort().await;
                external_tools.shutdown();
                write_line(
                    &stdout,
                    &rpc_protocol::response(
                        Some(id.clone()),
                        "stop",
                        Ok(Some(serde_json::json!({"stopped": true}))),
                    ),
                )
                .await;
                break;
            }
            "prompt" | "compact" => {
                let compact = kind == "compact";
                if run_active.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    write_line(
                        &stdout,
                        &rpc_protocol::response(
                            Some(id.clone()),
                            &kind,
                            Err("a run is already active".to_string()),
                        ),
                    )
                    .await;
                    continue;
                }
                if let Some(task) = run_task.take() {
                    let _ = task.await;
                }
                run_cancel = tokio_util::sync::CancellationToken::new();
                owner.run_cancel = run_cancel.clone();
                let cancel_task = run_cancel.clone();
                let lane_task = Arc::clone(&lane);
                let out_task = stdout.clone();
                let active_task = Arc::clone(&run_active);
                let mesh_session = harness.session().storage().metadata().id.clone();
                let mailbox_task = ui_dialog.clone();
                let flush_events = event_flush.clone();
                // A prompt is a top-level turn: it gets a checkpoint.
                let checkpoints_task = checkpoints.clone().filter(|_| kind == "prompt");
                let harness_task = harness.clone();
                let instructions = msg
                    .get("customInstructions")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                // The run slot includes validation. Reader/control traffic keeps
                // flowing while the single bounded blocking worker decodes.
                // Rejections receive ONE failed prompt response, no acceptance,
                // no model call, no user persistence, and no agent_settled.
                run_task = Some(OwnedRpcRun::new(
                    tokio::spawn(async move {
                        #[cfg(test)]
                        let _finished =
                            crate::rpc::prompt_content::validation_test_hook::for_command(&msg)
                                .map(crate::rpc::prompt_content::validation_test_hook::RunFinished);
                        let validation_timing =
                            RpcPhaseTiming::start(phase_diagnostics, "validation");
                        let content = if compact {
                            Ok(crate::rpc::prompt_content::ParsedPrompt::Legacy(
                                String::new(),
                            ))
                        } else {
                            rpc_validate_prompt(&lane_task, msg, &cancel_task).await
                        };
                        validation_timing.finish();
                        let content = match content {
                            Ok(content) => content,
                            Err(error) => {
                                write_line(
                                    &out_task,
                                    &rpc_protocol::response(Some(id), &kind, Err(error)),
                                )
                                .await;
                                active_task.store(false, std::sync::atomic::Ordering::Release);
                                return;
                            }
                        };
                        // `UserPromptSubmit` hooks: block the prompt, or add context.
                        let content = if compact {
                            content
                        } else {
                            match rpc_prompt_hooks(content, &mesh_session).await {
                                Ok(content) => content,
                                Err(reason) => {
                                    write_line(
                                        &out_task,
                                        &rpc_protocol::response(
                                            Some(id),
                                            &kind,
                                            Err(format!("Blocked by a hook: {reason}")),
                                        ),
                                    )
                                    .await;
                                    active_task.store(false, std::sync::atomic::Ordering::Release);
                                    return;
                                }
                            }
                        };
                        write_line(
                            &out_task,
                            &rpc_protocol::response(
                                Some(id),
                                &kind,
                                Ok(Some(serde_json::json!({"accepted": true}))),
                            ),
                        )
                        .await;
                        // Where a mate's turn happens, for its brief (FR-50).
                        let brief_place = (!compact).then(mate_brief_log).flatten().map(|log| {
                            let text = crate::channel::coordinator::prompt_text(&content);
                            (log, crate::mates::brief::place_of(&text))
                        });
                        crate::mesh::session_run(&mesh_session, true, None);
                        // A turn's totals count what the run adds after here
                        // (a compaction is not a turn).
                        let turn_start = if compact {
                            None
                        } else {
                            Some(rpc_turn_start(&lane_task).await)
                        };
                        // The folder as the turn starts, taken off this task;
                        // file-changing calls wait for it (checkpoints.rs).
                        let checkpoint_turn = checkpoints_task
                            .as_ref()
                            .and_then(|checkpoints| checkpoints.begin(&harness_task));
                        let outcome_cancel = cancel_task.clone();
                        let execute_timing = RpcPhaseTiming::start(phase_diagnostics, "execute");
                        let result = if compact {
                            rpc_compact_cancellable(&lane_task, instructions, cancel_task).await
                        } else if let Some(channel) = crate::channel::coordinator::active() {
                            crate::usage_log::set_mates_run(false);
                            // A channel's message goes to its mates, not a model.
                            let text = crate::channel::coordinator::prompt_text(&content);
                            channel.turn(&harness_task, text, cancel_task).await
                        } else {
                            // A mate's heartbeat turn counts as Evo Mates' work (FR-71).
                            let text = crate::channel::coordinator::prompt_text(&content);
                            crate::usage_log::set_mates_run(
                                text.trim_start().starts_with("<evo-mates-heartbeat"),
                            );
                            rpc_prompt_cancellable(&lane_task, content, cancel_task).await
                        };
                        execute_timing.finish();
                        let flush_timing = RpcPhaseTiming::start(phase_diagnostics, "event_flush");
                        if let Some(flush) = flush_events {
                            let (done, drained) = tokio::sync::oneshot::channel();
                            if flush.send(done).is_ok() {
                                let _ = drained.await;
                            }
                        }
                        flush_timing.finish();
                        let (outcome, aborted, error) = match &result {
                            Ok(value) => {
                                let outcome = value
                                    .get("outcome")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("completed")
                                    .to_string();
                                let error = value
                                    .get("error")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_owned);
                                (outcome.clone(), outcome == "aborted", error)
                            }
                            Err(error) if outcome_cancel.is_cancelled() => {
                                ("aborted".to_string(), true, Some(error.clone()))
                            }
                            Err(ref error) => ("failed".to_string(), false, Some(error.clone())),
                        };
                        // Recovery may leave a continuable run behind an abort, so the
                        // settlement carries what the client needs to offer "continue".
                        let resume_timing =
                            RpcPhaseTiming::start(phase_diagnostics, "pending_resume");
                        let pending_resume = lane_task.has_pending_resume().await;
                        resume_timing.finish();
                        let summary = result
                            .as_ref()
                            .ok()
                            .and_then(|value| value.get("summary"))
                            .cloned();
                        // A seat's report is its line in the channel: everything it
                        // wrote this turn, not only its last message, which a
                        // tool call (a reaction, a hand-off) may leave empty
                        // (e2e bug A).
                        let seat_text = match (&turn_start, compact) {
                            (Some(start), false)
                                if crate::session_roles::current_is_channel_seat() =>
                            {
                                Some(rpc_turn_text(&lane_task, start.clone()).await)
                            }
                            _ => None,
                        }
                        .filter(|text| !text.trim().is_empty());
                        // A turn's report (a compaction is not a turn).
                        let report = (!compact).then(|| {
                            let status = match outcome.as_str() {
                                "completed" => crate::mesh::RunStatus::Done,
                                "aborted" => crate::mesh::RunStatus::Cancelled,
                                _ => crate::mesh::RunStatus::Failed,
                            };
                            let text = seat_text
                                .clone()
                                .or_else(|| {
                                    result
                                        .as_ref()
                                        .ok()
                                        .and_then(|value| value.get("finalText"))
                                        .and_then(|text| text.as_str())
                                        .map(str::to_owned)
                                })
                                .or_else(|| error.clone())
                                .unwrap_or_default();
                            (status, text)
                        });
                        crate::mesh::session_run(&mesh_session, false, report);
                        // A mate's finished turn leaves a line for its other
                        // places' briefs (FR-50).
                        if let (Some((log, place)), "completed") = (&brief_place, outcome.as_str())
                        {
                            let reply = result
                                .as_ref()
                                .ok()
                                .and_then(|value| value.get("finalText"))
                                .and_then(|text| text.as_str())
                                .unwrap_or_default();
                            if let Some(text) = crate::mates::brief::summary(reply) {
                                let entry = crate::mates::brief::Entry {
                                    at: rpc_now_ms(),
                                    session: mesh_session.clone(),
                                    place: place.clone(),
                                    text,
                                };
                                if let Err(error) = crate::mates::brief::record(log, &entry) {
                                    tracing::warn!("could not note the mate's work: {error}");
                                }
                            }
                        }
                        let checkpoint = match (checkpoints_task, checkpoint_turn) {
                            (Some(checkpoints), Some(started)) => {
                                let run_id = result
                                    .as_ref()
                                    .ok()
                                    .and_then(|value| value.get("runId"))
                                    .and_then(|value| value.as_str());
                                checkpoints
                                    .finish(
                                        started,
                                        &harness_task,
                                        run_id,
                                        turn_start.clone().unwrap_or((None, 0)),
                                    )
                                    .await
                            }
                            _ => None,
                        };
                        let turn = match turn_start {
                            Some(start) => {
                                let final_text = result
                                    .as_ref()
                                    .ok()
                                    .and_then(|value| value.get("finalText"))
                                    .and_then(|text| text.as_str());
                                Some(
                                    rpc_turn_totals(
                                        &lane_task,
                                        start,
                                        &mesh_session,
                                        final_text,
                                        incognito,
                                    )
                                    .await,
                                )
                            }
                            None => None,
                        };
                        let mut settled = serde_json::json!({
                            "type": "agent_settled",
                            "runId": result.as_ref().ok().and_then(|value| value.get("runId")),
                            "outcome": outcome,
                            "aborted": aborted,
                            "error": error,
                            "summary": summary,
                            // The run's last reply: a mate's heartbeat turn that
                            // has nothing to say stays silent (evo-mates FR-64).
                            "finalText": result.as_ref().ok().and_then(|value| value.get("finalText")),
                            // A `compact` command's run: it has no turn of its
                            // own, so its outcome says nothing about the last one.
                            "compact": compact,
                            "pendingResume": pending_resume,
                            // Present when this settlement also aborted a run:
                            // the queue the abort reclaimed, so nothing staged
                            // is silently swallowed.
                            "reclaimed": result
                                .as_ref()
                                .ok()
                                .and_then(|value| value.get("reclaimed"))
                                .cloned(),
                        });
                        // What the run used, for the shell's turn record
                        // (docs/features/shell-hosted-engines/spec.md, FR-6).
                        if let Some(turn) = turn {
                            settled["turn"] = turn;
                        }
                        // The files the turn changed, in a repository
                        // (docs/features/source-control/plan.md, 3.3).
                        if let Some(checkpoint) =
                            checkpoint.and_then(|checkpoint| serde_json::to_value(checkpoint).ok())
                        {
                            settled["checkpoint"] = checkpoint;
                        }
                        let enqueue_timing =
                            RpcPhaseTiming::start(phase_diagnostics, "settled_enqueue");
                        write_line(&out_task, &settled).await;
                        enqueue_timing.finish();
                        if !compact {
                            crate::hooks::stop(&outcome);
                        }
                        mailbox_task.cancel_all();
                        active_task.store(false, std::sync::atomic::Ordering::Release);
                    }),
                    run_cancel.clone(),
                ));
                continue;
            }
            _ => {}
        }

        // A prompt never gets here: the match above handles it.
        let Some(command) = command else { continue };
        let result = commands::answer(
            commands::Answerer {
                harness,
                lane: &lane,
                rpc_providers: &rpc_providers,
                oauth_snapshot: &oauth_snapshot,
                checkpoints: &checkpoints,
                external_tools: &external_tools,
                external_names: &mut external_names,
                run_active: &run_active,
                run_cancel: &run_cancel,
                side_questions: &side_questions,
            },
            command,
            &kind,
            &msg,
        )
        .await;

        let response = rpc_protocol::response(Some(id.clone()), &kind, result.map(Some));
        write_line(&stdout, &response).await;
    }

    // EOF closes the input half of the protocol, not an accepted prompt.
    // There can be no more dialog answers, so release approvals, then await the
    // run before SessionShutdown can unload plugins or the runtime exits.
    ui_dialog.detach();
    crate::hooks::session_end("exit").await;
    if cancel_on_exit {
        run_cancel.cancel();
        let _ = lane.abort().await;
    }
    // EOF makes future external replies impossible. Disable the backend before
    // joining, without cancelling an otherwise healthy model-only run.
    external_tools.shutdown();
    for task in command_tasks {
        let _ = task.await;
    }
    let mut exit_code = 0;
    // A broken transport during healthy EOF waiting must still cancel the run.
    if let Some(mut task) = run_task {
        let result = tokio::select! {
            biased;
            result = &mut task => result,
            _ = writer_failed.cancelled() => {
                run_cancel.cancel();
                let _ = lane.abort().await;
                external_tools.shutdown();
                task.await
            }
        };
        if let Err(error) = result {
            eprintln!("[evo] rpc prompt task failed: {error}");
            exit_code = 1;
        }
    }
    pump_stop.cancel();
    harness.session().set_entry_commit_publisher(None);
    // Accepted writers have finished. Close the last local sender and let the
    // receiver forward queued commits before the output writer is flushed.
    drop(commit_tx);
    if let Err(error) = commit_task.await {
        eprintln!("[evo] rpc commit event task failed: {error}");
        exit_code = 1;
    }
    let _ = dialog_task.await;
    let _ = mesh_task.await;
    if let Some(task) = event_task {
        let _ = task.await;
    }
    // All producers have joined; close the queue and flush every queued line.
    drop(stdout);
    match writer_task.await {
        Ok(Ok(())) => {}
        error => {
            eprintln!("[evo] rpc output failed: {error:?}");
            exit_code = 1;
        }
    }
    owner.armed = false;
    exit_code
}

// All dispatcher-created tasks have a retained join, including writer/pumps
// and extension commands. Root cancellation transfers ownership to cleanup;
// never abort a future which may be joining spawn_blocking work. Cleanup needs
// the Tokio runtime to remain alive; an OS write already in progress and plugin
// callbacks cannot be forcibly preempted safely.
type OwnedRpcRun = RetainedRpcTask<()>;
struct RetainedRpcTask<T: Send + 'static> {
    task: Option<tokio::task::JoinHandle<T>>,
    cancel: tokio_util::sync::CancellationToken,
}
impl<T: Send + 'static> RetainedRpcTask<T> {
    fn new(task: tokio::task::JoinHandle<T>, cancel: tokio_util::sync::CancellationToken) -> Self {
        Self {
            task: Some(task),
            cancel,
        }
    }
    fn is_finished(&self) -> bool {
        self.task.as_ref().is_none_or(|task| task.is_finished())
    }
}
impl<T: Send + 'static> std::future::Future for RetainedRpcTask<T> {
    type Output = Result<T, tokio::task::JoinError>;
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let result = std::future::Future::poll(
            std::pin::Pin::new(self.task.as_mut().expect("RPC task already joined")),
            cx,
        );
        if result.is_ready() {
            self.task.take();
        }
        result
    }
}
impl<T: Send + 'static> Drop for RetainedRpcTask<T> {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            // Pruning a completed command must not cancel a healthy transport.
            if !task.is_finished() {
                self.cancel.cancel();
            }
            tokio::spawn(async move {
                if let Err(error) = task.await {
                    eprintln!("[evo] cancelled RPC task cleanup failed: {error}");
                }
            });
        }
    }
}

// Synchronous cleanup survives cancellation/drop of the RPC owner future.
// The run is signalled before retiring waiters, preserving aborted settlement.
struct RpcOwner<'a> {
    harness: &'a AgentHarness,
    backend: Arc<crate::rpc::external_tools::ExternalTools>,
    run_cancel: tokio_util::sync::CancellationToken,
    pump_stop: tokio_util::sync::CancellationToken,
    failed: tokio_util::sync::CancellationToken,
    mailbox: evo_extensions::UiDialogMailbox,
    armed: bool,
}
impl Drop for RpcOwner<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.run_cancel.cancel();
            self.backend.shutdown();
            self.failed.cancel();
            self.pump_stop.cancel();
            self.mailbox.detach();
            self.harness.session().set_entry_commit_publisher(None);
        }
    }
}

mod cli;
mod commands;
mod prompt;
mod settings;
mod state;

use cli::*;
use prompt::*;
use settings::*;
use state::*;

pub use cli::{interactive_repl, json, print};
pub(crate) use state::{branch_entry_query, branch_snapshot};

#[cfg(test)]
#[path = "modes/checkpoints_tests.rs"]
mod checkpoints_tests;
#[cfg(test)]
#[path = "rpc/native_dispatch_tests.rs"]
mod native_dispatch_tests;
#[cfg(test)]
#[path = "modes/run_guard_tests.rs"]
mod run_guard_tests;
#[cfg(test)]
#[path = "modes/transcript_page_tests.rs"]
mod transcript_page_tests;
#[cfg(test)]
#[path = "modes/turn_totals_tests.rs"]
mod turn_totals_tests;

#[cfg(test)]
mod state_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod page_window_tests;

#[cfg(test)]
mod session_storage_notice_tests;

#[cfg(test)]
mod set_model_mode_tests;
