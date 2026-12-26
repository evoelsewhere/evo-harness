//! Code mode for this engine (docs/features/code-mode/spec.md, FR-1 – FR-3,
//! FR-20, FR-23 – FR-25, FR-33).
//!
//! Off unless the engine starts with `--code-mode` (the desktop passes it
//! from the person's **Settings → Experimental → Code mode**). Project
//! settings have no key for it. `set_code_mode` changes it live.
//!
//! When it is on, [`shape`] turns the session's tools into what the model
//! sees and what a program can call:
//! - each tool has an exposure (Direct, Code, On search, Hidden); connector
//!   tools carry theirs from the app;
//! - in the `on` style a declared tool a program can call gets a line saying
//!   what a call from code resolves to; in the `only` style those tools are
//!   hidden from the model and listed in `run_code`'s description instead;
//! - `run_code` is rebuilt with the tools it lists.
//!
//! In the keelgate build it is always on, in the `on` style, and nothing changes
//! it (`keelgate::fix`; docs/features/keelgate-build/spec.md, FR-15). There
//! `tool_search` and `models` are not added.
//!
//! Undeclared tools stay in the session (and so in a program's reach) behind
//! a [`View`], which also refuses a direct call from the model. Subagents
//! take the parent's active tools, so they follow it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use evo_agent::agent_tool::AgentTool;
use evo_agent::error::AgentError;
use evo_agent::types::{AgentToolResult, ToolExecutionMode, ToolResultPartial};
use evo_ai::types::Tool;
use evo_harness::agent_harness::AgentHarness;
use evo_harness::types::HarnessTool;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::tools::code::declarations::{self, Namespace};
use crate::tools::code::{create_code_tool_described, NAME};
use crate::tools::info::callable_from_code;

/// The tool that loads On-search tools (FR-33).
pub const TOOL_SEARCH: &str = "tool_search";

/// The tools code mode itself adds, rebuilt by every [`shape`].
const ENGINE_TOOLS: &[&str] = &[
    NAME,
    TOOL_SEARCH,
    crate::tools::models::LIST,
    crate::tools::models::GENERATE,
];

/// How the direct tools and `run_code` share the work (FR-24).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    /// Next to the tools: everything stays declared.
    #[default]
    On,
    /// Code only: tools a program can call are hidden from the model.
    Only,
}

impl Style {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "on" => Some(Self::On),
            "only" => Some(Self::Only),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Only => "only",
        }
    }
}

/// How one tool is reached (FR-23).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Exposure {
    /// Declared to the model, callable from code.
    #[default]
    Direct,
    /// Callable from code only.
    Code,
    /// Declared once `tool_search` loads it.
    OnSearch,
    /// Unreachable.
    Hidden,
}

impl Exposure {
    /// The app's words (`direct`, `code`, `deferred`, `hidden`); pi's
    /// `codemode` and `codemode-deferred` mean `code`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "direct" => Some(Self::Direct),
            "code" | "codemode" | "codemode-deferred" => Some(Self::Code),
            "deferred" | "search" => Some(Self::OnSearch),
            "hidden" => Some(Self::Hidden),
            _ => None,
        }
    }
}

struct State {
    on: bool,
    style: Style,
    inline_budget: usize,
    /// Exposure of the app's tools, by name; other tools are Direct.
    exposure: BTreeMap<String, Exposure>,
    namespaces: Vec<Namespace>,
    /// On-search tools `tool_search` loaded.
    loaded: BTreeSet<String>,
}

static STATE: RwLock<State> = RwLock::new(State {
    on: false,
    style: Style::On,
    inline_budget: declarations::DEFAULT_INLINE_BUDGET,
    exposure: BTreeMap::new(),
    namespaces: Vec::new(),
    loaded: BTreeSet::new(),
});

fn read() -> std::sync::RwLockReadGuard<'static, State> {
    STATE.read().unwrap_or_else(|e| e.into_inner())
}

fn write() -> std::sync::RwLockWriteGuard<'static, State> {
    STATE.write().unwrap_or_else(|e| e.into_inner())
}

/// Whether code mode is on.
pub fn enabled() -> bool {
    read().on
}

/// Turn code mode on or off; [`apply`] makes a running session follow.
pub fn set(on: bool) {
    write().on = on;
}

