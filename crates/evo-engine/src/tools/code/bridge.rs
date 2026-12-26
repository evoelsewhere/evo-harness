//! Calls from a program to tools, over the tool program capability
//! (docs/features/code-mode/spec.md, FR-5, FR-7, FR-12, FR-13; plan 3.5).
//!
//! Each [`Call`] the interpreter sends becomes a nested tool call through
//! [`ToolProgram`], so it passes the whole `before_tool_call` /
//! `after_tool_call` chain like a direct call (FR-10). At most
//! [`CONCURRENCY`] run at once; the rest wait their turn.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use evo_agent::tool_program::ToolProgram;
use evo_agent::types::TextContentOrImage;
use serde_json::{json, Value};
use tokio::sync::Semaphore;

use super::runtime::Call;
use crate::tools::info::callable_from_code;

/// Calls one program runs at once: the tool program's own active limit.
pub const CONCURRENCY: usize = 8;

/// What a call keeps for the transcript's Code row (FR-15): string
/// arguments past this many characters are cut, output past this many is cut,
/// details larger than this many bytes are left out, and once the kept copies
/// of one program pass [`KEPT_BYTES`] only names and outcomes are kept.
const ARG_CHARS: usize = 1_000;
const OUTPUT_CHARS: usize = 4_000;
const DETAILS_BYTES: usize = 8 * 1024;
const KEPT_BYTES: usize = 256 * 1024;
/// The most the notes of one program's calls hold.
const NOTE_BYTES: usize = 256 * 1024;
/// The most image data one program's calls give the agent in the keelgate build.
const IMAGE_BYTES: usize = 4 * 1024 * 1024;

/// One call a program made, in start order, with a bounded copy of what it
/// was given and returned for the transcript (FR-15).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallRecord {
    pub name: String,
    /// `None` while running.
    pub ok: Option<bool>,
    pub ms: u64,
    pub args: Value,
    pub output: String,
    pub details: Value,
}

impl CallRecord {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ok: None,
            ms: 0,
            args: Value::Null,
            output: String::new(),
            details: Value::Null,
        }
    }
}

/// What the bridge saw.
#[derive(Debug, Default)]
pub struct Served {
    pub calls: Vec<CallRecord>,
    /// Images the calls returned, for the program's result (FR-8).
    pub images: Vec<TextContentOrImage>,
    /// The data of each image `models.generateImages` returned (FR-32), to
    /// tell the agent about those the program did not show.
    pub generated: Vec<String>,
    /// What hooks and the repository's instructions add to a call's result, for
    /// the agent and not for the program ([`own_text`]).
    pub notes: Vec<String>,
    /// Bytes of kept copies so far.
    pub(crate) kept: usize,
}

impl Served {
    /// Keep a note once, while there is room.
    fn note(&mut self, note: String) {
        let size: usize = self.notes.iter().map(String::len).sum();
        if size + note.len() <= NOTE_BYTES && !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    /// Keep the images of a call, in the keelgate build while there is room: a
    /// program can make hundreds of calls.
    fn show(&mut self, images: Vec<TextContentOrImage>) {
        let size = |image: &TextContentOrImage| match image {
            TextContentOrImage::Image(image) => image.data.len(),
            _ => 0,
        };
        let mut kept: usize = self.images.iter().map(size).sum();
        self.images.extend(images.into_iter().filter(|image| {
            kept += size(image);
            cfg!(feature = "full") || kept <= IMAGE_BYTES
        }));
    }
}

fn cut(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        text.to_owned()
    } else {
        format!("{}…[cut]", text.chars().take(chars).collect::<String>())
    }
}

/// Arguments with long strings cut and large nested values left out.
fn kept_args(args: &Value) -> Value {
    let Some(fields) = args.as_object() else {
        return Value::Null;
    };
    Value::Object(
        fields
            .iter()
            .map(|(key, value)| {
                let kept = match value {
                    Value::String(text) => Value::String(cut(text, ARG_CHARS)),
                    other if other.to_string().len() <= ARG_CHARS => other.clone(),
                    _ => Value::String("[cut]".into()),
                };
                (key.clone(), kept)
            })
            .collect(),
    )
}

