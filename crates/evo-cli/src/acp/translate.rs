//! What the engine tells, as the updates of an ACP session (plan 3.4).

use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, Diff, ImageContent, Meta, Plan, PlanEntry, PlanEntryPriority,
    PlanEntryStatus, SessionUpdate, ToolCall, ToolCallContent, ToolCallId, ToolCallLocation,
    ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use serde_json::{json, Value};

use crate::connectors;

struct OpenCall {
    id: String,
    tool: String,
    args: Value,
    /// The call of `run_code` whose program made this one.
    parent: Option<String>,
    in_progress: bool,
    todos: bool,
}

/// Remembers the calls that are open: later messages only have their id.
pub struct Translator {
    cwd: PathBuf,
    read: fn(&Path) -> Option<String>,
    calls: Vec<OpenCall>,
}

impl Translator {
    /// `read` gives a file's text, for what a `write` replaces.
    pub fn new(cwd: PathBuf, read: fn(&Path) -> Option<String>) -> Self {
        Self {
            cwd,
            read,
            calls: Vec::new(),
        }
    }

    /// What the client should be told of one message of the engine; often
    /// nothing.
    pub fn updates(&mut self, message: &Value) -> Vec<SessionUpdate> {
        match message.get("type").and_then(Value::as_str) {
            Some("message_update") => self.message_update(message),
            Some("tool_execution_start") => self.start(message),
            Some("tool_execution_update") => self.progress(id_of(message)),
            Some("tool_execution_end") => self.end(message),
            _ => Vec::new(),
        }
    }

    /// An open call, as a question about it names it. A connector's question
    /// has no call id: then the open call with this tool and these arguments
    /// is meant.
    pub fn call(&self, id: Option<&str>, tool: &str, args: &Value) -> Option<ToolCallUpdate> {
        let open = if let Some(id) = id {
            self.calls.iter().find(|call| call.id == id && !call.todos)
        } else {
            let matches = |call: &&OpenCall| !call.todos && call.tool == tool && call.args == *args;
            let mut matching = self.calls.iter().filter(matches);
            let first = matching.next();
            match (first, matching.next()) {
                (Some(only), None) => Some(only),
                _ => self
                    .calls
                    .iter()
                    .filter(matches)
                    .find(|call| !call.in_progress),
            }
        }?;
        let fields = self.fields(&open.tool, &open.args, ToolCallStatus::Pending);
        let meta = open.meta();
        Some(ToolCallUpdate::new(open.id.clone(), fields).meta(meta))
    }

    fn message_update(&self, message: &Value) -> Vec<SessionUpdate> {
        let event = message.get("eventType").and_then(Value::as_str);
        let Some(text) = message.get("delta").and_then(Value::as_str) else {
            return Vec::new();
        };
        if text.is_empty() {
            return Vec::new();
        }
        let chunk = ContentChunk::new(ContentBlock::from(text));
        match event {
            Some("text_delta") => vec![SessionUpdate::AgentMessageChunk(chunk)],
            Some("thinking_delta") => vec![SessionUpdate::AgentThoughtChunk(chunk)],
            _ => Vec::new(),
        }
    }

    fn start(&mut self, message: &Value) -> Vec<SessionUpdate> {
        let (Some(id), Some(tool), Some(args)) = (
            id_of(message),
            message.get("toolName").and_then(Value::as_str),
            message.get("args"),
        ) else {
            return Vec::new();
        };
        if self.calls.iter().any(|call| call.id == id) {
            return Vec::new();
        }
        let todos = tool == "update_todos";
        let open = OpenCall {
            id: id.to_string(),
            tool: tool.to_string(),
            args: args.clone(),
            parent: parent_of(message),
            in_progress: false,
            todos,
        };
        let meta = open.meta();
        self.calls.push(open);
        if todos {
            return vec![SessionUpdate::Plan(plan(args))];
        }
        let (tool, args) = connectors::called(tool, args);
        let call = ToolCall::new(id.to_string(), title(tool, args))
            .kind(kind(tool))
            .status(ToolCallStatus::Pending)
            .locations(self.locations(args))
            .raw_input(args.clone())
            .content(self.diffs(tool, args))
            .meta(meta);
        vec![SessionUpdate::ToolCall(call)]
    }

