//! The code tool, `run_code`: the agent writes a JavaScript program that
//! calls tools, runs them in parallel and returns only what it needs
//! (docs/features/code-mode/spec.md; plan 3.2 – 3.6; ADR 0025).
//!
//! The program runs in [`runtime`] (QuickJS, no abilities of its own). Each
//! tool call it makes goes through [`bridge`] to the tool program capability,
//! so it is checked like a direct call (FR-10). The API it sees is
//! `prelude.js` (FR-5, FR-6).
//!
//! In the keelgate build the interpreter is in a process of its own
//! ([`process`]), the limits are tighter, and a program has neither `models`
//! nor `store` (docs/features/keelgate-build/spec.md, FR-15 – FR-18).

pub mod bridge;
pub mod declarations;
pub mod output;
#[cfg(not(feature = "full"))]
pub mod process;
pub mod runtime;
pub mod source;
#[cfg(feature = "full")]
pub mod store;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use evo_agent::agent_tool::AgentTool;
use evo_agent::error::AgentError;
use evo_agent::tool_program::{self, ToolProgram};
use evo_agent::types::{AgentToolResult, TextContentOrImage, ToolExecutionMode, ToolResultPartial};
use evo_ai::types::{Schema, Tool};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::tools::info::callable_from_code;

/// The tool's name.
pub const NAME: &str = crate::approval::CODE_TOOL;

/// The API a program sees.
pub const PRELUDE: &str = include_str!("prelude.js");

/// The most characters `details` keeps of the result and of each output
/// stream; the agent's text and the full-output file have the rest (FR-28).
const DETAILS_CHARS: usize = 64 * 1024;
/// The most `text()` items `details` keeps.
const DETAILS_TEXTS: usize = 256;

/// Run after the API: what this build has not is not there.
#[cfg(feature = "full")]
const LEFT_OUT: &str = "";
#[cfg(not(feature = "full"))]
const LEFT_OUT: &str =
    "for (const name of [\"models\", \"store\", \"load\"]) delete globalThis[name];";

pub struct CodeTool {
    schema: Tool,
    limits: runtime::Limits,
}

/// The tool with the spec's limits (FR-13).
pub fn create_code_tool() -> Arc<dyn AgentTool> {
    create_code_tool_with(runtime::Limits::default())
}

/// The tool with typed declarations of `tools` in its description (FR-18).
pub fn create_code_tool_for(tools: &[&Tool]) -> Arc<dyn AgentTool> {
    create_code_tool_described(declarations::description_with(tools))
}

/// The tool with `description` (FR-25; `code_mode::code_tool` builds it).
pub fn create_code_tool_described(description: String) -> Arc<dyn AgentTool> {
    let tool = CodeTool {
        schema: Tool {
            description,
            ..schema()
        },
        limits: own_limits(),
    };
    register_view();
    Arc::new(tool)
}

/// The limits of this build.
fn own_limits() -> runtime::Limits {
    match cfg!(feature = "full") {
        true => runtime::Limits::default(),
        false => runtime::Limits::keelgate(),
    }
}

/// The most tokens a program's `max_output_tokens` may ask for in the keelgate
/// build; `evo` has no limit.
pub const MAX_OUTPUT_TOKENS: u64 = 25_000;

fn register_view() {
    crate::hooks::register_output_view(
        NAME,
        crate::hooks::OutputView {
            view: hook_view,
            apply: hook_apply,
        },
    );
}

/// The tool with other limits (tests).
pub fn create_code_tool_with(limits: runtime::Limits) -> Arc<dyn AgentTool> {
    register_view();
    Arc::new(CodeTool {
        schema: schema(),
        limits,
    })
}

fn schema() -> Tool {
    Tool {
        name: NAME.into(),
        description: declarations::DESCRIPTION.into(),
        parameters: Schema::new(json!({
            "type": "object",
            "properties": {
                "code": {
                    "type": "string",
                    "description": "The JavaScript program. Top-level await works; the value of the last expression is the result."
                },
                "description": {
                    "type": "string",
                    "description": "One line saying what the program is for, shown to the person."
                }
            },
            "required": ["code"],
            "additionalProperties": false
        })),
        constrained_sampling: None,
    }
}

