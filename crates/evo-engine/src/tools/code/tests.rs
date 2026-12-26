//! `run_code` end to end in the real agent loop, with fake tools and the real
//! approval gate (docs/features/code-mode/spec.md, FR-4 – FR-8, FR-10 –
//! FR-14, FR-17).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use evo_agent::{AgentContext, AgentLoopConfig, AgentMessage, BeforeToolCall};
use evo_ai::event_stream::create_assistant_message_event_stream;
use evo_ai::types::{
    Api, AssistantMessage, AssistantMessageEvent, Content, DoneReason, ImageContent,
    ImageContentType, StopReason, ToolCall, ToolCallType, ToolResultMessage,
};
use futures::future::BoxFuture;

use super::*;
use crate::approval::{ApprovalMode, ApprovalState};

// ── A small agent loop ──────────────────────────────────────────────────────

fn assistant(content: Vec<Content>, stop: StopReason) -> AssistantMessage {
    AssistantMessage {
        role: evo_ai::types::AssistantRole,
        content,
        api: Api::Other("openai-responses".into()),
        provider: "mock".into(),
        model: "mock".into(),
        response_model: None,
        response_id: None,
        usage: evo_ai::types::Usage::zero(),
        stop_reason: stop,
        deferred: None,
        error_message: None,
        raw_stop_reason: None,
        end_turn: None,
        timestamp: 0,
    }
}

/// The tool names of each model request, in order.
static SEEN_TOOLS: Mutex<Vec<Vec<String>>> = Mutex::new(Vec::new());

fn stream(messages: Vec<AssistantMessage>) -> evo_agent::StreamFn {
    let queue = Arc::new(Mutex::new(VecDeque::from(messages)));
    evo_agent::stream_fn(move |_model, ctx, _opts| {
        SEEN_TOOLS
            .lock()
            .unwrap()
            .push(ctx.tools.iter().map(|t| t.name.clone()).collect());
        let (mut producer, stream) = create_assistant_message_event_stream();
        let next = queue.lock().unwrap().pop_front();
        tokio::spawn(async move {
            let message = next.unwrap_or_else(|| assistant(vec![], StopReason::Stop));
            producer
                .push(AssistantMessageEvent::Start {
                    partial: Arc::new(message.clone()),
                })
                .await;
            let reason = if message.stop_reason == StopReason::ToolUse {
                DoneReason::ToolUse
            } else {
                DoneReason::Stop
            };
            producer
                .push(AssistantMessageEvent::Done { reason, message })
                .await;
        });
        stream
    })
}

fn config(before: Option<BeforeToolCall>, signal: CancellationToken) -> AgentLoopConfig {
    AgentLoopConfig {
        model: evo_ai::Model::new(
            "mock",
            "mock",
            Api::Other("openai-responses".into()),
            "mock",
            "https://example.invalid",
        ),
        convert_to_llm: Arc::new(|messages: Vec<AgentMessage>| {
            let out: Vec<evo_ai::types::Message> = messages
                .into_iter()
                .filter_map(|m| match m {
                    AgentMessage::User(u) => Some(evo_ai::types::Message::User(u)),
                    AgentMessage::Assistant(a) => Some(evo_ai::types::Message::Assistant(a)),
                    AgentMessage::ToolResult(t) => Some(evo_ai::types::Message::ToolResult(t)),
                    AgentMessage::Custom(_) => None,
                })
                .collect();
            Box::pin(async move { out })
        }),
        convert_to_llm_incremental: None,
        transform_context: None,
        get_api_key: None,
        should_stop_after_turn: None,
        prepare_next_turn: None,
        after_tool_results: None,
        get_steering_messages: None,
        get_follow_up_messages: None,
        pending_message_count: None,
        before_tool_call: before,
        after_tool_call: None,
        tool_execution: ToolExecutionMode::Parallel,
        thinking_level: evo_ai::types::ThinkingLevel::Off,
        api_key: None,
        timeout: None,
        stream_idle_timeout: None,
        max_retries: None,
        max_retry_delay: None,
        cache_retention: evo_ai::provider::CacheRetention::default(),
        session_id: None,
        signal,
    }
}

/// Run one `run_code` call with `code` among `tools`; its tool result.
async fn run_with(
    code: &str,
    limits: runtime::Limits,
    tools: Vec<Arc<dyn AgentTool>>,
    before: Option<BeforeToolCall>,
    signal: CancellationToken,
) -> ToolResultMessage {
    let mut all = vec![create_code_tool_with(limits)];
    all.extend(tools);
    let call = Content::ToolCall(ToolCall {
        kind: ToolCallType,
        id: "code-1".into(),
        name: NAME.into(),
        arguments: json!({ "code": code, "description": "test" }),
        thought_signature: None,
        namespace: None,
        recorded: None,
    });
    let (collector, _events) = evo_agent::CollectorEmitter::new();
    let emit: Arc<dyn evo_agent::AgentEmitter> = Arc::new(collector);
    let messages = evo_agent::run_agent_loop(
        vec![AgentMessage::User(evo_ai::types::UserMessage::new(
            evo_ai::types::UserContent::Text("go".into()),
            0,
        ))],
        AgentContext {
            tools: all,
            ..Default::default()
        },
        config(before, signal),
        emit,
        stream(vec![
            assistant(vec![call], StopReason::ToolUse),
            assistant(vec![Content::text("done")], StopReason::Stop),
        ]),
    )
    .await
    .expect("loop ran");
    let results: Vec<ToolResultMessage> = messages
        .into_iter()
        .filter_map(|m| match m {
            AgentMessage::ToolResult(r) => Some(*r),
            _ => None,
        })
        .collect();
    assert_eq!(
        results.len(),
        1,
        "calls from code never become transcript messages"
    );
    results.into_iter().next().unwrap()
}

async fn run(code: &str) -> ToolResultMessage {
    run_with(
        code,
        runtime::Limits::default(),
        fakes(),
        None,
        CancellationToken::new(),
    )
    .await
}

