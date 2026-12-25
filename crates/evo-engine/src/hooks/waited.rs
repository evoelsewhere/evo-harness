//! Hooks that the keelgate build waits for, because they may change what comes
//! next (docs/features/keelgate-build/spec.md, FR-11, FR-12): `Stop` and
//! `SubagentStop` can send the agent back to work, `SubagentStart` can tell it
//! something, and `PreCompact` comes before a compaction.
//!
//! In the full build `Stop` and `SubagentStop` run in the background and cannot
//! block; that stays as it is.

use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{context_block, has, run, unless_stopped};

/// How often in a row these hooks may send an agent back to work.
pub const MAX_BLOCKS: usize = 20;

/// The message that sends the agent back to work.
fn feedback(event: &str, reason: &str) -> String {
    format!("{event} hook feedback:\n{reason}")
}

/// `Stop`: what the agent has to go on with, or `None` when it may end.
/// `again`: a hook sent it back already. A `stop` of the client ends the hooks.
pub async fn stop(said: &str, again: bool, stop: &CancellationToken) -> Option<String> {
    if !has("Stop") {
        return None;
    }
    let input = json!({ "stop_hook_active": again, "last_assistant_message": said });
    let outcome = unless_stopped(stop, run("Stop", None, input)).await?;
    // `continue: false` means the agent has to end.
    let reason = outcome.block.filter(|_| outcome.stop.is_none())?;
    Some(feedback("Stop", &reason))
}

/// The same for a subagent. The caller ends the wait by dropping it.
pub async fn subagent_stop(id: &str, kind: &str, said: &str, again: bool) -> Option<String> {
    if !has("SubagentStop") {
        return None;
    }
    let input = json!({
        "agent_id": id,
        "agent_type": kind,
        "stop_hook_active": again,
        "last_assistant_message": said,
    });
    let outcome = run("SubagentStop", Some(kind), input).await;
    let reason = outcome.block.filter(|_| outcome.stop.is_none())?;
    Some(feedback("SubagentStop", &reason))
}

/// `SubagentStart`: what its hooks add to the subagent's brief.
pub async fn subagent_start(id: &str, kind: &str, stop: &CancellationToken) -> Option<String> {
    if !has("SubagentStart") {
        return None;
    }
    let input = json!({ "agent_id": id, "agent_type": kind });
    let outcome = unless_stopped(stop, run("SubagentStart", Some(kind), input)).await?;
    context_block(&outcome.context)
}

/// `PreCompact`, for the harness to call before a compaction, which it cannot
/// stop.
pub fn before_compaction() -> evo_harness::agent_harness::BeforeCompaction {
    std::sync::Arc::new(|manual, stop: CancellationToken| {
        Box::pin(async move {
            if has("PreCompact") {
                let trigger = if manual { "manual" } else { "auto" };
                let hooks = run("PreCompact", Some(trigger), json!({ "trigger": trigger }));
                unless_stopped(&stop, hooks).await;
            }
        })
    })
}
