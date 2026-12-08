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
            match lane.abort().await {
                Ok(reclaimed) => prompt.await.map(|mut value| {
                    if let Some(object) = value.as_object_mut() {
                        object.insert(
                            "reclaimed".to_string(),
                            reclaimed_payload(&reclaimed),
                        );
                    }
                    value
                }),
                Err(_) => Err("Operation aborted".to_string()),
            }
        }
        result = &mut prompt => result,
    }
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
            let _ = lane.abort().await;
            compact.await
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
