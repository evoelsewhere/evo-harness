//! Connector tools (MCP servers) as agent tools, answered by the shell (ADR 0013,
//! ADR 0014): `mcp__<server>__<tool>` for every connected, allowed tool of the
//! chat, or past a size the pair `mcp_search_tools` / `mcp_call_tool` instead.
//!
//! They are *dynamic* per chat, so they are not in the static registry: this
//! module is a [`Provider`] (agent_tools/mod.rs). It lists a chat's definitions
//! and claims and runs the calls, on top of the shell's one MCP pool
//! (`crate::mcp`, `crates/evo-mcp`):
//!
//! * which connectors exist for the chat: the person's own plus the approved
//!   servers of the project of the chat's folder (the pool decides);
//! * the per-chat switches (Customize → composer `+` → Connectors): the webview
//!   reports a change with [`agent_mcp_chat_config`]; the shell keeps them in
//!   the app setting `connectors.chatOff`, so chats no window shows get theirs
//!   too (docs/features/shell-hosted-engines/spec.md, FR-8, NFR-4);
//! * permissions Allow / Ask / Block per tool: Block tools are not offered and
//!   are refused, Ask tools raise the composer's Allow once / Always allow / Deny
//!   prompt through [`ToolCtx::ask`], Always allow saves Allow in the pool.
//!
//! Behaviour, names, schemas and wording are those of the webview code this
//! replaces (`stores/engine-store.ts` `loadMcpTools` / `runMcpTool`, `lib/mcp.ts`
//! `shouldDefer` / `searchToolDefinitions` / `searchTools`). The approval mode is
//! not consulted: as before, only the tool's own permission asks.
//!
//! Spec: docs/features/agent-tools-layers (FR-4, T10); docs/features/
//! customize-skills-plugins-connectors (FR-19 – FR-21, FR-27, FR-28).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use evo_mcp::Permission;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter, Manager};

use super::{chat_folder, BoxFuture, Content, Provider, ToolCtx, ToolOutput};

/// The search tool a chat gets instead of every connector tool.
pub const SEARCH_TOOL: &str = "mcp_search_tools";
/// The tool that runs a connector tool found with [`SEARCH_TOOL`].
pub const CALL_TOOL: &str = "mcp_call_tool";
/// Defer past this many tools...
const DEFER_COUNT: usize = 40;
/// ...or this many characters of names, descriptions and schemas.
const DEFER_CHARS: usize = 60_000;
/// The ask prompt shows at most this many characters of the arguments.
const PREVIEW_CHARS: usize = 600;
/// Results of a search, by default.
const DEFAULT_LIMIT: f64 = 8.0;
/// Results of a search, at most.
const MAX_LIMIT: f64 = 25.0;

// ── Per-chat state: the switched-off connectors ─────────────────────────────

fn chat_off() -> &'static Mutex<HashMap<String, HashSet<String>>> {
    static OFF: OnceLock<Mutex<HashMap<String, HashSet<String>>>> = OnceLock::new();
    OFF.get_or_init(Default::default)
}

/// The connectors (pool keys) switched off for `chat`.
pub fn switched_off(chat: &str) -> HashSet<String> {
    off_of(chat)
}

fn off_of(chat: &str) -> HashSet<String> {
    chat_off().lock().expect("connector switches lock").get(chat).cloned().unwrap_or_default()
}

/// The connectors (pool keys) switched off for `chat`: the webview reports a
/// switch it changed. An empty list switches every connector on. A change is
/// saved (`connectors.chatOff`) and gives the chat's running engine its tools
/// again (docs/features/shell-hosted-engines/spec.md, FR-1, FR-8).
#[tauri::command]
pub fn agent_mcp_chat_config(app: AppHandle, chat: String, off: Vec<String>) {
    // Changed and saved under one lock: two switches never save out of order.
    let mut all = chat_off().lock().expect("connector switches lock");
    if !switch(&mut all, &chat, off) {
        return;
    }
    let saved = switches_value(&all);
    if let Some(db) = app.try_state::<crate::db::Db>() {
        if let Err(error) = db.with(|conn| evo_store::settings::set(conn, crate::supervisor::settings::CHAT_OFF_KEY, &saved)) {
            db.log(evo_store::logs::NewLog::new("warn", "mcp", format!("connector switches not saved: {error}")).chat(Some(&chat)));
        }
    }
    drop(all);
    crate::supervisor::chat_tools_changed(&app, chat);
}

/// Read the saved switches (`connectors.chatOff`) at app start, before any
/// engine is set up.
pub fn load_switches(app: &AppHandle) {
    let Some(db) = app.try_state::<crate::db::Db>() else {
        return;
    };
    let saved = db.with(|conn| evo_store::settings::get(conn, crate::supervisor::settings::CHAT_OFF_KEY)).ok().flatten();
    *chat_off().lock().expect("connector switches lock") = switches_from(saved.as_ref().unwrap_or(&Value::Null));
}

/// The saved switches were replaced (a window's import): every chat whose
/// switches changed gets its tools again.
pub fn chat_off_changed(app: &AppHandle, value: &Value) {
    let next = switches_from(value);
    let changed: Vec<String> = {
        let mut all = chat_off().lock().expect("connector switches lock");
        let chats: HashSet<String> = all.keys().chain(next.keys()).cloned().collect();
        let changed = chats.into_iter().filter(|chat| all.get(chat) != next.get(chat)).collect();
        *all = next;
        changed
    };
    for chat in changed {
        crate::supervisor::chat_tools_changed(app, chat);
    }
}

/// `{ chat: [server] }` as saved; anything else is no switch.
fn switches_from(value: &Value) -> HashMap<String, HashSet<String>> {
    let Some(saved) = value.as_object() else {
        return HashMap::new();
    };
    saved
        .iter()
        .filter_map(|(chat, off)| {
            let off: HashSet<String> = off.as_array()?.iter().filter_map(Value::as_str).map(str::to_string).collect();
            (!off.is_empty()).then(|| (chat.clone(), off))
        })
        .collect()
}

/// The switches as saved: chats and servers in order.
fn switches_value(all: &HashMap<String, HashSet<String>>) -> Value {
    let mut chats: Vec<&String> = all.keys().collect();
    chats.sort();
    let mut out = Map::new();
    for chat in chats {
        let mut off: Vec<&String> = all[chat].iter().collect();
        off.sort();
        out.insert(chat.clone(), json!(off));
    }
    Value::Object(out)
}

/// Keep `chat`'s switched-off connectors; true when they changed.
#[cfg(test)]
fn set_chat_off(chat: &str, off: Vec<String>) -> bool {
    switch(&mut chat_off().lock().expect("connector switches lock"), chat, off)
}