    fn progress(&mut self, id: Option<&str>) -> Vec<SessionUpdate> {
        let Some(call) = self
            .calls
            .iter_mut()
            .find(|call| Some(call.id.as_str()) == id)
        else {
            return Vec::new();
        };
        if call.todos || call.in_progress {
            return Vec::new();
        }
        call.in_progress = true;
        let fields = ToolCallUpdateFields::new().status(ToolCallStatus::InProgress);
        vec![SessionUpdate::ToolCallUpdate(
            ToolCallUpdate::new(call.id.clone(), fields).meta(call.meta()),
        )]
    }

    fn end(&mut self, message: &Value) -> Vec<SessionUpdate> {
        let Some(id) = id_of(message) else {
            return Vec::new();
        };
        let open = self
            .calls
            .iter()
            .position(|call| call.id == id)
            .map(|position| self.calls.remove(position));
        let tool = message
            .get("toolName")
            .and_then(Value::as_str)
            .or(open.as_ref().map(|call| call.tool.as_str()));
        if open.as_ref().is_some_and(|call| call.todos) || tool == Some("update_todos") {
            return Vec::new();
        }
        let failed = message
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let status = if failed {
            ToolCallStatus::Failed
        } else {
            ToolCallStatus::Completed
        };
        let mut fields = ToolCallUpdateFields::new().status(status);
        if failed || !matches!(tool, Some("edit") | Some("write")) {
            fields = fields.content(result_content(message));
        }
        let args = open.as_ref().map_or(&Value::Null, |call| &call.args);
        let parent = open.as_ref().and_then(|call| call.parent.clone());
        let mut facts = facts(tool.unwrap_or_default(), args, parent.as_deref());
        if let Some(code) = failed.then(|| exit_code(tool, message)).flatten() {
            facts["exitCode"] = json!(code);
        }
        let skill = &message["result"]["details"]["skill"];
        if !failed && tool == Some("skill") && skill.is_object() {
            facts["skill"] = json!({ "name": skill["name"], "path": skill["path"] });
        }
        vec![SessionUpdate::ToolCallUpdate(
            ToolCallUpdate::new(id.to_string(), fields).meta(meta(facts)),
        )]
    }

    fn fields(&self, tool: &str, args: &Value, status: ToolCallStatus) -> ToolCallUpdateFields {
        let (tool, args) = connectors::called(tool, args);
        let mut fields = ToolCallUpdateFields::new()
            .title(title(tool, args))
            .kind(kind(tool))
            .status(status)
            .locations(self.locations(args))
            .raw_input(args.clone());
        let diffs = self.diffs(tool, args);
        if !diffs.is_empty() {
            fields = fields.content(diffs);
        }
        fields
    }

    fn absolute(&self, path: &str) -> PathBuf {
        // With the separators of the system: an editor compares it with its own.
        self.cwd.join(path).components().collect()
    }

    fn locations(&self, args: &Value) -> Vec<ToolCallLocation> {
        args.get("path")
            .and_then(Value::as_str)
            .map(|path| vec![ToolCallLocation::new(self.absolute(path))])
            .unwrap_or_default()
    }

    fn diffs(&self, tool: &str, args: &Value) -> Vec<ToolCallContent> {
        let Some(path) = args.get("path").and_then(Value::as_str) else {
            return Vec::new();
        };
        let path = self.absolute(path);
        match tool {
            "edit" => {
                // The engine also takes the list as text, and one edit without it.
                let as_text = args["edits"]
                    .as_str()
                    .and_then(|edits| serde_json::from_str::<Value>(edits).ok());
                let edits = as_text.as_ref().unwrap_or(&args["edits"]);
                if let Some(edits) = edits.as_array() {
                    edits
                        .iter()
                        .filter_map(|edit| edit_diff(&path, edit))
                        .collect()
                } else {
                    edit_diff(&path, args).into_iter().collect()
                }
            }
            "write" => {
                let Some(content) = args.get("content").and_then(Value::as_str) else {
                    return Vec::new();
                };
                let old = (self.read)(&path);
                if old.as_deref() == Some(content) {
                    Vec::new()
                } else {
                    vec![Diff::new(path, content).old_text(old).into()]
                }
            }
            _ => Vec::new(),
        }
    }
}