#[async_trait]
impl AgentTool for CodeTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }

    fn label(&self) -> &str {
        "Code"
    }

    /// The tool program capability starts nested calls only from a
    /// Sequential tool.
    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Sequential
    }

    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let code = params["code"]
            .as_str()
            .ok_or_else(|| AgentError::Tool("code is required".into()))?
            .to_owned();
        let description = params["description"].as_str().unwrap_or("").to_owned();
        let program = tool_program::current().ok_or_else(|| {
            AgentError::Tool("run_code can only run inside the agent loop".into())
        })?;
        let started = std::time::Instant::now();
        // FR-30: the options line, if any, sets this run's limits.
        let run = match source::parse(&code) {
            Ok(parsed) => {
                let mut limits = self.limits.clone();
                if let Some(ms) = parsed.timeout_ms {
                    let asked = Duration::from_millis(ms);
                    limits.time = limits.max_time.map_or(asked, |max| asked.min(max));
                }
                let mut run = run_program(&program, parsed.code, limits).await;
                run.max_output_tokens = match cfg!(feature = "full") {
                    true => parsed.max_output_tokens,
                    false => parsed.max_output_tokens.map(|n| n.min(MAX_OUTPUT_TOKENS)),
                };
                run
            }
            Err(message) => Run {
                outcome: runtime::Outcome {
                    error: Some(runtime::ProgramError {
                        message,
                        line: None,
                    }),
                    ..Default::default()
                },
                limits: self.limits.clone(),
                ..Default::default()
            },
        };
        let run = Run {
            wall: started.elapsed(),
            ..run
        };
        let result = build_result(&code, &description, run);
        if result.details["error"].is_string() {
            Err(AgentError::StructuredTool(Box::new(result)))
        } else {
            Ok(result)
        }
    }
}

/// What one run produced: the interpreter's outcome and the bridge's record.
#[derive(Default)]
struct Run {
    outcome: runtime::Outcome,
    served: bridge::Served,
    /// The person's "Stop code" reason, if they stopped it (FR-11).
    stopped: Option<String>,
    limits: runtime::Limits,
    /// From the program's `@options` line (FR-30).
    max_output_tokens: Option<u64>,
    wall: Duration,
}

/// A nested call's own timeout. The program's time limit, which leaves out
/// time at approval prompts, is enforced by the interpreter and ends every
/// call with it; shell commands keep their own timeout (FR-11, FR-13).
const CALL_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;

async fn run_program(program: &Arc<ToolProgram>, code: String, limits: runtime::Limits) -> Run {
    // A program may run longer than a day (FR-30): its calls may too.
    let timeout_ms = CALL_TIMEOUT_MS.max(limits.time.as_millis() as u64);
    program.set_timeout_limit_ms(timeout_ms);
    program.set_start_limit(limits.max_calls.unwrap_or(usize::MAX));
    let namespaces: Vec<Value> = crate::code_mode::namespaces()
        .into_iter()
        .map(|space| {
            json!({
                "name": space.name, "description": space.description,
                "instructions": space.instructions,
            })
        })
        .collect();
    // This chat's stored values (FR-31).
    #[cfg(feature = "full")]
    let host = crate::code_mode::host();
    #[cfg(feature = "full")]
    let stored = match &host {
        Some(harness) => store::snapshot(harness).await,
        None => serde_json::Map::new(),
    };
    #[cfg(not(feature = "full"))]
    let stored = serde_json::Map::new();
    let quoted = |value: Value| serde_json::to_string(&value.to_string()).unwrap_or_default();
    let prelude = format!(
        "globalThis.__evo_catalog = JSON.parse({});\nglobalThis.__evo_namespaces = JSON.parse({});\nglobalThis.__evo_store = JSON.parse({});\n{PRELUDE}\n{LEFT_OUT}",
        quoted(catalog(program)),
        quoted(Value::Array(namespaces)),
        quoted(Value::Object(stored)),
    );
    let (calls_tx, calls_rx) = tokio::sync::mpsc::unbounded_channel();
    let served = tokio::spawn(bridge::serve(program.clone(), calls_rx, timeout_ms));
    let cancel = program.cancellation();
    let weak = Arc::downgrade(program);
    let paused: Arc<dyn Fn() -> Duration + Send + Sync> =
        Arc::new(move || weak.upgrade().map(|p| p.paused()).unwrap_or_default());
    let worker_limits = limits.clone();
    #[cfg(not(feature = "full"))]
    use process::run as interpret;
    #[cfg(feature = "full")]
    use runtime::run as interpret;
    let outcome = tokio::task::spawn_blocking(move || {
        interpret(runtime::Program {
            code: &code,
            prelude: &prelude,
            limits: worker_limits,
            cancel,
            paused,
            calls: calls_tx,
        })
    })
    .await
    .unwrap_or_else(|error| runtime::Outcome {
        error: Some(runtime::ProgramError {
            message: format!("The interpreter failed: {error}"),
            line: None,
        }),
        ..Default::default()
    });
    let stopped = program.stopped();
    // Calls the program started but did not wait for stop with it (FR-14).
    program.cancel_all();
    let served = served.await.unwrap_or_default();
    // A program that succeeded keeps what it stored (FR-31).
    #[cfg(feature = "full")]
    if outcome.error.is_none() && stopped.is_none() {
        if let Some(harness) = &host {
            store::save(harness, &outcome.store_writes).await;
        }
    }
    Run {
        outcome,
        served,
        stopped,
        limits,
        ..Default::default()
    }
}

