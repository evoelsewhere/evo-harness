//! The code tool's interpreter: one QuickJS runtime per program, with no
//! standard library, no modules and no host functions except the tool bridge
//! (docs/features/code-mode/spec.md, FR-9, FR-13, NFR-1, NFR-4;
//! ADR 0025; plan 3.5).
//!
//! [`run`] is blocking: the code tool calls it on a blocking worker, so a busy
//! loop never starves the engine's async runtime. Each tool call the program
//! makes goes out as a [`Call`] on `calls`; its reply comes back on a channel
//! the worker owns and settles the JavaScript promise the call returned.
//! Between replies the worker runs QuickJS's job queue. The interrupt handler
//! stops the program when its time is up or when it is cancelled, and the
//! runtime's memory limit stops a program that allocates without bound.
//!
//! The interrupt handler cannot stop everything: a few of QuickJS's own loops
//! (`Array.prototype.join` on `{ length: 2 ** 31 }`) never ask it. So the
//! keelgate build runs this in a process of its own ([`super::process`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use rquickjs::{
    context::EvalOptions, CatchResultExt, CaughtError, Context, Ctx, Exception, Function,
    Persistent, Promise, Runtime, Value,
};
use serde_json::Value as Json;
use tokio_util::sync::CancellationToken;

/// The file name programs run under, as it appears in errors and stacks.
const FILE: &str = "code.js";
/// The longest name of a tool that a call may have, where data that waits is
/// limited too.
pub const MAX_NAME: usize = 256;
/// What is said of a thrown value that says nothing itself.
const NOT_AN_ERROR: &str = "a non-Error value was thrown";
/// How often the worker wakes while waiting for a reply, to notice time and
/// cancellation.
const TICK: Duration = Duration::from_millis(20);
/// The most characters of text and image data one program may output, and
/// the most `text`, `image` and `console` calls (FR-28, pi's limits).
pub const OUTPUT_CHARS: usize = 16 * 1024 * 1024;
pub const OUTPUT_ITEMS: usize = 100_000;
/// What a program that passes either output limit fails with.
fn output_limit_message(limits: &Limits) -> String {
    format!(
        "script output exceeded the limit of {} characters or {} text(), image(), and console \
         calls. Print a summary instead, or write large data to a file with a tool.",
        limits.output_chars, limits.output_items
    )
}

/// Hard limits for one program (FR-13).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Limits {
    /// The runtime's memory limit.
    pub memory_bytes: usize,
    /// Running time, not counting time [`Program::paused`] reports.
    pub time: Duration,
    /// Tool calls one program may start; `None` is no cap (the default: a
    /// program that reads every file of a large folder needs more than any
    /// fixed number, and time and memory still bound it).
    pub max_calls: Option<usize>,
    /// The most a program's `timeout_ms` may set `time` to.
    pub max_time: Option<Duration>,
    /// Running time that is not spent waiting for a tool call.
    pub busy: Option<Duration>,
    /// The most characters of arguments in calls that have no reply yet.
    pub waiting_chars: Option<usize>,
    pub output_chars: usize,
    pub output_items: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_bytes: 64 * 1024 * 1024,
            time: Duration::from_secs(10 * 60),
            max_calls: None,
            max_time: None,
            busy: None,
            waiting_chars: None,
            output_chars: OUTPUT_CHARS,
            output_items: OUTPUT_ITEMS,
        }
    }
}

impl Limits {
    /// The limits of the keelgate build, where a program runs next to those of
    /// other people (docs/features/keelgate-build/spec.md, FR-16).
    pub fn keelgate() -> Self {
        Self {
            max_calls: Some(500),
            max_time: Some(Duration::from_secs(30 * 60)),
            busy: Some(Duration::from_secs(30)),
            waiting_chars: Some(8 * 1024 * 1024),
            output_chars: 4 * 1024 * 1024,
            output_items: 10_000,
            ..Self::default()
        }
    }
}

/// One tool call a program started.
#[derive(Debug)]
pub struct Call {
    pub id: u64,
    pub name: String,
    pub args: Json,
    /// Where the reply goes: the call's id and its outcome.
    pub reply: mpsc::Sender<(u64, Reply)>,
}