impl OpenCall {
    fn meta(&self) -> Meta {
        meta(facts(&self.tool, &self.args, self.parent.as_deref()))
    }
}

/// What a client reads of a call instead of its title (spec FR-17), and for a
/// call of a program the call of `run_code` it is of (FR-26).
fn facts(tool: &str, args: &Value, parent: Option<&str>) -> Value {
    let mut facts = json!({ "toolName": connectors::called(tool, args).0 });
    if let Some(parent) = parent {
        facts["parentToolCallId"] = json!(parent);
    }
    facts
}

fn parent_of(message: &Value) -> Option<String> {
    message["parentToolCallId"].as_str().map(str::to_string)
}

/// A tool call of the subagent `id`, which works for the call `parent`; one of a
/// program of the subagent stays below its `run_code`. Other updates are not for
/// the client.
pub fn of_agent(update: SessionUpdate, id: &str, parent: &str) -> Option<SessionUpdate> {
    // Ids are unique only within one agent.
    let own = |call: &ToolCallId| ToolCallId::new(format!("{id}/{call}"));
    let with_parent = |meta: Option<Meta>| {
        let mut meta = meta.unwrap_or_default();
        let evo = meta.entry("evo").or_insert_with(|| json!({}));
        evo["parentToolCallId"] = match evo["parentToolCallId"].as_str() {
            Some(program) => json!(format!("{id}/{program}")),
            None => json!(parent),
        };
        meta
    };
    match update {
        SessionUpdate::ToolCall(mut call) => {
            call.tool_call_id = own(&call.tool_call_id);
            call.meta = Some(with_parent(call.meta));
            Some(SessionUpdate::ToolCall(call))
        }
        SessionUpdate::ToolCallUpdate(mut call) => {
            call.tool_call_id = own(&call.tool_call_id);
            call.meta = Some(with_parent(call.meta));
            Some(SessionUpdate::ToolCallUpdate(call))
        }
        _ => None,
    }
}

fn meta(facts: Value) -> Meta {
    Meta::from_iter([("evo".to_string(), facts)])
}

/// The code a command ended with. The engine puts it on the last line of the
/// result, after all output: what a command prints cannot take its place.
fn exit_code(tool: Option<&str>, message: &Value) -> Option<i64> {
    let start = match tool? {
        "bash" => "Command exited with code ",
        "powershell" => "PowerShell exited with code ",
        _ => return None,
    };
    let blocks = message["result"]["content"].as_array()?;
    let last = blocks.last()?["text"].as_str()?.lines().last()?;
    // Without output the line has the engine's prefix.
    let last = last.strip_prefix("tool error: ").unwrap_or(last);
    last.strip_prefix(start)?.parse().ok()
}

fn id_of(message: &Value) -> Option<&str> {
    message.get("toolCallId").and_then(Value::as_str)
}

fn edit_diff(path: &Path, edit: &Value) -> Option<ToolCallContent> {
    let old = edit.get("oldText")?.as_str()?;
    let new = edit.get("newText")?.as_str()?;
    Some(
        Diff::new(path.to_path_buf(), new)
            .old_text(old.to_string())
            .into(),
    )
}

fn kind(tool: &str) -> ToolKind {
    match tool {
        "read" | "ls" => ToolKind::Read,
        "edit" | "write" => ToolKind::Edit,
        "grep" | "find" | "glob" => ToolKind::Search,
        "bash" | "powershell" | "run_code" => ToolKind::Execute,
        "web_search" | "web_fetch" => ToolKind::Fetch,
        _ => ToolKind::Other,
    }
}

