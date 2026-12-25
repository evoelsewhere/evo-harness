//! The person's connectors (MCP servers) in a session (FR-19 to FR-21).
//!
//! `evo-mcp` connects them; the engine takes their tools as external tools and
//! asks its client to run each call. What a client does around a call, the
//! desktop shell does in `agent_tools/mcp.rs`; this is the same for `evo`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use evo_mcp::pool::exposed_name;
use evo_mcp::{AppServer, Permission, Pool};
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

use crate::say;
use crate::{text, ui};

/// The type of the message a finished call puts among the engine's own.
pub const RESULT: &str = "evo_connector_result";

const SEARCH_TOOL: &str = "mcp_search_tools";
const CALL_TOOL: &str = "mcp_call_tool";
/// With more tools, or more text, the agent searches them.
const DEFER_COUNT: usize = 40;
const DEFER_CHARS: usize = 60_000;
/// A question shows this much of a call's arguments.
const PREVIEW_CHARS: usize = 600;
/// The engine drops a client whose message is too large.
const MAX_RESULT_BYTES: usize = 900_000;

pub struct Connectors {
    pool: Pool,
    /// Those of this session only.
    added: Option<Added>,
    changes: watch::Receiver<u64>,
    folder: PathBuf,
    /// Weak: the engine's end shows as the end of its messages.
    results: Option<mpsc::WeakUnboundedSender<Value>>,
    running: HashMap<String, AbortHandle>,
    /// Servers of the client whose tools are always offered themselves.
    direct: Vec<String>,
}

/// The servers a client sends for one session.
#[derive(Default)]
pub struct Sent {
    pub servers: Vec<AppServer>,
    /// The names of those whose tools the agent must not have to search for.
    pub direct: Vec<String>,
}

impl From<Vec<AppServer>> for Sent {
    fn from(servers: Vec<AppServer>) -> Self {
        Sent {
            servers,
            direct: Vec::new(),
        }
    }
}

/// Servers a client sent for one session. Their pool has a file of its own,
/// because it writes their tools and permissions down.
struct Added {
    pool: Pool,
    connecting: tokio::task::JoinHandle<()>,
    /// Goes with the session.
    _dir: tempfile::TempDir,
}

/// One tool, as [`Pool::chat_tools`] gives it, and whether it is of an added
/// server.
#[derive(Clone, Debug)]
pub struct Tool(Value, bool);

/// What to do with a call of the agent's.
pub enum Call {
    /// This is the result already.
    Answer(Value),
    Run(Tool, Map<String, Value>),
}

impl Tool {
    fn text(&self, key: &str) -> &str {
        self.0[key].as_str().unwrap_or_default()
    }

    pub fn name(&self) -> &str {
        self.text("name")
    }

    pub fn asks(&self) -> bool {
        self.0["permission"] == json!(Permission::Ask)
    }

    /// The parts of `mcp__<server>__<tool>`.
    fn label(&self) -> (&str, &str) {
        let rest = self.name().strip_prefix("mcp__").unwrap_or(self.name());
        rest.split_once("__").unwrap_or((rest, ""))
    }

    fn definition(&self) -> Value {
        json!({
            "name": self.0["name"],
            "description": self.0["description"],
            "inputSchema": self.0["inputSchema"],
        })
    }

    /// With code mode on: also how the tool is offered, and its connector.
    fn code_definition(&self, exposures: &Value) -> Value {
        const EXPOSURES: [&str; 4] = ["direct", "code", "deferred", "hidden"];
        let pick = |key: &str| {
            let saved = exposures[key].as_str();
            saved.filter(|value| EXPOSURES.contains(value))
        };
        let server = self.text("server");
        let exposure = pick(&format!("{server}/{}", self.text("tool")))
            .or_else(|| pick(server))
            .unwrap_or("code");
        let mut namespace = json!({ "name": format!("mcp__{}", self.label().0) });
        let instructions = self.text("instructions");
        if let Some(line) = instructions.lines().map(str::trim).find(|l| !l.is_empty()) {
            namespace["instructions"] = json!(instructions);
            namespace["description"] = json!(line.chars().take(200).collect::<String>());
        }
        let mut definition = self.definition();
        definition["exposure"] = json!(exposure);
        definition["namespace"] = namespace;
        definition
    }

