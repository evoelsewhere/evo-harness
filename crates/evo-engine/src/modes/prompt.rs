//! Running a prompt or a compaction for the RPC loop, and the turn's preview, totals and content.

use super::*;

pub(super) async fn drain_rpc_events(
    out: &RpcWriter,
    events: &mut tokio::sync::broadcast::Receiver<AgentEvent>,
) {
    loop {
        match events.try_recv() {
            Ok(event) => write_agent_event(out, &event).await,
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(_) => break,
        }
    }
}

/// Admission owns and drains its blocking decoder even when cancellation wins.
/// Bounds are per prompt, and the single run slot bounds workers to one.
pub(super) async fn rpc_validate_prompt(
    lane: &Arc<dyn AgentLane>,
    command: serde_json::Value,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<crate::rpc::prompt_content::ParsedPrompt, String> {
    use crate::rpc::prompt_content::parse_prompt_content;
    if cancel.is_cancelled() {
        return Err("Operation aborted during prompt validation".into());
    }
    // Capture the model before decoding. Client set_model is excluded until
    // settlement. The identity recheck below is not a model lock: extensions
    // may still mutate the harness after it, pending a harness-owned run API.
    let model = lane.get_model().await.map_err(|e| e.to_string())?;
    let mut worker = tokio::task::spawn_blocking(move || parse_prompt_content(&command));
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            // abort() cannot preempt an active spawn_blocking decoder. Await it;
            // never drop/detach its JoinHandle and never persist its result.
            let _ = worker.await;
            return Err("Operation aborted during prompt validation".into());
        }
        result = &mut worker => result.map_err(|_| "prompt validation worker failed".to_string())?,
    }?;
    if cancel.is_cancelled() {
        return Err("Operation aborted during prompt validation".into());
    }
    if result.has_images() {
        let current = lane.get_model().await.map_err(|e| e.to_string())?;
        if current.id != model.id || current.provider != model.provider || current.api != model.api
        {
            return Err("model changed during image prompt validation; retry while idle".into());
        }
        if !model.input.contains(&evo_ai::types::InputModality::Image)
            || !current.input.contains(&evo_ai::types::InputModality::Image)
        {
            return Err("selected model does not support image input".into());
        }
    }
    Ok(result)
}

/// Await `abort` while `run` goes on; what `run` ended with, if it ended first.
///
/// A run holds the harness's message gate across awaits (it saves the turn's
/// end so), and `abort` waits for that gate: with the run left unpolled
/// neither would ever go on.
async fn abort_beside<A, R>(
    abort: impl std::future::Future<Output = A>,
    mut run: std::pin::Pin<&mut impl std::future::Future<Output = R>>,
) -> (A, Option<R>) {
    tokio::pin!(abort);
    let mut ended = None;
    loop {
        tokio::select! {
            biased;
            aborted = &mut abort => return (aborted, ended),
            result = run.as_mut(), if ended.is_none() => ended = Some(result),
        }
    }
}

/// Cancellation is delivered even if abort/stop arrives before prompt_text has
/// registered a run. Once active, await its normal aborted outcome and cleanup.
pub(super) async fn rpc_prompt_cancellable(
    lane: &Arc<dyn AgentLane>,
    content: crate::rpc::prompt_content::ParsedPrompt,
    cancel: tokio_util::sync::CancellationToken,
) -> Result<serde_json::Value, String> {
    if cancel.is_cancelled() {
        return Err("Operation aborted".into());
    }
    let prompt = rpc_prompt_content(lane, content);
    tokio::pin!(prompt);
    tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            // `abort()` reclaims the queue atomically. The entries are not
            // dropped: they ride back on the settlement so the client can
            // restore what the user staged while the run was in flight.
            let (aborted, ended) = abort_beside(lane.abort(), prompt.as_mut()).await;
            let result = match (&aborted, ended) {
                (_, Some(result)) => result,
                (Ok(_), None) => prompt.await,
                (Err(_), None) => Err("Operation aborted".to_string()),
            };
            match aborted {
                Ok(reclaimed) => result.map(|mut value| {
                    if let Some(object) = value.as_object_mut() {
                        object.insert(
                            "reclaimed".to_string(),
                            reclaimed_payload(&reclaimed),
                        );
                    }
                    value
                }),
                Err(_) => result,
            }
        }
        result = &mut prompt => result,
    }
}

