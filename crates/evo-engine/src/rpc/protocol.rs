//! Minimal P0 JSONL protocol for the native evo RPC host.
use serde_json::{json, Value};

pub const MAX_FRAME_BYTES: usize = 1_048_576;
pub const TOOL_PROGRAM_CHILD_EVENT_MAX_BYTES: usize =
    evo_harness::session::session::NATIVE_JOURNAL_EVENT_MAX_BYTES;
pub const EVO_BASELINE: &str = "1.2.0";

#[allow(dead_code)]
/// An app tool's definition, with code mode's fields beside it: its
/// `exposure` and its `namespace` (docs/features/code-mode/spec.md, FR-23,
/// FR-26). `configure_external_tools` takes them apart before the
/// definition itself is read.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[allow(dead_code)]
pub struct ExternalToolEntry {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(default)]
    pub exposure: Option<String>,
    #[serde(default)]
    pub namespace: Option<Value>,
}

#[derive(Debug, serde::Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(flatten)]
    pub command: Command,
}

/// Payload schema for `Request`. Only deserialization matters: the dispatcher
/// matches on the raw `type` string, so the parsed fields are never read.
#[allow(dead_code)]
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Prompt {
        #[serde(flatten)]
        content: PromptPayload,
    },
    Abort,
    GetState,
    /// Versioned, bounded exact startup resource observations.
    GetResourceState {
        version: Option<u32>,
    },
    /// List extension slash commands (name and description).
    GetCommands,
    /// Invoke an extension handler and return its JSON result as response data.
    /// `command` accepts a registered name with or without a leading slash.
    ExecuteCommand {
        command: String,
        #[serde(default)]
        args: String,
    },
    /// Read-only identity snapshot for ToolProgram live reconciliation.
    GetToolProgramBranch,
    /// Read-only snapshot of the current branch's message entries.
    GetMessages {
        limit: Option<u64>,
        #[serde(rename = "beforeId")]
        before_id: Option<String>,
    },
    /// Optional bounded user summaries and transcript windows.
    GetMessageSummaries {
        limit: Option<u64>,
        role: Option<String>,
        #[serde(rename = "beforeId")]
        before_id: Option<String>,
        #[serde(rename = "leafId")]
        leaf_id: Option<String>,
    },
    GetMessageWindow {
        limit: Option<u64>,
        #[serde(rename = "anchorId")]
        anchor_id: Option<String>,
        #[serde(rename = "beforeId")]
        before_id: Option<String>,
        #[serde(rename = "afterId")]
        after_id: Option<String>,
        #[serde(rename = "leafId")]
        leaf_id: Option<String>,
    },
    /// Strict typed queries are validated after stripping only the RPC envelope.
    GetToolProgramChildren,
    GetToolProgramChildPhases,
    GetToolProgramChildBody,
    GetHistory {
        limit: Option<u64>,
        #[serde(rename = "afterSeq")]
        after_seq: Option<u64>,
        #[serde(rename = "beforeSeq")]
        before_seq: Option<u64>,
    },
    /// Query custom entries on the selected branch. Query validation is shared
    /// with the runtime action (required non-empty `customTypes`; optional
    /// `afterSeq`, `limit`, `order`), after removing the RPC envelope.
    GetSessionBranch,
    /// Append a protocol-neutral custom entry to the current branch.
    AppendEntry {
        #[serde(rename = "customType")]
        custom_type: String,
        data: Option<Value>,
    },
    GetStats,
    GetQueue,
    /// A plain `message`, or ordered `contentBlocks` (text and images) as for `prompt`.
    QueueMessage {
        #[serde(flatten)]
        content: PromptPayload,
        #[serde(rename = "deliverAs")]
        deliver_as: Option<String>,
    },
    CancelQueued {
        #[serde(rename = "entryId")]
        entry_id: String,
    },
    ClearQueue,
    Navigate {
        #[serde(rename = "targetId")]
        target_id: Option<String>,
    },
    /// Continue the run that recovery left interrupted.
    ResumePending,
    /// Rewrite the model's view of the branch into a summary.
    Compact {
        #[serde(rename = "customInstructions")]
        custom_instructions: Option<String>,
    },
    GetAvailableModels,
    GetAuthStatus,
    #[serde(rename = "oauth")]
    OAuth {
        provider: String,
        action: String,
        input: Option<Value>,
    },
    SetApiKey {
        provider: String,
        #[serde(rename = "apiKey")]
        api_key: String,
    },
    SetModel {
        provider: Option<String>,
        #[serde(rename = "modelId")]
        model_id: String,
        /// A speed mode models.dev lists for the model; absent = Standard
        /// (docs/features/model-speed-modes, FR-2).
        #[serde(default)]
        mode: Option<String>,
    },
    /// What fills the context window, by category.
    GetContextBreakdown,
    /// The provider catalog with connection state (never credential values).
    GetProviders,
    /// Save a provider's key and/or base URL, verify it, and hot-swap runtimes.
    SetProvider {
        provider: String,
        #[serde(rename = "apiKey")]
        api_key: Option<String>,
        #[serde(rename = "baseUrl")]
        base_url: Option<String>,
    },
    /// Forget a provider's key and settings.
    RemoveProvider {
        provider: String,
    },
    /// Re-read a provider's model list from its `/models` endpoint.
    RefreshProviderModels {
        provider: String,
    },
    /// Start a provider's sign-in (Codex PKCE, Copilot device flow).
    ProviderLogin {
        provider: String,
    },
    ProviderLoginCancel {
        provider: String,
    },
    /// Plan usage and quota (Codex, Copilot, OpenCode Go).
    GetProviderUsage {
        provider: String,
    },
    /// Revalidate the models.dev database now.
    RefreshModelsCatalog,
    /// Rebuild provider runtimes from the saved settings (another engine
    /// changed them).
    ReloadProviders,
    /// The model new sessions start with, from `settings.json`.
    GetDefaultModel,
    /// Save (or, with no `modelId`, clear) the model new sessions start with.
    SetDefaultModel {
        provider: Option<String>,
        #[serde(rename = "modelId")]
        model_id: Option<String>,
        #[serde(rename = "thinkingLevel")]
        thinking_level: Option<String>,
    },
    GetAvailableThinkingLevels,
    SetThinkingLevel {
        level: evo_ai::types::ThinkingLevel,
    },
    ConfigureFileIo {
        #[serde(rename = "readText")]
        read_text: bool,
        #[serde(rename = "writeText")]
        write_text: bool,
    },
    FileIoResponse {
        #[serde(rename = "requestId")]
        request_id: String,
    },
    ConfigureExternalTools {
        tools: Vec<ExternalToolEntry>,
    },
    // Outcome validation is presence-aware in ExternalTools::respond: Option
    // would conflate explicit null with an absent outcome.
    ExternalToolResponse {
        #[serde(rename = "requestId")]
        request_id: String,
    },
    /// The client is (or is no longer) asking the person about a request:
    /// its deadline pauses (docs/features/shell-hosted-engines/spec.md, FR-9).
    ExternalToolWaiting {
        #[serde(rename = "requestId")]
        request_id: String,
        waiting: bool,
    },
    GetAvailableTools,
    SetActiveTools {
        tools: Vec<String>,
    },
    UiDialogResponse {
        #[serde(rename = "requestId")]
        request_id: String,
        answer: Option<Value>,
        #[serde(default)]
        cancelled: bool,
    },
    Ping,
    /// A session mesh envelope (`crate::mesh`, `evo_protocol::mesh`): only
    /// the envelope header is checked here; the router validates the rest.
    Mesh {
        v: u32,
        kind: String,
        op: String,
        #[serde(default)]
        body: Value,
    },
    /// Skills, commands, templates and agent types (`customize.rs`).
    ListCustomizations,
    /// Switch a skill on or off (`on`, `off`, `name-only`, `user-invocable-only`).
    SetSkillOverride {
        name: String,
        #[serde(default)]
        state: Option<String>,
    },
    /// Skill settings: the listing budget and shell lines in skills.
    SetSkillSettings {
        #[serde(rename = "listingBudget", default)]
        listing_budget: Option<u64>,
        #[serde(rename = "shellDisabled", default)]
        shell_disabled: Option<bool>,
    },
    /// Custom instructions: personal, project and parent-folder files.
    ListInstructions,
    /// Save personal or project instructions (empty text removes the file).
    SaveInstructions {
        scope: String,
        #[serde(default)]
        content: String,
    },
    /// Language servers (`tools/lsp.rs`).
    ListLanguageServers,
    InstallLanguageServer {
        server: String,
    },
    UninstallLanguageServer {
        server: String,
    },
    SetLanguageServerEnabled {
        server: String,
        #[serde(default)]
        enabled: bool,
    },
    /// The switches of Customize → Code intelligence; a key left out keeps
    /// its value.
    #[serde(rename_all = "camelCase")]
    SetCodeIntelligenceOptions {
        #[serde(default)]
        edit_diagnostics: Option<bool>,
        #[serde(default)]
        lsp_tool: Option<bool>,
    },
    /// Memory across chats (`memory.rs`).
    ListMemories,
    SaveMemory {
        scope: String,
        name: String,
        #[serde(default)]
        description: String,
        /// The memory's type (`user`, `feedback`, `project`, `reference`).
        #[serde(default)]
        kind: String,
        #[serde(default)]
        content: String,
        #[serde(default)]
        previous: Option<String>,
        /// The topic's hash when the panel opened it; a topic changed since
        /// is not overwritten (learning-layers FR-3).
        #[serde(default)]
        hash: Option<String>,
    },
    DeleteMemory {
        scope: String,
        name: String,
    },
    SetMemoryEnabled {
        #[serde(default)]
        enabled: bool,
    },
    /// **Include sensitive subjects** and this project's **Use personal
    /// memory** (docs/features/memory-topics-and-chat-recall/plan.md, 3.3).
    #[serde(rename_all = "camelCase")]
    SetMemorySettings {
        #[serde(default)]
        sensitive: Option<bool>,
        #[serde(default)]
        use_personal: Option<bool>,
    },
    /// Forget every topic in every scope.
    ResetMemory,
    /// The changes indexing made to this project's and personal topics.
    ListMemoryChanges {
        #[serde(default)]
        limit: Option<u32>,
    },
    /// `change` is the change's id (`id` is the request's own).
    UndoMemoryChange {
        change: i64,
    },
    /// Post a retro's card in this channel (learning-layers FR-21).
    ChannelPostRetro {
        card: serde_json::Value,
    },
    // The shell's channel calls (evo-mates-messaging FR-3, FR-19, FR-20;
    // evo-mates-threads-board FR-13, FR-18; evo-mates-team-work FR-11,
    // FR-14). Their handlers read the payload themselves; these variants let
    // it through the payload check (`modes.rs`), which refused every one.
    /// A new limit of subagents running at once (Settings, without a
    /// restart). Refused by the payload check until it had this variant.
    SetLimits {
        #[serde(rename = "maxRunningSubagents", default)]
        max_running_subagents: Option<serde_json::Value>,
    },
    /// Who wrote a channel line.
    ChannelLine {
        #[serde(default)]
        line: String,
    },
    /// A board line, shown and never delivered.
    ChannelPostLine {
        #[serde(default)]
        text: String,
        #[serde(default)]
        card: String,
        #[serde(rename = "cardId", default)]
        card_id: String,
    },
    /// A share card: a mate's `share_to`, or the person's from a direct chat.
    ChannelPostShare {
        #[serde(default)]
        by: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        files: Vec<String>,
    },
    /// A membership line from the person's change of the channel.
    ChannelPostNotice {
        #[serde(default)]
        notice: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        author: Option<String>,
    },
    /// Whether a line is a question a reaction answers.
    ChannelOpenQuestion {
        #[serde(default)]
        line: String,
    },
    /// A mate reacted to a line.
    ChannelMateReacted {
        #[serde(default)]
        mate: String,
        #[serde(default)]
        line: String,
        #[serde(default)]
        reaction: String,
    },
    /// Re-read skills, templates and extensions in place.
    ReloadResources,
    /// The plugin host API's URL and a key per plugin id, for plugins' hook
    /// commands (`hooks.rs`; plugin-settings FR-26).
    SetPluginHost {
        url: String,
        #[serde(default)]
        keys: std::collections::HashMap<String, String>,
    },
    /// The hooks in effect, problems, and recent runs (`hooks.rs`).
    ListHooks,
    /// Turn every hook off (or on) in user settings.
    SetHooksDisabled {
        #[serde(default)]
        disabled: bool,
    },
    /// Change the approval mode (`ask`, `auto-edits`, `auto`); it applies from
    /// the next tool call (`approval.rs`).
    SetApprovalMode {
        mode: String,
    },
    /// Code mode on or off (docs/features/code-mode/spec.md, FR-2): `run_code`
    /// is offered from the next model request.
    SetCodeMode {
        enabled: bool,
        /// `on` (next to the tools) or `only` (code only; FR-24).
        #[serde(default)]
        style: Option<String>,
        /// The declarations' token budget (FR-25).
        #[serde(default, rename = "inlineBudget")]
        inline_budget: Option<u64>,
    },
    /// The web settings (docs/features/web-search-and-fetch, FR-11).
    GetWebSettings,
    /// Use the model maker's own search and page reader where it has them.
    SetWebSettings {
        #[serde(default, rename = "nativeSearch")]
        native_search: Option<bool>,
    },
    /// The approval mode and this chat's "allow for this chat" grants.
    GetApprovalState,
    /// Forget this chat's grants, so the prompts come back.
    ClearApprovalGrants,
    /// The chat's kept turn checkpoints (`checkpoints.rs`;
    /// docs/features/source-control/plan.md, 3.3).
    ListCheckpoints,
    /// Put a turn's files back (`c-<seq>`), or undo that (`c-<seq>-undo`).
    RevertTurn {
        checkpoint: String,
        #[serde(default)]
        force: bool,
        #[serde(default)]
        paths: Option<Vec<String>>,
    },
    /// Draft a commit message for a staged diff (`commit_message.rs`).
    DraftCommitMessage {
        diff: String,
        #[serde(default)]
        subjects: Vec<String>,
    },
    Stop,
}