    /// The question before a call, as the engine's own look.
    pub fn question(&self, request_id: &str, arguments: &Map<String, Value>) -> Value {
        let (server, tool) = self.label();
        let always = if self.1 {
            "Always allow in this session"
        } else {
            "Always allow (also in the app)"
        };
        let shown = serde_json::to_string_pretty(arguments).unwrap_or_default();
        json!({ "requestId": request_id, "ui": {
            "title": format!("Allow {server} to run {tool}?"),
            "description": text::short_lines(&shown, PREVIEW_CHARS),
            "options": [{ "title": "Allow once" }, { "title": always },
                { "title": "Deny" }],
        }})
    }
}

/// The pool on the app's own file, and a signal for its changes.
pub fn pool(agent_dir: &Path) -> (Pool, watch::Receiver<u64>) {
    let (sender, changes) = watch::channel(0);
    // Commands start in the home folder, as with the app.
    let pool = Pool::new(
        agent_dir.join("mcp.json"),
        std::env::home_dir(),
        move || {
            sender.send_modify(|count| *count += 1);
        },
    );
    (pool, changes)
}

/// `evo-mcp` gives a connection 45 seconds, but the lists after it no limit.
const SETTLE_WITHIN: Duration = Duration::from_secs(60);

/// How long a call may take, where the engine's own minute does not count.
const CALL_WITHIN: Duration = Duration::from_secs(15 * 60);

/// Wait until no server of `pool` is still connecting, within limits. Can be
/// dropped while it waits.
pub async fn settle(pool: &Pool, changes: &mut watch::Receiver<u64>) {
    let _ = tokio::time::timeout(SETTLE_WITHIN, settled(pool, changes)).await;
}

async fn settled(pool: &Pool, changes: &mut watch::Receiver<u64>) {
    loop {
        changes.borrow_and_update();
        let snapshot = pool.snapshot();
        let servers = snapshot["servers"].as_array();
        let busy = servers.is_some_and(|all| all.iter().any(|s| s["status"] == "connecting"));
        if !busy || changes.changed().await.is_err() {
            return;
        }
    }
}

impl Connectors {
    /// Start connecting the servers for a session in `folder`; `own`: the
    /// person's and the project's.
    pub async fn start(agent_dir: &Path, folder: PathBuf, own: bool) -> Self {
        let (pool, changes) = pool(agent_dir);
        if own {
            for done in [pool.start(), pool.open_project(&folder).await] {
                if let Err(error) = done {
                    ui::warn(&format!("connectors: {}", text::short(&error, 300)));
                }
            }
        }
        Connectors {
            pool,
            added: None,
            changes,
            folder,
            results: None,
            running: HashMap::new(),
            direct: Vec::new(),
        }
    }

    /// Connect the client's servers too, for this session.
    pub fn add(&mut self, sent: Sent) -> Result<(), String> {
        let Sent { servers, direct } = sent;
        self.direct = direct;
        if servers.is_empty() {
            return Ok(());
        }
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let pool = Pool::new(dir.path().join("mcp.json"), std::env::home_dir(), || {});
        let connects = pool.clone();
        self.added = Some(Added {
            pool,
            connecting: tokio::spawn(async move { connects.set_app_servers(servers).await }),
            _dir: dir,
        });
        Ok(())
    }

    /// Where the results of calls go: among the engine's messages.
    pub fn report_to(&mut self, results: mpsc::WeakUnboundedSender<Value>) {
        self.results = Some(results);
    }

    /// Wait until every server is connected or not, and tell which are not.
    pub async fn ready(&mut self) {
        let settled = settle(&self.pool, &mut self.changes);
        tokio::pin!(settled);
        let soon = tokio::time::timeout(Duration::from_secs(2), &mut settled).await;
        if soon.is_err() {
            let note = "connecting to connectors… (--no-mcp leaves them out)";
            let mark = if ui::on() { "" } else { "evo: " };
            say!("{}", ui::paint(ui::Style::Dim, &format!("{mark}{note}")));
            settled.await;
        }
        let mut snapshots = vec![self.pool.snapshot()];
        if let Some(added) = &mut self.added {
            let _ = tokio::time::timeout(SETTLE_WITHIN, &mut added.connecting).await;
            snapshots.push(added.pool.snapshot());
        }
        for snapshot in &snapshots {
            for server in snapshot["servers"].as_array().into_iter().flatten() {
                if let Some(problem) = problem(server) {
                    ui::warn(&problem);
                }
            }
        }
        let project = self.pool.project_state(&self.folder);
        let servers = project["servers"].as_array().into_iter().flatten();
        let pending: Vec<String> = servers
            .filter(|server| server["approval"] == "pending" && server["shadowed"] != true)
            .map(|server| text::clean(server["name"].as_str().unwrap_or_default()))
            .collect();
        if !pending.is_empty() {
            ui::warn(&format!(
                "this project has connectors you have not approved: {}. See evo mcp list, then: evo mcp approve <name>",
                pending.join(", ")
            ));
        }
    }