pub fn style() -> Style {
    read().style
}

pub fn set_style(style: Style) {
    write().style = style;
}

/// The declarations' budget in tokens (FR-25).
pub fn inline_budget() -> usize {
    read().inline_budget
}

pub fn set_inline_budget(tokens: usize) {
    write().inline_budget = tokens;
}

/// The app's tools: each one's exposure, and the namespaces they belong to
/// (FR-23, FR-26). Replaces what the app said before.
pub fn set_external(exposure: Vec<(String, Exposure)>, namespaces: Vec<Namespace>) {
    let mut state = write();
    state.exposure = exposure.into_iter().collect();
    state.namespaces = namespaces;
}

/// The app's tool definitions without code mode's fields, each tool's
/// exposure, and the namespaces they name (FR-23, FR-26). A definition may
/// carry `exposure` (`direct`, `code`, `deferred`, `hidden`) and
/// `namespace` (`{name, description?, instructions?}`).
pub fn split_external(tools: &Value) -> (Value, Vec<(String, Exposure)>, Vec<Namespace>) {
    let mut exposure = Vec::new();
    let mut namespaces: Vec<Namespace> = Vec::new();
    let mut plain = Vec::new();
    for tool in tools.as_array().into_iter().flatten() {
        let mut tool = tool.clone();
        if let Some(fields) = tool.as_object_mut() {
            let name = fields
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if let Some(kind) = fields
                .remove("exposure")
                .as_ref()
                .and_then(Value::as_str)
                .and_then(Exposure::parse)
            {
                exposure.push((name, kind));
            }
            if let Some(space) = fields.remove("namespace") {
                let text = |key: &str| {
                    space
                        .get(key)
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .filter(|t| !t.trim().is_empty())
                };
                if let Some(space_name) = text("name") {
                    if !namespaces.iter().any(|n| n.name == space_name) {
                        namespaces.push(Namespace {
                            name: space_name,
                            description: text("description"),
                            instructions: text("instructions"),
                        });
                    }
                }
            }
        }
        plain.push(tool);
    }
    namespaces.sort_by(|a, b| a.name.cmp(&b.name));
    (Value::Array(plain), exposure, namespaces)
}

/// The chat's harness, for the code tool's store (FR-31): set when the
/// session is built, read when a program runs.
static HOST: std::sync::Mutex<Option<crate::tools::agent::HarnessCell>> =
    std::sync::Mutex::new(None);

/// Remember the chat's harness cell (filled once the harness exists).
pub fn set_host(cell: crate::tools::agent::HarnessCell) {
    *HOST.lock().unwrap_or_else(|e| e.into_inner()) = Some(cell);
}

/// The chat's harness, if it is up.
pub fn host() -> Option<AgentHarness> {
    HOST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()?
        .get()?
        .upgrade()
}

/// The namespaces the app named (connectors), for `describeNamespace`.
pub fn namespaces() -> Vec<Namespace> {
    read().namespaces.clone()
}

/// The On-search tools named in `names` that are not loaded yet are now
/// (FR-33); the next request declares them.
pub fn load(names: &[String]) {
    let mut state = write();
    for name in names {
        state.loaded.insert(name.clone());
    }
}

/// Whether a program can reach the tool and the model is not told about it
/// in the current style (`only` hides it; FR-24).
fn hidden_by_style(state: &State, name: &str) -> bool {
    state.style == Style::Only && callable_from_code(name) && name != TOOL_SEARCH
}

/// Whether the model is told about the tool now (FR-23, FR-24, FR-33).
pub fn declared(name: &str) -> bool {
    let state = read();
    if !state.on {
        return true;
    }
    match state.exposure.get(name).copied().unwrap_or_default() {
        Exposure::Direct => !hidden_by_style(&state, name),
        Exposure::Code | Exposure::Hidden => false,
        Exposure::OnSearch => state.loaded.contains(name),
    }
}

/// A tool as code mode shows it: another description (the FR-24 line), and
/// a declaration that follows [`declared`]. A direct call from the model to
/// an undeclared tool fails before anything runs.
pub struct View {
    inner: Arc<dyn AgentTool>,
    schema: Tool,
}