/// A call's outcome: a JSON value for the program (the bridge's shape), or an
/// error message the call's promise rejects with.
pub type Reply = Result<Json, String>;

/// Which limit stopped a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Limit {
    Time,
    /// Too much computing between the tool calls.
    Busy,
    Memory,
    Calls,
    Cancelled,
    /// FR-28: too much output.
    Output,
}

impl Limit {
    pub fn message(self, limits: &Limits) -> String {
        match self {
            Limit::Time if limits.time.subsec_millis() != 0 || limits.time.as_secs() == 0 => {
                format!(
                    "The program ran out of time ({} ms limit).",
                    limits.time.as_millis()
                )
            }
            Limit::Time => format!(
                "The program ran out of time ({} s limit).",
                limits.time.as_secs()
            ),
            Limit::Busy => format!(
                "The program computed for too long ({} s limit, without the time of its tool calls).",
                limits.busy.unwrap_or_default().as_secs()
            ),
            Limit::Output => output_limit_message(limits),
            Limit::Memory => format!(
                "The program ran out of memory ({} MB limit).",
                limits.memory_bytes / (1024 * 1024)
            ),
            Limit::Calls => format!(
                "The program reached the limit of {} tool calls.",
                limits.max_calls.unwrap_or(usize::MAX)
            ),
            Limit::Cancelled => "The program was stopped.".into(),
        }
    }
}

/// One piece of a program's output, in the order it was made (FR-28).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Item {
    /// `text(value)`.
    Text(String),
    /// `image(value)`: base64 data and its type.
    Image { data: String, mime_type: String },
    /// A `console` line; `error` for `console.warn` / `console.error`.
    Console { error: bool, line: String },
}

/// What a program produced.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Outcome {
    /// The value of the last expression, as JSON (`None` for `undefined`).
    pub value: Option<Json>,
    /// Its output, in order (FR-28).
    pub items: Vec<Item>,
    /// It called `exit()`.
    pub exited: bool,
    /// `store()` writes in order: the key and the value's JSON, `None` to
    /// delete (FR-31). The engine saves them when the run succeeds.
    pub store_writes: Vec<(String, Option<String>)>,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
    /// Why it failed, with its line when known.
    pub error: Option<ProgramError>,
    /// Tool calls it started.
    pub calls: usize,
    /// The limit that stopped it, if one did.
    pub limit: Option<Limit>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramError {
    pub message: String,
    pub line: Option<u32>,
}

/// A program and what it may use.
pub struct Program<'a> {
    pub code: &'a str,
    /// JavaScript run before the program, defining its API on top of the
    /// host functions (`__evo_call`, `__evo_log`).
    pub prelude: &'a str,
    pub limits: Limits,
    pub cancel: CancellationToken,
    /// Time the program spent waiting on the person (approval prompts), which
    /// does not count toward [`Limits::time`] (FR-11).
    pub paused: Arc<dyn Fn() -> Duration + Send + Sync>,
    /// Where tool calls go.
    pub calls: tokio::sync::mpsc::UnboundedSender<Call>,
}

/// A call without a reply: how to settle its promise, and its arguments' size.
type Pending = (
    Persistent<Function<'static>>,
    Persistent<Function<'static>>,
    usize,
);

/// Shared between the worker loop and the host functions.
struct Shared {
    next_id: u64,
    calls: usize,
    pending: HashMap<u64, Pending>,
    /// Characters of arguments in the pending calls.
    waiting: usize,
    items: Vec<Item>,
    store_writes: Vec<(String, Option<String>)>,
    /// Characters of text and image data output so far.
    chars: usize,
    stdout: Vec<String>,
    stderr: Vec<String>,
    limit: Option<Limit>,
}

/// Why a program must end now, whatever it catches: the interrupt handler
/// sees it and stops the interpreter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Halt {
    Exit,
    /// It reached a limit that it could catch the error of.
    Limit,
}