/// Set `chat`'s switched-off connectors in `all`; true when they changed.
fn switch(all: &mut HashMap<String, HashSet<String>>, chat: &str, off: Vec<String>) -> bool {
    let off: HashSet<String> = off.into_iter().collect();
    let before = all.get(chat).cloned().unwrap_or_default();
    if off.is_empty() {
        all.remove(chat);
    } else {
        all.insert(chat.to_string(), off.clone());
    }
    before != off
}

// ── A chat's connector tools ────────────────────────────────────────────────

/// One tool of `mcp_chat_tools`: what the chat sees, plus where it comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub permission: Permission,
    /// The pool's key of the server (`name`, or `name#project`).
    pub server: String,
    /// The tool's own name on the server.
    pub tool: String,
    /// The server marks it as only reading (`readOnlyHint`).
    pub read_only: bool,
    /// What the server says about using it (MCP `instructions`), for code
    /// mode's namespaces (code-mode FR-26).
    pub instructions: Option<String>,
}

impl ChatTool {
    fn from_value(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        Some(Self {
            name: text("name")?,
            description: text("description").unwrap_or_default(),
            input_schema: value.get("inputSchema").cloned().unwrap_or_else(|| json!({ "type": "object" })),
            permission: value.get("permission").and_then(|p| serde_json::from_value(p.clone()).ok()).unwrap_or(Permission::Ask),
            server: text("server").unwrap_or_default(),
            tool: text("tool").unwrap_or_default(),
            read_only: value.get("readOnly").and_then(Value::as_bool).unwrap_or(false),
            instructions: text("instructions").filter(|text| !text.trim().is_empty()),
        })
    }

    /// `{name, description, inputSchema}`: the definition the engine takes.
    fn definition(&self) -> Value {
        json!({ "name": self.name, "description": self.description, "inputSchema": self.input_schema })
    }
}

/// The pool's tools for a chat, without those of the connectors switched off.
fn parse_tools(list: &[Value], off: &HashSet<String>) -> Vec<ChatTool> {
    list.iter().filter_map(ChatTool::from_value).filter(|tool| !off.contains(&tool.server)).collect()
}

/// The tools of `chat` working in `folder` now. `open_project` first connects the
/// approved servers of the folder's project (a chat started there).
async fn chat_tools(app: &AppHandle, chat: &str, folder: &Path, open_project: bool) -> Vec<ChatTool> {
    let Some(state) = app.try_state::<crate::mcp::McpState>() else {
        return Vec::new();
    };
    if open_project {
        let _ = state.0.open_project(folder).await;
    }
    let mut tools = parse_tools(&state.0.chat_tools(Some(folder)), &off_of(chat));
    // Connected apps' sandbox is never a limited mate's (connected-apps plan 3.7).
    tools.retain(|tool| crate::connected_apps::run::offered(app, chat, folder, tool));
    tools
}

// ── Names ───────────────────────────────────────────────────────────────────

/// `mcp__<server>__<tool>` names a connector's tool.
pub fn is_mcp_tool(name: &str) -> bool {
    name.starts_with("mcp__")
}

/// The server and tool parts of an exposed name: `mcp__a__b__c` is `("a", "b__c")`.
pub fn label(name: &str) -> (String, String) {
    let parts: Vec<&str> = name.split("__").collect();
    (parts.get(1).copied().unwrap_or("").to_string(), parts.get(2..).unwrap_or(&[]).join("__"))
}

// ── Code mode ───────────────────────────────────────────────────────────────

/// Each connector's and each connector tool's exposure while code mode is on,
/// `{ "<server>": "code", "<server>/<tool>": "direct" }`: `direct`, `code`
/// (from code only), `deferred` (on search) or `hidden`. A tool's own setting
/// wins over its connector's; the default is `code` (code-mode FR-23).
pub const EXPOSURE_KEY: &str = "connectors.exposure";
const EXPOSURES: &[&str] = &["direct", "code", "deferred", "hidden"];

/// `tool`'s exposure under the saved `settings`.
pub fn exposure_of(settings: &Value, tool: &ChatTool) -> &'static str {
    let pick = |key: &str| settings.get(key).and_then(Value::as_str).and_then(|value| EXPOSURES.iter().find(|e| **e == value).copied());
    pick(&format!("{}/{}", tool.server, tool.tool)).or_else(|| pick(&tool.server)).unwrap_or("code")
}

/// The definitions while code mode is on: every tool, with its `exposure` and
/// its connector as `namespace` `{ name, description?, instructions? }`
/// (code-mode FR-23, FR-26, FR-34). The description is the first line of the
/// server's instructions.
pub fn code_definitions(tools: &[ChatTool], settings: &Value) -> Vec<Value> {
    tools
        .iter()
        .map(|tool| {
            let mut definition = tool.definition();
            definition["exposure"] = json!(exposure_of(settings, tool));
            let mut namespace = json!({ "name": format!("mcp__{}", label(&tool.name).0) });
            if let Some(instructions) = &tool.instructions {
                namespace["instructions"] = json!(instructions);
                if let Some(line) = instructions.lines().map(str::trim).find(|line| !line.is_empty()) {
                    namespace["description"] = json!(line.chars().take(200).collect::<String>());
                }
            }
            definition["namespace"] = namespace;
            definition
        })
        .collect()
}

// ── Deferral and search ─────────────────────────────────────────────────────

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Whether `tools` should sit behind search rather than be listed: past 40 tools,
/// or about 60k characters of names, descriptions and schemas.
pub fn should_defer(tools: &[ChatTool]) -> bool {
    if tools.len() > DEFER_COUNT {
        return true;
    }
    let size: usize = tools.iter().map(|t| utf16_len(&t.name) + utf16_len(&t.description) + utf16_len(&t.input_schema.to_string())).sum();
    size > DEFER_CHARS
}

/// The two tools a chat gets instead of `tools`.
pub fn search_tool_definitions(tools: &[ChatTool]) -> Vec<Value> {
    let mut servers: Vec<(String, usize)> = Vec::new();
    for tool in tools {
        let server = label(&tool.name).0;
        match servers.iter_mut().find(|(s, _)| *s == server) {
            Some((_, count)) => *count += 1,
            None => servers.push((server, 1)),
        }
    }
    let listing = servers.iter().map(|(server, count)| format!("{server} ({count})")).collect::<Vec<_>>().join(", ");
    vec![
        json!({
            "name": SEARCH_TOOL,
            "description": format!(
                "Find tools of the connected MCP servers \u{2014} {listing} \u{2014} and get their input schemas. Search by what you want to do (\"create issue\", \"query database\"), or pass \"select:<name>,<name>\" for exact tool names. Then run one with {CALL_TOOL}."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Words describing the task, or \"select:name1,name2\"." },
                    "limit": { "type": "number", "description": "At most this many results (default 8)." },
                },
                "required": ["query"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": CALL_TOOL,
            "description": format!("Run a connector tool found with {SEARCH_TOOL}, by its full name (mcp__server__tool), with arguments matching its input schema."),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "The tool's full name, e.g. mcp__github__create_issue." },
                    "arguments": { "type": "object", "description": "The tool's arguments." },
                },
                "required": ["name"],
                "additionalProperties": false,
            },
        }),
    ]
}

