//! Mirrors `packages/agent/src/harness/agent-harness.ts` — the `AgentHarness`
//! run loop and `AgentLane` trait.
//!
//! **Plan §2.3 refinement #2:** the TS `AgentHarness` is a stub shell (every
//! operation rejects with `HarnessNotImplemented`). The Rust port implements
//! the *real* run loop on top of [`evo_agent::run_agent_loop`]. The TS file is
//! treated as the **type contract only**: the option shape, the `AgentLane`
//! interface, the outcome unions, and the defensive-copy contract (setters
//! clone inputs, getters return clones — mirroring TS `[...]`/`{...}`).
//!
//! What the v1 port implements (the rest is documented as deferred in
//! the initial port notes (retired)):
//! - [`AgentHarness::create`] — reject when the session already has records
//!   (TS `create.restore` is not implemented either; we surface restore as a
//!   `HarnessError::Io` rejection rather than a panic).
//! - `prompt` (text + message overloads), `skill`, `prompt_from_template` —
//!   drive `run_agent_loop` over the lane's branch path, persist each new
//!   `AgentMessage` via the [`Session`] facade, emit `RunStart`/`RunEnd` on the
//!   [`HarnessEventBus`], and write `operation_started`/`operation_finished`
//!   `LaneRecord`s. Pre-run compaction is evaluated (`should_compact` →
//!   `prepare_compaction` + `compact`) and the resulting `Compaction` entry is
//!   persisted before the run proceeds.
//! - `compact` (explicit), `abort`, `record_usage`, `wait_for_idle`,
//!   `run_when_idle`, and the full set of cloned get/set accessors.
//! - `AgentLane` trait + lane-bound runners. Existing session lanes execute
//!   against their own branch while sharing harness configuration and events.
//!
//! Outcome mapping: `run_agent_loop` returns `Result<NewMessages, AgentError>`.
//! The terminal assistant message's `stop_reason` decides
//! `Completed`/`Aborted`/`Failed`; `Deferred` + a `deferred` handle produces
//! `RunOutcome::Suspended` (the operation stays open until `resume`). All
//! rejections are `Result<T, HarnessError>`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

use evo_agent::message::AgentMessage;
use evo_agent::{
    run_agent_loop, run_agent_loop_from_assistant, AfterToolCall, AfterToolResults, AgentContext,
    AgentEmitter, AgentEvent, AgentLoopConfig, AgentTool, BeforeToolCall, ConvertToLlm, QueueMode,
    ShouldStopAfterTurnContext, StreamFn, TransformContext,
};
use evo_ai::types::{
    AssistantMessage, Content, DeferredHandle, StopReason, ThinkingLevel, Usage, UserContent,
    UserMessage,
};
use evo_ai::{Model, Provider as AiProvider};

use crate::compaction::{
    compact, estimate_context_tokens, prepare_compaction, should_compact, CompactionErrorCode,
    CompactionLlmOptions,
};
use crate::error::{SessionError, SessionErrorCode};
use crate::events::{HarnessEvent, HarnessEventBus, RunEndEvent, RunEndOutcome, RunStartEvent};
use crate::messages::{
    convert_to_llm as harness_convert_to_llm,
    convert_to_llm_incremental as harness_convert_to_llm_incremental,
    create_compaction_summary_message,
};
use crate::prompt_templates::format_prompt_template_invocation;
use crate::result::{HarnessError, HarnessResult, OperationKind};
use crate::session::context::{
    build_session_context, build_session_context_owned, ContextEntryTransform,
    CustomEntryContextMessageProjector, SessionContextBuildOptions,
};
use crate::session::session::Session;
use crate::session::types::{
    AssistantFrameOp, AssistantFrameRecord, BranchBounds, CompactionReason, Entry, EntryCursor,
    EntryOrder, EntryQuery, JsonValue, LaneRecord, OperationError, OperationFinishedRecord,
    OperationIntent, OperationOutcome, OperationStartedRecord, ProvisionedEntry, ProvisionedKind,
    QueueCancelledRecord, QueueEnqueuedRecord, QueueKind, RecordBase, RecordQuery,
    RetryPendingRecord, SessionStats, SessionTree, StepAttemptRecord, StepKind, ToolReplay,
    ToolStartedRecord, UsageCause, UsageRecord, WriteDeferredRecord,
};
use crate::skills::{format_skill_command, format_skill_invocation, parse_skill_command};
use crate::system_prompt::compose_system_prompt;
use crate::types::{
    AgentHarnessOptions, AgentHarnessResources, AgentHarnessStreamOptions, CompactionSettings,
    DrivingMode, HarnessTool, HarnessToolExecution, MessageDelivery, PromptTemplate, RetryPolicy,
    SendMessageOptions, Skill,
};
use crate::watcher::{watch_listener, HarnessWatcher};

// ===========================================================================
// Outcomes — mirror the TS RunOutcome / CompactionOutcome / NavigationOutcome
// unions (agent-harness.ts:89-103). Each carries the lane + terminal ids.
// ===========================================================================

/// `RunOutcome` (harness-level). Mirrors TS `RunOutcome`. `leaf_id`/`final_entry_id`
/// name the lane's leaf + final persisted entry; `final_message` is the terminal
/// assistant message. `Suspended` carries the provider deferred handle.
#[derive(Debug, Clone)]
pub enum HarnessRunOutcome {
    Completed {
        leaf_id: String,
        final_entry_id: String,
        final_message: evo_ai::types::AssistantMessage,
    },
    Aborted {
        leaf_id: String,
        final_entry_id: String,
        final_message: evo_ai::types::AssistantMessage,
    },
    Failed {
        leaf_id: String,
        error: OperationError,
        final_entry_id: Option<String>,
        final_message: Option<evo_ai::types::AssistantMessage>,
    },
    Suspended {
        leaf_id: String,
        final_entry_id: String,
        deferred: DeferredHandle,
    },
}