    /// The connected servers, each with how many tools it has.
    pub fn connected(&self) -> Vec<(String, usize)> {
        let snapshot = self.pool.snapshot();
        let servers = snapshot["servers"].as_array().into_iter().flatten();
        servers
            .filter(|server| server["status"] == "connected")
            .map(|server| {
                let name = text::clean(server["name"].as_str().unwrap_or_default());
                (name, server["tools"].as_array().map_or(0, Vec::len))
            })
            .collect()
    }

    fn tools(&self) -> Vec<Tool> {
        let own = self.pool.chat_tools(Some(&self.folder));
        let mut tools: Vec<Tool> = own.into_iter().map(|tool| Tool(tool, false)).collect();
        for tool in self.added.iter().flat_map(|a| a.pool.chat_tools(None)) {
            // The person's own of the same name stays.
            if tools.iter().all(|own| own.0["name"] != tool["name"]) {
                tools.push(Tool(tool, true));
            }
        }
        tools
    }

    /// The tools for `configure_external_tools`. `exposures`: with code mode
    /// on, the saved way to offer each one.
    pub fn definitions(&self, exposures: Option<&Value>) -> Vec<Value> {
        let tools = self.tools();
        match exposures {
            Some(saved) => tools.iter().map(|t| t.code_definition(saved)).collect(),
            None => {
                let direct = |tool: &Tool| {
                    let of = |server| tool.name().starts_with(&exposed_name(server, ""));
                    tool.1 && self.direct.iter().any(|server| of(server))
                };
                let (mut offered, others): (Vec<_>, Vec<_>) = tools.into_iter().partition(direct);
                let search = too_many(&others);
                let mut pair = Vec::new();
                match search {
                    true => pair = search_definitions(&others),
                    false => offered.extend(others),
                }
                let offered = offered.iter().map(Tool::definition);
                offered.chain(pair).collect()
            }
        }
    }

    /// The agent called `name`.
    pub fn call(&self, name: &str, arguments: &Value) -> Call {
        let object = |value: &Value| value.as_object().cloned().unwrap_or_default();
        let tools = self.tools();
        if name == SEARCH_TOOL {
            return Call::Answer(search(&tools, arguments));
        }
        let (name, arguments) = if name == CALL_TOOL {
            let name = arguments["name"].as_str().unwrap_or_default();
            (name, object(&arguments["arguments"]))
        } else {
            (name, object(arguments))
        };
        match tools.into_iter().find(|tool| tool.name() == name) {
            Some(tool) => Call::Run(tool, arguments),
            None => Call::Answer(failed(&format!(
                "{name} is not available: its connector is off or disconnected, or the tool is blocked."
            ))),
        }
    }

    fn pool_of(&self, tool: &Tool) -> &Pool {
        match &self.added {
            Some(added) if tool.1 => &added.pool,
            _ => &self.pool,
        }
    }

    /// Save that `tool` runs without asking.
    pub fn always_allow(&self, tool: &Tool) -> Result<(), String> {
        let (server, name) = (tool.text("server"), tool.text("tool"));
        self.pool_of(tool)
            .set_permission(server, name, Permission::Allow)
    }

    /// Run `tool` for the engine's request. Its result comes as a [`RESULT`]
    /// message, so the engine's other messages go on meanwhile.
    pub fn run(&mut self, request_id: &str, tool: &Tool, arguments: Map<String, Value>) {
        let (pool, folder) = (self.pool_of(tool).clone(), self.folder.clone());
        let (id, name) = (request_id.to_string(), tool.name().to_string());
        let results = self.results.clone();
        let call = tokio::spawn(async move {
            let call = pool.call(&name, Some(arguments), Some(&folder));
            let result = match tokio::time::timeout(CALL_WITHIN, call).await {
                Ok(Ok(result)) => fit(shape(&result), MAX_RESULT_BYTES),
                Ok(Err(error)) => fit(failed(&error), MAX_RESULT_BYTES),
                Err(_) => failed("The tool gave no answer in 15 minutes."),
            };
            if let Some(results) = results.and_then(|results| results.upgrade()) {
                let _ = results.send(json!({ "type": RESULT, "requestId": id, "result": result }));
            }
        });
        self.running
            .insert(request_id.to_string(), call.abort_handle());
    }