/// The definitions a chat gets for `tools`: all of them, or the search pair.
pub fn definitions(tools: &[ChatTool]) -> Vec<Value> {
    if should_defer(tools) {
        search_tool_definitions(tools)
    } else {
        tools.iter().map(ChatTool::definition).collect()
    }
}

/// Order like `String.prototype.localeCompare` does for tool names: punctuation
/// before digits before letters, letters without regard to case, a lower-case
/// letter before its capital when nothing else differs.
fn locale_cmp(a: &str, b: &str) -> Ordering {
    fn rank(c: char) -> u8 {
        if c.is_alphabetic() {
            2
        } else if c.is_numeric() {
            1
        } else {
            0
        }
    }
    let (mut left, mut right) = (a.chars(), b.chars());
    let mut tertiary = Ordering::Equal;
    loop {
        match (left.next(), right.next()) {
            (None, None) => return tertiary,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let primary = rank(x).cmp(&rank(y)).then_with(|| x.to_lowercase().cmp(y.to_lowercase()));
                if primary != Ordering::Equal {
                    return primary;
                }
                if tertiary == Ordering::Equal && x != y {
                    // Lower case first.
                    tertiary = if x.is_lowercase() { Ordering::Less } else { Ordering::Greater };
                }
            }
        }
    }
}

/// `Array.prototype.slice(0, end)` for a number that may be fractional or negative.
fn slice_end(len: usize, end: f64) -> usize {
    let end = end.trunc();
    if end.is_nan() {
        0
    } else if end < 0.0 {
        (len as f64 + end).max(0.0) as usize
    } else {
        end.min(len as f64) as usize
    }
}

/// The best matches for `query` among `tools`: `select:a,b` picks tools by exact
/// name (full or the tool's own); otherwise by words, three points for a hit in
/// the name and one in the description.
pub fn search_tools<'a>(tools: &'a [ChatTool], query: &str, limit: f64) -> Vec<&'a ChatTool> {
    let q = query.trim();
    if q.to_lowercase().starts_with("select:") {
        let rest: String = q.chars().skip(7).collect();
        let names: Vec<&str> = rest.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
        return tools.iter().filter(|t| names.contains(&t.name.as_str()) || names.contains(&label(&t.name).1.as_str())).collect();
    }
    let lower = q.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit())).filter(|w| w.len() > 1).collect();
    if words.is_empty() {
        return tools.iter().take(slice_end(tools.len(), limit)).collect();
    }
    let mut scored: Vec<(usize, &ChatTool)> = tools
        .iter()
        .map(|tool| {
            let name = tool.name.to_lowercase();
            let description = tool.description.to_lowercase();
            let score = words.iter().map(|w| usize::from(name.contains(w)) * 3 + usize::from(description.contains(w))).sum::<usize>();
            (score, tool)
        })
        .filter(|(score, _)| *score > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| locale_cmp(&a.1.name, &b.1.name)));
    let take = limit.min(MAX_LIMIT).max(1.0).trunc() as usize;
    scored.into_iter().take(take).map(|(_, tool)| tool).collect()
}

/// `Number(value) || 8`: the search limit as the model gave it.
fn limit_of(value: Option<&Value>) -> f64 {
    let number = match value {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => {
            let s = s.trim();
            if s.is_empty() {
                0.0
            } else {
                s.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        Some(Value::Bool(true)) => 1.0,
        Some(Value::Bool(false)) | Some(Value::Null) => 0.0,
        _ => f64::NAN,
    };
    if number == 0.0 || number.is_nan() {
        DEFAULT_LIMIT
    } else {
        number
    }
}

/// `String(value ?? "")`.
fn js_string(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items.iter().map(|v| js_string(Some(v))).collect::<Vec<_>>().join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
        Some(other) => other.to_string(),
    }
}

/// The answer to `mcp_search_tools`.
fn search_reply(tools: &[ChatTool], args: &Value) -> ToolOutput {
    let query = js_string(args.get("query"));
    let found = search_tools(tools, &query, limit_of(args.get("limit")));
    if found.is_empty() {
        return ToolOutput::text(format!("No connector tool matches \"{query}\". Try other words."));
    }
    let text = found
        .iter()
        .map(|t| format!("{}: {}\n{}", t.name, if t.description.is_empty() { "(no description)" } else { t.description.as_str() }, t.input_schema))
        .collect::<Vec<_>>()
        .join("\n\n");
    let results: Vec<Value> = found.iter().map(|t| t.definition()).collect();
    ToolOutput::text(text).with_structured(json!({ "tools": results }))
}

// ── Permissions and prompts ─────────────────────────────────────────────────

/// What the person's answer to the Ask prompt means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// "Allow once".
    Once,
    /// "Always allow": run, and save Allow.
    Always,
    /// "Deny".
    Deny,
    /// The question became moot (the call was dropped).
    Gone,
}

const OPTIONS: [&str; 3] = ["Allow once", "Always allow", "Deny"];

fn answer_of(index: i32) -> Answer {
    match index {
        -1 => Answer::Gone,
        1 => Answer::Always,
        2 => Answer::Deny,
        _ => Answer::Once,
    }
}

/// Whether a tool with `permission` asks before it runs. A blocked tool is not
/// offered; if one is called anyway the pool refuses it.
fn asks(permission: Permission) -> bool {
    permission == Permission::Ask
}

/// The card the person's own chat shows before a connector call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Card {
    /// "Send on your behalf?": a built-in connector's write, with what it sends.
    Send,
    /// "Allow … to run …?": any other tool, with its arguments.
    Plain,
}

/// Which card, if any, the person's chat shows: every tool follows its
/// permission, a built-in connector's write too (`sends`; microsoft-365
/// FR-7). A mate's call goes through `mate_gate` instead.
fn person_card(sends: bool, permission: Permission) -> Option<Card> {
    asks(permission).then_some(if sends { Card::Send } else { Card::Plain })
}

/// The arguments as the Ask prompt shows them: pretty JSON, cut at 600 characters.
fn ask_description(args: &Value) -> String {
    let preview = serde_json::to_string_pretty(args).unwrap_or_default();
    if preview.chars().count() > PREVIEW_CHARS {
        let cut: String = preview.chars().take(PREVIEW_CHARS).collect();
        format!("{cut}\u{2026}")
    } else {
        preview
    }
}

// ── Results ─────────────────────────────────────────────────────────────────