/// The `Stop` hooks of the keelgate build, after an agent that ended by itself:
/// as long as one blocks, the agent goes on with its reason. The result of the
/// last run, with the outcome of a cancel when one came meanwhile.
#[cfg(not(feature = "full"))]
async fn rpc_stop_hooks(
    lane: &Arc<dyn AgentLane>,
    mut result: Result<serde_json::Value, String>,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<serde_json::Value, String> {
    use crate::hooks::waited;
    for round in 0..waited::MAX_BLOCKS {
        let Ok(ended) = &mut result else { break };
        if ended["outcome"] != "completed" {
            break;
        }
        let said = ended["finalText"].as_str().unwrap_or_default().to_string();
        let feedback = waited::stop(&said, round > 0, cancel).await;
        if cancel.is_cancelled() {
            ended["outcome"] = serde_json::json!("aborted");
            break;
        }
        let Some(feedback) = feedback else { break };
        let more = crate::rpc::prompt_content::ParsedPrompt::Legacy(feedback);
        result = rpc_prompt_cancellable(lane, more, cancel.clone()).await;
    }
    result
}

/// Reclaimed queue entries from an abort, for replies that also settle a run.
pub(super) fn reclaimed_payload(
    result: &evo_harness::agent_harness::AbortResult,
) -> serde_json::Value {
    serde_json::json!({
        "steer": crate::extensions_actions::queued_message_payloads(&result.steer),
        "followUp": crate::extensions_actions::queued_message_payloads(&result.follow_up),
    })
}

/// Compact the branch, unless the caller cancels first.
///
/// Compaction is its own operation kind in the harness: it spends a provider
/// call on the summary, so it takes the same single-run slot and reports the
/// same settlement shape a prompt does.
pub(super) async fn rpc_compact_cancellable(
    lane: &Arc<dyn AgentLane>,
    instructions: Option<String>,
    cancel: tokio_util::sync::CancellationToken,
) -> Result<serde_json::Value, String> {
    let compact = async {
        match lane.compact(instructions.as_deref()).await {
            Ok(result) => Ok(compaction_json(&result)),
            Err(error) => Err(error.to_string()),
        }
    };
    tokio::pin!(compact);
    tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            match abort_beside(lane.abort(), compact.as_mut()).await {
                (_, Some(result)) => result,
                (_, None) => compact.await,
            }
        }
        result = &mut compact => result,
    }
}

/// Reduce a compaction result to what a client needs: the verdict, and a line
/// a transcript can print.
pub(super) fn compaction_json(result: &CompactionResult) -> serde_json::Value {
    let mut value = match &result.outcome {
        CompactionOutcome::Completed { leaf_id, entry } => {
            let (tokens_before, retained) = match entry {
                evo_harness::session::types::Entry::Compaction(compaction) => {
                    (compaction.tokens_before, compaction.retained_tail.len())
                }
                _ => (0, 0),
            };
            serde_json::json!({
                "outcome": "compacted",
                "leafId": leaf_id,
                "tokensBefore": tokens_before,
                "retainedMessages": retained,
                "summary": format!(
                    "Conversation compacted · {} tokens before, {} messages kept.",
                    tokens_before, retained
                ),
            })
        }
        CompactionOutcome::Declined { leaf_id } => serde_json::json!({
            "outcome": "declined",
            "leafId": leaf_id,
            "summary": "Nothing to compact yet.",
        }),
        CompactionOutcome::Aborted { leaf_id } => serde_json::json!({
            "outcome": "aborted",
            "leafId": leaf_id,
            "summary": "Compaction aborted.",
        }),
        CompactionOutcome::Failed { leaf_id, error } => serde_json::json!({
            "outcome": "failed",
            "leafId": leaf_id,
            "error": error.message,
            "summary": format!("Compaction failed: {}", error.message),
        }),
    };
    value["runId"] = serde_json::json!(result.run_id);
    value
}

