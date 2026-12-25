//! Hooks that the keelgate build waits for, because they may change what comes
//! next (docs/features/keelgate-build/spec.md, FR-11, FR-12): `Stop` and
//! `SubagentStop` can send the agent back to work, `SubagentStart` can tell it
//! something, and `PreCompact` comes before a compaction.
//!
//! In the full build `Stop` and `SubagentStop` run in the background and cannot
//! block; that stays as it is.

use std::collections::HashMap;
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
/// How many hooks of an event the client was told of.
static BUSY: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

/// Where [`told`] writes, from now on. The writer ends only without its last
/// copy, so `None` before the transport closes.
pub fn tell(client: Option<RpcWriter>) {
    *CLIENT.lock().unwrap_or_else(|e| e.into_inner()) = client;
}

/// `{"type":"hook_progress","event":…,"active":…}` when the first slow hook of
/// `event` starts, or the last one ends.
fn progress(event: &str, active: bool) -> Option<(RpcWriter, Value)> {
    let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let count = busy
        .get_or_insert_default()
        .entry(event.into())
        .or_default();
    let changed = if active { *count == 0 } else { *count == 1 };
    *count = if active {
        *count + 1
    } else {
        count.saturating_sub(1)
    };
    let client = CLIENT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let line = json!({ "type": "hook_progress", "event": event, "active": active });
    client.filter(|_| changed).map(|client| (client, line))
}

/// Says that the hooks of an event ended, also when nobody waits for them any
/// more.
struct Busy(Option<String>);

impl Drop for Busy {
    fn drop(&mut self) {
        let Some(event) = self.0.take() else { return };
        if let Some((client, line)) = progress(&event, false) {
            tokio::spawn(async move { write_line(&client, &line).await });
        }
    }
}

/// `hooks`, the ones of `event`, and a word to the client when they are slow.
pub async fn told<T>(event: &str, hooks: impl Future<Output = T>) -> T {
    tokio::pin!(hooks);
    tokio::select! {
        biased;
        done = &mut hooks => return done,
        _ = tokio::time::sleep(SLOW) => {}
    }
    let mut busy = Busy(Some(event.to_string()));
    if let Some((client, line)) = progress(event, true) {
        write_line(&client, &line).await;
    }
    let done = hooks.await;
    // In its place among the engine's messages.
    busy.0 = None;
    if let Some((client, line)) = progress(event, false) {
        write_line(&client, &line).await;
    }
    done
}