/// `CompactionOutcome`. Mirrors TS `CompactionOutcome`.
#[derive(Debug, Clone)]
pub enum CompactionOutcome {
    Completed {
        leaf_id: String,
        entry: Entry,
    },
    Declined {
        leaf_id: String,
    },
    Aborted {
        leaf_id: String,
    },
    Failed {
        leaf_id: String,
        error: OperationError,
    },
}

/// `NavigationOutcome`. Mirrors TS `NavigationOutcome`. v1 only emits
/// `Declined` on a no-op navigation (the real branch navigation loop is
/// deferred).
#[derive(Debug, Clone)]
pub enum NavigationOutcome {
    Completed {
        new_leaf_id: Option<String>,
        summary_entry: Option<Entry>,
    },
    Declined {
        leaf_id: Option<String>,
    },
    Aborted {
        leaf_id: Option<String>,
    },
    Failed {
        leaf_id: Option<String>,
        error: OperationError,
    },
}

/// Result of a `prompt`/`skill`/`prompt_from_template` call. Mirrors TS `RunResult`
/// = `Result<{ runId } & RunOutcome, RunRejected>`.
#[derive(Debug, Clone)]
pub struct RunResult {
    pub run_id: String,
    pub outcome: HarnessRunOutcome,
}

/// Result of an explicit `compact`. Mirrors TS `CompactionResult`.
#[derive(Debug, Clone)]
pub struct CompactionResult {
    pub run_id: String,
    pub outcome: CompactionOutcome,
}

/// Result of `navigate_tree`. Mirrors TS `NavigationResult`.
#[derive(Debug, Clone)]
pub struct NavigationResult {
    pub run_id: String,
    pub outcome: NavigationOutcome,
}

/// Result of `steer`/`follow_up`/`next_run`. Mirrors TS `QueueResult`.
#[derive(Debug, Clone)]
pub struct QueueResult {
    pub entry_id: String,
}

/// Outcome of sending a message. Queued entry ids are stable reservations;
/// their transcript entries become readable when the selected queue is drained.
#[derive(Debug, Clone)]
pub enum SendMessageResult {
    Appended { entry_id: String },
    Queued { entry_id: String, queue: QueueKind },
    Run(RunResult),
}

/// Result of `abort`. Mirrors TS `AbortResult`.
///
/// `steer` / `follow_up` are the queued messages that were **reclaimed** by
/// the abort, images included and per message.
///
/// Upstream used to leave these empty: its TUI calls `clearQueue()` *before*
/// `abort()`, and a plugin/remote caller cannot do that without a race — a
/// message enqueued between the two calls is drained into the transcript by the
/// loop *and* handed back, so a remote UI resends it and the model sees it
/// twice. Reclaiming inside the same write gate as the cancellation removes
/// that window.
#[derive(Debug, Clone)]
pub struct AbortResult {
    pub run_id: String,
    pub steer: Vec<AgentMessage>,
    pub follow_up: Vec<AgentMessage>,
}

/// Result of `record_usage`. Mirrors TS `RecordUsageResult` (`Result<void, Closed>`).
#[derive(Debug, Clone, Default)]
pub struct RecordUsageResult;

/// Result of `cancel_queued`. Mirrors TS `CancelQueuedResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelQueuedOutcome {
    Cancelled,
    AlreadyConsumed,
    AlreadyCleared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelQueuedResult {
    pub outcome: CancelQueuedOutcome,
}

/// A snapshot of the queued (not-yet-consumed) user messages on one lane,
/// split by queue kind. Mirrors upstream's `getSteeringMessages()` /
/// `getFollowUpMessages()` — the payload the pending-messages display renders
/// (`Steering: <text>` / `Follow-up: <text>`) and the `app.message.dequeue`
/// action restores into the editor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueuedMessages {
    pub steering: Vec<QueuedMessageView>,
    pub follow_up: Vec<QueuedMessageView>,
}

impl QueuedMessages {
    /// True when nothing is queued on the lane.
    pub fn is_empty(&self) -> bool {
        self.steering.is_empty() && self.follow_up.is_empty()
    }

    /// Every queued entry in restore order (steering first, then follow-up).
    pub fn iter(&self) -> impl Iterator<Item = &QueuedMessageView> {
        self.steering.iter().chain(self.follow_up.iter())
    }

    /// The queued texts, attachments dropped.
    ///
    /// For callers that only render a single-line pending row (`Steering: …`).
    /// Anything that has to restore a draft must use [`Self::iter`] instead —
    /// flattening loses which image belonged to which message.
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        self.iter().map(|message| message.text.as_str())
    }
}

/// One queued message, with the images that belong to **it**.
///
/// The pairing matters: a queue can hold several messages, each with its own
/// attachments. Collecting every image into one flat list would lose which
/// picture went with which text — a restored remote draft would then attach
/// the wrong image (or attach it to the wrong message).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueuedMessageView {
    /// The user's text (image blocks excluded; they are in `images`).
    pub text: String,
    /// Image attachments of this specific message.
    pub images: Vec<evo_ai::types::ImageContent>,
}