fn title(tool: &str, args: &Value) -> String {
    let argument = |name| args.get(name).and_then(Value::as_str);
    let connector = tool
        .strip_prefix("mcp__")
        .and_then(|name| name.split_once("__"));
    let raw = if let Some((server, tool)) = connector {
        format!("{server}: {tool}")
    } else if matches!(tool, "bash" | "powershell") {
        argument("command")
            .filter(|arg| !arg.is_empty())
            .unwrap_or(tool)
            .to_string()
    } else {
        let argument = ["path", "command", "pattern", "query", "url", "description"]
            .into_iter()
            .find_map(|key| argument(key).filter(|arg| !arg.is_empty()));
        match argument {
            Some(argument) if tool.is_empty() => argument.to_string(),
            Some(argument) => format!("{tool} {argument}"),
            None => tool.to_string(),
        }
    };
    raw.chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .take(120)
        .collect()
}

fn plan(args: &Value) -> Plan {
    let entries = args
        .get("todos")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|todo| {
            let content = todo.get("content")?.as_str()?;
            let status = match todo.get("status").and_then(Value::as_str) {
                Some("in_progress") => PlanEntryStatus::InProgress,
                Some("completed") => PlanEntryStatus::Completed,
                _ => PlanEntryStatus::Pending,
            };
            Some(PlanEntry::new(content, PlanEntryPriority::Medium, status))
        })
        .collect();
    Plan::new(entries)
}