/// Run `program` to completion. Blocking.
pub fn run(program: Program<'_>) -> Outcome {
    let runtime = match Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => return failed(format!("Could not start the interpreter: {error}")),
    };
    runtime.set_memory_limit(program.limits.memory_bytes);
    runtime.set_max_stack_size(1024 * 1024);
    let started = Instant::now();
    let interrupt = Rc::new(RefCell::new(None::<Limit>));
    let halt = Rc::new(Cell::new(None::<Halt>));
    // Time spent waiting for replies.
    let waited = Rc::new(Cell::new(Duration::ZERO));
    {
        let cancel = program.cancel.clone();
        let paused = program.paused.clone();
        let time = program.limits.time;
        let interrupt = interrupt.clone();
        let halt = halt.clone();
        let (busy, waited) = (program.limits.busy, waited.clone());
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if halt.get().is_some() {
                return true;
            }
            let computed = || started.elapsed().saturating_sub(waited.get());
            let hit = over_limits(&cancel, paused.as_ref(), time, started)
                .or_else(|| busy.filter(|busy| computed() > *busy).map(|_| Limit::Busy));
            if let Some(limit) = hit {
                interrupt.borrow_mut().get_or_insert(limit);
            }
            hit.is_some()
        })));
    }
    let context = match Context::full(&runtime) {
        Ok(context) => context,
        Err(error) => return failed(format!("Could not start the interpreter: {error}")),
    };
    let (reply_tx, reply_rx) = mpsc::channel::<(u64, Reply)>();
    let shared = Rc::new(RefCell::new(Shared {
        next_id: 1,
        calls: 0,
        pending: HashMap::new(),
        waiting: 0,
        items: Vec::new(),
        store_writes: Vec::new(),
        chars: 0,
        stdout: Vec::new(),
        stderr: Vec::new(),
        limit: None,
    }));

    let mut outcome = context.with(|ctx| {
        if let Err(error) = install_host(&ctx, &shared, &halt, &program, reply_tx) {
            return failed(format!("Could not start the interpreter: {error}"));
        }
        let mut prelude_options = EvalOptions::default();
        prelude_options.filename = Some("prelude.js".into());
        if let Err(error) = ctx
            .eval_with_options::<(), _>(program.prelude, prelude_options)
            .catch(&ctx)
        {
            return failed(format!("The code tool's prelude failed: {error}"));
        }
        let compile = |code: &str| {
            let mut options = EvalOptions::default();
            options.promise = true;
            options.filename = Some(FILE.into());
            ctx.eval_with_options::<Promise, _>(code, options)
                .catch(&ctx)
        };
        let promise: Promise = match compile(program.code) {
            Ok(promise) => promise,
            Err(error) => {
                // A program may `return` its result at the top level: run it
                // as the body of an async function, on the same lines, so its
                // returned value is the result (docs/features/code-mode/spec.md, FR-8).
                let outcome = error_outcome(&ctx, error);
                let top_level_return = outcome
                    .error
                    .as_ref()
                    .is_some_and(|e| e.message.contains("return not in a function"));
                if !top_level_return {
                    return outcome;
                }
                match compile(&format!("await (async () => {{{}\n}})()", program.code)) {
                    Ok(promise) => promise,
                    Err(error) => return error_outcome(&ctx, error),
                }
            }
        };
        drive(
            &ctx, &promise, &shared, &halt, &program, &reply_rx, &interrupt, started, &waited,
        )
    });

    // Without room for an error QuickJS throws `null`.
    let used = u64::try_from(runtime.memory_usage().malloc_size).unwrap_or_default();
    let full = used >= program.limits.memory_bytes as u64 / 10 * 9;
    // Persistent handles must go before the runtime does.
    let mut state = shared.borrow_mut();
    state.pending.clear();
    outcome.items = std::mem::take(&mut state.items);
    outcome.store_writes = std::mem::take(&mut state.store_writes);
    outcome.stdout = std::mem::take(&mut state.stdout);
    outcome.stderr = std::mem::take(&mut state.stderr);
    outcome.calls = state.calls;
    if halt.get() == Some(Halt::Exit) {
        // `exit()` ends the program successfully, with what it output so far.
        outcome.exited = true;
        outcome.error = None;
        outcome.value = None;
        return outcome;
    }
    // The value is output too, so it counts toward the limits.
    let value_chars = outcome.value.as_ref().map_or(0, |value| match value {
        Json::String(text) => text.chars().count(),
        other => other.to_string().len(),
    });
    if outcome.value.is_some()
        && (state.chars + value_chars > program.limits.output_chars
            || state.items.len() >= program.limits.output_items)
    {
        state.limit.get_or_insert(Limit::Output);
    }
    let limit = interrupt.borrow().or(state.limit).or_else(|| {
        outcome
            .error
            .as_ref()
            .filter(|e| e.message.contains("out of memory") || e.message == NOT_AN_ERROR && full)
            .map(|_| Limit::Memory)
    });
    if let Some(limit) = limit {
        outcome.limit = Some(limit);
        let message = limit.message(&program.limits);
        // An interrupt for time or a stop has no reliable line (QuickJS
        // reports where the function began), so none is given.
        let line = match limit {
            Limit::Time | Limit::Busy | Limit::Cancelled => None,
            _ => outcome.error.as_ref().and_then(|e| e.line),
        };
        outcome.error = Some(ProgramError { line, message });
        outcome.value = None;
    }
    outcome
}