/// Serve `calls` until the interpreter drops its sender and every call has
/// finished. `timeout_ms` is each nested call's limit; a shell command keeps
/// its own, shorter, timeout (FR-13).
pub async fn serve(
    program: Arc<ToolProgram>,
    mut calls: tokio::sync::mpsc::UnboundedReceiver<Call>,
    timeout_ms: u64,
) -> Served {
    let gate = Arc::new(Semaphore::new(CONCURRENCY));
    let served = Arc::new(Mutex::new(Served::default()));
    let mut running = tokio::task::JoinSet::new();
    while let Some(call) = calls.recv().await {
        let index = {
            let mut served = served.lock().unwrap();
            served.calls.push(CallRecord::new(&call.name));
            served.calls.len() - 1
        };
        running.spawn(one(
            program.clone(),
            gate.clone(),
            served.clone(),
            index,
            call,
            timeout_ms,
        ));
    }
    while running.join_next().await.is_some() {}
    let mut served = served.lock().unwrap();
    std::mem::take(&mut *served)
}

async fn one(
    program: Arc<ToolProgram>,
    gate: Arc<Semaphore>,
    served: Arc<Mutex<Served>>,
    index: usize,
    call: Call,
    timeout_ms: u64,
) {
    let started = Instant::now();
    let args = kept_args(&call.args);
    let (mut reply, images) = if callable_from_code(&call.name) {
        let _permit = gate.acquire_owned().await;
        dispatch(&program, &call.name, call.args, timeout_ms).await
    } else {
        (
            failure(format!("{} cannot be called from code", call.name)),
            Vec::new(),
        )
    };
    {
        let mut served = served.lock().unwrap();
        let output = cut(reply["text"].as_str().unwrap_or_default(), OUTPUT_CHARS);
        let details = Some(&reply["details"])
            .filter(|d| !d.is_null() && d.to_string().len() <= DETAILS_BYTES)
            .cloned()
            .unwrap_or(Value::Null);
        let size = args.to_string().len() + output.len() + details.to_string().len();
        let keep = served.kept + size <= KEPT_BYTES;
        if keep {
            served.kept += size;
        }
        if let Some(record) = served.calls.get_mut(index) {
            record.ok = Some(reply["ok"] == true);
            record.ms = started.elapsed().as_millis() as u64;
            if keep {
                record.args = args;
                record.output = output;
                record.details = details;
            }
        }
        served.show(images);
        for note in reply["notes"].take().as_array().into_iter().flatten() {
            served.note(note.as_str().unwrap_or_default().to_owned());
        }
        if call.name == crate::tools::models::GENERATE {
            let output = reply["details"]["output"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            served.generated.extend(
                output
                    .iter()
                    .filter(|part| part["type"] == "image")
                    .filter_map(|part| part["data"].as_str().map(str::to_owned)),
            );
        }
    }
    let _ = call.reply.send((call.id, Ok(reply)));
}

/// The program's view of a failed call.
fn failure(text: String) -> Value {
    json!({ "ok": false, "text": text })
}

/// Start the call, wait for it, release it, and shape the reply.
async fn dispatch(
    program: &Arc<ToolProgram>,
    name: &str,
    args: Value,
    timeout_ms: u64,
) -> (Value, Vec<TextContentOrImage>) {
    let request = json!({
        "op": "start", "name": name, "arguments": args, "timeoutMs": timeout_ms,
    });
    // A call that just finished releases its slot a moment after its result
    // is published; wait for it rather than fail (FR-7).
    let mut tries = 0;
    let started = loop {
        match program.handle(request.clone()).await {
            Err(error) if error.contains("active request limit") && tries < 5_000 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            other => break other,
        }
    };
    let id = match started {
        Ok(reply) => reply["requestId"].as_str().unwrap_or_default().to_owned(),
        Err(error) if error.contains("effective active subset") => {
            return (
                failure(format!("{name} is not a tool in this chat")),
                Vec::new(),
            )
        }
        Err(error) => return (failure(error), Vec::new()),
    };
    let started = Instant::now();
    let done = program.wait(&id).await;
    let _ = program
        .handle(json!({ "op": "dispose", "requestId": id }))
        .await;
    match done {
        Ok(done) => {
            let (mut reply, mut images) = shape(&done);
            own_text(name, &mut reply, &done["result"]);
            structure(
                name,
                &mut reply,
                &mut images,
                started.elapsed().as_secs_f64(),
            );
            (reply, images)
        }
        Err(error) => (failure(error), Vec::new()),
    }
}

/// A call's text is what the tool answered: `write(path, await read(path))` must
/// not save what a hook says about the call. That goes to `notes`. And when a
/// hook replaced the answer, the first one is nowhere in what the program gets.
///
/// In the keelgate build the repository's instructions come behind a tool's first
/// block, and go to `notes` too. In the app a plugin's tool may answer with many.
fn own_text(name: &str, reply: &mut Value, result: &Value) {
    let hooks = &result["details"]["hooks"];
    if hooks["replacedOutput"] == true {
        reply["details"] = Value::Null;
    }
    let blocks = result["content"].as_array().into_iter().flatten();
    let mut texts: Vec<&str> = blocks.filter_map(|block| block["text"].as_str()).collect();
    let said = hooks["notes"].as_array().into_iter().flatten();
    let said = said
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    let mut notes = Vec::new();
    // `hooks.rs` adds them as the last block.
    if !said.is_empty() && texts.last() == Some(&said.as_str()) {
        notes.extend(texts.pop());
    }
    // A tool of the client's answers with as many blocks as it likes.
    if cfg!(not(feature = "full")) && !name.starts_with("mcp") && texts.len() > 1 {
        notes.splice(0..0, texts.drain(1..));
    }
    if !notes.is_empty() {
        reply["notes"] = json!(notes);
        reply["text"] = json!(texts.join("\n"));
    }
}

/// The most of a shell's whole output a program gets: its first and last
/// halves (FR-27, pi's 1 MiB).
const SHELL_OUTPUT_BYTES: usize = 1024 * 1024;

/// What a call resolves to when its tool has a structured shape (FR-27):
/// `reply.value`, and `reply.resolves` when it resolves even though the call
/// failed (a non-zero exit, a connector's `isError`). A `read` image becomes
/// a value instead of an attachment.
///
/// A connector's result without `externalToolResult` is one that a hook
/// replaced ([`own_text`]): its text is the content then.
pub(crate) fn structure(
    name: &str,
    reply: &mut Value,
    images: &mut Vec<TextContentOrImage>,
    wall: f64,
) {
    let ok = reply["ok"] == true;
    let text = reply["text"].as_str().unwrap_or_default().to_owned();
    match name {
        "bash" | "powershell" => {
            if let Some(value) = shell_value(&text, ok, &reply["details"], wall) {
                reply["value"] = value;
                reply["resolves"] = json!(true);
            }
        }
        "read" if ok => {
            if let Some(TextContentOrImage::Image(image)) = images.first() {
                reply["value"] = json!({
                    "type": "image", "data": &*image.data, "mimeType": image.mime_type, "note": text,
                });
                images.clear();
            }
        }
        crate::tools::models::LIST | crate::tools::models::GENERATE
            if ok && !reply["details"].is_null() =>
        {
            reply["value"] = reply["details"].clone();
            reply["resolves"] = json!(true);
        }
        _ if name.starts_with("mcp__") => {
            let raw = &reply["details"]["externalToolResult"];
            if raw.is_object() {
                let mut value = json!({
                    "content": raw.get("content").cloned().unwrap_or_else(|| json!([])),
                    "isError": raw["isError"] == true,
                });
                if let Some(structured) = raw.get("structuredContent").filter(|s| !s.is_null()) {
                    value["structuredContent"] = structured.clone();
                }
                reply["value"] = value;
                reply["resolves"] = json!(true);
            } else if ok && (cfg!(not(feature = "full")) || reply["details"].is_null()) {
                reply["value"] = json!({
                    "content": [{ "type": "text", "text": text }], "isError": false,
                });
            }
        }
        _ => {}
    }
}

/// A shell call as pi gives it:
/// `{output, truncated, full_output_path?, full_output_error?, exit_code,
/// wall_time_seconds}`. `None` when the call failed some other way (a
/// timeout, an abort, a refusal), which still rejects.
fn shell_value(text: &str, ok: bool, details: &Value, wall: f64) -> Option<Value> {
    static STATUS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static NOTICE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let status = STATUS.get_or_init(|| {
        regex::Regex::new(r"(?:\n\n)?(?:Command|PowerShell) exited with code (-?\d+)\s*$").unwrap()
    });
    let notice = NOTICE.get_or_init(|| {
        regex::Regex::new(r"\n\n\[Showing [^\]\n]*?(?:\. |\) )?(?:Full output: ([^\]\n]*))?\]\s*$")
            .unwrap()
    });
    let mut output = text.strip_prefix("tool error: ").unwrap_or(text).to_owned();
    let exit_code: i64 = if ok {
        0
    } else {
        let found = status.captures(&output)?;
        let code = found[1].parse().ok()?;
        let at = found.get(0).map_or(output.len(), |m| m.start());
        output.truncate(at);
        code
    };
    let mut path = details["full_output_path"].as_str().map(str::to_owned);
    if let Some(found) = notice.captures(&output) {
        let named = found.get(1).map(|m| m.as_str().trim());
        let named = named.filter(|p| !p.is_empty() && *p != "?");
        // A command can print such a line too. Then it is its output.
        let own = named.is_none_or(|p| {
            path.as_deref() == Some(p) || evo_tools::full_output::is_one(p.as_ref())
        });
        if own {
            path = path.or(named.map(str::to_owned));
            let at = found.get(0).map_or(output.len(), |m| m.start());
            output.truncate(at);
        }
    }
    if output == "(no output)" {
        output.clear();
    }
    let mut value = json!({
        "output": output,
        "truncated": false,
        "exit_code": exit_code,
        "wall_time_seconds": (wall * 1000.0).round() / 1000.0,
    });
    if let Some(path) = path {
        value["full_output_path"] = json!(path);
        // The keelgate build opens no file for a program, which reads it with the
        // `read` tool: that is checked.
        if cfg!(not(feature = "full")) {
            value["truncated"] = json!(true);
            return Some(value);
        }
        match evo_tools::full_output::read(path.as_ref(), SHELL_OUTPUT_BYTES) {
            Ok((whole, cut)) => {
                value["output"] = json!(whole);
                value["truncated"] = json!(cut);
            }
            Err(error) => {
                // What the tool showed is the tail; say why the rest is missing.
                value["full_output_error"] = json!(error.to_string());
                value["truncated"] = json!(true);
            }
        }
    }
    Some(value)
}

/// `{ ok, text, details, images }` from a finished request; images go to the
/// program's result instead of into the program.
fn shape(done: &Value) -> (Value, Vec<TextContentOrImage>) {
    if done["status"] != "done" {
        let error = done["error"].as_str().unwrap_or("the call failed");
        return (failure(error.to_owned()), Vec::new());
    }
    let result = &done["result"];
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for part in result["content"].as_array().into_iter().flatten() {
        match part["type"].as_str() {
            Some("text") => texts.push(part["text"].as_str().unwrap_or_default().to_owned()),
            Some("image") => {
                if let Ok(image) = serde_json::from_value(part.clone()) {
                    images.push(TextContentOrImage::Image(image));
                }
            }
            _ => {}
        }
    }
    let reply = json!({
        "ok": done["isError"] != true,
        "text": texts.join("\n"),
        "details": result.get("details").cloned().unwrap_or(Value::Null),
        "images": images.len(),
    });
    (reply, images)
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