impl QueuedMessageView {
    /// True when the entry carries neither text nor images (nothing to restore).
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.images.is_empty()
    }

    /// Convert back to an [`AgentMessage`], preserving text **and** images.
    ///
    /// A message with images becomes `UserContent::Blocks` (text block first,
    /// then the images); a text-only message stays `UserContent::Text` so it
    /// round-trips with what the user typed.
    pub fn into_message(self) -> AgentMessage {
        use evo_ai::types::{Content, TextContent, TextContentType, UserContent};
        let content = if self.images.is_empty() {
            UserContent::Text(self.text)
        } else {
            let mut blocks: Vec<Content> = Vec::with_capacity(self.images.len() + 1);
            if !self.text.is_empty() {
                blocks.push(Content::Text(TextContent {
                    kind: TextContentType,
                    text: self.text,
                    text_signature: None,
                }));
            }
            blocks.extend(self.images.into_iter().map(Content::Image));
            UserContent::Blocks(blocks)
        };
        AgentMessage::User(evo_ai::types::UserMessage::new(content, 0))
    }
}

/// The display text of a queued message. Steer / follow-up entries are always
/// user content, so this is the text the user typed (image blocks are ignored,
/// matching the single-line pending row).
fn queued_message_text(message: &AgentMessage) -> String {
    match message {
        AgentMessage::User(user) => match &user.content {
            evo_ai::types::UserContent::Text(text) => text.clone(),
            evo_ai::types::UserContent::Blocks(blocks) => blocks
                .iter()
                .filter_map(|block| match block {
                    evo_ai::types::Content::Text(text) => Some(text.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        },
        _ => String::new(),
    }
}

/// A queued message as text **plus the images that belong to it**.
///
/// Deliberately one view per message rather than `texts: Vec<String>` +
/// `images: Vec<ImageContent>`: two queued messages can each carry a different
/// picture, and a flat image list cannot express which is which.
fn queued_message_view(message: &AgentMessage) -> QueuedMessageView {
    let mut images = Vec::new();
    if let AgentMessage::User(user) = message {
        if let evo_ai::types::UserContent::Blocks(blocks) = &user.content {
            images.extend(blocks.iter().filter_map(|block| match block {
                evo_ai::types::Content::Image(image) => Some(image.clone()),
                _ => None,
            }));
        }
    }
    QueuedMessageView {
        text: queued_message_text(message),
        images,
    }
}

// ===========================================================================
// Deferred-operation + inspection read models (TS `runtime/` surface). These
// back the `AgentHarness` methods `drive`/`resume`/`inspectExecution`/
// `getResult`/`snapshot`, which the coding-agent product layer consumes.
// ===========================================================================

/// Terminal/disposition state after driving a durable operation.
#[derive(Debug, Clone)]
pub enum DriveOutcome {
    /// The operation ran to a terminal run outcome.
    Completed(Box<RunResult>),
    /// The operation parked again on a fresh deferred handle.
    Suspended(DeferredHandle),
    /// There was nothing pending to drive on this lane.
    Idle,
}

/// Result of `drive(operationId)`. Mirrors the TS runtime drive result.
#[derive(Debug, Clone)]
pub struct DriveResult {
    pub operation_id: String,
    pub outcome: DriveOutcome,
}

/// The active-operation half of a [`LaneSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveOperationSnapshot {
    pub run_id: String,
    pub lane: String,
    pub kind: OperationKind,
}

/// A point-in-time read model of one lane. Mirrors the TS lane snapshot the
/// runtime/TUI renders from: the leaf pointer, the session name, rolled-up
/// stats, and (when a run is in flight) the active operation.
#[derive(Debug, Clone, Default)]
pub struct LaneSnapshot {
    pub lane: String,
    pub leaf_id: Option<String>,
    pub name: Option<String>,
    pub stats: Option<SessionStats>,
    pub active: Option<ActiveOperationSnapshot>,
    /// Labels keyed by target entry id (mirrors the TS `labels` fact map).
    pub labels: std::collections::BTreeMap<String, String>,
}

/// A tool-execution record surfaced by `inspect_execution`. Unlike the live
/// `ToolExecutionComponent` (a UI concern), this is the durable view: which
/// entry persisted the call, and whether a result landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolExecutionInfo {
    pub tool_call_id: String,
    pub tool_name: String,
    /// The entry id the tool call was persisted under, when known.
    pub entry_id: Option<String>,
    /// The entry id of the matching tool result, when one exists.
    pub result_entry_id: Option<String>,
}

// ===========================================================================
// AgentLane trait — the per-lane surface (TS AgentLane interface, lines 271-303)
// ===========================================================================

/// Per-lane operations. Mirrors TS `AgentLane`. [`AgentHarness`] (the main lane)
/// implements the run loop; [`LaneHandle`] (non-main lanes) delegate reads to a
/// [`SessionTree`] view and reject run ops with [`HarnessError::InvalidLane`].
#[async_trait::async_trait]
pub trait AgentLane: Send + Sync {
    fn name(&self) -> &str;
    async fn get_leaf_id(&self) -> HarnessResult<Option<String>>;

    /// Whether recovery left an interrupted run that should be continued.
    ///
    /// The caller (the TUI) decides *when* to continue: driving a run has to
    /// happen somewhere the output is rendered, and the harness cannot know that.
    async fn has_pending_resume(&self) -> bool;

    /// Continue the interrupted run, if there is one to continue.
    ///
    /// `Ok(None)` means there was nothing to resume; the caller should carry on
    /// with a normal prompt.
    async fn resume_pending(&self) -> HarnessResult<Option<RunResult>>;

    async fn prompt_text(
        &self,
        text: &str,
        images: Vec<evo_ai::types::ImageContent>,
    ) -> HarnessResult<RunResult>;
    async fn prompt_message(&self, message: AgentMessage) -> HarnessResult<RunResult>;
    /// Send using Evo's `triggerTurn`/`deliverAs` semantics. Active-run deliveries
    /// enqueue immediately rather than waiting for the executing tool to finish.
    async fn send_message(
        &self,
        message: AgentMessage,
        options: SendMessageOptions,
    ) -> HarnessResult<SendMessageResult>;
    async fn prompt_messages(&self, messages: Vec<AgentMessage>) -> HarnessResult<RunResult>;
    async fn skill(
        &self,
        name: &str,
        additional_instructions: Option<&str>,
    ) -> HarnessResult<RunResult>;
    async fn prompt_from_template(&self, name: &str, args: &[String]) -> HarnessResult<RunResult>;

    async fn compact(&self, custom_instructions: Option<&str>) -> HarnessResult<CompactionResult>;
    async fn navigate_tree(
        &self,
        target_id: Option<&str>,
        summarize: bool,
        custom_instructions: Option<&str>,
        label: Option<&str>,
    ) -> HarnessResult<NavigationResult>;

    async fn abort(&self) -> HarnessResult<AbortResult>;

    async fn steer(&self, message: AgentMessage) -> HarnessResult<QueueResult>;
    async fn follow_up(&self, message: AgentMessage) -> HarnessResult<QueueResult>;
    async fn next_run(&self, message: AgentMessage) -> HarnessResult<QueueResult>;
    async fn cancel_queued(&self, entry_id: &str) -> HarnessResult<CancelQueuedResult>;

    /// Snapshot the lane's queued (not-yet-consumed) steering + follow-up user
    /// messages. Read-only; drives the pending-messages display. Mirrors native
    /// evo's `getSteeringMessages()` / `getFollowUpMessages()`.
    async fn queued_messages(&self) -> HarnessResult<QueuedMessages>;

    /// Remove and return every queued steering + follow-up message on the lane.
    /// Mirrors upstream's `clearQueue()` (the `app.message.dequeue` action
    /// restores the returned text into the editor).
    async fn clear_queue(&self) -> HarnessResult<QueuedMessages>;
    async fn record_usage(
        &self,
        usage: Usage,
        entry_id: Option<&str>,
        details: Option<JsonValue>,
    ) -> HarnessResult<RecordUsageResult>;

    async fn wait_for_idle(&self) -> HarnessResult<()>;

    /// Wait for every in-flight durable write to settle.
    ///
    /// Called at the end of each run so the window in which a forced exit could
    /// lose the turn the user just watched is one turn wide instead of the whole
    /// session. Backends with nothing to wait for are a no-op.
    async fn drain_session(&self) {}
    /// Take the session writes that failed during this lane's runs.
    ///
    /// The host renders them: a warning inside an alternate screen reaches
    /// nobody, and a conversation that silently stopped being saved is the one
    /// failure a user has to act on before exiting.
    fn take_write_failures(&self) -> Vec<HarnessWriteFailure> {
        Vec::new()
    }
    async fn run_when_idle(
        &self,
        callback: Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>,
    ) -> HarnessResult<()>;

    async fn get_model(&self) -> HarnessResult<Model>;
    async fn set_model(&self, model: Model) -> HarnessResult<()>;
    async fn get_thinking_level(&self) -> HarnessResult<ThinkingLevel>;
    async fn set_thinking_level(&self, level: ThinkingLevel) -> HarnessResult<()>;
    async fn get_active_tools(&self) -> HarnessResult<Vec<String>>;
    async fn set_active_tools(&self, names: Vec<String>) -> HarnessResult<()>;

    fn session_view(&self) -> Arc<dyn SessionTree>;

    // -- durable-session read/write surface (TS `AgentLane` additions).
    //    Non-generic so the trait stays dyn-compatible; `watch` lives on the
    //    concrete `AgentHarness` because it is generic over the callback. ----

    async fn get_tip_id(&self) -> HarnessResult<Option<String>>;
    async fn find_entries(&self, query: &EntryQuery) -> HarnessResult<Vec<Entry>>;
    async fn find_entry(&self, query: &EntryQuery) -> HarnessResult<Option<Entry>>;
    async fn get_entry(&self, id: &str) -> HarnessResult<Option<Entry>>;
    async fn append_message(&self, message: AgentMessage) -> HarnessResult<String>;
    async fn append_custom_entry(
        &self,
        custom_type: &str,
        data: Option<JsonValue>,
    ) -> HarnessResult<String>;
    async fn get_name(&self) -> HarnessResult<Option<String>>;
    async fn set_name(&self, name: Option<&str>) -> HarnessResult<()>;
    async fn get_label(&self, target_id: &str) -> HarnessResult<Option<String>>;
    async fn set_label(&self, target_id: &str, label: Option<&str>) -> HarnessResult<()>;
    async fn get_stats(&self) -> HarnessResult<SessionStats>;
    async fn snapshot(&self) -> HarnessResult<LaneSnapshot>;
    /// Lightweight active-operation read. Custom lanes retain their snapshot
    /// semantics unless they provide an equivalent projection without labels.
    async fn active_operation(&self) -> HarnessResult<Option<ActiveOperationSnapshot>> {
        Ok(self.snapshot().await?.active)
    }
    async fn inspect_execution(
        &self,
        tool_call_id: &str,
    ) -> HarnessResult<Option<ToolExecutionInfo>>;
    async fn get_result(&self, run_id: &str) -> HarnessResult<Option<RunResult>>;
    async fn accept(&self, entry_id: &str) -> HarnessResult<bool>;
    async fn request_abort(&self, run_id: &str) -> HarnessResult<bool>;
    async fn drive(&self, operation_id: &str) -> HarnessResult<DriveResult>;
    async fn resume(&self, suspended_id: &str) -> HarnessResult<RunResult>;
}

// ===========================================================================
// HarnessInner - the shared mutable state behind the harness (model,
// thinking level, active tools, providers, run guard). Guarded by a Mutex so
// the AgentHarness (main lane) and LaneHandle (non-main) can share it.
// Defensive-copy: setters Clone, getters return clones.
// ===========================================================================

/// In-flight run guard. Held while a run/compaction operation is driving the
/// loop on `main`. The `signal` is a child of the harness root token; cancel it
/// to abort. `idle` fires when the guard is released.
struct ActiveRun {
    /// The durable operation ended, but its final callbacks still own admission.
    finishing: bool,
    /// Recovery can replay external tools, so it cannot hold message_writes.
    /// Scoped mutations are refused until those repairs have completed.
    recovering: bool,
    run_id: String,
    lane: String,
    signal: CancellationToken,
    /// Cancels delegated work on abort OR normal parent completion.
    children: CancellationToken,
    idle: Arc<tokio::sync::Notify>,
    kind: OperationKind,
}

/// A queued user message keeps its public entry id until the agent loop drains
/// it. The loop only needs the message, while the harness API also needs the id
/// for cancellation and UI feedback.
#[derive(Clone)]
struct QueuedMessage {
    entry_id: String,
    lane: String,
    message: AgentMessage,
}

struct MessageQueue {
    mode: QueueMode,
    pending: VecDeque<QueuedMessage>,
    reserved: std::collections::HashSet<String>,
}

type SharedMessageQueue = Arc<Mutex<MessageQueue>>;

impl MessageQueue {
    fn new(mode: QueueMode) -> Self {
        Self {
            mode,
            pending: VecDeque::new(),
            reserved: Default::default(),
        }
    }

    /// How many items are queued **for this lane**, without draining.
    ///
    /// Needed by the `pending_message_count` hook (the `turn_end`
    /// `pendingMessages` field): the drain helpers below consume the queue,
    /// so asking "how many are left?" with them would eat the messages.
    fn len_for_lane(&self, lane: &str) -> usize {
        self.pending.iter().filter(|item| item.lane == lane).count()
    }

    /// Take every queued item for `lane`, keeping each item's id.
    ///
    /// The id matters: it is what the durable `queue_enqueued` record named, so
    /// the caller can record the consumption against it. Dropping the ids here
    /// (as this used to) is what would make a consumed message come back to life
    /// on the next start.
    #[cfg(test)]
    fn drain_for_lane(&mut self, lane: &str) -> Vec<QueuedMessage> {
        let items: Vec<QueuedMessage> = match self.mode {
            QueueMode::All => {
                let mut selected = Vec::new();
                let mut retained = VecDeque::new();
                for item in self.pending.drain(..) {
                    if item.lane == lane {
                        selected.push(item);
                    } else {
                        retained.push_back(item);
                    }
                }
                self.pending = retained;
                selected
            }
            QueueMode::OneAtATime => {
                let Some(index) = self.pending.iter().position(|item| item.lane == lane) else {
                    return Vec::new();
                };
                self.pending.remove(index).into_iter().collect()
            }
        };
        items
    }

    /// Remove and return every queued item for `lane`, regardless of
    /// [`QueueMode`]. Used by the `app.message.dequeue` action (restore all
    /// queued messages into the editor), which also cancels them durably.
    #[cfg(test)]
    fn take_items_for_lane(&mut self, lane: &str) -> Vec<QueuedMessage> {
        let mut selected = Vec::new();
        let mut retained = VecDeque::new();
        for item in self.pending.drain(..) {
            if item.lane == lane {
                selected.push(item);
            } else {
                retained.push_back(item);
            }
        }
        self.pending = retained;
        selected
    }

    fn remove(&mut self, entry_id: &str) -> bool {
        let before = self.pending.len();
        self.pending.retain(|item| item.entry_id != entry_id);
        self.pending.len() != before
    }

    /// The queued message texts for `lane`, in queue order, without touching
    /// the queue. Used by the pending-messages display.
    fn peek_for_lane(&self, lane: &str) -> Vec<QueuedMessageView> {
        self.pending
            .iter()
            .filter(|item| item.lane == lane && !self.reserved.contains(&item.entry_id))
            .map(|item| queued_message_view(&item.message))
            .collect()
    }
}

/// Releases the in-memory active-run slot on every exit path, including an
/// early `?` caused by session I/O or configuration errors.
struct ActiveRunLease<'a> {
    harness: &'a AgentHarness,
    run_id: String,
}