#[async_trait]
impl AgentTool for View {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        self.inner.label()
    }
    fn execution_mode(&self) -> ToolExecutionMode {
        self.inner.execution_mode()
    }
    fn prepare_arguments(&self, args: Value) -> Result<Value, AgentError> {
        let name = &self.schema.name;
        if evo_agent::tool_program::nested_parent().is_none() && !declared(name) {
            return Err(AgentError::Tool(format!(
                "{name} can only be called from run_code"
            )));
        }
        self.inner.prepare_arguments(args)
    }
    fn declared(&self) -> bool {
        declared(&self.schema.name)
    }
    fn view_of(&self) -> Option<Arc<dyn AgentTool>> {
        Some(self.inner.clone())
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        params: Value,
        signal: CancellationToken,
        on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        self.inner
            .execute(tool_call_id, params, signal, on_update)
            .await
    }
}

/// The global lines the description gives for the parts of the API this
/// engine has (FR-31, FR-32).
fn extra_lines() -> Vec<&'static str> {
    match cfg!(feature = "full") {
        true => vec![declarations::STORE_LINE, declarations::MODELS_LINE],
        false => Vec::new(),
    }
}

/// The code tool for a session whose listed tools are `listed`.
pub fn code_tool(listed: &[Tool]) -> HarnessTool {
    let state = read();
    let refs: Vec<&Tool> = listed.iter().collect();
    let description = declarations::description(
        &refs,
        &state.namespaces,
        Some(state.inline_budget),
        &extra_lines(),
    );
    HarnessTool::new(create_code_tool_described(description))
}

/// The session's tools as code mode shows them (see the module doc): views
/// rebuilt from the originals, Hidden tools gone, `run_code` rebuilt from
/// the tools it lists. With code mode off, the originals and no `run_code`.
pub fn shape(tools: Vec<HarnessTool>, mut active: Vec<String>) -> (Vec<HarnessTool>, Vec<String>) {
    let mut originals: Vec<HarnessTool> = tools
        .into_iter()
        .filter(|tool| !ENGINE_TOOLS.contains(&tool.tool.schema().name.as_str()))
        .map(|tool| HarnessTool {
            tool: tool.tool.view_of().unwrap_or(tool.tool),
            replay: tool.replay,
        })
        .collect();
    active.retain(|name| !ENGINE_TOOLS.contains(&name.as_str()));
    let state = read();
    if !state.on {
        return (originals, active);
    }
    let exposure = |name: &str| state.exposure.get(name).copied().unwrap_or_default();
    originals.retain(|tool| exposure(&tool.tool.schema().name) != Exposure::Hidden);
    active.retain(|name| exposure(name) != Exposure::Hidden);

    // Listed in the description: tools the model is not told about because
    // of the style. Code and On-search tools are found with searchTools()
    // instead (FR-25).
    let listed: Vec<Tool> = originals
        .iter()
        .map(|tool| tool.tool.schema())
        .filter(|schema| active.contains(&schema.name))
        .filter(|schema| exposure(&schema.name) == Exposure::Direct)
        .filter(|schema| hidden_by_style(&state, &schema.name))
        .cloned()
        .collect();
    // What `tool_search` can load (FR-33).
    let on_search: Vec<Tool> = originals
        .iter()
        .map(|tool| tool.tool.schema())
        .filter(|schema| active.contains(&schema.name))
        .filter(|schema| exposure(&schema.name) == Exposure::OnSearch)
        .cloned()
        .collect();

    let shaped: Vec<HarnessTool> = originals
        .into_iter()
        .map(|tool| {
            let schema = tool.tool.schema().clone();
            let name = schema.name.clone();
            let kind = exposure(&name);
            let hidden = kind != Exposure::Direct || hidden_by_style(&state, &name);
            // A tool the model may call directly and a program may call too
            // says what the program's call resolves to (FR-24).
            let noted = callable_from_code(&name)
                && matches!(kind, Exposure::Direct | Exposure::OnSearch)
                && !hidden_by_style(&state, &name);
            if !hidden && !noted {
                return tool;
            }
            let mut shown = schema;
            if noted {
                shown.description = format!(
                    "{}{}",
                    shown.description.trim_end(),
                    declarations::note(&name)
                );
            }
            HarnessTool {
                tool: Arc::new(View {
                    inner: tool.tool,
                    schema: shown,
                }),
                replay: tool.replay,
            }
        })
        .collect();
    drop(state);
    let mut shaped = shaped;
    shaped.push(code_tool(&listed));
    if !active.iter().any(|name| name == NAME) {
        active.push(NAME.to_owned());
    }
    #[cfg(not(feature = "full"))]
    let _ = on_search;
    #[cfg(feature = "full")]
    if !on_search.is_empty() {
        shaped.push(HarnessTool::new(
            crate::tools::tool_search::create_tool_search(on_search),
        ));
        active.push(TOOL_SEARCH.to_owned());
    }
    // `models` for programs (FR-32): code-only tools.
    #[cfg(feature = "full")]
    {
        shaped.push(HarnessTool::new(crate::tools::models::create_model_list()));
        shaped.push(HarnessTool::new(
            crate::tools::models::create_generate_images(),
        ));
        active.push(crate::tools::models::LIST.to_owned());
        active.push(crate::tools::models::GENERATE.to_owned());
    }
    (shaped, active)
}