/// The tools a program may call: the effective tool set, minus the code tool
/// and the excluded tools (FR-12), with their parameters for `tools.describe`.
/// Each entry has the tool's `sample` (what `describeTool` gives) and its
/// `namespace`, if any (FR-26).
fn catalog(program: &Arc<ToolProgram>) -> Value {
    Value::Array(
        program
            .catalog()
            .into_iter()
            .filter(|tool| callable_from_code(&tool.name))
            // `models` reaches these; they are not tools to find (FR-32).
            .filter(|tool| {
                ![crate::tools::models::LIST, crate::tools::models::GENERATE]
                    .contains(&tool.name.as_str())
            })
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters.0,
                    "sample": declarations::sample(&tool),
                    "namespace": declarations::namespace_of(&tool.name),
                })
            })
            .collect(),
    )
}

/// `text` cut to `chars` characters, marked when cut.
fn cut(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        text.to_owned()
    } else {
        format!("{}…[cut]", text.chars().take(chars).collect::<String>())
    }
}

/// A value bounded for `details` (FR-28).
fn kept_value(value: &Value) -> Value {
    match value {
        Value::String(text) => json!(cut(text, DETAILS_CHARS)),
        other => {
            let text = other.to_string();
            if text.chars().count() <= DETAILS_CHARS {
                other.clone()
            } else {
                json!(cut(&text, DETAILS_CHARS))
            }
        }
    }
}

/// The `text()` items `details` keeps: at most [`DETAILS_TEXTS`] of them and
/// [`DETAILS_CHARS`] characters in all.
fn kept_texts(items: &[runtime::Item]) -> Vec<String> {
    let mut left = DETAILS_CHARS;
    let mut kept = Vec::new();
    for item in items {
        if let runtime::Item::Text(text) = item {
            if kept.len() == DETAILS_TEXTS || left == 0 {
                break;
            }
            let piece = cut(text, left);
            left = left.saturating_sub(piece.chars().count());
            kept.push(piece);
        }
    }
    kept
}

/// Pi's note on images `models.generateImages` returned that the program
/// did not show with image() (FR-32).
fn unshown_note(generated: &[String], items: &[runtime::Item]) -> Option<String> {
    let shown: std::collections::HashSet<&str> = items
        .iter()
        .filter_map(|item| match item {
            runtime::Item::Image { data, .. } => Some(data.as_str()),
            _ => None,
        })
        .collect();
    let unshown = generated
        .iter()
        .filter(|data| !shown.contains(data.as_str()))
        .count();
    (unshown > 0).then(|| {
        format!(
            "Note: models.generateImages() returned {unshown} image(s) that the script did not show. \
             Show each image block of result.output with image(block)."
        )
    })
}