/// Shape-only deserialization; pixel validation belongs to the owned run worker.
/// Presence, not serde aliases, determines legacy precedence.
#[allow(dead_code)] // Shape-only schema; production dispatch uses the owned raw frame.
#[derive(Debug)]
pub enum PromptPayload {
    Legacy(String),
    Blocks(Vec<Value>),
}
impl<'de> serde::Deserialize<'de> for PromptPayload {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <Value as serde::Deserialize>::deserialize(deserializer)?;
        let invalid = |error: String| <D::Error as serde::de::Error>::custom(error);
        super::prompt_content::validate_prompt_shape(&value).map_err(invalid)?;
        if let Some(blocks) = value.get("contentBlocks") {
            Ok(Self::Blocks(
                blocks.as_array().expect("validated blocks").clone(),
            ))
        } else {
            Ok(Self::Legacy(
                value
                    .get("message")
                    .or_else(|| value.get("content"))
                    .or_else(|| value.get("prompt"))
                    .and_then(Value::as_str)
                    .expect("validated legacy string")
                    .to_owned(),
            ))
        }
    }
}

pub const SUPPORTED_EVENTS: &[&str] = &[
    "providers_changed",
    "office_file_changed",
    "session_entry_committed",
    "external_tool_request",
    "external_tool_request_closed",
    "file_io_request",
    "file_io_request_closed",
    "tool_program_child_begin",
    "tool_program_child_phase",
    "tool_program_child_resync_required",
    "mesh",
];