impl Drop for ActiveRunLease<'_> {
    fn drop(&mut self) {
        self.harness.release_run(&self.run_id);
    }
}

/// A run that recovery repaired and that can be continued without the user
/// restating their request.
///
/// Upstream resumes the interrupted operation in place (`driveOperation`
/// re-enters at `state.at`). evo's run has no durable re-entry point, so the
/// equivalent is to start a run with **no new prompt**: the branch already
/// ends with the resolved tool results, so the next thing the loop does is
/// exactly what the interrupted run would have done next — ask the provider
/// to continue.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingResume {
    /// The run that just died. Names the notice and the log entry.
    pub interrupted_run_id: String,
    /// The run the whole resume chain starts from. Every resumed run points back
    /// at this one, so the attempt count is a property of the chain rather than
    /// of whichever run happens to have died last.
    pub chain_origin_run_id: String,
    /// How many resumes this chain has already had. Bounds a run that keeps dying
    /// from restarting the process's work forever.
    pub attempt: u32,
}

/// How many times one interrupted run may be resumed automatically.
///
/// Without a bound, a run that crashes deterministically would be re-driven on
/// every startup: an unbounded loop that spends tokens and repeats side
/// effects while the user only ever sees a crash.
pub const MAX_RESUME_ATTEMPTS: u32 = 3;