/// Cancelled, or out of running time (paused time excluded).
fn over_limits(
    cancel: &CancellationToken,
    paused: &(dyn Fn() -> Duration + Send + Sync),
    time: Duration,
    started: Instant,
) -> Option<Limit> {
    if cancel.is_cancelled() {
        Some(Limit::Cancelled)
    } else if started.elapsed().saturating_sub(paused()) > time {
        Some(Limit::Time)
    } else {
        None
    }
}

fn over(program: &Program<'_>, started: Instant) -> Option<Limit> {
    over_limits(
        &program.cancel,
        program.paused.as_ref(),
        program.limits.time,
        started,
    )
}

fn failed(message: String) -> Outcome {
    Outcome {
        error: Some(ProgramError {
            message,
            line: None,
        }),
        ..Default::default()
    }
}

/// Refuse anything more from a program that has ended (FR-28).
fn halted(ctx: &Ctx<'_>, halt: &Cell<Option<Halt>>, too_much: &str) -> rquickjs::Result<()> {
    match halt.get() {
        None => Ok(()),
        Some(Halt::Exit) => Err(Exception::throw_message(ctx, "the program has exited")),
        Some(Halt::Limit) => Err(Exception::throw_range(ctx, too_much)),
    }
}

/// `__evo_call(name, argsJson) -> Promise<replyJson>`,
/// `__evo_log(kind, text)` (1 console, 2 console errors, 3 `text()`, 4
/// `image()` as `{data, mimeType}` JSON) and `__evo_exit()`: the only host
/// functions a program has.
fn install_host<'js>(
    ctx: &Ctx<'js>,
    shared: &Rc<RefCell<Shared>>,
    halt: &Rc<Cell<Option<Halt>>>,
    program: &Program<'_>,
    reply_tx: mpsc::Sender<(u64, Reply)>,
) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    let call_shared = shared.clone();
    let call_halt = halt.clone();
    let calls = program.calls.clone();
    let max_calls = program.limits.max_calls;
    let max_waiting = program.limits.waiting_chars;
    let too_much = output_limit_message(&program.limits);
    let call_too_much = too_much.clone();
    let call = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, name: String, args: String| -> rquickjs::Result<Promise<'js>> {
            halted(&ctx, &call_halt, &call_too_much)?;
            let size = args.len();
            if max_waiting.is_some() && name.len() > MAX_NAME {
                return Err(Exception::throw_type(&ctx, "the tool's name is too long"));
            }
            if max_waiting.is_some_and(|max| call_shared.borrow().waiting + size > max) {
                return Err(Exception::throw_range(
                    &ctx,
                    "too much data in tool calls that are not finished: await some of them first",
                ));
            }
            let args: Json = serde_json::from_str(&args)
                .map_err(|e| Exception::throw_type(&ctx, &format!("arguments: {e}")))?;
            let mut state = call_shared.borrow_mut();
            if let Some(max_calls) = max_calls.filter(|max| state.calls >= *max) {
                state.limit.get_or_insert(Limit::Calls);
                call_halt.set(Some(Halt::Limit));
                return Err(Exception::throw_range(
                    &ctx,
                    &format!("The program reached the limit of {max_calls} tool calls."),
                ));
            }
            state.calls += 1;
            let id = state.next_id;
            state.next_id += 1;
            let (promise, resolve, reject) = ctx.promise()?;
            state.pending.insert(
                id,
                (
                    Persistent::save(&ctx, resolve),
                    Persistent::save(&ctx, reject),
                    size,
                ),
            );
            state.waiting += size;
            let sent = calls.send(Call {
                id,
                name,
                args,
                reply: reply_tx.clone(),
            });
            if sent.is_err() {
                state.pending.remove(&id);
                state.waiting -= size;
                return Err(Exception::throw_internal(&ctx, "the code tool has stopped"));
            }
            Ok(promise)
        },
    )?;
    globals.set("__evo_call", call)?;
    let log_shared = shared.clone();
    let log_halt = halt.clone();
    let (max_chars, max_items) = (program.limits.output_chars, program.limits.output_items);
    let log = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, kind: i32, text: String| -> rquickjs::Result<()> {
            halted(&ctx, &log_halt, &too_much)?;
            if kind == 5 {
                // A `store()` write: `[key, json | null]`, not output.
                let write: (String, Option<String>) = serde_json::from_str(&text)
                    .map_err(|e| Exception::throw_type(&ctx, &format!("store: {e}")))?;
                log_shared.borrow_mut().store_writes.push(write);
                return Ok(());
            }
            let item = match kind {
                3 => Item::Text(text),
                4 => {
                    let block: Json = serde_json::from_str(&text)
                        .map_err(|e| Exception::throw_type(&ctx, &format!("image: {e}")))?;
                    Item::Image {
                        data: block["data"].as_str().unwrap_or_default().to_owned(),
                        mime_type: block["mimeType"].as_str().unwrap_or_default().to_owned(),
                    }
                }
                _ => Item::Console {
                    error: kind == 2,
                    line: text,
                },
            };
            let size = match &item {
                Item::Text(text) | Item::Console { line: text, .. } => text.chars().count(),
                Item::Image { data, .. } => data.len(),
            };
            let mut state = log_shared.borrow_mut();
            if state.chars + size > max_chars || state.items.len() >= max_items {
                state.limit.get_or_insert(Limit::Output);
                log_halt.set(Some(Halt::Limit));
                return Err(Exception::throw_range(&ctx, &too_much));
            }
            state.chars += size;
            if let Item::Console { error, line } = &item {
                if *error {
                    state.stderr.push(line.clone());
                } else {
                    state.stdout.push(line.clone());
                }
            }
            state.items.push(item);
            Ok(())
        },
    )?;
    globals.set("__evo_log", log)?;
    let exit_halt = halt.clone();
    let exit = Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<()> {
        exit_halt.set(Some(Halt::Exit));
        Err(Exception::throw_message(&ctx, "the program has exited"))
    })?;
    globals.set("__evo_exit", exit)?;
    Ok(())
}