pub const SUPPORTED_COMMANDS: &[&str] = &[
    "get_resource_state",
    "get_state",
    "get_commands",
    "execute_command",
    "get_tool_program_branch",
    "get_messages",
    "get_message_summaries",
    "get_message_window",
    "get_tool_program_children",
    "get_tool_program_child_phases",
    "get_tool_program_child_body",
    "get_history",
    "get_session_branch",
    "append_entry",
    "get_stats",
    "get_queue",
    "queue_message",
    "cancel_queued",
    "clear_queue",
    "navigate",
    "prompt",
    "resume_pending",
    "compact",
    "abort",
    "get_available_models",
    "get_auth_status",
    "oauth",
    "set_api_key",
    "set_model",
    "get_default_model",
    "set_default_model",
    "get_context_breakdown",
    "get_providers",
    "set_provider",
    "remove_provider",
    "refresh_provider_models",
    "provider_login",
    "provider_login_cancel",
    "refresh_models_catalog",
    "reload_providers",
    "get_provider_usage",
    "get_available_thinking_levels",
    "set_thinking_level",
    "configure_file_io",
    "file_io_response",
    "configure_external_tools",
    "external_tool_response",
    "external_tool_waiting",
    "get_available_tools",
    "set_active_tools",
    "ui_dialog_response",
    "ping",
    "mesh",
    "list_customizations",
    "set_skill_override",
    "set_skill_settings",
    "list_instructions",
    "list_memories",
    "list_language_servers",
    "install_language_server",
    "uninstall_language_server",
    "set_language_server_enabled",
    "set_code_intelligence_options",
    "save_memory",
    "delete_memory",
    "set_memory_enabled",
    "set_memory_settings",
    "reset_memory",
    "list_memory_changes",
    "undo_memory_change",
    "channel_post_retro",
    "channel_line",
    "channel_post_line",
    "channel_post_share",
    "channel_post_notice",
    "channel_open_question",
    "channel_mate_reacted",
    "save_instructions",
    "reload_resources",
    "set_plugin_host",
    "list_hooks",
    "set_hooks_disabled",
    "set_approval_mode",
    "set_code_mode",
    "get_web_settings",
    "set_web_settings",
    "set_limits",
    "get_approval_state",
    "clear_approval_grants",
    "list_checkpoints",
    "revert_turn",
    "draft_commit_message",
    "stop",
];