pub(super) fn rpc_outcome_str(
    outcome: &HarnessRunOutcome,
) -> (&'static str, Option<String>, Option<String>) {
    match outcome {
        HarnessRunOutcome::Completed { final_message, .. } => {
            ("completed", Some(assistant_text(final_message)), None)
        }
        HarnessRunOutcome::Aborted { final_message, .. } => {
            ("aborted", Some(assistant_text(final_message)), None)
        }
        // A failed run can end with nothing to say, which is exactly when the
        // reason matters: rate limits and provider errors live here.
        HarnessRunOutcome::Failed {
            final_message,
            error,
            ..
        } => (
            "failed",
            final_message.as_ref().map(assistant_text),
            Some(error.message.clone()),
        ),
        HarnessRunOutcome::Suspended { .. } => ("suspended", None, None),
    }
}

/// Characters of a run's final text kept as its turn's preview.
pub(super) const TURN_PREVIEW_CHARS: usize = 400;

/// Where a run starts on the lane: its leaf and that entry's seq. The run's
/// own entries come after it.
pub(super) async fn rpc_turn_start(lane: &Arc<dyn AgentLane>) -> (Option<String>, u64) {
    let leaf = lane.get_leaf_id().await.ok().flatten();
    let seq = match &leaf {
        Some(id) => lane
            .get_entry(id)
            .await
            .ok()
            .flatten()
            .map_or(0, |entry| entry.base().seq),
        None => 0,
    };
    (leaf, seq)
}

/// What a finished run used, for its `agent_settled` line's `turn`
/// (docs/features/shell-hosted-engines/spec.md, FR-6; plan 3.3): the tokens
/// and cost of its own responses (the assistant messages it added to the
/// lane after `start`), the model of its last response, and the usage of the
/// session's subagents and plugin children that ended since the last turn
/// (subagents-and-nested-sessions FR-6: a background agent that ends after
/// its turn counts in the next one, a continued agent only with what it used
/// since). `preview` is the start of the final text, with each UI block as
/// its title, left out for an incognito chat.
/// Every text a run wrote, oldest first, each message's own text joined by a
/// blank line (e2e bug A).
pub(super) async fn rpc_turn_text(
    lane: &Arc<dyn AgentLane>,
    start: (Option<String>, u64),
) -> String {
    use evo_harness::session::types::{BranchBounds, Entry, EntryOrder, EntryQuery};
    let (start_leaf, start_seq) = start;
    let entries = lane
        .session_view()
        .find_entries_on_branch(
            &EntryQuery {
                entry_type: Some("message"),
                order: Some(EntryOrder::OldestFirst),
                ..Default::default()
            },
            &BranchBounds {
                stop_at_id: start_leaf.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap_or_default();
    // `None` marks a message that came in during the run (a member's mail):
    // what the seat wrote before it is a line of its own.
    let items: Vec<Option<String>> = entries
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Message(entry)
                if start_leaf.as_deref() != Some(entry.base.id.as_str())
                    && entry.base.seq > start_seq =>
            {
                match &entry.message {
                    evo_agent::AgentMessage::Assistant(message) => {
                        Some(Some(assistant_text(message)))
                    }
                    evo_agent::AgentMessage::User(_) | evo_agent::AgentMessage::Custom(_) => {
                        Some(None)
                    }
                    evo_agent::AgentMessage::ToolResult(_) => None,
                }
            }
            _ => None,
        })
        .collect();
    join_turn_text(&items)
}

/// A run's texts as its report: the texts between two incoming messages
/// joined by a blank line, each stretch apart from the next by
/// [`crate::channel::coordinator::SEGMENT_BREAK`], so the channel posts it as
/// its own line (e2e bug A, product owner's follow-up).
pub fn join_turn_text(items: &[Option<String>]) -> String {
    let mut segments: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for item in items {
        match item {
            Some(text) if !text.trim().is_empty() => current.push(text.trim()),
            Some(_) => {}
            None => {
                if !current.is_empty() {
                    segments.push(current.join("\n\n"));
                    current.clear();
                }
            }
        }
    }
    if !current.is_empty() {
        segments.push(current.join("\n\n"));
    }
    segments.join(crate::channel::coordinator::SEGMENT_BREAK)
}