/// Shared mutable state. Cloned out (field-by-field) at the start of each
/// operation so the loop sees a consistent snapshot; setters replace fields
/// in place.
struct HarnessInner {
    // The final harness owner cancels children even if weak runtime bindings
    // still retain the public session/event facades.
    child_scope: Arc<Mutex<CancellationToken>>,
    execution_scope: Option<Arc<evo_agent::tool_execution_scope::ToolExecutionScope>>,
    skill_execution_env: Option<Arc<dyn evo_tools::ExecutionEnv>>,
    model: Model,
    thinking_level: ThinkingLevel,
    active_tool_names: Vec<String>,
    exact_resources: bool,
    tools: Vec<HarnessTool>,
    resources: AgentHarnessResources,
    stream_options: AgentHarnessStreamOptions,
    retry: RetryPolicy,
    compaction: CompactionSettings,
    /// v1 leaves the harness in `Automatic` driving mode; the field is kept so
    /// the contract mirrors TS `AgentHarnessOptions.drive`.
    #[allow(dead_code)]
    driving: DrivingMode,
    tool_execution: HarnessToolExecution,
    system_prompt: Option<String>,
    /// Provider registry; the harness resolves by `model.provider`.
    models: Vec<Arc<dyn AiProvider>>,
    /// Optional caller-supplied converter; if `None` the harness-level
    /// `convert_to_llm` is used.
    to_provider_messages: Option<ConvertToLlm>,
    entry_projectors: BTreeMap<String, CustomEntryContextMessageProjector>,
    /// Caller-supplied context-entry transforms (B3b). Forwarded into
    /// `SessionContextBuildOptions.entry_transforms` at the `build_opts` site.
    entry_transforms: Vec<ContextEntryTransform>,
    /// Optional emitter override; see [`AgentHarnessOptions::agent_emitter`].
    agent_emitter: Option<Arc<dyn AgentEmitter>>,
    /// Set by `create` when recovery repaired a run that can be continued, and
    /// consumed by [`AgentHarness::resume_pending`]. See [`PendingResume`].
    pending_resume: Option<PendingResume>,
    // ---- B3b: the three exists-but-`None` AgentLoopConfig hooks -----------
    before_tool_call: Option<BeforeToolCall>,
    after_tool_call: Option<AfterToolCall>,
    transform_context: Option<TransformContext>,
    /// B4: per-call provider hooks fired inside the `StreamFn` closure.
    provider_hooks: Option<Arc<dyn evo_ai::ProviderHooks>>,
    closed: bool,
    active_run: Option<ActiveRun>,
    steering_queue: SharedMessageQueue,
    follow_up_queue: SharedMessageQueue,
    next_run_queue: SharedMessageQueue,
    /// Fast path only; durable context enqueue records remain authoritative.
    pending_context_lanes: std::collections::HashSet<String>,
    /// The system prompt's named parts (docs/features/prompt-cache/spec.md,
    /// FR-3); `None` is the whole prompt as one `base` part.
    prompt_parts: Option<Vec<crate::prompt_prefix::PromptPart>>,
    /// Every lane's fixed prompt prefix (prompt-cache FR-1, FR-2).
    prefix: Arc<Mutex<crate::prompt_prefix::PrefixState>>,
    /// Told about each response with its request's prefix (prompt-cache FR-6).
    prefix_observer: Option<Arc<dyn crate::prompt_prefix::PrefixObserver>>,
    /// Awaited before each compaction.
    before_compaction: Option<BeforeCompaction>,
}