fn result_content(message: &Value) -> Vec<ToolCallContent> {
    message
        .get("result")
        .and_then(|result| result.get("content"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| match block.get("type").and_then(Value::as_str) {
            Some("text") => block
                .get("text")
                .and_then(Value::as_str)
                .map(ToolCallContent::from),
            Some("image") => Some(
                ContentBlock::Image(ImageContent::new(
                    block.get("data")?.as_str()?,
                    block.get("mimeType")?.as_str()?,
                ))
                .into(),
            ),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        ContentBlock, PlanEntryPriority, PlanEntryStatus, ToolCall, ToolCallContent,
        ToolCallStatus, ToolKind,
    };
    use serde_json::{json, Value};

    fn cwd() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\work")
        } else {
            PathBuf::from("/work")
        }
    }

    fn no_read(_: &Path) -> Option<String> {
        None
    }

    fn existing(_: &Path) -> Option<String> {
        Some("before".to_string())
    }

    fn translator() -> Translator {
        Translator::new(cwd(), no_read)
    }

    fn start(id: &str, tool: &str, args: Value) -> Value {
        json!({"type":"tool_execution_start", "toolCallId":id, "toolName":tool, "args":args})
    }

    fn end(id: &str, tool: &str, error: bool, content: Value) -> Value {
        json!({"type":"tool_execution_end", "toolCallId":id, "toolName":tool,
            "isError":error, "result":{"content":content}})
    }

    fn call_of(update: SessionUpdate) -> ToolCall {
        match update {
            SessionUpdate::ToolCall(call) => call,
            other => panic!("not a tool call: {other:?}"),
        }
    }

    fn update_of(update: SessionUpdate) -> ToolCallUpdate {
        match update {
            SessionUpdate::ToolCallUpdate(update) => update,
            other => panic!("not a tool call update: {other:?}"),
        }
    }

    #[test]
    fn text_and_thought_deltas_become_distinct_chunks() {
        let mut translator = translator();
        for (event, thought) in [("text_delta", false), ("thinking_delta", true)] {
            let updates = translator.updates(&json!({"type":"message_update", "eventType":event,
                "delta":"héllo\n"}));
            assert_eq!(updates.len(), 1);
            let chunk = match (&updates[0], thought) {
                (SessionUpdate::AgentMessageChunk(chunk), false)
                | (SessionUpdate::AgentThoughtChunk(chunk), true) => chunk,
                other => panic!("wrong chunk: {other:?}"),
            };
            match &chunk.content {
                ContentBlock::Text(text) => assert_eq!(text.text, "héllo\n"),
                other => panic!("not text: {other:?}"),
            }
        }
        for delta in ["", "\u{0}"] {
            let updates = translator.updates(&json!({"type":"message_update",
                "eventType":"text_delta", "delta":delta}));
            assert_eq!(updates.is_empty(), delta.is_empty());
        }
        assert!(translator
            .updates(&json!({"type":"message_update", "eventType":"text_end", "delta":"x"}))
            .is_empty());
    }

    #[test]
    fn a_start_creates_a_pending_call_and_an_open_duplicate_is_ignored() {
        let mut translator = translator();
        let message = start("c1", "read", json!({"path":"a.txt"}));
        let mut updates = translator.updates(&message);
        let call = call_of(updates.remove(0));
        assert_eq!(call.tool_call_id.to_string(), "c1");
        assert_eq!(call.title, "read a.txt");
        assert_eq!(call.kind, ToolKind::Read);
        assert_eq!(call.status, ToolCallStatus::Pending);
        assert_eq!(call.raw_input, Some(json!({"path":"a.txt"})));
        assert_eq!(call.locations[0].path, cwd().join("a.txt"));
        assert!(translator.updates(&message).is_empty());
    }

    #[test]
    fn every_tool_name_has_the_requested_kind() {
        let mut translator = translator();
        for (names, kind) in [
            (vec!["read", "ls"], ToolKind::Read),
            (vec!["edit", "write"], ToolKind::Edit),
            (vec!["grep", "find", "glob"], ToolKind::Search),
            (vec!["bash", "powershell"], ToolKind::Execute),
            (vec!["web_search", "web_fetch"], ToolKind::Fetch),
            (vec!["mystery"], ToolKind::Other),
        ] {
            for (index, name) in names.into_iter().enumerate() {
                let id = format!("{name}-{index}");
                let call = call_of(translator.updates(&start(&id, name, json!({}))).remove(0));
                assert_eq!(call.kind, kind);
            }
        }
    }

    #[test]
    fn todos_become_a_plan_and_their_end_is_silent() {
        let mut translator = translator();
        let message = start(
            "t",
            "update_todos",
            json!({"todos":[
                {"content":"Do", "status":"in_progress"},
                {"content":"Wait", "status":"pending"},
                {"content":"Done", "status":"completed"}
            ]}),
        );
        let mut updates = translator.updates(&message);
        match updates.remove(0) {
            SessionUpdate::Plan(plan) => {
                assert_eq!(plan.entries.len(), 3);
                assert_eq!(plan.entries[0].content, "Do");
                assert_eq!(plan.entries[0].status, PlanEntryStatus::InProgress);
                assert_eq!(plan.entries[1].status, PlanEntryStatus::Pending);
                assert_eq!(plan.entries[2].status, PlanEntryStatus::Completed);
                assert!(plan
                    .entries
                    .iter()
                    .all(|entry| entry.priority == PlanEntryPriority::Medium));
            }
            other => panic!("not a plan: {other:?}"),
        }
        assert!(translator.updates(&message).is_empty());
        assert!(translator
            .updates(&end("t", "update_todos", false, json!([])))
            .is_empty());
    }

    #[test]
    fn progress_is_emitted_once() {
        let mut translator = translator();
        translator.updates(&start("c", "bash", json!({"command":"pwd"})));
        for (message, expected) in [
            // Says nothing about the answer.
            (json!({"type":"ui_dialog_closed", "toolCallId":"c"}), 0),
            (json!({"type":"tool_execution_update", "toolCallId":"c"}), 1),
            (json!({"type":"tool_execution_update", "toolCallId":"c"}), 0),
        ] {
            let mut updates = translator.updates(&message);
            assert_eq!(updates.len(), expected);
            if expected == 1 {
                assert_eq!(
                    update_of(updates.remove(0)).fields.status,
                    Some(ToolCallStatus::InProgress)
                );
            }
        }
        assert!(translator
            .updates(&json!({"type":"tool_execution_update", "toolCallId":"unknown"}))
            .is_empty());
    }

    #[test]
    fn successful_edits_and_writes_keep_their_diffs() {
        for (tool, args) in [
            ("edit", json!({"path":"a", "oldText":"a", "newText":"b"})),
            ("write", json!({"path":"a", "content":"b"})),
        ] {
            let mut translator = translator();
            translator.updates(&start("c", tool, args));
            let update = update_of(
                translator
                    .updates(&end(
                        "c",
                        tool,
                        false,
                        json!([{"type":"text", "text":"done"}]),
                    ))
                    .remove(0),
            );
            assert_eq!(update.fields.status, Some(ToolCallStatus::Completed));
            assert_eq!(update.fields.content, None);
            assert_eq!(update.fields.raw_output, None);
        }
    }

    #[test]
    fn ordinary_and_failed_ends_contain_text_and_images() {
        for (tool, error) in [("read", false), ("edit", true)] {
            let mut translator = translator();
            let update = update_of(
                translator
                    .updates(&end(
                        "unknown",
                        tool,
                        error,
                        json!([
                            {"type":"text", "text":"result"},
                            {"type":"image", "data":"aGk=", "mimeType":"image/png"},
                            {"type":"audio", "data":"ignored"}
                        ]),
                    ))
                    .remove(0),
            );
            assert_eq!(
                update.fields.status,
                Some(if error {
                    ToolCallStatus::Failed
                } else {
                    ToolCallStatus::Completed
                })
            );
            let content = update.fields.content.unwrap();
            assert_eq!(content.len(), 2);
            match &content[0] {
                ToolCallContent::Content(content) => match &content.content {
                    ContentBlock::Text(text) => assert_eq!(text.text, "result"),
                    other => panic!("not text: {other:?}"),
                },
                other => panic!("not content: {other:?}"),
            }
            match &content[1] {
                ToolCallContent::Content(content) => match &content.content {
                    ContentBlock::Image(image) => {
                        assert_eq!(image.data, "aGk=");
                        assert_eq!(image.mime_type, "image/png");
                    }
                    other => panic!("not image: {other:?}"),
                },
                other => panic!("not content: {other:?}"),
            }
            assert_eq!(update.fields.raw_output, None);
        }
    }

    #[test]
    fn an_id_is_reusable_after_its_end() {
        let mut translator = translator();
        translator.updates(&start("c", "read", json!({})));
        translator.updates(&end("c", "read", false, json!([])));
        assert_eq!(translator.updates(&start("c", "read", json!({}))).len(), 1);
    }

    #[test]
    fn titles_choose_arguments_and_shells_show_only_the_command() {
        let mut translator = translator();
        let call = call_of(
            translator
                .updates(&start(
                    "1",
                    "grep",
                    json!({
                        "path":"src", "command":"no", "pattern":"yes", "query":"no"
                    }),
                ))
                .remove(0),
        );
        assert_eq!(call.title, "grep src");
        let call = call_of(
            translator
                .updates(&start(
                    "2",
                    "bash",
                    json!({
                        "path":"src", "command":"echo hi"
                    }),
                ))
                .remove(0),
        );
        assert_eq!(call.title, "echo hi");
        let call = call_of(
            translator
                .updates(&start(
                    "3",
                    "mcp__web__search",
                    json!({
                        "query":"rust"
                    }),
                ))
                .remove(0),
        );
        assert_eq!(call.title, "web: search");
    }

    #[test]
    fn titles_drop_controls_and_cut_at_120_unicode_characters() {
        let mut translator = translator();
        let argument = format!("{}\u{1b}[31m\n", "é".repeat(130));
        let call = call_of(
            translator
                .updates(&start("c", "bash", json!({"command":argument})))
                .remove(0),
        );
        assert_eq!(call.title.chars().count(), 120);
        assert!(!call.title.chars().any(char::is_control));
        assert!(call.title.starts_with('é'));
    }

    #[test]
    fn edit_diffs_have_absolute_paths_and_accept_both_shapes() {
        let mut translator = translator();
        let call = call_of(translator.updates(&start("c", "edit", json!({
            "path":"a.txt", "edits":[{"oldText":"one", "newText":"1"}, {"oldText":"two", "newText":"2"}]
        }))).remove(0));
        assert_eq!(call.content.len(), 2);
        for (content, (old, new)) in call.content.iter().zip([("one", "1"), ("two", "2")]) {
            match content {
                ToolCallContent::Diff(diff) => {
                    assert_eq!(diff.path, cwd().join("a.txt"));
                    assert!(diff.path.is_absolute());
                    assert_eq!(diff.old_text.as_deref(), Some(old));
                    assert_eq!(diff.new_text, new);
                }
                other => panic!("not a diff: {other:?}"),
            }
        }
        let absolute = cwd().join("absolute.txt");
        let call = call_of(
            translator
                .updates(&start(
                    "d",
                    "edit",
                    json!({
                        "path":absolute, "oldText":"old", "newText":"new"
                    }),
                ))
                .remove(0),
        );
        match &call.content[0] {
            ToolCallContent::Diff(diff) => assert_eq!(diff.path, absolute),
            other => panic!("not a diff: {other:?}"),
        }
    }

    #[test]
    fn a_new_file_write_has_no_old_text() {
        let mut translator = translator();
        let call = call_of(
            translator
                .updates(&start(
                    "c",
                    "write",
                    json!({
                        "path":"new.txt", "content":"new"
                    }),
                ))
                .remove(0),
        );
        match &call.content[0] {
            ToolCallContent::Diff(diff) => {
                assert_eq!(diff.path, cwd().join("new.txt"));
                assert!(diff.path.is_absolute());
                assert_eq!(diff.old_text, None);
                assert_eq!(diff.new_text, "new");
            }
            other => panic!("not a diff: {other:?}"),
        }
    }

    #[test]
    fn an_overwritten_file_has_old_text_and_an_unchanged_file_has_no_diff() {
        let mut translator = Translator::new(cwd(), existing);
        let call = call_of(
            translator
                .updates(&start(
                    "c",
                    "write",
                    json!({
                        "path":"old.txt", "content":"after"
                    }),
                ))
                .remove(0),
        );
        match &call.content[0] {
            ToolCallContent::Diff(diff) => {
                assert_eq!(diff.path, cwd().join("old.txt"));
                assert_eq!(diff.old_text.as_deref(), Some("before"));
                assert_eq!(diff.new_text, "after");
            }
            other => panic!("not a diff: {other:?}"),
        }
        let call = call_of(
            translator
                .updates(&start(
                    "d",
                    "write",
                    json!({
                        "path":"same.txt", "content":"before"
                    }),
                ))
                .remove(0),
        );
        assert!(call.content.is_empty());
    }

    #[test]
    fn call_by_id_rebuilds_the_pending_details() {
        let mut translator = translator();
        let args = json!({"path":"a", "oldText":"a", "newText":"b"});
        translator.updates(&start("c", "edit", args.clone()));
        let update = translator.call(Some("c"), "edit", &args).unwrap();
        assert_eq!(update.tool_call_id.to_string(), "c");
        assert_eq!(update.fields.title.as_deref(), Some("edit a"));
        assert_eq!(update.fields.kind, Some(ToolKind::Edit));
        assert_eq!(update.fields.status, Some(ToolCallStatus::Pending));
        assert_eq!(update.fields.raw_input, Some(args));
        assert_eq!(update.fields.locations.unwrap()[0].path, cwd().join("a"));
        assert_eq!(update.fields.content.unwrap().len(), 1);
        assert!(translator
            .call(Some("missing"), "edit", &json!({}))
            .is_none());
    }

    #[test]
    fn connector_calls_with_different_arguments_choose_the_matching_call() {
        let mut translator = translator();
        translator.updates(&start("one", "mcp__s__t", json!({"query":"one"})));
        translator.updates(&start("two", "mcp__s__t", json!({"query":"two"})));
        assert_eq!(
            translator
                .call(None, "mcp__s__t", &json!({"query":"two"}))
                .unwrap()
                .tool_call_id
                .to_string(),
            "two"
        );
        assert!(translator
            .call(None, "mcp__s__t", &json!({"query":"three"}))
            .is_none());
    }

    #[test]
    fn equal_connector_calls_choose_the_first_pending_call() {
        let mut translator = translator();
        translator.updates(&start("one", "mcp__s__t", json!({"query":"same"})));
        translator.updates(&start("two", "mcp__s__t", json!({"query":"same"})));
        assert_eq!(
            translator
                .call(None, "mcp__s__t", &json!({"query":"same"}))
                .unwrap()
                .tool_call_id
                .to_string(),
            "one"
        );
        translator.updates(&json!({"type":"tool_execution_update", "toolCallId":"one"}));
        assert_eq!(
            translator
                .call(None, "mcp__s__t", &json!({"query":"same"}))
                .unwrap()
                .tool_call_id
                .to_string(),
            "two"
        );
    }

    #[test]
    fn unrelated_and_odd_messages_are_ignored_without_panics() {
        let mut translator = translator();
        for message in [
            Value::Null,
            json!(42),
            json!({}),
            json!({"type":"other"}),
            json!({"type":"tool_execution_start", "toolCallId":[]}),
            json!({"type":"message_update", "eventType":"text_delta", "delta":null}),
        ] {
            assert!(translator.updates(&message).is_empty());
        }
    }

    #[test]
    fn a_path_has_the_separators_of_the_system() {
        let shown = translator().absolute("./b/new.txt").display().to_string();
        let expected = if cfg!(windows) {
            r"C:\work\b\new.txt"
        } else {
            "/work/b/new.txt"
        };
        assert_eq!(shown, expected);
    }

    #[test]
    fn a_call_of_a_program_stays_below_it_also_in_a_subagent() {
        let parent = |update: &SessionUpdate| {
            let update = serde_json::to_value(update).unwrap();
            let id = update["toolCallId"].as_str().unwrap().to_string();
            (id, update["_meta"]["evo"]["parentToolCallId"].clone())
        };
        let mut translator = translator();
        let mut messages = [
            start("c1/tp-1", "bash", json!({"command":"ls"})),
            json!({"type":"tool_execution_update", "toolCallId":"c1/tp-1"}),
            end("c1/tp-1", "bash", false, json!([])),
        ];
        for message in &mut messages {
            message["parentToolCallId"] = json!("c1");
            let update = translator.updates(message).remove(0);
            assert_eq!(parent(&update), ("c1/tp-1".into(), json!("c1")));
            let of_child = of_agent(update, "a_1", "c0").unwrap();
            assert_eq!(parent(&of_child), ("a_1/c1/tp-1".into(), json!("a_1/c1")));
        }
        // The agent's own calls have none, and a subagent's that of its agent.
        let own = translator
            .updates(&start("c2", "bash", json!({})))
            .remove(0);
        assert_eq!(parent(&own), ("c2".into(), Value::Null));
        let of_child = of_agent(own, "a_1", "c0").unwrap();
        assert_eq!(parent(&of_child), ("a_1/c2".into(), json!("c0")));
    }

    #[test]
    fn a_question_knows_its_call_by_the_id_alone() {
        let mut translator = translator();
        let args = json!({"path":"a", "edits":"[{\"oldText\":\"x\",\"newText\":\"y\"}]"});
        translator.updates(&start("c", "edit", args));
        let call = translator.call(Some("c"), "", &Value::Null).unwrap();
        assert_eq!(call.fields.title.as_deref(), Some("edit a"));
        // Its list of edits came as text.
        assert_eq!(call.fields.content.unwrap().len(), 1);
    }
}