/// An MCP `tools/call` result as the engine reads one: text and image parts,
/// `structuredContent` beside them, `isError`. The pool already cut very long
/// text (100k characters). Parts that are neither text nor image (resources,
/// audio, links) become text, since the engine refuses any other part.
pub fn shape_result(result: &Value) -> ToolOutput {
    let mut content = Vec::new();
    for part in result.get("content").and_then(Value::as_array).into_iter().flatten() {
        let field = |key: &str| part.get(key).and_then(Value::as_str);
        match field("type") {
            Some("text") => content.push(Content::Text(field("text").unwrap_or("").to_string())),
            Some("image") => content.push(Content::Image {
                data: field("data").unwrap_or("").to_string(),
                mime_type: field("mimeType").unwrap_or("").to_string(),
            }),
            Some("resource") => {
                let resource = part.get("resource").unwrap_or(&Value::Null);
                let text = resource.get("text").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| part.to_string());
                content.push(Content::Text(text));
            }
            Some("resource_link") => content.push(Content::Text(field("uri").map(str::to_string).unwrap_or_else(|| part.to_string()))),
            _ => content.push(Content::Text(part.to_string())),
        }
    }
    let structured = result.get("structuredContent").filter(|s| s.is_object()).cloned();
    ToolOutput { content, is_error: result.get("isError") == Some(&Value::Bool(true)), structured }
}

// ── The provider ────────────────────────────────────────────────────────────

/// The connector tools of every chat.
pub struct Connectors;

impl Provider for Connectors {
    fn definitions_for(&self, app: AppHandle, chat: String, folder: Option<PathBuf>) -> BoxFuture<Vec<Value>> {
        Box::pin(async move {
            let folder = folder.unwrap_or_else(|| chat_folder(&app, &chat));
            let mut tools = chat_tools(&app, &chat, &folder, true).await;
            // A read-only session gets only the tools their server marks
            // read-only (session-roles-and-mail FR-13).
            if super::read_only_chat(&app, &chat) {
                tools.retain(|tool| tool.read_only);
            }
            // With code mode on, every tool goes to the engine with its
            // exposure and namespace, and no search pair (code-mode FR-23, FR-34).
            let db = app.try_state::<crate::db::Db>();
            if db.as_deref().is_some_and(crate::engine::code_mode) {
                let settings = db
                    .and_then(|db| db.with(|conn| evo_store::settings::get(conn, EXPOSURE_KEY)).ok().flatten())
                    .unwrap_or(Value::Null);
                return code_definitions(&tools, &settings);
            }
            definitions(&tools)
        })
    }

    fn claims(&self, name: &str) -> bool {
        is_mcp_tool(name) || name == SEARCH_TOOL || name == CALL_TOOL
    }

    fn run(&self, ctx: ToolCtx, name: String, args: Value) -> BoxFuture<ToolOutput> {
        Box::pin(async move {
            match name.as_str() {
                SEARCH_TOOL => {
                    let tools = chat_tools(&ctx.app, &ctx.chat, &ctx.folder(), false).await;
                    search_reply(&tools, &args)
                }
                CALL_TOOL => {
                    let name = js_string(args.get("name"));
                    if !is_mcp_tool(&name) {
                        let shown = if name.is_empty() { "(no name)" } else { &name };
                        return ToolOutput::error(format!("{shown} is not a connector tool; find one with {SEARCH_TOOL}."));
                    }
                    let tool_args = args.get("arguments").filter(|a| a.is_object()).cloned().unwrap_or_else(|| json!({}));
                    run_tool(ctx, &name, tool_args).await
                }
                _ => run_tool(ctx, &name, args).await,
            }
        })
    }
}

/// A connector's tool: ask when its permission says so, then call it through the pool.
async fn run_tool(ctx: ToolCtx, name: &str, args: Value) -> ToolOutput {
    let folder = ctx.folder();
    let mut tool = find_tool(&chat_tools(&ctx.app, &ctx.chat, &folder, false).await, name);
    if tool.is_none() {
        // Maybe the chat's project was not open yet (as the webview reloaded the list).
        tool = find_tool(&chat_tools(&ctx.app, &ctx.chat, &folder, true).await, name);
    }
    let Some(tool) = tool else {
        return ToolOutput::error(format!("{name} is not available: its connector is off or disconnected."));
    };
    let mut args = args;
    if !tool.read_only && super::read_only_chat(&ctx.app, &ctx.chat) {
        return ToolOutput::error(super::READ_ONLY_REFUSAL.replace("{tool}", name));
    }
    // Connected apps have their own gate (docs/features/connected-apps, FR-7 – FR-15).
    if tool.server == crate::connected_apps::gate::KEY {
        return crate::connected_apps::run::call(ctx, &tool, name, args).await;
    }
    // A mate's call: its own grants and its sending setting (evo-mates FR-41, FR-42).
    let mate = ctx.app.try_state::<crate::db::Db>().and_then(|db| {
        db.with(|conn| evo_store::mates::mate_of_chat(conn, &ctx.chat))
            .ok()
            .flatten()
    });
    // A built-in connector (evo-customize, ADR 0030): its own check before
    // anyone is asked. Its writes act on the person's behalf: a mate always
    // asks for them; the person's chats follow the tool's permission, Ask
    // until chosen (microsoft-365 FR-7).
    let builtin = crate::builtins::id_of_server(&tool.server).map(str::to_string);
    if let Some(id) = &builtin {
        if let Err(output) = crate::builtins::precheck(&ctx, mate.as_ref(), id, &tool.tool, &mut args) {
            return output;
        }
    }
    let sends = builtin.is_some() && !tool.read_only;
    if let Some(mate) = &mate {
        if let Err(output) = mate_gate(&ctx, mate, &tool, name, &args, sends).await {
            return output;
        }
    } else if let Some(card) = person_card(sends, tool.permission) {
        let (server, tool_name) = label(name);
        let (title, what) = match card {
            Card::Send => (
                format!("Send on your behalf? {server} wants to run {tool_name}"),
                crate::builtins::describe(&ctx.app, builtin.as_deref().unwrap_or(""), &tool.tool, &args),
            ),
            Card::Plain => (format!("Allow {server} to run {tool_name}?"), ask_description(&args)),
        };
        let answer = ctx.ask(&title, &what, &OPTIONS).await;
        match answer_of(answer) {
            Answer::Gone => return ToolOutput::text(""),
            Answer::Deny => return ToolOutput::error("The user declined this tool call."),
            Answer::Always => {
                if let Some(state) = ctx.app.try_state::<crate::mcp::McpState>() {
                    let _ = state.0.set_permission(&tool.server, &tool.tool, Permission::Allow);
                }
            }
            Answer::Once => {}
        }
    }
    if let Some(id) = &builtin {
        return crate::builtins::call(&ctx, id, &tool.tool, &args).await;
    }
    // A plugin's tool that needs an account not signed in: ask first
    // (docs/features/plugin-settings/spec.md, FR-28).
    if tool.server.starts_with("plugin:") {
        if let Err(output) = sign_in_first(&ctx, &tool.server).await {
            return output;
        }
    }
    let Some(state) = ctx.app.try_state::<crate::mcp::McpState>() else {
        return ToolOutput::error(format!("{name} is not available: its connector is off or disconnected."));
    };
    let pool = state.0.clone();
    // A mate's `{{secret:NAME}}` gets its value only here, inside the call;
    // a value the tool echoes is masked (evo-mates FR-43).
    let secrets = match &mate {
        Some(mate) => mate_secrets(&mate.id, &args).await,
        None => Ok(Vec::new()),
    };
    let secrets = match secrets {
        Ok(secrets) => secrets,
        Err(output) => return output,
    };
    let args = if secrets.is_empty() {
        args
    } else {
        let lookup = |name: &str| {
            secrets
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        };
        match crate::mates::secrets::resolve(&args, &lookup) {
            Ok(resolved) => resolved,
            Err(missing) => {
                return ToolOutput::error(format!(
                    "No saved secret named {}: ask for it with request_secret.",
                    missing.join(", ")
                ))
            }
        }
    };
    let arguments: Map<String, Value> = args.as_object().cloned().unwrap_or_default();
    let call = pool.call(name, Some(arguments), Some(folder.as_path()));
    tokio::select! {
        result = call => match result {
            Ok(result) => masked(shape_result(&result), &secrets),
            Err(error) => masked(ToolOutput::error(error), &secrets),
        },
        // The engine dropped the call: nobody waits for the answer.
        _ = ctx.cancel.cancelled() => ToolOutput::text(""),
    }
}