    /// The engine no longer waits for `request_id`, or has its result.
    pub fn end(&mut self, request_id: &str) {
        if let Some(call) = self.running.remove(request_id) {
            call.abort();
        }
    }

    /// Close every connection; the servers `evo` started end with it.
    pub async fn stop(mut self) {
        for (_, call) in self.running.drain() {
            call.abort();
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(self.pool.shutdown(), async {
                if let Some(added) = &self.added {
                    added.connecting.abort();
                    added.pool.shutdown().await;
                }
            });
        })
        .await;
    }
}

/// Why `server` (of a snapshot) has no tools, and what helps; `None` when it
/// is connected or off.
pub fn problem(server: &Value) -> Option<String> {
    let name = text::clean(server["name"].as_str().unwrap_or_default());
    match server["status"].as_str() {
        Some("needs-auth") => Some(format!(
            "connector {name} needs a sign-in: evo mcp login {name}"
        )),
        Some("connected" | "off") => None,
        Some("connecting") => Some(format!(
            "connector {name} is not connected: it did not answer in time"
        )),
        status => {
            let error = server["error"].as_str().or(status).unwrap_or("failed");
            Some(format!(
                "connector {name} is not connected: {}",
                text::short(&text::without_keys(error), 300)
            ))
        }
    }
}

/// A result that says what went wrong.
pub fn failed(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

/// A `tools/call` result as the engine takes it: only text and images.
fn shape(result: &Value) -> Value {
    let part = |part: &Value| {
        let or_all = |value: &Value| {
            value
                .as_str()
                .map_or_else(|| part.to_string(), str::to_string)
        };
        let text = match part["type"].as_str() {
            Some("text") => part["text"].as_str().unwrap_or_default().to_string(),
            Some("image") => {
                return json!({ "type": "image", "data": part["data"], "mimeType": part["mimeType"] })
            }
            Some("resource") => {
                let resource = &part["resource"];
                let kind = resource["mimeType"].as_str().unwrap_or("binary");
                match resource["blob"].as_str() {
                    Some(blob) if kind.starts_with("image/") => {
                        return json!({ "type": "image", "data": blob, "mimeType": kind })
                    }
                    // Not its bytes: they say nothing to a model.
                    Some(_) => {
                        let uri = resource["uri"].as_str().unwrap_or_default();
                        format!("[{kind} file, not shown: {uri}]")
                    }
                    None => or_all(&resource["text"]),
                }
            }
            Some("resource_link") => or_all(&part["uri"]),
            _ => part.to_string(),
        };
        json!({ "type": "text", "text": text })
    };
    let parts = result["content"].as_array().into_iter().flatten();
    let mut shaped = json!({
        "content": parts.map(part).collect::<Vec<_>>(),
        "isError": result["isError"] == true,
    });
    if result["structuredContent"].is_object() {
        shaped["structuredContent"] = result["structuredContent"].clone();
    }
    shaped
}

/// `result` in at most `limit` bytes: without its largest images, then with
/// less text, then without what is only for programs.
fn fit(mut result: Value, limit: usize) -> Value {
    loop {
        let size = result.to_string().len();
        if size <= limit {
            return result;
        }
        let parts = result["content"].as_array_mut();
        let images = parts.into_iter().flatten().filter(|p| p["type"] == "image");
        if let Some(image) = images.max_by_key(|p| p["data"].as_str().map_or(0, str::len)) {
            *image = json!({ "type": "text", "text": "[image omitted: too large]" });
            continue;
        }
        if result
            .as_object_mut()
            .is_some_and(|all| all.remove("structuredContent").is_some())
        {
            continue;
        }
        let parts = result["content"].as_array_mut();
        let longest = parts
            .into_iter()
            .flatten()
            .max_by_key(|p| p["text"].as_str().map_or(0, str::len));
        let Some((part, text)) = longest.and_then(|part| {
            let text = part["text"].as_str()?.to_string();
            (text.len() > 200).then_some((part, text))
        }) else {
            return failed("[result omitted: too large]");
        };
        // Written as JSON a character can take several bytes: halve it.
        let mut end = text.len() / 2;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let kept = text[..end].trim_end_matches("\n[output truncated]");
        part["text"] = json!(format!("{kept}\n[output truncated]"));
    }
}

// ── many tools ───────────────────────────────────────────────────────────────

/// The tool a call is about, and its arguments: with very many tools, one
/// calls all others.
pub fn called<'a>(tool: &'a str, args: &'a Value) -> (&'a str, &'a Value) {
    match args["name"].as_str() {
        Some(name) if tool == CALL_TOOL => (name, &args["arguments"]),
        _ => (tool, args),
    }
}