pub(super) async fn rpc_turn_totals(
    lane: &Arc<dyn AgentLane>,
    start: (Option<String>, u64),
    session_id: &str,
    final_text: Option<&str>,
    incognito: bool,
) -> serde_json::Value {
    use evo_harness::session::types::{BranchBounds, Entry, EntryOrder, EntryQuery};
    let (start_leaf, start_seq) = start;
    let entries = lane
        .session_view()
        .find_entries_on_branch(
            &EntryQuery {
                entry_type: Some("message"),
                order: Some(EntryOrder::NewestFirst),
                ..Default::default()
            },
            &BranchBounds {
                stop_at_id: start_leaf.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap_or_default();
    let (mut input, mut output, mut cache_read, mut cache_write) = (0i64, 0i64, 0i64, 0i64);
    let mut cost = 0.0f64;
    let mut model: Option<(String, String)> = None;
    for entry in entries {
        let Entry::Message(entry) = entry else {
            continue;
        };
        // The run's own entries only: the start leaf and older ones are not.
        if start_leaf.as_deref() == Some(entry.base.id.as_str()) || entry.base.seq <= start_seq {
            continue;
        }
        let evo_agent::AgentMessage::Assistant(message) = &entry.message else {
            continue;
        };
        input += message.usage.input;
        output += message.usage.output;
        cache_read += message.usage.cache_read;
        cache_write += message.usage.cache_write;
        cost += message.usage.cost.total;
        // Newest first: the last response names the model.
        model.get_or_insert_with(|| (message.provider.clone(), message.model.clone()));
    }
    if model.is_none() {
        model = lane
            .get_model()
            .await
            .ok()
            .map(|model| (model.provider.clone(), model.id.clone()));
    }
    let children =
        crate::mesh::router().take_child_usage(&crate::mesh::Address::session(session_id));
    let mut turn = serde_json::json!({
        "provider": model.as_ref().map(|(provider, _)| provider),
        "model": model.as_ref().map(|(_, model)| model),
        "input": input,
        "output": output,
        "cacheRead": cache_read,
        "cacheWrite": cache_write,
        "costUsd": cost,
        "childCostUsd": children.cost,
        "childTokens": children.input + children.output + children.cache_read + children.cache_write,
    });
    // A UI block shows as its title, not its JSON (rich-replies FR-4).
    let preview = final_text
        .map(|text| {
            crate::ui_blocks::preview_text(text)
                .trim()
                .chars()
                .take(TURN_PREVIEW_CHARS)
                .collect::<String>()
        })
        .filter(|text| !text.is_empty() && !incognito);
    if let Some(preview) = preview {
        turn["preview"] = serde_json::json!(preview);
    }
    turn
}

pub(super) async fn rpc_prompt_content(
    lane: &Arc<dyn AgentLane>,
    content: crate::rpc::prompt_content::ParsedPrompt,
) -> Result<serde_json::Value, String> {
    use crate::rpc::prompt_content::ParsedPrompt;
    let result = match content {
        ParsedPrompt::Legacy(text) => lane.prompt_text(&text, Vec::new()).await,
        ParsedPrompt::Blocks(blocks) => {
            lane.prompt_message(evo_agent::AgentMessage::User(UserMessage::new(
                evo_ai::types::UserContent::Blocks(blocks),
                rpc_now_ms(),
            )))
            .await
        }
    }
    .map_err(|e| e.to_string())?;
    let (outcome, final_text, error) = rpc_outcome_str(&result.outcome);
    Ok(
        serde_json::json!({"runId":result.run_id, "outcome": outcome, "finalText": final_text, "error": error}),
    )
}

/// One accepted `prompt` or `compact` frame, and what its run needs from the loop.
pub(super) struct PromptJob {
    pub msg: serde_json::Value,
    pub id: serde_json::Value,
    pub kind: String,
    pub compact: bool,
    pub phase_diagnostics: bool,
    pub incognito: bool,
    pub instructions: Option<String>,
    pub lane_task: Arc<dyn AgentLane>,
    pub harness_task: AgentHarness,
    pub cancel_task: tokio_util::sync::CancellationToken,
    pub out_task: RpcWriter,
    pub active_task: Arc<std::sync::atomic::AtomicBool>,
    pub mesh_session: String,
    pub mailbox_task: evo_extensions::UiDialogMailbox,
    pub flush_events: Option<tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>>,
    pub checkpoints_task: Option<Arc<crate::checkpoints::Checkpoints>>,
}

/// Run one prompt or compaction to its `agent_settled` line. The run slot
/// includes validation: a rejected prompt gets ONE failed response, no
/// acceptance, no model call, no user persistence and no `agent_settled`.
pub(super) async fn run_prompt(job: PromptJob) {
    let PromptJob {
        msg,
        id,
        kind,
        compact,
        phase_diagnostics,
        incognito,
        instructions,
        lane_task,
        harness_task,
        cancel_task,
        out_task,
        active_task,
        mesh_session,
        mailbox_task,
        flush_events,
        checkpoints_task,
    } = job;
    #[cfg(test)]
    let _finished = crate::rpc::prompt_content::validation_test_hook::for_command(&msg)
        .map(crate::rpc::prompt_content::validation_test_hook::RunFinished);
    let validation_timing = RpcPhaseTiming::start(phase_diagnostics, "validation");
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
        let hooks = rpc_prompt_hooks(content, &mesh_session);
        // A stop of the client ends the hooks; `evo` waits for them as before.
        #[cfg(not(feature = "full"))]
        let hooks = async {
            tokio::select! {
                biased;
                _ = cancel_task.cancelled() => Err("the prompt was stopped".to_string()),
                done = hooks => done,
            }
        };
        match hooks.await {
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
        crate::usage_log::set_mates_run(text.trim_start().starts_with("<evo-mates-heartbeat"));
        rpc_prompt_cancellable(&lane_task, content, cancel_task).await
    };
    // They may send the agent back to work, so the turn is not over yet.
    #[cfg(not(feature = "full"))]
    let result = if compact {
        result
    } else {
        rpc_stop_hooks(&lane_task, result, &outcome_cancel).await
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
        (Some(start), false) if crate::session_roles::current_is_channel_seat() => {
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
    if let (Some((log, place)), "completed") = (&brief_place, outcome.as_str()) {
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
            Some(rpc_turn_totals(&lane_task, start, &mesh_session, final_text, incognito).await)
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
    let enqueue_timing = RpcPhaseTiming::start(phase_diagnostics, "settled_enqueue");
    write_line(&out_task, &settled).await;
    enqueue_timing.finish();
    // The keelgate build waited for them before (`rpc_stop_hooks`).
    if !compact && cfg!(feature = "full") {
        crate::hooks::stop(&outcome);
    }
    mailbox_task.cancel_all();
    active_task.store(false, std::sync::atomic::Ordering::Release);
}

#[cfg(test)]
mod abort_tests {
    use super::abort_beside;
    use std::time::Duration;

    /// The run holds the gate the abort needs, as at the end of a turn.
    #[tokio::test]
    async fn an_abort_does_not_wait_for_a_run_nobody_polls() {
        let gate = tokio::sync::Mutex::new(());
        let run = async {
            let _held = gate.lock().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            "done"
        };
        tokio::pin!(run);
        // The run has the gate when the abort comes.
        assert!(tokio::time::timeout(Duration::ZERO, run.as_mut())
            .await
            .is_err());
        assert!(gate.try_lock().is_err());
        let both = abort_beside(gate.lock(), run.as_mut());
        let (_gate, ended) = tokio::time::timeout(Duration::from_secs(5), both)
            .await
            .expect("the abort hangs");
        assert_eq!(ended, Some("done"));
    }

    #[tokio::test]
    async fn an_abort_that_needs_nothing_leaves_the_run_to_its_caller() {
        let run = std::future::pending::<()>();
        tokio::pin!(run);
        let (aborted, ended) = abort_beside(async { 7 }, run.as_mut()).await;
        assert_eq!((aborted, ended), (7, None));
    }
}