/// Run jobs and settle replies until `promise` settles, the program can no
/// longer progress, or a limit stops it.
#[allow(clippy::too_many_arguments)]
fn drive<'js>(
    ctx: &Ctx<'js>,
    promise: &Promise<'js>,
    shared: &Rc<RefCell<Shared>>,
    halt: &Cell<Option<Halt>>,
    program: &Program<'_>,
    replies: &mpsc::Receiver<(u64, Reply)>,
    interrupt: &Rc<RefCell<Option<Limit>>>,
    started: Instant,
    waited: &Cell<Duration>,
) -> Outcome {
    loop {
        while ctx.execute_pending_job() {}
        if halt.get().is_some() {
            // `exit()` or the output limit: what the program does after does
            // not count (FR-28).
            let thrown = match promise.result::<Value>() {
                Some(Err(_)) => thrown_outcome(ctx, ctx.catch()),
                _ => Outcome::default(),
            };
            return thrown;
        }
        match promise.result::<Value>() {
            Some(Ok(completion)) => return value_outcome(ctx, completion),
            Some(Err(_)) => {
                let thrown = ctx.catch();
                return thrown_outcome(ctx, thrown);
            }
            None => {}
        }
        if interrupt.borrow().is_some() {
            return Outcome::default();
        }
        if shared.borrow().pending.is_empty() {
            return failed(
                "The program is waiting for a promise that nothing will settle \
                 (no tool call is running)."
                    .into(),
            );
        }
        let from = Instant::now();
        let reply = replies.recv_timeout(TICK);
        waited.set(waited.get() + from.elapsed());
        let reply = match reply {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Let the interrupt handler see time and cancellation even
                // while no JavaScript runs.
                if let Some(limit) = over(program, started) {
                    interrupt.borrow_mut().get_or_insert(limit);
                    return Outcome::default();
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return failed("The code tool stopped before the program finished.".into())
            }
        };
        let (id, reply) = reply;
        let handles = {
            let mut state = shared.borrow_mut();
            let handles = state.pending.remove(&id);
            state.waiting -= handles.as_ref().map_or(0, |(_, _, size)| *size);
            handles
        };
        let Some((resolve, reject, _)) = handles else {
            continue;
        };
        let settled = match reply {
            Ok(value) => resolve
                .restore(ctx)
                .and_then(|f| f.call::<_, ()>((value.to_string(),))),
            Err(message) => reject.restore(ctx).and_then(|f| {
                let error = Exception::from_message(ctx.clone(), &message)?;
                f.call::<_, ()>((error,))
            }),
        };
        if settled.is_err() {
            let _ = ctx.catch();
        }
    }
}