fn too_many(tools: &[Tool]) -> bool {
    let chars = |tool: &Tool| {
        let schema = tool.0["inputSchema"].to_string();
        [tool.name(), tool.text("description"), &schema]
            .iter()
            .map(|text| text.encode_utf16().count())
            .sum::<usize>()
    };
    tools.len() > DEFER_COUNT || tools.iter().map(chars).sum::<usize>() > DEFER_CHARS
}

/// The two tools the agent gets instead of `tools`, in the shell's words.
fn search_definitions(tools: &[Tool]) -> Vec<Value> {
    let mut servers: Vec<(&str, usize)> = Vec::new();
    for tool in tools {
        let server = tool.label().0;
        match servers.iter_mut().find(|(name, _)| *name == server) {
            Some((_, count)) => *count += 1,
            None => servers.push((server, 1)),
        }
    }
    let servers: Vec<String> = servers
        .iter()
        .map(|(name, count)| format!("{name} ({count})"))
        .collect();
    vec![
        json!({
            "name": SEARCH_TOOL,
            "description": format!(
                "Find tools of the connected MCP servers \u{2014} {} \u{2014} and get their input schemas. Search by what you want to do (\"create issue\", \"query database\"), or pass \"select:<name>,<name>\" for exact tool names. Then run one with {CALL_TOOL}.",
                servers.join(", ")
            ),
            "inputSchema": { "type": "object", "additionalProperties": false, "required": ["query"], "properties": {
                "query": { "type": "string", "description": "Words describing the task, or \"select:name1,name2\"." },
                "limit": { "type": "number", "description": "At most this many results (default 8)." },
            }},
        }),
        json!({
            "name": CALL_TOOL,
            "description": format!("Run a connector tool found with {SEARCH_TOOL}, by its full name (mcp__server__tool), with arguments matching its input schema."),
            "inputSchema": { "type": "object", "additionalProperties": false, "required": ["name"], "properties": {
                "name": { "type": "string", "description": "The tool's full name, e.g. mcp__github__create_issue." },
                "arguments": { "type": "object", "description": "The tool's arguments." },
            }},
        }),
    ]
}

fn search(tools: &[Tool], arguments: &Value) -> Value {
    let query = arguments["query"].as_str().unwrap_or_default().trim();
    let limit = arguments["limit"].as_f64().filter(|limit| *limit >= 1.0);
    let found = matches(
        tools,
        query,
        limit.map_or(8, |limit| limit.min(25.0) as usize),
    );
    if found.is_empty() {
        let text = format!("No connector tool matches \"{query}\". Try other words.");
        return json!({ "content": [{ "type": "text", "text": text }] });
    }
    let shown: Vec<String> = found
        .iter()
        .map(|tool| {
            let description = tool.text("description");
            format!("{}: {description}\n{}", tool.name(), tool.0["inputSchema"])
        })
        .collect();
    let result = json!({ "content": [{ "type": "text", "text": shown.join("\n\n") }] });
    fit(result, MAX_RESULT_BYTES)
}