pub fn response(id: Option<Value>, command: &str, result: Result<Option<Value>, String>) -> Value {
    let mut out = json!({
        "type": "response",
        "command": command,
        "success": result.is_ok(),
        // Keep the original remote-client response fields during the RPC
        // protocol transition. New clients use success/data; older clients
        // still require status/result to deserialize the response.
        "status": if result.is_ok() { "ok" } else { "error" },
    });
    if let Some(id) = id {
        out["id"] = id;
    }
    match result {
        Ok(Some(data)) => {
            out["data"] = data.clone();
            out["result"] = data;
        }
        Ok(None) => {}
        Err(error) => out["error"] = json!(error),
    }
    out
}

pub fn ready(mode: crate::args::RpcMessageUpdates) -> Value {
    json!({
        "type": "ready",
        "protocol": "evo",
        "evoCompatibilityTarget": EVO_BASELINE,
        "supportedCommands": SUPPORTED_COMMANDS,
        "supportedEvents": SUPPORTED_EVENTS,
        "promptContent": super::prompt_content::prompt_capabilities(),
        "fileIO": super::file_io::capabilities(),
        "mesh": crate::mesh::capabilities(),
        // `agent_settled` carries `turn`: what the run used, for the host's
        // turn record (docs/features/shell-hosted-engines/spec.md, FR-6).
        "turnTotals": true,
        "toolProgramChildren": {
            "version": 1,
            "summaryCommand": "get_tool_program_children",
            "phaseCommand": "get_tool_program_child_phases",
            "bodyCommand": "get_tool_program_child_body",
            "maxCount": evo_harness::tool_program_queries::MAX_COUNT,
            "maxPhaseCandidates": evo_harness::tool_program_queries::MAX_PHASE_CANDIDATES,
            // This bounds the serialized native data page, not the RPC frame:
            // response() duplicates data into result for compatibility.
            "maxResponseBytes": evo_harness::tool_program_queries::MAX_RESPONSE_BYTES,
            "responseBytesScope": "pageBytes",
            "maxBodyDecodedBytes": evo_harness::tool_program_body::MAX_PAGE_BYTES,
            "summaryState": "unknown",
            "recovery": "readOnly"
        },
        "toolProgramChildEvents": {
            "version": 1,
            "beginEvent": "tool_program_child_begin",
            "phaseEvent": "tool_program_child_phase",
            "resyncEvent": "tool_program_child_resync_required",
            "sequence": "nativeEntrySeq-v1",
            "delivery": "bestEffortResync",
            "maxEventBytes": TOOL_PROGRAM_CHILD_EVENT_MAX_BYTES
        },
        "toolProgramBranch": {
            "version": 1,
            "command": "get_tool_program_branch",
            "identity": "bindingAndLaneGeneration"
        },
        "semantics": {
            "messageUpdates": mode.as_str(),
            "messageIds": "sessionEntryId-v1",
            "promptResponse": "accepted",
            "settlementEvent": "agent_settled",
            "agentEndIsTerminal": false
        },
        "limits": {"frameBytes": MAX_FRAME_BYTES, "maxConcurrentPrompts": 1},
        "parityComplete": false
    })
}