/// What follows `Script error:`: what ended the program, and where (FR-28).
fn error_text(message: &str, line: Option<u64>, limit: Option<&str>, stopped: bool) -> String {
    let head = match limit {
        _ if stopped => format!("Script aborted: {message}"),
        Some("time") => format!("Script timed out: {message}"),
        Some("cancelled") => format!("Script aborted: {message}"),
        _ => message.to_owned(),
    };
    match line {
        Some(line) => format!("{head}\n    at code.js:{line}"),
        None => head,
    }
}

fn call_status(ok: Option<bool>) -> &'static str {
    match ok {
        Some(true) => "ok",
        Some(false) => "error",
        None => "cancelled",
    }
}

/// The result: pi's text for the agent (FR-28, FR-29) and `details`, which
/// keeps bounded copies and is also what hooks see (FR-8, FR-15, FR-17).
fn build_result(code: &str, description: &str, run: Run) -> AgentToolResult {
    let Run {
        outcome,
        served,
        stopped,
        limits,
        max_output_tokens,
        wall,
    } = run;
    let mut tools_used: Vec<String> = Vec::new();
    for call in &served.calls {
        if !tools_used.contains(&call.name) {
            tools_used.push(call.name.clone());
        }
    }
    // Once the person stopped the code, that is why it ended, whatever the
    // program did after the refused call (FR-11).
    let error = match (&stopped, &outcome.error) {
        (Some(reason), error) => Some((reason.clone(), error.as_ref().and_then(|e| e.line))),
        (None, Some(error)) => Some((error.message.clone(), error.line)),
        (None, None) => None,
    };
    let limit = outcome
        .limit
        .map(|limit| format!("{limit:?}").to_lowercase());
    let shown = output::render(output::Render {
        ok: error.is_none(),
        wall,
        items: &outcome.items,
        value: outcome.value.as_ref(),
        error: error.as_ref().map(|(message, line)| {
            error_text(
                message,
                line.map(u64::from),
                limit.as_deref(),
                stopped.is_some(),
            )
        }),
        calls: served
            .calls
            .iter()
            .map(|call| (call.name.clone(), call_status(call.ok)))
            .collect(),
        max_output_tokens: max_output_tokens.unwrap_or(output::DEFAULT_MAX_OUTPUT_TOKENS),
        notes: unshown_note(&served.generated, &outcome.items)
            .into_iter()
            .collect(),
    });
    let mut details = json!({
        "code": code,
        "description": description,
        "result": kept_value(outcome.value.as_ref().unwrap_or(&Value::Null)),
        "stdout": cut(&outcome.stdout.join("\n"), DETAILS_CHARS),
        "stderr": cut(&outcome.stderr.join("\n"), DETAILS_CHARS),
        "texts": kept_texts(&outcome.items),
        "imageLines": shown.image_lines,
        "toolsUsed": tools_used,
        "wallSeconds": wall.as_secs_f64(),
        "maxOutputTokens": max_output_tokens,
        // A bounded copy of each call for the transcript's Code row (FR-15).
        "calls": served.calls.iter().map(|call| json!({
            "name": call.name, "ok": call.ok, "ms": call.ms,
            "args": call.args, "output": call.output, "details": call.details,
        })).collect::<Vec<_>>(),
    });
    if !served.notes.is_empty() {
        details["notes"] = json!(served.notes);
    }
    if let Some(path) = &shown.output_path {
        details["outputPath"] = json!(path);
    }
    if let Some((message, line)) = &error {
        details["error"] = json!(message);
        if let Some(line) = line {
            details["line"] = json!(line);
        }
    }
    if stopped.is_some() {
        details["stopped"] = json!(true);
    }
    if let Some(limit) = &limit {
        details["limit"] = json!(limit);
        details["limits"] = json!({
            "seconds": limits.time.as_secs(),
            "ms": limits.time.as_millis() as u64,
            "memoryMb": limits.memory_bytes / (1024 * 1024),
            "calls": limits.max_calls,
        });
    }
    let mut content = shown.content;
    content.extend(served.notes.iter().map(TextContentOrImage::text));
    content.extend(served.images);
    AgentToolResult {
        content,
        details,
        ..Default::default()
    }
}