/// `select:a,b` finds tools by name; words score three in a name and one in
/// a description.
fn matches<'a>(tools: &'a [Tool], query: &str, limit: usize) -> Vec<&'a Tool> {
    let query = query.to_lowercase();
    if let Some(names) = query.strip_prefix("select:") {
        let names: Vec<&str> = names.split(',').map(str::trim).collect();
        let wanted = |name: &str| names.contains(&name.to_lowercase().as_str());
        return tools
            .iter()
            .filter(|tool| wanted(tool.name()) || wanted(tool.label().1))
            .collect();
    }
    let words: Vec<&str> = query
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| word.len() > 1)
        .collect();
    if words.is_empty() {
        return tools.iter().take(limit).collect();
    }
    let mut found: Vec<(usize, &Tool)> = tools
        .iter()
        .map(|tool| {
            let name = tool.name().to_lowercase();
            let description = tool.text("description").to_lowercase();
            let score = |word: &&str| {
                usize::from(name.contains(word)) * 3 + usize::from(description.contains(word))
            };
            (words.iter().map(score).sum(), tool)
        })
        .filter(|(score, _)| *score > 0)
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name().cmp(b.1.name())));
    found
        .into_iter()
        .take(limit)
        .map(|(_, tool)| tool)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str) -> Tool {
        Tool(
            json!({ "name": name, "description": description, "inputSchema": {"type": "object"},
            "permission": "ask", "server": "s", "tool": name }),
            false,
        )
    }

    #[test]
    fn many_tools_are_searched_instead_of_listed() {
        let few: Vec<Tool> = (0..40)
            .map(|n| tool(&format!("mcp__s__t{n}"), ""))
            .collect();
        assert!(!too_many(&few));
        let many = [few.clone(), vec![tool("mcp__s__last", "")]].concat();
        assert!(too_many(&many));
        assert!(too_many(&[tool("mcp__s__t", &"x".repeat(DEFER_CHARS))]));
        let two = search_definitions(&many);
        assert_eq!(two.len(), 2);
        assert!(two[0]["description"].as_str().unwrap().contains("s (41)"));
    }

    #[test]
    fn a_search_finds_by_words_and_by_name() {
        let tools = [
            tool("mcp__git__create_issue", "Make a new one"),
            tool("mcp__git__list", "List each issue"),
            tool("mcp__db__query", "Run SQL"),
        ];
        let names = |query: &str| -> Vec<String> {
            let found = matches(&tools, query, 8);
            found.iter().map(|t| t.label().1.to_string()).collect()
        };
        assert_eq!(names("create an issue"), ["create_issue", "list"]);
        assert_eq!(names("select:query,mcp__git__list"), ["list", "query"]);
        assert!(names("weather").is_empty());
    }

    #[test]
    fn results_are_text_and_images_only() {
        let shaped = shape(&json!({ "content": [
            {"type": "text", "text": "a", "annotations": {}},
            {"type": "resource", "resource": {"uri": "x:/", "text": "b"}},
            {"type": "resource_link", "uri": "x:/c"},
            {"type": "image", "data": "AA==", "mimeType": "image/png"},
            {"type": "audio", "data": "AA=="},
            {"type": "resource", "resource": {"uri": "x:/d", "blob": "BB==", "mimeType": "image/png"}},
            {"type": "resource", "resource": {"uri": "x:/e", "blob": "CC==", "mimeType": "application/pdf"}},
        ], "structuredContent": {"n": 1}}));
        let kinds: Vec<&str> = shaped["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["type"].as_str().unwrap())
            .collect();
        let expected = ["text", "text", "text", "image", "text", "image", "text"];
        assert_eq!(kinds, expected);
        assert_eq!(shaped["content"][5]["data"], "BB==");
        let file = &shaped["content"][6]["text"];
        assert_eq!(file, "[application/pdf file, not shown: x:/e]");
        assert_eq!(shaped["content"][2]["text"], "x:/c");
        assert_eq!(shaped["structuredContent"]["n"], 1);
        assert_eq!(shaped["isError"], false);
    }

    #[test]
    fn a_large_result_is_cut_to_the_limit() {
        // Each of these takes six bytes in JSON.
        let text = "\u{1}".repeat(5_000);
        let big = json!({ "content": [
            {"type": "image", "data": "A".repeat(5_000), "mimeType": "image/png"},
            {"type": "text", "text": text}, {"type": "text", "text": "short"}],
            "structuredContent": {"all": "x".repeat(5_000)}});
        let cut = fit(big, 2_000);
        assert!(cut.to_string().len() <= 2_000);
        assert!(cut["content"][1]["text"]
            .as_str()
            .unwrap()
            .ends_with("[output truncated]"));
        assert_eq!(cut["content"][2]["text"], "short");
        let tiny: Vec<Value> = (0..200)
            .map(|_| json!({"type": "text", "text": "x"}))
            .collect();
        assert_eq!(fit(json!({ "content": tiny }), 2_000)["isError"], true);
    }

    /// The names, limits and permissions are a copy of the shell's, which
    /// this crate cannot link. A change there must be made here too.
    #[test]
    fn the_limits_are_still_the_shells() {
        let shell = include_str!("../../../apps/desktop/src-tauri/src/agent_tools/mcp.rs");
        for line in [
            "const SEARCH_TOOL: &str = \"mcp_search_tools\";",
            "const CALL_TOOL: &str = \"mcp_call_tool\";",
            "const DEFER_COUNT: usize = 40;",
            "const DEFER_CHARS: usize = 60_000;",
            "const EXPOSURE_KEY: &str = \"connectors.exposure\";",
        ] {
            assert!(shell.contains(line), "{line}");
        }
    }
}