/// Something to wait for before a compaction, which it cannot stop: whether a
/// person asked for the compaction, and the signal that ends the wait.
pub type BeforeCompaction =
    Arc<dyn Fn(bool, CancellationToken) -> BoxFuture<'static, ()> + Send + Sync>;

// ===========================================================================
// AgentHarness - a lane-bound runner. Drives run_agent_loop over its session
// branch path, persists entries/records, emits RunStart/RunEnd.
// ===========================================================================

/// The harness created by [`AgentHarness::create`] is bound to `"main"`.
/// [`AgentHarness::lane`] creates another lane-bound runner. Cheap to clone;
/// clones share the same session, event bus, and inner state.
#[derive(Clone)]
pub struct AgentHarness {
    session: Session,
    inner: Arc<Mutex<HarnessInner>>,
    bus: HarnessEventBus,
    lane: String,
    /// Serializes external appends with operation admission and boundary drains.
    /// Never held while executing a tool or invoking an external event handler.
    message_writes: Arc<tokio::sync::Mutex<()>>,
    /// Session writes that failed while the run continued. Drained by the host
    /// so the transcript can report them: a `tracing::warn!` inside an alternate
    /// screen reaches nobody, and a conversation that silently stopped being
    /// saved is the one failure a user has to act on before exiting.
    write_failures: Arc<Mutex<Vec<HarnessWriteFailure>>>,
    /// Messages whose append was refused, kept verbatim so `/export` can still
    /// write them. Session-backed export reads applied entries only, so without
    /// this the refused content would exist nowhere but the screen.
    unsaved_messages: Arc<Mutex<Vec<UnsavedMessage>>>,
    child_scope: Arc<Mutex<CancellationToken>>,
    is_child: bool,
    max_turns: Option<u32>,
    /// One-shot "finish this turn, then stop" request (runtime action
    /// `StopRound`).
    ///
    /// This is the gentle counterpart of abort: it does not interrupt the
    /// in-flight provider call or running tools, it only prevents the loop from
    /// starting another turn — which is what "stop after this round" means to a
    /// user who does not want the current answer truncated.
    ///
    /// Consumed at the next turn boundary, so it never leaks into the next prompt.
    stop_round: Arc<std::sync::atomic::AtomicBool>,
}

/// A session write that failed after the run had already decided to continue.
///
/// Carried to the host rather than logged: see `AgentHarness::take_write_failures`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessWriteFailure {
    /// What could not be persisted, e.g. "a salvaged assistant message".
    pub what: String,
    /// The backend's message, verbatim.
    pub message: String,
    /// When the failure was recorded (`Clock` milliseconds).
    pub at: i64,
}