/// Only expose capability metadata, never provider credentials or headers.
pub fn model_descriptor(model: &evo_ai::Model) -> Value {
    json!({
        "id": model.id,
        "name": model.name,
        "api": model.api,
        "provider": model.provider,
        "reasoning": model.reasoning,
        "input": model.input,
        "contextWindow": model.context_window,
        "maxTokens": model.max_tokens,
        // USD per million tokens from models.dev (`input`, `output`,
        // `cacheRead`, `cacheWrite`, long-context `tiers`); the desktop's
        // Usage page shows them beside what each model cost.
        "cost": model.cost,
        "costConfigured": model.cost_configured,
        // Speed modes models.dev lists, and the one applied (model-speed-modes
        // FR-2): the picker shows a speed choice only when there are modes.
        "modes": model
            .modes
            .iter()
            .map(|mode| json!({"name": mode.name, "priced": mode.cost.is_some()}))
            .collect::<Vec<_>>(),
        "mode": model.mode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every advertised command has a variant: a listed command with none is
    // refused as "invalid command payload" before its handler runs (the
    // shell's channel calls were, until the product owner's e2e run).
    #[test]
    fn every_advertised_command_has_a_request_variant() {
        for name in SUPPORTED_COMMANDS {
            if let Err(error) = serde_json::from_value::<Request>(json!({ "type": name })) {
                assert!(
                    !error.to_string().contains("unknown variant"),
                    "{name} has no Request variant: {error}"
                );
            }
        }
    }

    // The frame the shell sends while it asks the person
    // (src-tauri/src/agent_tools/mod.rs, `waiting_message`).
    #[test]
    fn the_shells_waiting_frame_passes_payload_validation() {
        for waiting in [true, false] {
            let frame = json!({"type": "external_tool_waiting", "requestId": "native:abc", "waiting": waiting});
            serde_json::from_value::<Request>(frame).expect("a valid request");
        }
        assert!(serde_json::from_value::<Request>(
            json!({"type": "external_tool_waiting", "requestId": "native:abc"})
        )
        .is_err());
    }

    // The payloads the shell and the window send (src-tauri/src/mates:
    // board.rs, links.rs, from_chat.rs, membership.rs, reactions.rs; the
    // window's engine-store `channel_open_question`).
    #[test]
    fn the_shells_channel_calls_pass_payload_validation() {
        for frame in [
            json!({"type": "channel_line", "id": 1, "line": "m-1"}),
            json!({"type": "channel_post_line", "id": 2, "text": "Kai moved LAUNCH-1 to Review", "card": "LAUNCH-1", "cardId": "card-1"}),
            json!({"type": "channel_post_line", "id": 3, "text": "Column removed", "card": "", "cardId": ""}),
            json!({"type": "channel_post_share", "id": 4, "by": "person", "from": "your chat with Writer", "text": "Started from your chat with Writer.", "files": []}),
            json!({"type": "channel_post_share", "id": 5, "by": "mate-1", "from": "#research", "text": "A paper", "files": ["C:/a.png"]}),
            json!({"type": "channel_post_notice", "id": 6, "notice": "member_joined", "text": "Analyst joined", "author": "mate-2"}),
            json!({"type": "channel_post_notice", "id": 7, "notice": "renamed", "text": "Renamed to #b", "author": null}),
            json!({"type": "channel_open_question", "id": 8, "line": "m-2"}),
            json!({"type": "channel_mate_reacted", "id": 9, "mate": "mate-1", "line": "m-2", "reaction": "like"}),
            json!({"type": "channel_post_retro", "id": 10, "card": {"job": "j"}}),
            json!({"type": "set_limits", "id": 11, "maxRunningSubagents": 2}),
        ] {
            let name = frame["type"].as_str().unwrap();
            assert!(SUPPORTED_COMMANDS.contains(&name), "{name} not advertised");
            assert!(
                serde_json::from_value::<Request>(frame.clone()).is_ok(),
                "{name} rejected"
            );
        }
    }

    #[test]
    fn advertised_commands_are_unique() {
        let commands: std::collections::HashSet<_> = SUPPORTED_COMMANDS.iter().collect();
        assert_eq!(commands.len(), SUPPORTED_COMMANDS.len());
    }

    #[test]
    fn child_inspection_capability_is_exact_v1_and_advertises_only_read_commands() {
        let ready = ready(crate::args::RpcMessageUpdates::default());
        let capability = &ready["toolProgramChildren"];
        assert_eq!(
            capability,
            &json!({
                "version": 1,
                "summaryCommand": "get_tool_program_children",
                "phaseCommand": "get_tool_program_child_phases",
                "bodyCommand": "get_tool_program_child_body",
                "maxCount": 32,
                "maxPhaseCandidates": 128,
                "maxResponseBytes": 131072,
                "responseBytesScope": "pageBytes",
                "maxBodyDecodedBytes": 65536,
                "summaryState": "unknown",
                "recovery": "readOnly"
            })
        );
        for (key, matches) in [
            ("summaryCommand", 0),
            ("phaseCommand", 1),
            ("bodyCommand", 2),
        ] {
            let name = capability[key].as_str().unwrap();
            assert!(SUPPORTED_COMMANDS.contains(&name));
            let request: Request =
                serde_json::from_value(json!({"type": name, "id": "req"})).unwrap();
            assert_eq!(request.id, Some(json!("req")));
            assert!(match (matches, request.command) {
                (0, Command::GetToolProgramChildren)
                | (1, Command::GetToolProgramChildPhases)
                | (2, Command::GetToolProgramChildBody) => true,
                _ => false,
            });
        }
        for name in ["get_tool_program_children_v2", "replay_tool_program_child"] {
            assert!(!SUPPORTED_COMMANDS.contains(&name));
            assert!(serde_json::from_value::<Request>(json!({"type": name})).is_err());
        }
        assert!(capability.get("events").is_none());
        let events = &ready["toolProgramChildEvents"];
        assert_eq!(
            events,
            &json!({
                "version": 1,
                "beginEvent": "tool_program_child_begin",
                "phaseEvent": "tool_program_child_phase",
                "resyncEvent": "tool_program_child_resync_required",
                "sequence": "nativeEntrySeq-v1",
                "delivery": "bestEffortResync",
                "maxEventBytes": 32 * 1024
            })
        );
        for event in [
            "tool_program_child_begin",
            "tool_program_child_phase",
            "tool_program_child_resync_required",
        ] {
            assert!(ready["supportedEvents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|advertised| advertised == event));
        }
        assert_eq!(ready["limits"]["frameBytes"], 1_048_576);
    }

    #[test]
    fn child_page_budget_does_not_claim_to_bound_the_compatibility_response_frame() {
        let data = json!({"body": "x".repeat(100_000)});
        assert!(serde_json::to_vec(&data).unwrap().len() <= 131072);
        let frame = response(
            Some(json!("req")),
            "get_tool_program_child_body",
            Ok(Some(data)),
        );
        let bytes = serde_json::to_vec(&frame).unwrap().len();
        assert!(bytes > 131072);
        assert!(bytes < MAX_FRAME_BYTES);
        assert_eq!(frame["data"], frame["result"]);
    }

    #[test]
    fn customization_and_mesh_commands_pass_payload_validation() {
        for frame in [
            json!({"type": "mesh", "v": 1, "id": "m", "kind": "cmd", "op": "list", "body": {}}),
            json!({"type": "list_customizations"}),
            json!({"type": "set_skill_override", "name": "deploy", "state": "off"}),
            json!({"type": "set_skill_settings", "listingBudget": 12000, "shellDisabled": true}),
            json!({"type": "list_instructions"}),
            json!({"type": "list_memories"}),
            json!({"type": "list_language_servers"}),
            json!({"type": "install_language_server", "server": "pyright"}),
            json!({"type": "uninstall_language_server", "server": "pyright"}),
            json!({"type": "set_language_server_enabled", "server": "pyright", "enabled": false}),
            json!({"type": "set_code_intelligence_options", "editDiagnostics": false}),
            json!({"type": "set_code_intelligence_options", "lspTool": true}),
            json!({"type": "save_memory", "scope": "project", "name": "a", "kind": "user", "content": "b"}),
            json!({"type": "delete_memory", "scope": "project", "name": "a"}),
            json!({"type": "set_memory_enabled", "enabled": false}),
            json!({"type": "set_memory_settings", "sensitive": true, "usePersonal": false}),
            json!({"type": "set_memory_settings"}),
            json!({"type": "reset_memory"}),
            json!({"type": "list_memory_changes"}),
            json!({"type": "list_memory_changes", "limit": 20}),
            json!({"type": "undo_memory_change", "change": 7}),
            json!({"type": "save_instructions", "scope": "personal", "content": "Be brief."}),
            json!({"type": "reload_resources"}),
            json!({"type": "set_plugin_host", "url": "http://127.0.0.1:1", "keys": {"p@m": "k"}}),
        ] {
            let name = frame["type"].as_str().unwrap();
            assert!(SUPPORTED_COMMANDS.contains(&name), "{name} not advertised");
            assert!(
                serde_json::from_value::<Request>(frame.clone()).is_ok(),
                "{name} rejected"
            );
        }
    }

    #[test]
    fn extension_commands_are_advertised_and_args_default_to_empty() {
        for name in ["get_commands", "execute_command"] {
            assert!(SUPPORTED_COMMANDS.contains(&name));
        }
        let request: Request = serde_json::from_value(json!({
            "type": "execute_command", "command": "/example"
        }))
        .unwrap();
        assert!(
            matches!(request.command, Command::ExecuteCommand { command, args }
            if command == "/example" && args.is_empty())
        );
        assert!(serde_json::from_value::<Request>(json!({
            "type": "execute_command", "command": "example", "args": 42
        }))
        .is_err());
    }

    #[test]
    fn ready_advertises_the_p0_contract() {
        for mode in [
            crate::args::RpcMessageUpdates::CompactDeltas,
            crate::args::RpcMessageUpdates::Snapshot,
        ] {
            assert_eq!(ready(mode)["semantics"]["messageUpdates"], mode.as_str());
        }
        let value = ready(crate::args::RpcMessageUpdates::default());
        assert_eq!(value["protocol"], "evo");
        assert_eq!(value["semantics"]["messageIds"], "sessionEntryId-v1");
        assert_eq!(value["semantics"]["settlementEvent"], "agent_settled");
        assert!(value["supportedCommands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command == "prompt"));
    }

    #[test]
    fn ready_advertises_the_read_only_history_snapshot() {
        let value = ready(crate::args::RpcMessageUpdates::default());
        assert!(value["supportedCommands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command == "get_messages"));
    }

    #[test]
    fn ready_advertises_resuming_an_interrupted_run() {
        let value = ready(crate::args::RpcMessageUpdates::default());
        assert!(value["supportedCommands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command == "resume_pending"));
    }

    #[test]
    fn ready_advertises_compaction() {
        let value = ready(crate::args::RpcMessageUpdates::default());
        assert!(value["supportedCommands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command == "compact"));
    }

    // docs/features/shell-hosted-engines/spec.md, FR-6 (T19).
    #[test]
    fn turn_totals_are_advertised_by_ready() {
        let value = ready(crate::args::RpcMessageUpdates::default());
        assert_eq!(value["turnTotals"], true);
    }

    #[test]
    fn compact_payload_carries_instructions() {
        let request: Request = serde_json::from_value(json!({
            "type": "compact", "id": 5, "customInstructions": "keep the decisions"
        }))
        .unwrap();
        assert!(matches!(
            request.command,
            Command::Compact {
                custom_instructions: Some(_)
            }
        ));
    }

    #[test]
    fn resume_pending_is_a_bare_command() {
        let request: Request =
            serde_json::from_value(json!({"type": "resume_pending", "id": 4})).unwrap();
        assert!(matches!(request.command, Command::ResumePending));
    }

    #[test]
    fn get_messages_payload_keeps_its_limit_and_cursor() {
        let request: Request = serde_json::from_value(json!({
            "type": "get_messages", "id": 3, "limit": 25, "beforeId": "entry-12"
        }))
        .unwrap();
        assert!(matches!(
            request.command,
            Command::GetMessages {
                limit: Some(25),
                before_id: Some(_)
            }
        ));
    }

    #[test]
    fn auth_commands_keep_secret_fields_in_request_only() {
        let request: Request = serde_json::from_value(json!({
            "type": "set_api_key",
            "id": 8,
            "provider": "anthropic",
            "apiKey": "secret-fixture"
        }))
        .unwrap();
        assert!(matches!(
            request.command,
            Command::SetApiKey { provider, api_key }
                if provider == "anthropic" && api_key == "secret-fixture"
        ));
        let status = response(
            Some(json!(8)),
            "set_api_key",
            Ok(Some(json!({
                "provider": "anthropic",
                "ready": true,
                "source": "auth.json",
                "requiresRestart": true
            }))),
        );
        assert!(!status.to_string().contains("secret-fixture"));
    }
    #[test]
    fn prompt_payload_accepts_legacy_content_and_prompt_fields() {
        for field in ["content", "prompt"] {
            let request: Request = serde_json::from_value(json!({
                "type": "prompt",
                field: "legacy text"
            }))
            .unwrap();
            assert!(
                matches!(request.command, Command::Prompt { content: PromptPayload::Legacy(message) } if message == "legacy text")
            );
        }
    }

    #[test]
    fn oauth_payload_keeps_provider_action_and_input() {
        let request: Request = serde_json::from_value(json!({
            "type": "oauth",
            "id": 9,
            "provider": "example",
            "action": "begin",
            "input": {"code": "fixture"}
        }))
        .unwrap();
        assert!(matches!(
            request.command,
            Command::OAuth { provider, action, input: Some(input) }
                if provider == "example"
                    && action == "begin"
                    && input["code"] == "fixture"
        ));
    }

    #[test]
    fn response_has_canonical_success_data_shape() {
        let value = response(
            Some(json!(7)),
            "prompt",
            Ok(Some(json!({"accepted": true}))),
        );
        assert_eq!(value["type"], "response");
        assert_eq!(value["success"], true);
        assert_eq!(value["status"], "ok");
        assert_eq!(value["data"]["accepted"], true);
        assert_eq!(value["result"]["accepted"], true);
        let legacy: crate::remote::protocol::RemoteResponse =
            serde_json::from_value(value).unwrap();
        assert!(legacy.is_ok());
        assert_eq!(legacy.result.unwrap()["accepted"], true);
    }

    /// docs/features/source-control/plan.md, 3.3.
    #[test]
    fn checkpoints_and_commit_message_commands_are_advertised_and_validated() {
        for frame in [
            json!({"type": "list_checkpoints", "id": 1}),
            json!({"type": "revert_turn", "id": 2, "checkpoint": "c-17", "force": false, "paths": null}),
            json!({"type": "revert_turn", "id": 3, "checkpoint": "c-17-undo", "paths": ["a.ts"]}),
            json!({"type": "draft_commit_message", "id": 4, "diff": "diff --git a/x b/x", "subjects": ["feat: x"]}),
            json!({"type": "draft_commit_message", "id": 5, "diff": ""}),
        ] {
            let name = frame["type"].as_str().unwrap();
            assert!(SUPPORTED_COMMANDS.contains(&name), "{name} not advertised");
            assert!(
                serde_json::from_value::<Request>(frame.clone()).is_ok(),
                "{frame} rejected"
            );
        }
        for frame in [
            json!({"type": "revert_turn"}),
            json!({"type": "revert_turn", "checkpoint": 17}),
            json!({"type": "draft_commit_message", "subjects": []}),
        ] {
            assert!(
                serde_json::from_value::<Request>(frame.clone()).is_err(),
                "{frame}"
            );
        }
    }
}