/// What `PostToolUse` hooks get as `tool_response` (FR-17).
fn hook_view(result: &AgentToolResult) -> Option<Value> {
    let details = &result.details;
    details["code"].as_str()?;
    let mut view = json!({
        "code": details["code"],
        "result": details["result"],
        "stdout": details["stdout"],
        "stderr": details["stderr"],
        "toolsUsed": details["toolsUsed"],
    });
    if let Some(error) = details["error"].as_str() {
        view["error"] = json!(error);
    }
    Some(view)
}

/// The result rebuilt from a hook's changed copy; `None` when the copy is
/// malformed: `code`, `stdout` and `stderr` must be strings, `error` a string
/// or absent, `toolsUsed` a list of strings (FR-17). The text is rendered
/// again from the kept copies; images stay.
fn hook_apply(result: &AgentToolResult, copy: &Value) -> Option<AgentToolResult> {
    let text = |key: &str| copy.get(key).and_then(Value::as_str).map(str::to_owned);
    let code = text("code")?;
    let stdout = text("stdout")?;
    let stderr = text("stderr")?;
    let error = match copy.get("error") {
        None | Some(Value::Null) => None,
        Some(Value::String(error)) => Some(error.clone()),
        Some(_) => return None,
    };
    let tools_used = match copy.get("toolsUsed") {
        None => result.details["toolsUsed"].clone(),
        Some(Value::Array(names)) if names.iter().all(Value::is_string) => {
            Value::Array(names.clone())
        }
        Some(_) => return None,
    };
    let mut details = result.details.clone();
    details["code"] = json!(code);
    details["result"] = copy.get("result").cloned().unwrap_or(Value::Null);
    details["stdout"] = json!(stdout);
    details["stderr"] = json!(stderr);
    details["toolsUsed"] = tools_used;
    match &error {
        Some(error) => details["error"] = json!(error),
        None => {
            if let Some(map) = details.as_object_mut() {
                map.remove("error");
                map.remove("line");
            }
        }
    }

    let mut items: Vec<runtime::Item> = details["texts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|text| runtime::Item::Text(text.to_owned()))
        .collect();
    for (key, is_error) in [("stdout", false), ("stderr", true)] {
        let text = details[key].as_str().unwrap_or_default();
        if !text.is_empty() {
            items.extend(text.lines().map(|line| runtime::Item::Console {
                error: is_error,
                line: line.to_owned(),
            }));
        }
    }
    let value = Some(&details["result"]).filter(|value| !value.is_null());
    let shown = output::render(output::Render {
        ok: error.is_none(),
        wall: Duration::from_secs_f64(details["wallSeconds"].as_f64().unwrap_or(0.0).max(0.0)),
        items: &items,
        value,
        error: error.as_ref().map(|message| {
            error_text(
                message,
                details["line"].as_u64(),
                details["limit"].as_str(),
                details["stopped"] == true,
            )
        }),
        calls: details["calls"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|call| {
                (
                    call["name"].as_str().unwrap_or("tool").to_owned(),
                    call_status(call["ok"].as_bool()),
                )
            })
            .collect(),
        max_output_tokens: details["maxOutputTokens"]
            .as_u64()
            .unwrap_or(output::DEFAULT_MAX_OUTPUT_TOKENS),
        notes: Vec::new(),
    });
    let mut content = shown.content;
    let lines: Vec<&str> = details["imageLines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let images = result
        .content
        .iter()
        .filter(|part| matches!(part, TextContentOrImage::Image(_)));
    // They are of the calls' hooks, not of the program: they stay.
    let notes = details["notes"].as_array().into_iter().flatten();
    content.extend(
        notes
            .filter_map(Value::as_str)
            .map(TextContentOrImage::text),
    );
    for (index, image) in images.enumerate() {
        if let Some(line) = lines.get(index) {
            content.push(TextContentOrImage::text(*line));
        }
        content.push(image.clone());
    }
    Some(AgentToolResult {
        content,
        details,
        ..result.clone()
    })
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