/// An unsaved message kept as a recovery copy for the host's export path.
///
/// JSONL storage applies an entry to its in-memory view only after the append
/// succeeds, so a refused write leaves *no* copy of that message anywhere the
/// session-backed `/export` can read. Without this the guidance to export before
/// exiting would promise a recovery the export cannot deliver.
#[derive(Debug, Clone, PartialEq)]
pub struct UnsavedMessage {
    /// The message whose append was refused, verbatim.
    pub message: AgentMessage,
    /// What could not be persisted, matching the [`HarnessWriteFailure`] `what`.
    pub what: String,
    /// When the refusal was recorded (`Clock` milliseconds).
    pub at: i64,
    /// The durable session the refused message belonged to. A harness-wide
    /// vector outlives `set_session` switches, so a consumer that ignored this
    /// would export session A's recovery content as part of session B.
    pub session_id: String,
    /// The lane the refused message was written on.
    pub lane: String,
}

/// Record a failed session write, keeping the queue bounded.
///
/// Free-standing so the associated helpers that run before a harness exists (the
/// interrupted-operation recovery in `create`) can report the same way.
fn record_write_failure(queue: &Mutex<Vec<HarnessWriteFailure>>, what: &str, message: &str) {
    let mut failures = queue.lock().unwrap_or_else(|e| e.into_inner());
    if failures.len() >= MAX_WRITE_FAILURES {
        return;
    }
    failures.push(HarnessWriteFailure {
        what: what.to_string(),
        message: message.to_string(),
        at: now_ms(),
    });
}

/// Upper bound on queued write failures.
///
/// A backend that fails every write would otherwise grow this without limit for
/// as long as the run lasts. The host drains on every `AgentEnd` and at run end,
/// so the cap only accumulates while a single run fails repeatedly — 16 covers
/// that while keeping the report short enough to read.
pub const MAX_WRITE_FAILURES: usize = 16;

mod child;
pub use child::{ChildHarness, ChildToolGuard, MAX_CHILD_TURNS};
mod queue_writes;
pub(crate) use queue_writes::QueueReservation;
mod run_results;
mod scoped_entries;
pub use scoped_entries::{BranchWriteGuard, ScopedEntry};
mod weak;
pub use weak::WeakAgentHarness;
mod admission;
mod control;
mod entries;
mod lane;
mod lifecycle;
mod records;
mod recovery;
mod run_loop;
mod stream_config;

/// Config snapshot cloned out of `HarnessInner` at the start of an operation.
/// One run's view of its lane's prompt prefix: the stream function records
/// each request, and [`PrefixEmitter`] pairs it with the response
/// (docs/features/prompt-cache/spec.md, FR-6, FR-7).
#[derive(Clone)]
struct PrefixTap {
    lane: String,
    state: Arc<Mutex<crate::prompt_prefix::PrefixState>>,
    observer: Option<Arc<dyn crate::prompt_prefix::PrefixObserver>>,
    pending: Arc<Mutex<Option<crate::prompt_prefix::PrefixRequest>>>,
}

impl PrefixTap {
    fn new(lane: &str, snap: &ConfigSnapshot) -> Self {
        Self {
            lane: lane.to_owned(),
            state: Arc::clone(&snap.prefix),
            observer: snap.prefix_observer.clone(),
            pending: Arc::default(),
        }
    }

    fn on_request(
        &self,
        model: &Model,
        ctx: &evo_ai::types::Context,
        retention: evo_ai::provider::CacheRetention,
    ) {
        let key = crate::prompt_prefix::model_key(&model.provider, &model.id, retention);
        let fingerprint =
            crate::prompt_prefix::Fingerprint::of(&ctx.tools, ctx.system_prompt.as_deref(), &key);
        let resumed = ctx
            .messages
            .iter()
            .any(|message| matches!(message, evo_ai::types::Message::Assistant(_)));
        let mut request = self.state.lock().unwrap().on_request(
            &self.lane,
            fingerprint,
            retention,
            resumed,
            now_ms(),
        );
        let rates = &model.cost.rates;
        request.caches = rates.cache_read > 0.0 || rates.cache_write > 0.0;
        *self.pending.lock().unwrap() = Some(request);
    }

    fn on_response(&self, message: &AssistantMessage) {
        let Some(request) = self.pending.lock().unwrap().take() else {
            return;
        };
        let usage = &message.usage;
        self.state.lock().unwrap().on_response(
            &self.lane,
            usage.input + usage.cache_read + usage.cache_write,
        );
        if let Some(observer) = &self.observer {
            observer.on_response(&request, message);
        }
    }
}

/// Passes every event on; tells the run's [`PrefixTap`] about each finished
/// response first, so whoever records usage further down already has its
/// prefix outcome.
struct PrefixEmitter {
    inner: Arc<dyn AgentEmitter>,
    tap: PrefixTap,
}

impl PrefixEmitter {
    fn new(inner: Arc<dyn AgentEmitter>, tap: PrefixTap) -> Self {
        Self { inner, tap }
    }

    fn observe(&self, event: &AgentEvent) {
        if let AgentEvent::MessageEnd {
            message: AgentMessage::Assistant(message),
            ..
        } = event
        {
            self.tap.on_response(message);
        }
    }
}

impl AgentEmitter for PrefixEmitter {
    fn tool_program_observer(
        &self,
    ) -> Option<Arc<dyn evo_agent::tool_program_observation::ToolProgramObserver>> {
        self.inner.tool_program_observer()
    }