/// The connectors whose tools the model reaches through `run_code` or
/// `tool_search`, one line each (FR-33); `None` when there is none.
pub fn connectors_notice(tools: &[String]) -> Option<String> {
    let state = read();
    if !state.on {
        return None;
    }
    let mut ways: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
    for name in tools {
        let way = match state.exposure.get(name).copied().unwrap_or_default() {
            Exposure::Code => "from code",
            Exposure::OnSearch => "on search",
            _ => continue,
        };
        if let Some(space) = declarations::namespace_of(name) {
            ways.entry(space).or_default().insert(way);
        }
    }
    if ways.is_empty() {
        return None;
    }
    let lines: Vec<String> = ways
        .into_iter()
        .map(|(space, how)| {
            let about = state
                .namespaces
                .iter()
                .find(|n| n.name == space)
                .and_then(|n| n.description.clone())
                .map(|d| format!(": {d}"))
                .unwrap_or_default();
            format!(
                "- {space} ({}){about}",
                how.into_iter().collect::<Vec<_>>().join(", ")
            )
        })
        .collect();
    Some(format!(
        "<mcp_servers>
Connectors whose tools are not declared to you. Tools \"from code\" are called from \n         run_code (find them with searchTools() or describeNamespace()); tools \"on search\" are \n         loaded with tool_search.
{}
</mcp_servers>",
        lines.join("
")
    ))
}

/// Tell the model which connectors it reaches through code, when that
/// changed since it was last told: a message appended to the conversation,
/// so the prompt prefix stays the same (FR-33).
pub async fn tell_connectors(harness: &AgentHarness) {
    static TOLD: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let Ok(active) = harness.lane("main").get_active_tools().await else {
        return;
    };
    let Some(text) = connectors_notice(&active) else {
        return;
    };
    {
        let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
        if told.as_deref() == Some(text.as_str()) {
            return;
        }
        *told = Some(text.clone());
    }
    let notice = evo_harness::messages::create_custom_message(
        "codeModeConnectors",
        evo_ai::types::UserContent::Text(text),
        false,
        None,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64),
    );
    let _ = harness.append_message(notice).await;
}

/// Make a running session follow code mode: reshape its tools and active set,
/// so the next model request has them, with no restart.
pub async fn apply(harness: &AgentHarness) -> Result<(), String> {
    let tools = harness.get_tools().await.map_err(|e| e.to_string())?;
    let active = harness
        .lane("main")
        .get_active_tools()
        .await
        .map_err(|e| e.to_string())?;
    let (tools, active) = shape(tools, active);
    harness
        .set_tools_for(
            tools,
            Some(active),
            evo_harness::prompt_prefix::PrefixChange::CodeMode,
        )
        .await
        .map_err(|e| e.to_string())?;
    tell_connectors(harness).await;
    Ok(())
}

/// Tests that switch code mode take this lock, so they do not race.
#[cfg(test)]
pub(crate) static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Back to the defaults (tests).
#[cfg(test)]
pub(crate) fn reset() {
    let mut state = write();
    state.on = false;
    state.style = Style::On;
    state.inline_budget = declarations::DEFAULT_INLINE_BUDGET;
    state.exposure.clear();
    state.namespaces.clear();
    state.loaded.clear();
    drop(state);
    *HOST.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
#[path = "code_mode_tests.rs"]
mod tests;