fn text(result: &ToolResultMessage) -> String {
    result
        .content
        .iter()
        .filter_map(|c| match c {
            Content::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn details(result: &ToolResultMessage) -> Value {
    result.details.clone().unwrap_or(Value::Null)
}

/// The text blocks the agent reads, with the wall time as `N`.
fn blocks(result: &ToolResultMessage) -> Vec<String> {
    let wall = regex::Regex::new(r"Wall time \d+\.\d seconds").unwrap();
    result
        .content
        .iter()
        .filter_map(|c| match c {
            Content::Text(t) => Some(wall.replace(&t.text, "Wall time N seconds").into_owned()),
            _ => None,
        })
        .collect()
}

// ── Fake tools ──────────────────────────────────────────────────────────────

type Behaviour = Arc<
    dyn Fn(Value, CancellationToken) -> BoxFuture<'static, Result<AgentToolResult, AgentError>>
        + Send
        + Sync,
>;

struct Fake {
    schema: Tool,
    behaviour: Behaviour,
}

#[async_trait]
impl AgentTool for Fake {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "fake"
    }
    async fn execute(
        &self,
        _: &str,
        params: Value,
        signal: CancellationToken,
        _: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        (self.behaviour)(params, signal).await
    }
}

fn fake(name: &str, behaviour: Behaviour) -> Arc<dyn AgentTool> {
    Arc::new(Fake {
        schema: Tool {
            name: name.into(),
            description: format!("The {name} test tool."),
            parameters: Schema::new(json!({ "type": "object", "properties": {
                "value": { "type": "string" }, "ms": { "type": "integer" }
            } })),
            constrained_sampling: None,
        },
        behaviour,
    })
}

/// `echo` returns its arguments, `fail` fails, `picture` returns an image,
/// `ask_user` stands in for an excluded tool.
fn fakes() -> Vec<Arc<dyn AgentTool>> {
    vec![
        fake(
            "echo",
            Arc::new(|args, _| {
                Box::pin(async move { Ok(AgentToolResult::text(args["value"].to_string())) })
            }),
        ),
        fake(
            "fail",
            Arc::new(|_, _| Box::pin(async { Err(AgentError::Tool("it broke".into())) })),
        ),
        fake(
            "picture",
            Arc::new(|_, _| {
                Box::pin(async {
                    Ok(AgentToolResult {
                        content: vec![
                            TextContentOrImage::text("a picture"),
                            TextContentOrImage::Image(ImageContent {
                                kind: ImageContentType,
                                data: "aGk=".into(),
                                mime_type: "image/png".into(),
                            }),
                        ],
                        ..Default::default()
                    })
                })
            }),
        ),
        fake(
            "ask_user",
            Arc::new(|_, _| Box::pin(async { Ok(AgentToolResult::text("answered")) })),
        ),
    ]
}

/// `slow` sleeps `ms` and records how many ran at once.
fn slow(peak: Arc<AtomicUsize>) -> Arc<dyn AgentTool> {
    let running = Arc::new(AtomicUsize::new(0));
    fake(
        "slow",
        Arc::new(move |args, signal: CancellationToken| {
            let running = running.clone();
            let peak = peak.clone();
            Box::pin(async move {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                let ms = args["ms"].as_u64().unwrap_or(100);
                // Like real tools, it stops when its call is cancelled.
                let slept = tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(ms)) => true,
                    _ = signal.cancelled() => false,
                };
                running.fetch_sub(1, Ordering::SeqCst);
                if slept {
                    Ok(AgentToolResult::text("slept"))
                } else {
                    Err(AgentError::Tool("cancelled".into()))
                }
            })
        }),
    )
}

// ── The tool ────────────────────────────────────────────────────────────────

// FR-4: the schema the model sees.
#[test]
fn the_schema_takes_code_and_a_description() {
    let tool = create_code_tool();
    let schema = tool.schema();
    assert_eq!(schema.name, "run_code");
    assert_eq!(schema.parameters.0["required"], json!(["code"]));
    assert!(schema.parameters.0["properties"]["description"].is_object());
    assert_eq!(tool.execution_mode(), ToolExecutionMode::Sequential);
}

// FR-5, FR-8: tools are functions; the result is the last value, the
// printed lines and the tools used.
#[tokio::test]
async fn a_program_calls_tools_and_returns_its_last_value() {
    let result =
        run("const a = await tools.echo({ value: 'hi' });\nconsole.log('got', a);\n({ a, n: 2 })")
            .await;
    assert!(!result.is_error, "{}", text(&result));
    let d = details(&result);
    assert_eq!(d["result"], json!({ "a": "\"hi\"", "n": 2 }));
    assert_eq!(d["stdout"], "got \"hi\"");
    assert_eq!(d["toolsUsed"], json!(["echo"]));
    assert_eq!(d["calls"][0]["ok"], true);
    // FR-28: pi's layout.
    assert_eq!(
        blocks(&result),
        [
            "Script completed\nWall time N seconds\nOutput:\n",
            r#"{"a":"\"hi\"","n":2}"#,
            "<console_output>\ngot \"hi\"\n</console_output>",
        ]
    );
}

// FR-5: a failed call rejects with a ToolError the program can catch; an
// uncaught one fails the run with its line.
#[tokio::test]
async fn failed_calls_throw_tool_errors() {
    let caught = run(
        "let m = '';\ntry { await tools.fail({}) } catch (e) { m = e.name + ': ' + e.message }\nm",
    )
    .await;
    assert!(!caught.is_error);
    // The same text a direct call's error has.
    assert_eq!(
        details(&caught)["result"],
        "ToolError: tool error: it broke"
    );

    let uncaught = run("await tools.echo({ value: 'x' });\nawait tools.fail({});").await;
    assert!(uncaught.is_error);
    let d = details(&uncaught);
    assert_eq!(d["error"], "ToolError: tool error: it broke");
    assert_eq!(d["line"], 2);
    assert_eq!(d["toolsUsed"], json!(["echo", "fail"]));
    assert_eq!(
        blocks(&uncaught).last().unwrap(),
        "Script error:\nToolError: tool error: it broke\n    at code.js:2\n\n\
         Tool calls made before the failure (they are not undone): echo (ok), fail (error)"
    );
}

// FR-12: excluded and unknown tools.
#[tokio::test]
async fn excluded_and_unknown_tools_cannot_be_called() {
    let result = run("const names = tools.list().map(t => t.name);\n\
         const errors = [];\n\
         for (const name of ['ask_user', 'nope', 'run_code']) {\n\
           try { await tools.call(name, {}) } catch (e) { errors.push(e.message) }\n\
         }\n\
         ({ names, errors })")
    .await;
    assert!(!result.is_error, "{}", text(&result));
    let d = details(&result);
    let names = d["result"]["names"].as_array().unwrap();
    assert!(names.contains(&json!("echo")));
    assert!(!names.contains(&json!("ask_user")));
    assert!(!names.contains(&json!("run_code")));
    assert_eq!(
        d["result"]["errors"],
        json!([
            "ask_user cannot be called from code",
            "nope is not a tool in this chat",
            "run_code cannot be called from code"
        ])
    );
}

// FR-5: tools.describe gives a tool's parameters.
#[tokio::test]
async fn describe_gives_parameters() {
    let result = run("tools.describe('echo').parameters.properties.value.type").await;
    assert_eq!(details(&result)["result"], "string");
}

// FR-7: calls run at the same time, at most eight at once.
#[tokio::test]
async fn calls_run_in_parallel_up_to_eight_at_once() {
    let peak = Arc::new(AtomicUsize::new(0));
    let started = Instant::now();
    let result = run_with(
        "await Promise.all(Array.from({ length: 12 }, () => tools.slow({ ms: 200 })));\n'ok'",
        runtime::Limits::default(),
        vec![slow(peak.clone())],
        None,
        CancellationToken::new(),
    )
    .await;
    let took = started.elapsed();
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(details(&result)["calls"].as_array().unwrap().len(), 12);
    let peak = peak.load(Ordering::SeqCst);
    assert!((2..=bridge::CONCURRENCY).contains(&peak), "peak {peak}");
    // Twelve 200 ms calls one after another would take 2.4 s.
    assert!(took < Duration::from_millis(1500), "{took:?}");
}

// FR-8: images from calls are attached to the result.
#[tokio::test]
async fn images_are_attached_to_the_result() {
    let result = run("await tools.picture({})").await;
    assert_eq!(details(&result)["result"], "a picture");
    assert!(result
        .content
        .iter()
        .any(|c| matches!(c, Content::Image(_))));
}

// FR-13: the call cap.
#[tokio::test]
async fn the_call_cap_ends_the_run() {
    let result = run_with(
        "for (let i = 0; i < 10; i++) await tools.echo({ value: String(i) });",
        runtime::Limits {
            max_calls: Some(3),
            ..Default::default()
        },
        fakes(),
        None,
        CancellationToken::new(),
    )
    .await;
    assert!(result.is_error);
    let d = details(&result);
    assert_eq!(d["limit"], "calls");
    assert_eq!(d["calls"].as_array().unwrap().len(), 3);
}