/// The mate's secrets when `args` refers to any (`{{secret:NAME}}`), else none.
/// `Err`: the vault could not be read, or a name is missing.
async fn mate_secrets(mate: &str, args: &Value) -> Result<Vec<(String, String)>, ToolOutput> {
    let names = crate::mates::secrets::references(&args.to_string());
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mate = mate.to_string();
    let all = tokio::task::spawn_blocking(move || crate::mates::secrets::read_all(&mate))
        .await
        .map_err(|e| ToolOutput::error(e.to_string()))?
        .map_err(|e| ToolOutput::error(format!("Could not read your secrets: {e}")))?;
    let missing: Vec<&String> = names
        .iter()
        .filter(|name| !all.iter().any(|(n, _)| n == *name))
        .collect();
    if !missing.is_empty() {
        let missing: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
        return Err(ToolOutput::error(format!(
            "No saved secret named {}: ask for it with request_secret.",
            missing.join(", ")
        )));
    }
    Ok(all)
}

/// `output` with every secret value shown as `[secret NAME]`.
fn masked(mut output: ToolOutput, secrets: &[(String, String)]) -> ToolOutput {
    if secrets.is_empty() {
        return output;
    }
    for part in output.content.iter_mut() {
        if let Content::Text(text) = part {
            *text = crate::mates::secrets::mask(text, secrets);
        }
    }
    if let Some(structured) = output.structured.take() {
        let text = crate::mates::secrets::mask(&structured.to_string(), secrets);
        output.structured = serde_json::from_str(&text).ok();
    }
    output
}

/// Ask what a mate's call of `tool` needs ([`crate::mates::grants::plan`]).
/// `Err`: the result to give instead of running it.
async fn mate_gate(
    ctx: &ToolCtx,
    mate: &evo_store::mates::Mate,
    tool: &ChatTool,
    name: &str,
    args: &Value,
    always_asks: bool,
) -> Result<(), ToolOutput> {
    use crate::mates::grants::{self, Pick, Plan};
    let db = ctx.app.state::<crate::db::Db>();
    let for_mate = db
        .with(|conn| evo_store::mates::list_grants(conn, &mate.id))
        .unwrap_or_default()
        .iter()
        .any(|t| t == name);
    // A heartbeat turn sends nothing unasked (evo-mates FR-68).
    // A tool that always asks does so whatever the mate's Sending setting is.
    let sending = if always_asks || crate::mates::initiative::in_heartbeat(&ctx.chat) { "ask" } else { mate.sending.as_str() };
    let plan = grants::plan(
        tool.read_only,
        asks(tool.permission),
        sending,
        for_mate,
        grants::allowed_here(&ctx.chat, name),
    );
    let Plan::Ask { picks, sending } = plan else {
        return Ok(());
    };
    let (server, tool_name) = label(name);
    let title = if sending {
        format!(
            "Send on your behalf? {} wants {server} to run {tool_name}",
            mate.name
        )
    } else {
        format!("Allow {server} to run {tool_name}?")
    };
    let labels: Vec<String> = picks.iter().map(|pick| pick.label(&mate.name)).collect();
    let options: Vec<&str> = labels.iter().map(String::as_str).collect();
    let answer = ctx.ask(&title, &ask_description(args), &options).await;
    if answer < 0 {
        return Err(ToolOutput::text(""));
    }
    match picks.get(answer as usize).copied().unwrap_or(Pick::Deny) {
        Pick::Deny => Err(ToolOutput::error("The user declined this tool call.")),
        Pick::Once => Ok(()),
        Pick::Conversation => {
            grants::allow_here(&ctx.chat, name);
            Ok(())
        }
        Pick::Mate => {
            if let Err(error) = db.with(|conn| evo_store::mates::add_grant(conn, &mate.id, name)) {
                db.log(
                    evo_store::logs::NewLog::new(
                        "warn",
                        "mates",
                        format!("could not keep an Always allow: {error}"),
                    )
                    .chat(Some(&ctx.chat)),
                );
            }
            let _ = ctx.app.emit("mates://changed", json!({}));
            Ok(())
        }
    }
}

