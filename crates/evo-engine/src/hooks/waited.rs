//! Hooks that the keelgate build waits for, because they may change what comes
//! next (docs/features/keelgate-build/spec.md, FR-11, FR-12): `Stop` and
//! `SubagentStop` can send the agent back to work, `SubagentStart` can tell it
//! something, and `PreCompact` comes before a compaction.
//!
//! In the full build `Stop` and `SubagentStop` run in the background and cannot
//! block; that stays as it is.

use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::{context_block, has, run, unless_stopped};
use crate::rpc::writer::{write_line, RpcWriter};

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

// ── a client that waits ──────────────────────────────────────────────────────

/// A hook that takes longer is told of: nothing else comes from the engine then,
/// and the client could take it for hanging.
const SLOW: Duration = Duration::from_secs(5);

static CLIENT: Mutex<Option<RpcWriter>> = Mutex::new(None);

/// Where [`told`] writes, from now on. The writer ends only without its last
/// copy, so `None` before the transport closes.
pub fn tell(client: Option<RpcWriter>) {
    *CLIENT.lock().unwrap_or_else(|e| e.into_inner()) = client;
}

/// A slow hook run that the client was told of. Dropped, it says that the run
/// ended, also when nobody waits for it any more.
struct Busy(Option<(RpcWriter, Value)>);

impl Drop for Busy {
    fn drop(&mut self) {
        if let Some((client, line)) = self.0.take() {
            tokio::spawn(async move { write_line(&client, &line).await });
        }
    }
}

/// `hooks`, the ones of `event` for `input`, and a word to the client when they
/// are slow: `{"type":"hook_progress","event","id","agentId"?,"active"}`, first
/// with `active` true and then false. `agentId` is there for a subagent.
pub fn told<T>(
    event: &str,
    input: &Value,
    hooks: impl Future<Output = T>,
) -> impl Future<Output = T> {
    let mut line = json!({ "type": "hook_progress", "event": event, "active": true });
    if let Some(agent) = input["agent_id"].as_str() {
        line["agentId"] = json!(format!("a_{agent}"));
    }
    async move {
        tokio::pin!(hooks);
        tokio::select! {
            biased;
            done = &mut hooks => return done,
            _ = tokio::time::sleep(SLOW) => {}
        }
        let client = CLIENT.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(client) = client else {
            return hooks.await;
        };
        line["id"] = json!(uuid::Uuid::new_v4().simple().to_string());
        write_line(&client, &line).await;
        line["active"] = json!(false);
        let mut busy = Busy(Some((client, line)));
        let done = hooks.await;
        // In its place among the engine's messages.
        if let Some((client, line)) = busy.0.take() {
            write_line(&client, &line).await;
        }
        done
    }
}