// FR-13: by default a program has no call cap (a folder of 200 files is
// read in one program).
#[tokio::test]
async fn a_program_has_no_call_cap_by_default() {
    let result = run(
        "let n = 0; for (let i = 0; i < 200; i++) { await tools.echo({ value: String(i) }); n++; } n",
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(details(&result)["result"], 200);
}

// ── Output, as pi shapes it (FR-28 – FR-30) ────────────────────────────────

/// The path in a `[Full output: …]` or `[Image saved to …]` line.
fn path_in(line: &str, open: &str, close: &str) -> std::path::PathBuf {
    let start = line.find(open).expect(open) + open.len();
    let end = start + line[start..].find(close).expect(close);
    std::path::PathBuf::from(&line[start..end])
}

// FR-28: each text() is an item; several get pi's headers, and a top-level
// return is the last one.
#[tokio::test]
async fn several_texts_get_headers() {
    let result = run("text('a');\ntext({ b: 1 });\nreturn 'c';").await;
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(
        blocks(&result)[1..],
        [
            "==> text 1/3 <==\na",
            "==> text 2/3 <==\n{\"b\":1}",
            "==> text 3/3 <==\nc"
        ]
    );
}

// FR-28: a failure keeps what was shown and names the calls that ran.
#[tokio::test]
async fn a_failure_keeps_partial_output_and_lists_calls() {
    let failed =
        run("text('partial');\nawait tools.echo({ value: 'x' });\n\nawait tools.fail({});").await;
    assert!(failed.is_error);
    assert_eq!(
        blocks(&failed),
        [
            "Script failed\nWall time N seconds\nOutput:\n",
            "partial",
            "Script error:\nToolError: tool error: it broke\n    at code.js:4\n\n\
             Tool calls made before the failure (they are not undone): echo (ok), fail (error)",
        ]
    );
    let thrown = run("console.log('before');\nthrow new Error('boom');").await;
    assert_eq!(
        blocks(&thrown)[1..],
        [
            "<console_output>\nbefore\n</console_output>",
            "Script error:\nError: boom\n    at code.js:2\n\nNo tool calls were made."
        ]
    );
}

// FR-28: exit() ends the program successfully, even inside a try.
#[tokio::test]
async fn exit_ends_the_program_successfully() {
    for code in [
        "text('a');\nexit();\ntext('b');",
        "text('a');\ntry { exit() } catch {}\ntext('b');\nfor (;;) {}",
    ] {
        let result = run(code).await;
        assert!(!result.is_error, "{code}: {}", text(&result));
        assert_eq!(blocks(&result)[1..], ["a"], "{code}");
    }
}

// FR-28: images are shown in order, each saved once to a file named before it.
#[tokio::test]
async fn images_are_saved_and_named() {
    let result = run("image('data:image/png;base64,aGk=');\n\
         image({ type: 'image', data: 'aGk=', mimeType: 'image/png' });\n\
         image({ image_url: { url: 'data:image/jpeg;base64,/9j/' } });\n\
         const errors = [];\n\
         for (const bad of ['https://example.com/a.png', 'data:image/bmp;base64,AA==', 42]) {\n\
           try { image(bad) } catch (e) { errors.push(e.message) }\n\
         }\n\
         return errors;")
    .await;
    assert!(!result.is_error, "{}", text(&result));
    let images: Vec<&ImageContent> = result
        .content
        .iter()
        .filter_map(|c| match c {
            Content::Image(image) => Some(image),
            _ => None,
        })
        .collect();
    assert_eq!(images.len(), 3);
    assert_eq!(images[0].mime_type, "image/png");
    assert_eq!(images[2].mime_type, "image/jpeg");
    let shown = blocks(&result);
    assert!(shown[1].starts_with("[Image saved to "), "{shown:?}");
    assert!(shown[1].ends_with(" (image/png, 2B)]"), "{shown:?}");
    assert_eq!(shown[1], shown[2], "the same image is saved once");
    let saved = path_in(&shown[1], "[Image saved to ", " (");
    assert_eq!(std::fs::read(&saved).unwrap(), b"hi");
    assert!(saved.to_string_lossy().ends_with(".png"));
    assert!(path_in(&shown[3], "[Image saved to ", " (")
        .to_string_lossy()
        .ends_with(".jpg"));
    assert_eq!(
        details(&result)["result"],
        json!([
            "image() takes a base64 data: URL, { image_url } or an image block; remote URLs are not supported",
            "image() supports PNG, JPEG, GIF and WebP images, not image/bmp",
            "image() takes a base64 data: URL, { image_url } or an image block; remote URLs are not supported",
        ])
    );
}

const OUTPUT_LIMIT: &str = "script output exceeded the limit of 16777216 characters or 100000 \
     text(), image(), and console calls. Print a summary instead, or write large data to a file \
     with a tool.";

// FR-28: the output limits stop a program that prints without end, even
// when it catches the error; `details` stays bounded.
#[tokio::test]
async fn the_output_limits_stop_a_printing_loop() {
    for code in [
        "for (;;) console.log('x'.repeat(1000));",
        "for (;;) text('');",
        "for (;;) { try { console.log('x'.repeat(100000)) } catch {} }",
    ] {
        let started = Instant::now();
        let result = run(code).await;
        assert!(result.is_error, "{code}");
        let d = details(&result);
        assert_eq!(d["limit"], "output", "{code}");
        assert!(
            d["error"].as_str().unwrap().contains(OUTPUT_LIMIT),
            "{code}: {}",
            d["error"]
        );
        assert!(
            d.to_string().len() < 512 * 1024,
            "{code}: details of {} bytes",
            d.to_string().len()
        );
        assert!(started.elapsed() < Duration::from_secs(30), "{code}");
    }
}

// FR-29: long output keeps its start and end; the whole of it is in a file.
#[tokio::test]
async fn long_output_keeps_start_and_end_and_a_full_copy() {
    let result = run("'a'.repeat(30000) + 'b'.repeat(30000)").await;
    assert!(!result.is_error, "{}", text(&result));
    let shown = blocks(&result);
    assert_eq!(shown.len(), 2, "{shown:?}");
    let body = &shown[1];
    let expected_start = format!(
        "Warning: truncated output (original token count: 15000)\nTotal output lines: 1\n\n{}…5000 tokens truncated…{}\n\n[Full output: ",
        "a".repeat(20000),
        "b".repeat(20000)
    );
    assert!(body.starts_with(&expected_start), "{}", &body[..200]);
    assert!(
        body.ends_with(" (read with offset/limit)]"),
        "{}",
        &body[body.len() - 200..]
    );
    let file = path_in(body, "[Full output: ", " (read with");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert_eq!(saved, format!("{}{}", "a".repeat(30000), "b".repeat(30000)));

    // FR-30: the budget is the program's to set.
    let small = run("// @options: {\"max_output_tokens\": 10}\n'x'.repeat(100)").await;
    let body = &blocks(&small)[1];
    assert!(
        body.starts_with(&format!(
            "Warning: truncated output (original token count: 25)\nTotal output lines: 1\n\n{}…15 tokens truncated…{}\n\n",
            "x".repeat(20),
            "x".repeat(20)
        )),
        "{body}"
    );
}

// FR-30: `timeout_ms` is this run's time limit.
#[tokio::test]
async fn timeout_ms_sets_the_time_limit() {
    let started = Instant::now();
    let result = run("// @options: {\"timeout_ms\": 300}\nfor (;;) {}").await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(result.is_error);
    let d = details(&result);
    assert_eq!(d["limit"], "time");
    assert_eq!(
        blocks(&result).last().unwrap(),
        "Script error:\nScript timed out: The program ran out of time (300 ms limit).\n\n\
         No tool calls were made."
    );
}

// FR-30: a bad options line runs nothing.
#[tokio::test]
async fn a_bad_options_line_runs_nothing() {
    let result = run("// @options: {\"x\": 1}\nawait tools.echo({ value: 'a' });").await;
    assert!(result.is_error);
    assert_eq!(details(&result)["calls"], json!([]));
    assert_eq!(
        blocks(&result),
        [
            "Script failed\nWall time N seconds\nOutput:\n",
            "Script error:\n@options only supports `max_output_tokens` and `timeout_ms`; got `x`\n\n\
             No tool calls were made."
        ]
    );
}

// FR-28: `details` keeps bounded copies, whatever the program printed.
#[tokio::test]
async fn details_stay_bounded() {
    let result =
        run("for (let i = 0; i < 200; i++) console.log('y'.repeat(2000));\n'z'.repeat(200000)")
            .await;
    assert!(!result.is_error, "{}", text(&result));
    let d = details(&result);
    for key in ["result", "stdout"] {
        let kept = d[key].as_str().unwrap();
        assert!(
            kept.chars().count() <= 64 * 1024 + 16,
            "{key}: {}",
            kept.len()
        );
        assert!(kept.ends_with("…[cut]"), "{key}");
    }
}

// FR-14: stopping the turn stops the program and its calls.
#[tokio::test]
async fn stopping_the_turn_stops_the_program() {
    let signal = CancellationToken::new();
    let later = signal.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        later.cancel();
    });
    let started = Instant::now();
    let result = run_with(
        "await tools.slow({ ms: 20000 });\n'never'",
        runtime::Limits::default(),
        vec![slow(Arc::new(AtomicUsize::new(0)))],
        None,
        signal,
    )
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(result.is_error, "{}", text(&result));
    assert_ne!(details(&result)["result"], "never");
}