/// Ask the person to sign in to each account the plugin behind `server`
/// needs and lacks; the call waits for the sign-in. `Err`: the result to give.
async fn sign_in_first(ctx: &ToolCtx, server: &str) -> Result<(), ToolOutput> {
    let server = server.to_string();
    let missing = tokio::task::spawn_blocking(move || crate::plugin_auth::missing_for_server(&server)).await.unwrap_or_default();
    for (plugin, id, account) in missing {
        if matches!(account.method, evo_plugins::accounts::Method::Token { .. }) {
            return Err(ToolOutput::error(format!("{plugin} needs your {} key: the person enters it in Customize → Plugins → {plugin} → Settings.", account.service)));
        }
        let verb = if matches!(account.method, evo_plugins::accounts::Method::Web(_)) { "Log in" } else { "Sign in" };
        let why = account.reason.clone().map(|r| format!("{plugin} uses it to: {r}")).unwrap_or_default();
        let answer = ctx.ask(&format!("{verb} to {} for {plugin}?", account.service), &why, &[verb, "Cancel"]).await;
        match answer {
            -1 => return Err(ToolOutput::text("")),
            0 => {}
            _ => return Err(ToolOutput::error(format!("The person did not sign in to {} for {plugin}, so its tool did not run.", account.service))),
        }
        let signing = crate::plugin_auth::sign_in_and_wait(&id, &account.id);
        tokio::select! {
            result = signing => {
                if let Err(error) = result {
                    let why = if error == "cancelled" { "the sign-in was cancelled".to_string() } else { error };
                    return Err(ToolOutput::error(format!("{plugin} could not sign in to {}: {why}.", account.service)));
                }
            }
            _ = ctx.cancel.cancelled() => {
                crate::plugin_auth::cancel(&id, &account.id);
                return Err(ToolOutput::text(""));
            }
        }
    }
    Ok(())
}