/// The completion object of an async eval is `{ value }`.
fn value_outcome<'js>(ctx: &Ctx<'js>, completion: Value<'js>) -> Outcome {
    let value = completion
        .as_object()
        .and_then(|o| o.get::<_, Value>("value").ok())
        .unwrap_or(completion);
    Outcome {
        value: to_json(ctx, value),
        ..Default::default()
    }
}

/// A value as JSON: strings as they are, `undefined` and functions as none.
pub(crate) fn to_json<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> Option<Json> {
    if value.is_undefined() {
        return None;
    }
    if let Some(text) = value.as_string() {
        return text.to_string().ok().map(Json::String);
    }
    match ctx.json_stringify(value).catch(ctx) {
        Ok(Some(text)) => text
            .to_string()
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok()),
        Ok(None) => None,
        Err(error) => Some(Json::String(format!("[value could not be shown: {error}]"))),
    }
}

fn error_outcome<'js>(ctx: &Ctx<'js>, error: CaughtError<'js>) -> Outcome {
    match error {
        CaughtError::Exception(exception) => thrown_outcome(ctx, exception.into_value()),
        CaughtError::Value(value) => thrown_outcome(ctx, value),
        CaughtError::Error(error) => failed(error.to_string()),
    }
}

/// What a thrown value says, and the line of the program it came from.
fn thrown_outcome<'js>(_ctx: &Ctx<'js>, thrown: Value<'js>) -> Outcome {
    let (message, stack) = match thrown.as_exception() {
        Some(exception) => {
            let name = exception
                .get::<_, String>("name")
                .unwrap_or_else(|_| "Error".into());
            let message = exception.message().unwrap_or_default();
            (
                if message.is_empty() {
                    name
                } else {
                    format!("{name}: {message}")
                },
                exception.stack(),
            )
        }
        None => (
            thrown
                .as_string()
                .and_then(|s| s.to_string().ok())
                .or_else(|| thrown.as_number().map(|n| n.to_string()))
                .unwrap_or_else(|| NOT_AN_ERROR.into()),
            None,
        ),
    };
    Outcome {
        error: Some(ProgramError {
            line: stack.as_deref().and_then(line_in_program),
            message,
        }),
        ..Default::default()
    }
}

/// The first `code.js:LINE` in a stack.
fn line_in_program(stack: &str) -> Option<u32> {
    let at = stack.find(&format!("{FILE}:"))? + FILE.len() + 1;
    stack[at..]
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