    fn emit(&self, event: AgentEvent) -> BoxFuture<'static, ()> {
        self.observe(&event);
        self.inner.emit(event)
    }

    fn emit_injected(&self, event: AgentEvent) -> BoxFuture<'static, ()> {
        self.observe(&event);
        self.inner.emit_injected(event)
    }

    fn try_emit(&self, event: AgentEvent) {
        self.observe(&event);
        self.inner.try_emit(event)
    }
}

/// The tool schemas a run offers, in order: what a prompt prefix boundary
/// compares (docs/features/prompt-cache/spec.md, FR-2).
fn offered_tools(tools: &[HarnessTool], active: &[String]) -> Vec<evo_ai::types::Tool> {
    tools
        .iter()
        .filter(|tool| active.is_empty() || active.contains(&tool.tool.schema().name))
        // What the model is told about (`AgentTool::declared`).
        .filter(|tool| tool.tool.declared())
        .map(|tool| tool.tool.schema().clone())
        .collect()
}

struct ConfigSnapshot {
    child_scope: CancellationToken,
    parent_signal: Option<CancellationToken>,
    model: Model,
    thinking_level: ThinkingLevel,
    active_tool_names: Vec<String>,
    tools: Vec<HarnessTool>,
    system_prompt: Option<String>,
    resources: AgentHarnessResources,
    stream_options: AgentHarnessStreamOptions,
    retry: RetryPolicy,
    compaction: CompactionSettings,
    tool_execution: HarnessToolExecution,
    driving: DrivingMode,
    models: Vec<Arc<dyn AiProvider>>,
    to_provider_messages: Option<ConvertToLlm>,
    entry_projectors: BTreeMap<String, CustomEntryContextMessageProjector>,
    entry_transforms: Vec<ContextEntryTransform>,
    agent_emitter: Option<Arc<dyn AgentEmitter>>,
    before_tool_call: Option<BeforeToolCall>,
    after_tool_call: Option<AfterToolCall>,
    transform_context: Option<TransformContext>,
    provider_hooks: Option<Arc<dyn evo_ai::ProviderHooks>>,
    steering_queue: SharedMessageQueue,
    follow_up_queue: SharedMessageQueue,
    prompt_parts: Option<Vec<crate::prompt_prefix::PromptPart>>,
    prefix: Arc<Mutex<crate::prompt_prefix::PrefixState>>,
    prefix_observer: Option<Arc<dyn crate::prompt_prefix::PrefixObserver>>,
}

// ===========================================================================
// AgentLane impl for AgentHarness (the main lane)
// ===========================================================================

async fn normalize_user_images(mut message: AgentMessage) -> HarnessResult<AgentMessage> {
    let has_images = matches!(&message, AgentMessage::User(user)
        if matches!(&user.content, UserContent::Blocks(blocks)
            if blocks.iter().any(|block| matches!(block, Content::Image(_)))));
    if !has_images {
        return Ok(message);
    }
    #[cfg(test)]
    let test_gate = image_normalization_tests::gate_for_message(&message);
    tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        let _worker = test_gate.map(|gate| gate.enter_worker());
        if let AgentMessage::User(user) = &mut message {
            if let UserContent::Blocks(blocks) = &mut user.content {
                evo_tools::image_processing::normalize_image_blocks(blocks);
            }
        }
        message
    })
    .await
    .map_err(|error| HarnessError::agent(format!("Image processing failed: {error}")))
}

// ===========================================================================
// LaneHandle - legacy read-oriented compatibility wrapper. New callers should
// use `AgentHarness::lane`, which returns a fully executable lane runner.
// ===========================================================================

/// A non-main lane handle. Cheap to clone (shares the harness inner state).
#[derive(Clone)]
pub struct LaneHandle {
    session: Session,
    lane: String,
    view: Arc<dyn SessionTree>,
    inner: Arc<Mutex<HarnessInner>>,
    /// Kept so non-main lanes can register listeners/watch the bus once
    /// `watch`/`events` are surfaced for non-main lanes; v1 leaves it unused.
    #[allow(dead_code)]
    bus: HarnessEventBus,
    message_writes: Arc<tokio::sync::Mutex<()>>,
    write_failures: Arc<Mutex<Vec<HarnessWriteFailure>>>,
    unsaved_messages: Arc<Mutex<Vec<UnsavedMessage>>>,
    child_scope: Arc<Mutex<CancellationToken>>,
    is_child: bool,
    max_turns: Option<u32>,
    /// Shared with the owning harness so a stop request reaches the run loop.
    stop_round: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(test)]
mod admission_window_tests;
#[cfg(test)]
#[path = "agent_harness/image_normalization_tests.rs"]
mod image_normalization_tests;

#[cfg(test)]
mod resumable_probe_tests;

#[cfg(test)]
mod queue_tests;

// ===========================================================================
// Free helpers
// ===========================================================================

/// Map a [`SessionError`] to a [`HarnessError`]. Session storage failures
/// surface as `Io`; invalid-lane errors surface as `InvalidLane`.
fn session_to_harness_err(e: SessionError) -> HarnessError {
    match e.code {
        SessionErrorCode::InvalidLane => HarnessError::invalid_lane("main", "session", e.message),
        // The backend refused the write. Kept distinct from `Io` so the host can
        // tell the user to export their transcript instead of retrying a request
        // that was never the problem.
        SessionErrorCode::Storage => HarnessError::session_storage(e.message),
        _ => HarnessError::io(e.message),
    }
}

/// Current time in unix milliseconds.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod session_switch_tests;

#[cfg(test)]
mod borrowed_context_tests;

#[cfg(test)]
mod unsaved_isolation_tests;

#[cfg(test)]
mod agent_end_log_barrier_tests;

#[cfg(test)]
mod recorded_recovery_tests;