fn find_tool(tools: &[ChatTool], name: &str) -> Option<ChatTool> {
    tools.iter().find(|t| t.name == name).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str) -> ChatTool {
        ChatTool {
            name: name.into(),
            description: description.into(),
            input_schema: json!({ "type": "object", "properties": { "q": { "type": "string" } } }),
            permission: Permission::Allow,
            server: name.split("__").nth(1).unwrap_or("").into(),
            tool: label(name).1,
            read_only: false,
            instructions: None,
        }
    }

    // docs/features/code-mode/spec.md (FR-23, FR-26, FR-34): with code mode on,
    // every tool goes with its exposure (its own, its connector's, or code)
    // and its connector as namespace; no search pair.
    #[test]
    fn code_mode_definitions_carry_exposure_and_namespace() {
        let mut tools: Vec<ChatTool> = (0..50)
            .map(|i| tool(&format!("mcp__gh__t{i}"), "d"))
            .collect();
        tools[0].instructions = Some("\nUse owner/repo names.\nMore.".into());
        tools.push(tool("mcp__db__q", "d"));
        let settings = json!({ "gh": "deferred", "gh/t1": "direct", "db": "nonsense" });
        assert_eq!(exposure_of(&settings, &tools[0]), "deferred");
        assert_eq!(exposure_of(&settings, &tools[1]), "direct");
        assert_eq!(exposure_of(&settings, &tools[50]), "code");
        assert_eq!(exposure_of(&Value::Null, &tools[0]), "code");
        let defs = code_definitions(&tools, &settings);
        assert_eq!(defs.len(), 51, "every tool, no search pair");
        assert_eq!(defs[0]["name"], "mcp__gh__t0");
        assert_eq!(defs[0]["exposure"], "deferred");
        assert_eq!(
            defs[0]["namespace"],
            json!({ "name": "mcp__gh", "description": "Use owner/repo names.", "instructions": "\nUse owner/repo names.\nMore." })
        );
        assert_eq!(defs[50]["namespace"], json!({ "name": "mcp__db" }));
        assert!(defs[0].get("permission").is_none());
    }

    // docs/features/session-roles-and-mail/spec.md (FR-13).
    #[test]
    fn read_only_chat_keeps_the_servers_read_only_hint() {
        let hinted = json!({"name": "mcp__docs__search", "server": "docs", "tool": "search", "readOnly": true});
        let plain = json!({"name": "mcp__docs__write", "server": "docs", "tool": "write"});
        assert!(ChatTool::from_value(&hinted).unwrap().read_only);
        assert!(!ChatTool::from_value(&plain).unwrap().read_only, "no hint: it may change something");
    }

    fn many(count: usize) -> Vec<ChatTool> {
        (0..count).map(|i| tool(&format!("mcp__s__t{i}"), "does a thing")).collect()
    }

    #[test]
    fn names_split_into_server_and_tool() {
        assert!(is_mcp_tool("mcp__github__create_issue"));
        assert!(!is_mcp_tool("mcp_search_tools"));
        assert!(!is_mcp_tool("browser_click"));
        assert_eq!(label("mcp__github__create_issue"), ("github".into(), "create_issue".into()));
        // A tool name that holds the separator keeps it.
        assert_eq!(label("mcp__a__b__c"), ("a".into(), "b__c".into()));
        assert_eq!(label("mcp__only"), ("only".into(), String::new()));
        assert_eq!(label("plain"), (String::new(), String::new()));
    }

    #[test]
    fn the_provider_claims_connector_tools_and_the_search_pair_only() {
        let provider = Connectors;
        assert!(provider.claims("mcp__github__create_issue"));
        assert!(provider.claims("mcp_search_tools"));
        assert!(provider.claims("mcp_call_tool"));
        assert!(!provider.claims("browser_click"));
        assert!(!provider.claims("terminal_run"));
        assert!(!provider.claims("mcp_other"));
    }

    #[test]
    fn tools_come_from_the_pool_without_the_switched_off_connectors() {
        let list = vec![
            json!({ "name": "mcp__a__x", "description": "[a] x", "inputSchema": { "type": "object" }, "permission": "ask", "server": "a", "tool": "x" }),
            json!({ "name": "mcp__b__y", "description": "[b] y", "inputSchema": { "type": "object" }, "permission": "allow", "server": "b#proj", "tool": "y" }),
            json!({ "description": "no name" }),
        ];
        let all = parse_tools(&list, &HashSet::new());
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].permission, Permission::Ask);
        assert_eq!(all[1].permission, Permission::Allow);
        assert_eq!(all[1].server, "b#proj");
        // A project server is switched off by its pool key.
        let off: HashSet<String> = ["b#proj".to_string()].into();
        let rest = parse_tools(&list, &off);
        assert_eq!(rest.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["mcp__a__x"]);
    }

    // docs/features/connected-apps/spec.md (FR-12): one switch for them all.
    #[test]
    fn connected_apps_off_in_a_chat_offers_none() {
        let key = crate::connected_apps::gate::KEY;
        let list = vec![
            json!({ "name": "mcp__connected_apps__COMPOSIO_SEARCH_TOOLS", "description": "", "permission": "allow", "server": key, "tool": "COMPOSIO_SEARCH_TOOLS" }),
            json!({ "name": "mcp__connected_apps__COMPOSIO_MULTI_EXECUTE_TOOL", "description": "", "permission": "ask", "server": key, "tool": "COMPOSIO_MULTI_EXECUTE_TOOL" }),
            json!({ "name": "mcp__a__x", "description": "", "permission": "ask", "server": "a", "tool": "x" }),
        ];
        assert_eq!(parse_tools(&list, &HashSet::new()).len(), 3);
        let off: HashSet<String> = [key.to_string()].into();
        let rest = parse_tools(&list, &off);
        assert_eq!(rest.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["mcp__a__x"]);
    }

    #[test]
    fn switches_are_kept_per_chat_and_cleared_by_an_empty_list() {
        assert!(set_chat_off("chat-switch-1", vec!["a".into(), "b#p".into()]));
        assert_eq!(off_of("chat-switch-1"), HashSet::from(["a".to_string(), "b#p".to_string()]));
        assert!(off_of("chat-switch-2").is_empty());
        // The same list again changes nothing (the chat's tools stay as they are).
        assert!(!set_chat_off("chat-switch-1", vec!["b#p".into(), "a".into()]));
        assert!(set_chat_off("chat-switch-1", vec![]));
        assert!(off_of("chat-switch-1").is_empty());
    }

    // docs/features/shell-hosted-engines/spec.md, FR-8, NFR-4 (T25).
    #[test]
    fn switches_are_saved_in_order_and_read_back_dropping_what_is_not_a_switch() {
        let mut all = HashMap::new();
        assert!(switch(&mut all, "c2", vec!["z".into(), "a#p".into()]));
        assert!(switch(&mut all, "c1", vec!["gh".into()]));
        let saved = switches_value(&all);
        assert_eq!(saved, json!({ "c1": ["gh"], "c2": ["a#p", "z"] }));
        assert_eq!(switches_from(&saved), all);
        let odd = json!({ "c1": [], "c2": "gh", "c3": ["ok", 4] });
        assert_eq!(switches_from(&odd), HashMap::from([("c3".to_string(), HashSet::from(["ok".to_string()]))]));
        assert!(switches_from(&Value::Null).is_empty());
    }

    #[test]
    fn a_few_tools_are_listed_with_name_description_and_schema() {
        let tools = vec![tool("mcp__gh__issues", "[gh] list issues")];
        assert!(!should_defer(&tools));
        let defs = definitions(&tools);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0]["name"], "mcp__gh__issues");
        assert_eq!(defs[0]["description"], "[gh] list issues");
        assert_eq!(defs[0]["inputSchema"]["type"], "object");
        assert!(defs[0].get("permission").is_none());
        assert!(definitions(&[]).is_empty());
    }

    #[test]
    fn deferral_starts_past_forty_tools() {
        assert!(!should_defer(&many(40)));
        assert!(should_defer(&many(41)));
        let defs = definitions(&many(41));
        assert_eq!(defs.iter().map(|d| d["name"].as_str().unwrap()).collect::<Vec<_>>(), [SEARCH_TOOL, CALL_TOOL]);
    }

    #[test]
    fn deferral_also_starts_past_sixty_thousand_characters() {
        let big = |chars: usize| vec![ChatTool { description: "x".repeat(chars), ..tool("mcp__s__t", "") }];
        let fixed = {
            let t = tool("mcp__s__t", "");
            t.name.len() + t.input_schema.to_string().len()
        };
        assert!(!should_defer(&big(DEFER_CHARS - fixed)));
        assert!(should_defer(&big(DEFER_CHARS - fixed + 1)));
    }

    #[test]
    fn the_search_pair_lists_servers_with_their_counts() {
        let tools = vec![tool("mcp__gh__a", "d"), tool("mcp__db__q", "d"), tool("mcp__gh__b", "d")];
        let defs = search_tool_definitions(&tools);
        assert_eq!(defs[0]["name"], "mcp_search_tools");
        let text = defs[0]["description"].as_str().unwrap();
        assert!(text.starts_with("Find tools of the connected MCP servers \u{2014} gh (2), db (1) \u{2014} and get their input schemas."));
        assert!(text.ends_with("Then run one with mcp_call_tool."));
        assert_eq!(defs[0]["inputSchema"]["required"], json!(["query"]));
        assert_eq!(defs[0]["inputSchema"]["additionalProperties"], false);
        assert_eq!(defs[1]["name"], "mcp_call_tool");
        assert_eq!(defs[1]["inputSchema"]["required"], json!(["name"]));
        assert_eq!(defs[1]["inputSchema"]["properties"]["arguments"]["type"], "object");
    }

    fn sample() -> Vec<ChatTool> {
        vec![
            tool("mcp__gh__create_issue", "[gh] Create an issue in a repository"),
            tool("mcp__gh__list_issues", "[gh] List the issues of a repository"),
            tool("mcp__gh__search_code", "[gh] Search code"),
            tool("mcp__db__run_query", "[db] Run a SQL query against the database"),
        ]
    }

    fn names(found: Vec<&ChatTool>) -> Vec<&str> {
        found.into_iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn search_ranks_name_hits_over_description_hits() {
        let tools = sample();
        // "issue": name (3) + description (1) for the two issue tools; "repository" is only a description hit.
        assert_eq!(names(search_tools(&tools, "issue", 8.0)), ["mcp__gh__create_issue", "mcp__gh__list_issues"]);
        // "query database": run_query matches "query" in name and description, "database" in description.
        assert_eq!(names(search_tools(&tools, "query database", 8.0)), ["mcp__db__run_query"]);
        // Score ties sort by name.
        assert_eq!(names(search_tools(&tools, "gh", 8.0)), ["mcp__gh__create_issue", "mcp__gh__list_issues", "mcp__gh__search_code"]);
        // Name hits (3) beat description-only hits (1).
        assert_eq!(names(search_tools(&tools, "repository", 8.0)), ["mcp__gh__create_issue", "mcp__gh__list_issues"]);
        let mixed = vec![tool("mcp__s__a", "mentions zeta"), tool("mcp__s__zeta", "plain")];
        assert_eq!(names(search_tools(&mixed, "zeta", 8.0)), ["mcp__s__zeta", "mcp__s__a"]);
        assert!(search_tools(&tools, "zebra", 8.0).is_empty());
    }

    #[test]
    fn search_limits_results() {
        let tools = sample();
        assert_eq!(search_tools(&tools, "gh", 2.0).len(), 2);
        // At least one, at most 25.
        assert_eq!(search_tools(&tools, "gh", 0.2).len(), 1);
        assert_eq!(search_tools(&many(30), "thing", 100.0).len(), 25);
        // Words under two characters do not count: the first `limit` tools.
        assert_eq!(names(search_tools(&tools, "a", 2.0)), ["mcp__gh__create_issue", "mcp__gh__list_issues"]);
        assert_eq!(search_tools(&tools, "   ", 8.0).len(), 4);
    }

    #[test]
    fn select_picks_exact_names_in_either_form() {
        let tools = sample();
        assert_eq!(names(search_tools(&tools, "select:mcp__db__run_query", 8.0)), ["mcp__db__run_query"]);
        assert_eq!(names(search_tools(&tools, "SELECT: search_code , mcp__gh__list_issues", 8.0)), ["mcp__gh__list_issues", "mcp__gh__search_code"]);
        assert!(search_tools(&tools, "select:nothing", 8.0).is_empty());
    }

    #[test]
    fn the_search_limit_reads_like_the_scripts_number_or_eight() {
        assert_eq!(limit_of(None), 8.0);
        assert_eq!(limit_of(Some(&json!(3))), 3.0);
        assert_eq!(limit_of(Some(&json!("5"))), 5.0);
        assert_eq!(limit_of(Some(&json!(0))), 8.0);
        assert_eq!(limit_of(Some(&json!("abc"))), 8.0);
        assert_eq!(limit_of(Some(&json!(null))), 8.0);
        assert_eq!(limit_of(Some(&json!({}))), 8.0);
    }

    #[test]
    fn ties_order_like_a_locale_compare() {
        assert_eq!(locale_cmp("mcp__a__b", "mcp__a__b"), Ordering::Equal);
        assert_eq!(locale_cmp("list", "list_issues"), Ordering::Less);
        assert_eq!(locale_cmp("a", "B"), Ordering::Less);
        assert_eq!(locale_cmp("a", "A"), Ordering::Less);
        assert_eq!(locale_cmp("x_y", "x2"), Ordering::Less);
        assert_eq!(locale_cmp("x2", "xa"), Ordering::Less);
    }

    #[test]
    fn a_search_answers_with_text_and_structured_tools() {
        let tools = sample();
        let reply = search_reply(&tools, &json!({ "query": "run query" })).to_json();
        let text = reply["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("mcp__db__run_query: [db] Run a SQL query against the database\n{"));
        assert_eq!(reply["structuredContent"]["tools"][0]["name"], "mcp__db__run_query");
        assert_eq!(reply["structuredContent"]["tools"][0]["inputSchema"]["type"], "object");
        assert!(reply.get("isError").is_none());
        // Two results are separated by a blank line; a tool without a description says so.
        let two = vec![tool("mcp__s__alpha", ""), tool("mcp__s__alpine", "")];
        let reply = search_reply(&two, &json!({ "query": "alp" })).to_json();
        let text = reply["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("mcp__s__alpha: (no description)\n{"));
        assert!(text.contains("}\n\nmcp__s__alpine: (no description)"));
    }

    #[test]
    fn a_search_without_a_match_says_so() {
        let reply = search_reply(&sample(), &json!({ "query": "zebra" })).to_json();
        assert_eq!(reply["content"][0]["text"], "No connector tool matches \"zebra\". Try other words.");
        assert!(reply.get("isError").is_none());
        assert!(reply.get("structuredContent").is_none());
        let none = search_reply(&sample(), &json!({})).to_json();
        assert!(!none["content"][0]["text"].as_str().unwrap().is_empty());
    }

    #[test]
    fn builtin_write_follows_permission_for_the_person() {
        // microsoft-365 FR-7: a built-in connector's write asks on Ask, with
        // its own card, and runs without one on Allow.
        assert_eq!(person_card(true, Permission::Ask), Some(Card::Send));
        assert_eq!(person_card(true, Permission::Allow), None);
        assert_eq!(person_card(false, Permission::Ask), Some(Card::Plain));
        assert_eq!(person_card(false, Permission::Allow), None);
        assert_eq!(person_card(true, Permission::Block), None);
    }

    #[test]
    fn only_ask_tools_ask() {
        assert!(asks(Permission::Ask));
        assert!(!asks(Permission::Allow));
        assert!(!asks(Permission::Block));
    }

    #[test]
    fn answers_map_to_run_remember_deny_or_gone() {
        assert_eq!(OPTIONS, ["Allow once", "Always allow", "Deny"]);
        assert_eq!(answer_of(0), Answer::Once);
        assert_eq!(answer_of(1), Answer::Always);
        assert_eq!(answer_of(2), Answer::Deny);
        assert_eq!(answer_of(-1), Answer::Gone);
    }

    #[test]
    fn the_prompt_shows_the_arguments_cut_at_six_hundred_characters() {
        assert_eq!(ask_description(&json!({})), "{}");
        assert_eq!(ask_description(&json!({ "a": 1 })), "{\n  \"a\": 1\n}");
        let long = ask_description(&json!({ "text": "x".repeat(2000) }));
        assert_eq!(long.chars().count(), PREVIEW_CHARS + 1);
        assert!(long.ends_with('\u{2026}'));
        assert!(long.starts_with("{\n  \"text\": \"xxx"));
    }

    #[test]
    fn a_result_keeps_text_images_structured_content_and_the_error_flag() {
        let out = shape_result(&json!({
            "content": [
                { "type": "text", "text": "hello" },
                { "type": "image", "data": "AAAA", "mimeType": "image/png" },
            ],
            "structuredContent": { "n": 1 },
        }))
        .to_json();
        assert_eq!(out["content"][0], json!({ "type": "text", "text": "hello" }));
        assert_eq!(out["content"][1], json!({ "type": "image", "data": "AAAA", "mimeType": "image/png" }));
        assert_eq!(out["structuredContent"]["n"], 1);
        assert!(out.get("isError").is_none());
        let failed = shape_result(&json!({ "content": [{ "type": "text", "text": "boom" }], "isError": true })).to_json();
        assert_eq!(failed["isError"], true);
        assert_eq!(failed["content"][0]["text"], "boom");
        // `isError: false` and a non-object structured content are not carried.
        let odd = shape_result(&json!({ "content": [], "isError": false, "structuredContent": [1] })).to_json();
        assert!(odd.get("isError").is_none());
        assert!(odd.get("structuredContent").is_none());
        assert_eq!(odd["content"], json!([]));
    }

    #[test]
    fn parts_that_are_not_text_or_images_become_text() {
        let out = shape_result(&json!({
            "content": [
                { "type": "resource", "resource": { "uri": "file:///a", "text": "body" } },
                { "type": "resource_link", "uri": "file:///b" },
                { "type": "audio", "data": "AA" },
            ],
        }))
        .to_json();
        assert_eq!(out["content"][0]["text"], "body");
        assert_eq!(out["content"][1]["text"], "file:///b");
        assert_eq!(out["content"][2]["type"], "text");
        assert!(out["content"][2]["text"].as_str().unwrap().contains("audio"));
    }

    #[test]
    fn a_blocked_or_missing_tool_is_not_in_the_chats_list() {
        // The pool leaves Block tools out of `chat_tools`; a call finds nothing.
        let list = vec![json!({ "name": "mcp__a__x", "permission": "allow", "server": "a", "tool": "x" })];
        let tools = parse_tools(&list, &HashSet::new());
        assert!(find_tool(&tools, "mcp__a__x").is_some());
        assert!(find_tool(&tools, "mcp__a__blocked").is_none());
    }
}