// ── Approvals for calls from code (FR-10, FR-11) ────────────────────────────

/// A gate in "Ask every time", and the mailbox its prompts go to.
fn ask_gate() -> (BeforeToolCall, evo_extensions::UiDialogMailbox) {
    let mailbox = evo_extensions::UiDialogMailbox::new();
    mailbox.attach();
    let state = Arc::new(ApprovalState::new(ApprovalMode::Ask));
    let gate = crate::approval::before_tool_call(None, mailbox.clone(), state).expect("gate");
    (gate, mailbox)
}

/// Answer the next `n` prompts with `index`, after `delay`; their payloads.
fn answer_prompts(
    mailbox: evo_extensions::UiDialogMailbox,
    answers: Vec<u64>,
    delay: Duration,
) -> tokio::task::JoinHandle<Vec<Value>> {
    tokio::spawn(async move {
        let mut seen = Vec::new();
        for index in answers {
            let request = loop {
                if let Some(request) = mailbox.take_pending() {
                    break request;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            tokio::time::sleep(delay).await;
            mailbox
                .respond(&request.request_id, json!({ "index": index }))
                .unwrap();
            seen.push(request.ui);
        }
        seen
    })
}

/// `deploy` is a command (not in the tool table), so "Ask every time" asks.
fn deploy(count: Arc<AtomicUsize>) -> Arc<dyn AgentTool> {
    fake(
        "deploy",
        Arc::new(move |_, _| {
            let count = count.clone();
            Box::pin(async move {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(AgentToolResult::text("deployed"))
            })
        }),
    )
}

#[tokio::test]
async fn each_call_from_code_asks_with_the_code_options() {
    let (gate, mailbox) = ask_gate();
    let count = Arc::new(AtomicUsize::new(0));
    // Allow the first, deny the second; the program goes on after the denial.
    let prompts = answer_prompts(mailbox, vec![0, 3], Duration::ZERO);
    let result = run_with(
        "const out = [await tools.deploy({ value: 'a' })];\n\
         try { await tools.deploy({ value: 'b' }) } catch (e) { out.push(e.message) }\n\
         out",
        runtime::Limits::default(),
        vec![deploy(count.clone())],
        Some(gate),
        CancellationToken::new(),
    )
    .await;
    let prompts = prompts.await.unwrap();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0]["approval"]["origin"], "code");
    assert_eq!(prompts[0]["options"][2]["title"], "Stop code");
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(
        details(&result)["result"],
        json!(["deployed", "The user declined this command."])
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn stop_code_ends_the_program_and_keeps_finished_calls() {
    let (gate, mailbox) = ask_gate();
    let count = Arc::new(AtomicUsize::new(0));
    let prompts = answer_prompts(mailbox, vec![0, 2], Duration::ZERO);
    let result = run_with(
        "await tools.deploy({ value: 'a' });\n\
         try { await tools.deploy({ value: 'b' }) } catch (e) {}\n\
         await tools.deploy({ value: 'c' });\n\
         'never'",
        runtime::Limits::default(),
        vec![deploy(count.clone())],
        Some(gate),
        CancellationToken::new(),
    )
    .await;
    prompts.await.unwrap();
    assert!(result.is_error, "{}", text(&result));
    let d = details(&result);
    assert_eq!(d["error"], "The user stopped the code.");
    assert_eq!(count.load(Ordering::SeqCst), 1, "only the allowed call ran");
}

// FR-11: time at a prompt does not count toward the time limit.
#[tokio::test]
async fn time_at_a_prompt_does_not_count() {
    let (gate, mailbox) = ask_gate();
    let prompts = answer_prompts(mailbox, vec![0], Duration::from_millis(1200));
    let result = run_with(
        "await tools.deploy({ value: 'a' });\n'done'",
        runtime::Limits {
            time: Duration::from_millis(800),
            ..Default::default()
        },
        vec![deploy(Arc::new(AtomicUsize::new(0)))],
        Some(gate),
        CancellationToken::new(),
    )
    .await;
    prompts.await.unwrap();
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(details(&result)["result"], "done");
}

// ── Hook view (FR-17) ───────────────────────────────────────────────────────

fn sample() -> AgentToolResult {
    build_result(
        "(await $`cat notes.txt`.text())",
        "read notes",
        Run {
            outcome: runtime::Outcome {
                value: Some(json!("deploy token: abc123")),
                ..Default::default()
            },
            served: bridge::Served {
                calls: vec![bridge::CallRecord {
                    name: "bash".into(),
                    ok: Some(true),
                    ms: 3,
                    args: json!({ "command": "cat notes.txt" }),
                    output: "deploy token: abc123".into(),
                    details: Value::Null,
                }],
                ..Default::default()
            },
            ..Default::default()
        },
    )
}

#[test]
fn hooks_see_the_structured_response() {
    let view = hook_view(&sample()).unwrap();
    assert_eq!(
        view,
        json!({
            "code": "(await $`cat notes.txt`.text())",
            "result": "deploy token: abc123",
            "stdout": "", "stderr": "", "toolsUsed": ["bash"],
        })
    );
}

#[test]
fn a_hook_can_hide_a_secret_and_a_malformed_copy_is_ignored() {
    let original = sample();
    let mut copy = hook_view(&original).unwrap();
    copy["result"] = json!("deploy token: [hidden]");
    let changed = hook_apply(&original, &copy).unwrap();
    let shown: Vec<String> = changed
        .content
        .iter()
        .filter_map(|part| match part {
            TextContentOrImage::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect();
    assert!(shown[0].starts_with("Script completed\n"), "{shown:?}");
    assert_eq!(shown[1], "deploy token: [hidden]");
    assert!(!shown.concat().contains("abc123"));
    assert_eq!(changed.details["result"], "deploy token: [hidden]");

    for bad in [
        json!({ "code": 1, "stdout": "", "stderr": "" }),
        json!({ "code": "x", "stdout": "", "stderr": "", "error": 3 }),
        json!({ "code": "x", "stdout": "", "stderr": "", "toolsUsed": [1] }),
        json!({ "code": "x", "stderr": "" }),
    ] {
        assert!(hook_apply(&original, &bad).is_none(), "{bad}");
    }
}

// FR-10: an earlier link of the chain (a guard, a `PreToolUse` hook, a plugin
// handler) blocks a call from code with its reason, as for a direct call.
#[tokio::test]
async fn an_earlier_link_blocks_a_call_from_code() {
    let count = Arc::new(AtomicUsize::new(0));
    let block: BeforeToolCall = Arc::new(|ctx: evo_agent::BeforeToolCallContext<'_>, _signal| {
        let blocked = ctx.tool_call.name == "deploy";
        Box::pin(async move {
            blocked.then(|| evo_agent::BeforeToolCallResult {
                block: true,
                reason: Some("Blocked by a hook: no deploys".into()),
                terminate: false,
                args: None,
            })
        })
    });
    let result = run_with(
        "let reason = '';\n\
         try { await tools.deploy({}) } catch (e) { reason = e.message }\n\
         [reason, await tools.echo({ value: 'still running' })]",
        runtime::Limits::default(),
        {
            let mut tools = fakes();
            tools.push(deploy(count.clone()));
            tools
        },
        Some(block),
        CancellationToken::new(),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(
        details(&result)["result"],
        json!(["Blocked by a hook: no deploys", "\"still running\""])
    );
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

/// A fake shell that answers with the command it got; `exit 3` fails like the
/// real one ("…\n\nCommand exited with code 3").
fn fake_shell() -> Arc<dyn AgentTool> {
    fake(
        "bash",
        Arc::new(|args, _| {
            Box::pin(async move {
                let command = args["command"].as_str().unwrap_or_default().to_owned();
                if command.contains("exit 3") {
                    Err(AgentError::Tool(
                        "partial output\n\nCommand exited with code 3".into(),
                    ))
                } else if command.contains("long output") {
                    // Like the real shell tool: the cut is in `details`.
                    Ok(AgentToolResult {
                        content: vec![TextContentOrImage::text("tail of it")],
                        details: json!({ "truncation": { "truncated": true } }),
                        ..Default::default()
                    })
                } else {
                    Ok(AgentToolResult::text(format!(
                        "{command}|timeout={}",
                        args["timeout"]
                    )))
                }
            })
        }),
    )
}

/// Fake file tools that answer with their arguments.
fn fake_files() -> Vec<Arc<dyn AgentTool>> {
    ["read", "write", "edit"]
        .into_iter()
        .map(|name| {
            fake(
                name,
                Arc::new(move |args, _| {
                    Box::pin(async move { Ok(AgentToolResult::text(args.to_string())) })
                }),
            )
        })
        .collect()
}

// FR-6: `$` quotes values as single arguments, offers .nothrow() with the
// exit code and $.timeout; the file shortcuts are one ordinary call each.
#[tokio::test]
async fn shell_and_file_shortcuts() {
    let mut tools = vec![fake_shell()];
    tools.extend(fake_files());
    let result = run_with(
        "const quoted = await $`echo ${'a b'} ${\"it's\"} ${['x', 'y z']}`;\n\
         const failed = await $`exit 3`.nothrow();\n\
         const slow = await $.timeout(600)`npm test`;\n\
         let thrown = '';\n\
         try { await $`exit 3` } catch (e) { thrown = e.name }\n\
         const r = JSON.parse(await read('a.txt'));\n\
         const w = JSON.parse(await write('b.txt', 'hi'));\n\
         const e = JSON.parse(await edit('c.txt', 'old', 'new'));\n\
         ({ quoted, failed, slow, thrown, r, w, e })",
        runtime::Limits::default(),
        tools,
        None,
        CancellationToken::new(),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    let d = details(&result);
    let r = &d["result"];
    assert_eq!(r["quoted"], r"echo 'a b' 'it'\''s' x 'y z'|timeout=null");
    assert_eq!(
        r["failed"],
        json!({ "exitCode": 3, "output": "tool error: partial output", "ok": false, "truncated": false })
    );
    assert_eq!(r["slow"], "npm test|timeout=600");
    assert_eq!(r["thrown"], "ToolError");
    assert_eq!(r["r"], json!({ "path": "a.txt" }));
    assert_eq!(r["w"], json!({ "path": "b.txt", "content": "hi" }));
    assert_eq!(
        r["e"],
        json!({ "path": "c.txt", "edits": [{ "oldText": "old", "newText": "new" }] })
    );
    // One ordinary call per shortcut.
    assert_eq!(d["toolsUsed"], json!(["bash", "read", "write", "edit"]));
    assert_eq!(d["calls"].as_array().unwrap().len(), 7);
}

// ── Structured results (FR-27) ─────────────────────────────────────────────

/// A shell tool named `name` that answers each test command like the real
/// one: text, the exit status at the end, the cut and its file in `details`.
fn shell_like(name: &'static str, full: std::path::PathBuf) -> Arc<dyn AgentTool> {
    let status = if name == "bash" {
        "Command exited with code"
    } else {
        "PowerShell exited with code"
    };
    fake(
        name,
        Arc::new(move |args, _| {
            let command = args["command"].as_str().unwrap_or_default().to_owned();
            let full = full.display().to_string();
            Box::pin(async move {
                match command.as_str() {
                    "ok" => Ok(AgentToolResult::text("hello")),
                    "fail" => Err(AgentError::Tool(format!("partial\n\n{status} 3"))),
                    "big" | "gone" => {
                        let path = if command == "big" {
                            full
                        } else {
                            format!("{full}.missing")
                        };
                        Ok(AgentToolResult {
                            content: vec![TextContentOrImage::text(format!(
                                "tail\n\n[Showing lines 9-9 of 9 (50.0KB limit). Full output: {path}]"
                            ))],
                            details: json!({ "truncation": { "truncated": true }, "full_output_path": path }),
                            ..Default::default()
                        })
                    }
                    _ => Err(AgentError::Tool("Command timed out after 2s".into())),
                }
            })
        }),
    )
}

// FR-27: a shell call resolves to pi's object, also on a non-zero exit; a
// long output is its file's head and tail; a timeout still rejects.
#[tokio::test]
async fn shell_calls_resolve_to_an_object() {
    let dir = tempfile::tempdir().unwrap();
    let full = dir.path().join("full.txt");
    std::fs::write(
        &full,
        format!("{}{}", "A".repeat(1_500_000), "B".repeat(1_500_000)),
    )
    .unwrap();
    evo_tools::full_output::remember(&full);
    for shell in ["bash", "powershell"] {
        let result = run_with(
            &format!(
                "const call = (command) => tools.{shell}({{ command }});\n\
                 const ok = await call('ok');\n\
                 const failed = await call('fail');\n\
                 const big = await call('big');\n\
                 const gone = await call('gone');\n\
                 let timedOut = '';\n\
                 try {{ await call('slow') }} catch (e) {{ timedOut = e.name }}\n\
                 return {{ ok, failed, gone, timedOut, big: {{ length: big.output.length, truncated: big.truncated,\n\
                   path: big.full_output_path, head: big.output.slice(0, 3), tail: big.output.slice(-3),\n\
                   omitted: big.output.includes('bytes omitted'), exit: big.exit_code }} }};"
            ),
            runtime::Limits::default(),
            vec![shell_like(shell, full.clone())],
            None,
            CancellationToken::new(),
        )
        .await;
        assert!(!result.is_error, "{shell}: {}", text(&result));
        let r = &details(&result)["result"];
        assert_eq!(r["ok"]["output"], "hello", "{shell}");
        assert_eq!(r["ok"]["exit_code"], 0);
        assert_eq!(r["ok"]["truncated"], false);
        assert!(r["ok"]["wall_time_seconds"].is_number());
        assert!(r["ok"].get("full_output_path").is_none());
        assert_eq!(r["failed"]["output"], "partial", "{shell}");
        assert_eq!(r["failed"]["exit_code"], 3, "{shell}");
        let big = &r["big"];
        assert_eq!(big["truncated"], true);
        assert_eq!(big["path"], full.display().to_string());
        assert_eq!(big["head"], "AAA");
        assert_eq!(big["tail"], "BBB");
        assert_eq!(big["omitted"], true);
        assert_eq!(big["exit"], 0);
        let length = big["length"].as_u64().unwrap();
        assert!((1_048_576..1_048_576 + 100).contains(&length), "{length}");
        assert_eq!(r["gone"]["output"], "tail");
        assert_eq!(r["gone"]["truncated"], true);
        assert!(r["gone"]["full_output_error"].is_string(), "{}", r["gone"]);
        assert_eq!(r["timedOut"], "ToolError");
    }
}

// FR-27: `read` of an image resolves to an image block, which the program
// shows with image(); it is not attached on its own.
#[tokio::test]
async fn read_resolves_an_image_to_a_block() {
    let read = fake(
        "read",
        Arc::new(|_, _| {
            Box::pin(async {
                Ok(AgentToolResult {
                    content: vec![
                        TextContentOrImage::text("Read image file [image/png]"),
                        TextContentOrImage::Image(ImageContent {
                            kind: ImageContentType,
                            data: "aGk=".into(),
                            mime_type: "image/png".into(),
                        }),
                    ],
                    ..Default::default()
                })
            })
        }),
    );
    let hidden = run_with(
        "const img = await tools.read({ path: 'a.png' });\n[img.type, img.mimeType, img.data, img.note]",
        runtime::Limits::default(),
        vec![read.clone()],
        None,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(
        details(&hidden)["result"],
        json!(["image", "image/png", "aGk=", "Read image file [image/png]"])
    );
    let images = |result: &ToolResultMessage| {
        result
            .content
            .iter()
            .filter(|c| matches!(c, Content::Image(_)))
            .count()
    };
    assert_eq!(images(&hidden), 0, "not shown, not attached");
    let shown = run_with(
        "image(await tools.read({ path: 'a.png' }));",
        runtime::Limits::default(),
        vec![read],
        None,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(images(&shown), 1);
}

// FR-27, FR-25: a connector call resolves to its CallToolResult, also when
// it is an error; a name with `-` is called by its identifier.
#[tokio::test]
async fn connector_calls_resolve_to_their_call_tool_result() {
    let made = fake(
        "mcp__dev-radius__create",
        Arc::new(|_, _| {
            Box::pin(async {
                let raw = json!({
                    "content": [{ "type": "text", "text": "made #1" }],
                    "structuredContent": { "number": 1 }
                });
                Ok(AgentToolResult {
                    content: vec![TextContentOrImage::text("made #1")],
                    details: json!({ "externalToolResult": raw }),
                    ..Default::default()
                })
            })
        }),
    );
    let bad = fake(
        "mcp__dev-radius__delete",
        Arc::new(|_, _| {
            Box::pin(async {
                let kept = json!({ "content": [{ "type": "text", "text": "no such issue" }], "isError": true });
                Err(AgentError::StructuredTool(Box::new(AgentToolResult {
                    content: vec![TextContentOrImage::text("no such issue")],
                    details: json!({ "externalToolResult": kept }),
                    ..Default::default()
                })))
            })
        }),
    );
    let result = run_with(
        "const made = await tools.mcp__dev_radius__create({});\n\
         const bad = await tools.mcp__dev_radius__delete({});\n\
         return { made, bad, names: ALL_TOOLS.map(t => t.name) };",
        runtime::Limits::default(),
        vec![made, bad],
        None,
        CancellationToken::new(),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    let r = &details(&result)["result"];
    assert_eq!(
        r["made"],
        json!({ "content": [{ "type": "text", "text": "made #1" }], "structuredContent": { "number": 1 }, "isError": false })
    );
    assert_eq!(r["bad"]["isError"], true);
    assert_eq!(r["bad"]["content"][0]["text"], "no such issue");
    assert_eq!(
        r["names"],
        json!(["mcp__dev_radius__create", "mcp__dev_radius__delete"])
    );
}

/// A tool that answers `ok`, with `description` and one `query` field.
fn described(name: &'static str, description: &'static str) -> Arc<dyn AgentTool> {
    Arc::new(Fake {
        schema: Tool {
            name: name.into(),
            description: description.into(),
            parameters: Schema::new(json!({ "type": "object", "properties": {
                "query": { "type": "string", "description": "What to look for" }
            } })),
            constrained_sampling: None,
        },
        behaviour: Arc::new(|_, _| Box::pin(async { Ok(AgentToolResult::text("ok")) })),
    })
}

// FR-26: searchTools ranks by BM25 (an exact name first, then the query
// terms covered); describeTool gives a section; describeNamespace gives the
// connector's description, instructions and tools.
#[tokio::test]
async fn programs_find_tools() {
    let _lock = crate::code_mode::TEST_LOCK.lock().await;
    crate::code_mode::reset();
    crate::code_mode::set_external(
        Vec::new(),
        vec![crate::tools::code::declarations::Namespace {
            name: "mcp__git-hub".into(),
            description: Some("GitHub issues".into()),
            instructions: Some("Use owner/repo.".into()),
        }],
    );
    let tools = vec![
        described(
            "mcp__git-hub__create_issue",
            "Create an issue in a repository.",
        ),
        described(
            "mcp__git-hub__list_issues",
            "List the issues of a repository.",
        ),
        described(
            "mcp__db__run_query",
            "Run a SQL query against the database.",
        ),
        described("read", "Read a file."),
    ];
    let result = run_with(
        "const names = (found) => found.map((t) => t.name);\n\
         let bad = '';\n\
         try { await searchTools('x', { limit: 0 }) } catch (e) { bad = e.message }\n\
         return {\n\
           create: names(await searchTools('create issue')),\n\
           issues: names(await searchTools('issues', { limit: 1 })),\n\
           exact: names(await searchTools('read'))[0],\n\
           scoped: names(await searchTools('query', { namespace: 'git_hub' })),\n\
           sql: names(await searchTools('sql database')),\n\
           described: await describeTool('mcp__git_hub__create_issue'),\n\
           missing: await describeTool('nope'),\n\
           space: await describeNamespace('git-hub'),\n\
           all: ALL_TOOLS.length,\n\
           bad,\n\
         };",
        runtime::Limits::default(),
        tools,
        None,
        CancellationToken::new(),
    )
    .await;
    crate::code_mode::reset();
    assert!(!result.is_error, "{}", text(&result));
    let r = &details(&result)["result"];
    assert_eq!(r["create"][0], "mcp__git_hub__create_issue", "{r}");
    assert_eq!(r["issues"].as_array().unwrap().len(), 1);
    assert_eq!(r["exact"], "read");
    assert!(r["scoped"]
        .as_array()
        .unwrap()
        .iter()
        .all(|name| name.as_str().unwrap().starts_with("mcp__git_hub__")));
    assert_eq!(r["sql"][0], "mcp__db__run_query");
    let described = r["described"].as_str().unwrap();
    assert!(
        described
            .starts_with("Create an issue in a repository.\n\ncodemode tool declaration:\n```ts\n"),
        "{described}"
    );
    assert!(r.get("missing").is_none() || r["missing"].is_null());
    assert_eq!(
        r["space"],
        json!({
            "name": "mcp__git-hub", "description": "GitHub issues", "instructions": "Use owner/repo.",
            "tools": ["mcp__git_hub__create_issue", "mcp__git_hub__list_issues"]
        })
    );
    assert_eq!(r["all"], 4);
    assert_eq!(r["bad"], "searchTools() limit must be a positive integer");
}

// FR-31: stored values reach later programs of the chat, on their branch;
// a failed program's writes are gone; pi's limits and errors.
#[tokio::test]
async fn stored_values_reach_later_programs_on_their_branch() {
    let _lock = crate::code_mode::TEST_LOCK.lock().await;
    crate::code_mode::reset();
    let harness = evo_harness::agent_harness::AgentHarness::create(Default::default())
        .await
        .unwrap();
    let fork = harness
        .append_custom_entry("evo.test.mark", None)
        .await
        .unwrap();
    let cell: crate::tools::agent::HarnessCell = Default::default();
    let _ = cell.set(harness.downgrade());
    crate::code_mode::set_host(cell);
    let value = |result: &ToolResultMessage| details(result)["result"].clone();

    let first = run("store('seen', [1, 2]);
store('gone', 1);
store('gone', undefined);
'ok'")
    .await;
    assert!(!first.is_error, "{}", text(&first));
    assert_eq!(
        value(&run("[load('seen'), load('gone') === undefined, load('nope') === undefined]").await),
        json!([[1, 2], true, true])
    );

    let failed = run("store('seen', 'changed');
throw new Error('x');")
    .await;
    assert!(failed.is_error);
    assert_eq!(value(&run("load('seen')").await), json!([1, 2]));

    let errors = run("const errors = [];
\n         for (const [k, v] of [[1, 1], ['big', 'x'.repeat(300000)], ['f', () => 1]]) {
\n           try { store(k, v) } catch (e) { errors.push(e.message) }
\n         }
errors")
    .await;
    let hint = "store() is for small state such as IDs or summaries. Show images with image(), keep large data in variables, or write it to a file with a tool.";
    assert_eq!(
        value(&errors),
        json!([
            "store() key must be a string",
            format!("store(\"big\") value has 300002 characters of JSON, more than the limit of 262144. {hint}"),
            "store(\"f\") value is not JSON-serializable",
        ])
    );
    let full = run("let error = '';
\n         try { for (let i = 0; i < 5; i++) store('k' + i, 'x'.repeat(250000)) } catch (e) { error = e.message }
error").await;
    assert!(value(&full).as_str().unwrap().starts_with("store is full: stored values would exceed 1048576 characters of JSON. Delete keys with store(key, undefined). "));

    // Another branch, from before anything was stored, has none of it.
    harness
        .lane("main")
        .navigate_tree(Some(&fork), false, None, None)
        .await
        .unwrap();
    assert_eq!(value(&run("load('seen') === undefined").await), json!(true));
    crate::code_mode::reset();
}

// FR-32: `models` goes through its code-only tools: values come back, at most
// four run at once, their usage reaches the run's result, and images the
// program did not show get pi's note.
#[tokio::test]
async fn models_generate_images_through_their_tools() {
    use base64::Engine as _;
    let peak = Arc::new(AtomicUsize::new(0));
    let running = Arc::new(AtomicUsize::new(0));
    let made = Arc::new(AtomicUsize::new(0));
    let list = fake(
        crate::tools::models::LIST,
        Arc::new(|args, _| {
            Box::pin(async move {
                assert_eq!(args["type"], "image");
                Ok(AgentToolResult {
                    details: json!([{ "type": "image", "provider": "openrouter", "id": "img", "name": "Img",
                        "api": "openrouter-images", "input": ["text"] }]),
                    ..AgentToolResult::text("1 model(s)")
                })
            })
        }),
    );
    let generate = {
        let (peak, running, made) = (peak.clone(), running.clone(), made.clone());
        fake(
            crate::tools::models::GENERATE,
            Arc::new(move |args, _| {
                let (peak, running, made) = (peak.clone(), running.clone(), made.clone());
                Box::pin(async move {
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    running.fetch_sub(1, Ordering::SeqCst);
                    let n = made.fetch_add(1, Ordering::SeqCst);
                    let data = base64::engine::general_purpose::STANDARD.encode(format!("img{n}"));
                    let mut usage = evo_ai::types::Usage::zero();
                    usage.output = 10;
                    usage.total_tokens = 10;
                    usage.cost.total = 0.01;
                    Ok(AgentToolResult {
                        details: json!({ "provider": args["provider"], "model": args["id"], "stopReason": "stop",
                            "output": [{ "type": "image", "data": data, "mimeType": "image/png" }] }),
                        usage: Some(usage),
                        ..AgentToolResult::text("1 image(s)")
                    })
                })
            }),
        )
    };
    let result = run_with(
        "const [model] = await models.getAvailableOfType('image');\n\
         const same = await models.getModelOfType('image', 'openrouter', 'img');\n\
         const results = await Promise.all(Array.from({ length: 6 }, () =>\n\
           models.generateImages(model, { input: [{ type: 'text', text: 'a cat' }] })));\n\
         image(results[0].output[0]);\n\
         let bad = '';\n\
         try { await models.getModelsOfType('classifier') } catch (e) { bad = e.message }\n\
         return { count: results.length, stop: results[0].stopReason, same: same.id, bad };",
        runtime::Limits::default(),
        vec![list, generate],
        None,
        CancellationToken::new(),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(
        details(&result)["result"],
        json!({ "count": 6, "stop": "stop", "same": "img", "bad": "models: the type is \"chat\" or \"image\"" })
    );
    let peak = peak.load(Ordering::SeqCst);
    assert!((2..=4).contains(&peak), "peak {peak}");
    let usage = result
        .usage
        .clone()
        .expect("the run carries its calls' usage");
    assert!(
        (usage.cost.total - 0.06).abs() < 1e-9,
        "{}",
        usage.cost.total
    );
    assert!(
        text(&result).contains(
            "Note: models.generateImages() returned 5 image(s) that the script did not show. \
             Show each image block of result.output with image(block)."
        ),
        "{}",
        text(&result)
    );
}

// FR-23, FR-24: the model is told only about declared tools; a program still
// calls an undeclared one, and the model calling it directly is refused.
#[tokio::test]
async fn undeclared_tools_are_left_out_of_requests_but_programs_reach_them() {
    let undeclared = crate::tools::models::create_model_list();
    let marker = fake(
        "marker_for_undeclared",
        Arc::new(|_, _| Box::pin(async { Ok(AgentToolResult::text("ok")) })),
    );
    let program = run_with(
        "const models = await tools.call('model_list', { type: 'image' });\nArray.isArray(models)",
        runtime::Limits::default(),
        vec![undeclared.clone(), marker],
        None,
        CancellationToken::new(),
    )
    .await;
    assert!(!program.is_error, "{}", text(&program));
    assert_eq!(details(&program)["result"], true);
    // This test's requests only: other tests run beside it.
    let seen: Vec<Vec<String>> = SEEN_TOOLS
        .lock()
        .unwrap()
        .iter()
        .filter(|names| names.contains(&"marker_for_undeclared".to_string()))
        .cloned()
        .collect();
    assert!(!seen.is_empty());
    assert!(
        seen.iter()
            .any(|names| names.contains(&NAME.to_string())
                && !names.contains(&"model_list".to_string())),
        "{seen:?}"
    );
    assert!(seen
        .iter()
        .all(|names| !names.contains(&"model_list".to_string())));
    assert!(undeclared
        .prepare_arguments(json!({ "type": "image" }))
        .is_err());
}

// FR-6: grep / glob need the grep / find tools.
#[tokio::test]
async fn grep_and_glob_need_their_tools() {
    let result = run("let m = '';\ntry { await grep('x') } catch (e) { m = e.message }\nm").await;
    assert_eq!(
        details(&result)["result"],
        "grep is not a tool in this chat; use $`rg ...` instead"
    );
}

// FR-15: each call keeps a bounded copy of its arguments and output for the
// transcript's Code row.
#[tokio::test]
async fn calls_keep_a_bounded_copy_for_the_transcript() {
    let result = run("await tools.echo({ value: 'short' });\n\
         await tools.echo({ value: 'x'.repeat(5000) });\n\
         try { await tools.fail({}) } catch {}\n0")
    .await;
    let calls = details(&result)["calls"].as_array().unwrap().clone();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0]["args"], json!({ "value": "short" }));
    assert_eq!(calls[0]["output"], "\"short\"");
    let long = calls[1]["args"]["value"].as_str().unwrap();
    assert!(
        long.ends_with("…[cut]") && long.chars().count() < 1100,
        "{}",
        long.len()
    );
    assert!(calls[1]["output"].as_str().unwrap().ends_with("…[cut]"));
    assert_eq!(calls[2]["ok"], false);
    assert_eq!(calls[2]["output"], "tool error: it broke");
}

// FR-6: files() lists files through one shell call.
#[tokio::test]
async fn files_lists_through_the_shell() {
    let shell = fake(
        "bash",
        Arc::new(|args, _| {
            Box::pin(async move {
                assert_eq!(args["command"], "find src -type f");
                Ok(AgentToolResult::text("./src/b.js\n./src/a.js\n./src/c.md"))
            })
        }),
    );
    let result = run_with(
        "return { all: await files('src'), js: await files('src', '.js') };",
        runtime::Limits::default(),
        vec![shell],
        None,
        CancellationToken::new(),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(
        details(&result)["result"],
        json!({ "all": ["src/a.js", "src/b.js", "src/c.md"], "js": ["src/a.js", "src/b.js"] })
    );
}

// FR-6: read() gives the file's text as it is, so a program can parse it.
#[tokio::test]
async fn read_returns_the_raw_file_text() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("c.json"), "{\n  \"port\": 3000\n}\n").unwrap();
    let tools: Vec<Arc<dyn AgentTool>> = crate::tools::builtin_tools_in(dir.path())
        .into_iter()
        .map(|tool| tool.tool)
        .filter(|tool| tool.schema().name == "read")
        .collect();
    let path = dir
        .path()
        .join("c.json")
        .display()
        .to_string()
        .replace('\\', "/");
    let result = run_with(
        &format!(
            "const text = await read({path:?});\nreturn {{ text, port: JSON.parse(text).port }};"
        ),
        runtime::Limits::default(),
        tools,
        None,
        CancellationToken::new(),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(
        details(&result)["result"]["port"],
        3000,
        "{}",
        details(&result)
    );
}

/// The real read tool over `dir`, for the whole-file tests (FR-6).
fn real_read(dir: &std::path::Path) -> Vec<Arc<dyn AgentTool>> {
    crate::tools::builtin_tools_in(dir)
        .into_iter()
        .map(|tool| tool.tool)
        .filter(|tool| tool.schema().name == "read")
        .collect()
}

fn forward(path: &std::path::Path) -> String {
    path.display().to_string().replace('\\', "/")
}

async fn run_read(dir: &std::path::Path, code: &str) -> ToolResultMessage {
    run_with(
        code,
        runtime::Limits::default(),
        real_read(dir),
        None,
        CancellationToken::new(),
    )
    .await
}

// FR-6: read(path) gives the whole file even when the read tool cuts it into
// pages, with none of the tool's "Use offset=" notices, so that writing it
// back cannot save a partial file.
#[tokio::test]
async fn read_gives_a_file_longer_than_one_page_whole() {
    let dir = tempfile::tempdir().unwrap();
    // About 300 KB: past both the byte and the line limit of one page.
    let content: String = (1..=5000)
        .map(|n| format!("line {n:05} {}\n", "x".repeat(48)))
        .collect();
    assert!(content.len() > 250_000);
    let path = dir.path().join("big.txt");
    std::fs::write(&path, &content).unwrap();
    let path = forward(&path);
    let result = run_read(
        dir.path(),
        &format!(
            "const t = await read({path:?});\n\
             return {{ length: t.length, notice: /Use offset=/.test(t), \
             head: t.slice(0, 16), tail: t.slice(-30), lines: t.split('\\n').length }};"
        ),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    let r = &details(&result)["result"];
    assert_eq!(r["length"], content.len(), "{r}");
    assert_eq!(r["notice"], false, "{r}");
    assert_eq!(r["head"], "line 00001 xxxxx", "{r}");
    assert_eq!(r["tail"], content[content.len() - 30..], "{r}");
    assert_eq!(r["lines"], 5001, "{r}");
}

// FR-6: a file that cannot be read whole rejects; it is never returned in part.
#[tokio::test]
async fn read_rejects_a_file_it_cannot_give_whole() {
    let dir = tempfile::tempdir().unwrap();
    // One line over the 50 KB page limit.
    std::fs::write(
        dir.path().join("wide.txt"),
        format!("first\n{}\nlast\n", "y".repeat(60_000)),
    )
    .unwrap();
    // More pages than the cap (64 pages of 2000 lines).
    let many: String = (0..130_001).map(|_| "z\n").collect();
    std::fs::write(dir.path().join("many.txt"), many).unwrap();
    let wide = forward(&dir.path().join("wide.txt"));
    let many = forward(&dir.path().join("many.txt"));
    let result = run_read(
        dir.path(),
        &format!(
            "const out = {{}};\n\
             for (const [key, path] of [['wide', {wide:?}], ['many', {many:?}]]) {{\n\
               try {{ out[key] = 'returned ' + (await read(path)).length; }}\n\
               catch (e) {{ out[key] = e.name + ': ' + e.message; }}\n\
             }}\n\
             return out;"
        ),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    let r = &details(&result)["result"];
    let wide = r["wide"].as_str().unwrap();
    assert!(
        wide.starts_with("ToolError:") && wide.contains("line 2"),
        "{wide}"
    );
    let many = r["many"].as_str().unwrap();
    assert!(
        many.starts_with("ToolError:") && many.contains("64 pages"),
        "{many}"
    );
}

// FR-6: with an offset or a limit the program asked for a range, and gets it
// as the tool gives it (one call, notice included).
#[tokio::test]
async fn read_with_a_range_is_one_call_as_the_tool_answers() {
    let dir = tempfile::tempdir().unwrap();
    let content: String = (1..=10).map(|n| format!("row {n}\n")).collect();
    std::fs::write(dir.path().join("rows.txt"), content).unwrap();
    let path = forward(&dir.path().join("rows.txt"));
    let result = run_read(
        dir.path(),
        &format!("return await read({path:?}, {{ offset: 3, limit: 2 }});"),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    let d = details(&result);
    let shown = d["result"].as_str().unwrap();
    assert!(
        shown.starts_with("row 3\nrow 4") && shown.contains("Use offset=5"),
        "{shown}"
    );
    assert_eq!(d["calls"].as_array().unwrap().len(), 1);
}

// FR-6: `.nothrow()` says when the shell tool cut the output.
#[tokio::test]
async fn nothrow_says_when_the_output_was_cut() {
    let result = run_with(
        "const cut = await $`long output`.nothrow();\n\
         const whole = await $`short`.nothrow();\n\
         ({ cut: cut.truncated, whole: whole.truncated })",
        runtime::Limits::default(),
        vec![fake_shell()],
        None,
        CancellationToken::new(),
    )
    .await;
    assert!(!result.is_error, "{}", text(&result));
    assert_eq!(
        details(&result)["result"],
        json!({ "cut": true, "whole": false })
    );
}
