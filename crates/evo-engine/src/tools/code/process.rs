//! The interpreter in a process of its own (docs/features/code-mode/spec.md,
//! docs/features/keelgate-build/spec.md, FR-16, FR-17; ADR 0034).
//!
//! The C code that runs what a model wrote is not in the process that has the
//! keys, and a program can always be ended: some loops inside QuickJS never ask
//! its interrupt handler, and only the end of the process stops them.
//!
//! The programs that start the engine offer this with [`offer`]. Without that,
//! as in this crate's tests, `evo` has the interpreter on a thread.
//!
//! [`run`] is [`runtime::run`] with the same arguments. It starts this program
//! again with an empty environment, which goes straight to [`serve`]: no engine,
//! no async runtime. The two speak JSON lines over the process's own pipes:
//!
//! - to it: a [`Start`], then a [`Said::Reply`] for each call, how long the
//!   program's clock stood still, and that it is to stop;
//! - from it: a [`Told::Call`] for each tool call, then [`Told::Done`].
//!
//! The process gives up what it does not need before it runs the program
//! ([`give_up`]): it can open no file or socket and start no process, and on
//! Linux the kernel refuses it every call but those that memory, time and its
//! pipes take. So a program that breaks out of QuickJS is still nowhere.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Barrier, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::runtime::{self, Call, Limit, Limits, Outcome, Program, ProgramError, MAX_NAME};

/// Set in the environment of the interpreter's process, and nothing else is.
const HALF_ENV: &str = "EVO_CODE_HALF";
/// The longest line taken from the process: a program's whole output.
const MAX_LINE: u64 = if cfg!(feature = "full") { 192 } else { 64 } * 1024 * 1024;
/// What the process may use in all: the interpreter's memory is limited apart.
#[cfg(target_os = "linux")]
const MAX_MEMORY: u64 = if cfg!(feature = "full") { 1024 } else { 512 } * 1024 * 1024;
/// How much longer a call is as JSON than its arguments, at the worst.
const JSON_GROWTH: usize = 8;
/// How often a wait looks for a stop.
const TICK: Duration = Duration::from_millis(20);
/// How much later than the interpreter this side ends a program.
const GRACE: Duration = Duration::from_secs(2);
/// How long it may take to say what the program did until a stop.
const LAST_WORDS: Duration = Duration::from_millis(300);
/// How often it is told that its clock stands still.
const PAUSE_NEWS: Duration = Duration::from_millis(200);

/// Whether this program becomes the interpreter when it is started again.
static OFFERED: AtomicBool = AtomicBool::new(false);

#[derive(Serialize, Deserialize)]
struct Start {
    code: String,
    prelude: String,
    limits: Limits,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Said {
    Reply {
        id: u64,
        reply: runtime::Reply,
    },
    /// Milliseconds that do not count, in all: a person was asked meanwhile.
    Paused(u64),
    Stop,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Told {
    Call { id: u64, name: String, args: Value },
    Done(Outcome),
}

/// The process, which never outlives this.
struct Half(Child);

impl Drop for Half {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn failed(message: impl Into<String>, limit: Option<Limit>) -> Outcome {
    Outcome {
        error: Some(ProgramError {
            message: message.into(),
            line: None,
        }),
        limit,
        ..Default::default()
    }
}

fn stopped_by(limit: Limit, limits: &Limits) -> Outcome {
    failed(limit.message(limits), Some(limit))
}

/// Run `program` to completion in a new process. Blocking.
pub fn run(program: Program<'_>) -> Outcome {
    #[cfg(feature = "full")]
    if !OFFERED.load(Ordering::Relaxed) {
        return runtime::run(program);
    }
    let mut half = match start() {
        Ok(child) => Half(child),
        // Better here than not at all. In the keelgate build it is the other way.
        #[cfg(feature = "full")]
        Err(error) => {
            tracing::warn!("the interpreter's process did not start: {error}");
            return runtime::run(program);
        }
        #[cfg(not(feature = "full"))]
        Err(error) => return failed(format!("Could not start the interpreter: {error}"), None),
    };
    let (Some(mut input), Some(output)) = (half.0.stdin.take(), half.0.stdout.take()) else {
        return failed("Could not start the interpreter: no pipes", None);
    };
    let started = Instant::now();
    let start = Start {
        code: program.code.to_owned(),
        prelude: program.prelude.to_owned(),
        limits: program.limits.clone(),
    };
    // What goes to the process is written by a thread of its own: a write waits
    // for as long as the process does not read.
    let (said_tx, said_rx) = mpsc::channel::<Said>();
    std::thread::spawn(move || {
        if write_line(&mut input, &start).is_err() {
            return;
        }
        for said in said_rx {
            if write_line(&mut input, &said).is_err() {
                return;
            }
        }
    });
    let (reply_tx, reply_rx) = mpsc::channel::<(u64, runtime::Reply)>();
    let waiting = Waiting::default();
    let (answered, answers) = (waiting.clone(), said_tx.clone());
    std::thread::spawn(move || {
        for (id, reply) in reply_rx {
            answered
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            if answers.send(Said::Reply { id, reply }).is_err() {
                return;
            }
        }
    });
    let (done_tx, done_rx) = mpsc::channel::<Option<Outcome>>();
    {
        let calls = program.calls.clone();
        let limits = program.limits.clone();
        std::thread::spawn(move || {
            let _ = done_tx.send(listen(output, &calls, &reply_tx, &waiting, &limits));
        });
    }
    let mut told = (Duration::ZERO, Instant::now());
    let mut stopping: Option<Instant> = None;
    loop {
        match done_rx.recv_timeout(TICK) {
            Ok(Some(outcome)) => return outcome,
            // It ended without a word.
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return ended(&mut half, &program.limits)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if program.cancel.is_cancelled() {
            // What it printed until now is worth a moment, not a wait.
            let since = *stopping.get_or_insert_with(|| {
                let _ = said_tx.send(Said::Stop);
                Instant::now()
            });
            if since.elapsed() > LAST_WORDS {
                return stopped_by(Limit::Cancelled, &program.limits);
            }
        }
        let paused = (program.paused)();
        if paused != told.0 && told.1.elapsed() >= PAUSE_NEWS {
            let _ = said_tx.send(Said::Paused(paused.as_millis() as u64));
            told = (paused, Instant::now());
        }
        let ran = started.elapsed().saturating_sub(paused);
        if ran > program.limits.time + GRACE {
            return stopped_by(Limit::Time, &program.limits);
        }
    }
}

fn start() -> std::io::Result<Child> {
    // Known since the first call: the file may be replaced while this runs.
    static EXE: OnceLock<std::path::PathBuf> = OnceLock::new();
    let exe = match EXE.get() {
        Some(exe) => exe,
        None => {
            let exe = std::env::current_exe()?;
            EXE.get_or_init(|| exe)
        }
    };
    let mut command = Command::new(exe);
    command
        .env_clear()
        .env(HALF_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    command.current_dir("/");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No window, and what Windows itself needs to start a program.
        command.creation_flags(0x0800_0000);
        for name in ["SystemRoot", "windir"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
    }
    command.spawn()
}

/// The sizes of the calls without a reply, by their ids.
type Waiting = Arc<Mutex<HashMap<u64, usize>>>;

/// Pass the calls on until the process says that it is done. The interpreter
/// keeps to the limits itself; `None` when what comes does not, because then it is
/// not the interpreter any more that speaks. Every call is checked by the bridge.
fn listen(
    output: impl Read,
    calls: &tokio::sync::mpsc::UnboundedSender<Call>,
    replies: &mpsc::Sender<(u64, runtime::Reply)>,
    waiting: &Waiting,
    limits: &Limits,
) -> Option<Outcome> {
    let max_calls = limits.max_calls.unwrap_or(usize::MAX);
    let max_waiting = limits.waiting_chars.unwrap_or(usize::MAX);
    let mut output = BufReader::new(output);
    let mut count = 0;
    loop {
        let (told, size) = read_line::<Told>(&mut output)?;
        match told {
            Told::Done(outcome) => return Some(outcome),
            Told::Call { id, name, args } => {
                count += 1;
                let open = {
                    let mut waiting = waiting.lock().unwrap_or_else(|e| e.into_inner());
                    waiting.insert(id, size);
                    waiting.values().sum::<usize>() / JSON_GROWTH
                };
                if count > max_calls || name.len() > MAX_NAME || open > max_waiting {
                    return None;
                }
                let reply = replies.clone();
                calls
                    .send(Call {
                        id,
                        name,
                        args,
                        reply,
                    })
                    .ok()?;
            }
        }
    }
}

/// Why a process that did not say it itself is gone.
fn ended(half: &mut Half, limits: &Limits) -> Outcome {
    // Its output is closed, so it ends now, if it has not.
    let _ = half.0.kill();
    let status = half.0.wait();
    #[cfg(unix)]
    if let Ok(status) = &status {
        use std::os::unix::process::ExitStatusExt;
        if status.signal() == Some(nix::sys::signal::Signal::SIGXCPU as i32) {
            return stopped_by(Limit::Busy, limits);
        }
    }
    let _ = status;
    failed(
        "The interpreter ended unexpectedly. The program may need too much memory.",
        None,
    )
}

fn write_line(to: &mut impl Write, value: &impl Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    to.write_all(&line)?;
    to.flush()
}

/// The next line and its size; `None` at the end, or when it is not what it
/// should be.
fn read_line<T: serde::de::DeserializeOwned>(from: &mut impl BufRead) -> Option<(T, usize)> {
    let mut line = Vec::new();
    from.take(MAX_LINE).read_until(b'\n', &mut line).ok()?;
    let value = line.ends_with(b"\n").then(|| serde_json::from_slice(&line));
    Some((value?.ok()?, line.len()))
}

// ── the process ──────────────────────────────────────────────────────────────

/// For `main`, before all else: the exit code when this process was started to
/// be the interpreter, after its program. Otherwise it will be started again
/// for each program.
pub fn offer() -> Option<i32> {
    if std::env::var_os(HALF_ENV).is_some() {
        return Some(serve());
    }
    OFFERED.store(true, Ordering::Relaxed);
    None
}

/// Be the interpreter for one program; its exit code.
fn serve() -> i32 {
    let mut input = BufReader::new(std::io::stdin());
    let Some((start, _)) = read_line::<Start>(&mut input) else {
        return 1;
    };
    // Every call has the same place for its reply: that of this one program.
    let replies: Arc<OnceLock<mpsc::Sender<(u64, runtime::Reply)>>> = Arc::default();
    let (calls_tx, mut calls_rx) = tokio::sync::mpsc::unbounded_channel::<Call>();
    // A thread needs more of the kernel to start than it may have later.
    let started = Arc::new(Barrier::new(3));
    let writer = {
        let (replies, started) = (replies.clone(), started.clone());
        std::thread::spawn(move || {
            started.wait();
            let mut output = std::io::stdout().lock();
            while let Some(call) = calls_rx.blocking_recv() {
                let _ = replies.set(call.reply);
                let told = Told::Call {
                    id: call.id,
                    name: call.name,
                    args: call.args,
                };
                if write_line(&mut output, &told).is_err() {
                    std::process::exit(1);
                }
            }
        })
    };
    let cancel = tokio_util::sync::CancellationToken::new();
    let paused = Arc::new(AtomicU64::new(0));
    let (reader, stop, pause) = (started.clone(), cancel.clone(), paused.clone());
    std::thread::spawn(move || {
        reader.wait();
        while let Some((said, _)) = read_line::<Said>(&mut input) {
            match said {
                Said::Reply { id, reply } => {
                    if let Some(replies) = replies.get() {
                        let _ = replies.send((id, reply));
                    }
                }
                Said::Paused(millis) => pause.store(millis, Ordering::Relaxed),
                Said::Stop => stop.cancel(),
            }
        }
        // The engine is gone, or it is done with this program.
        std::process::exit(1);
    });
    started.wait();
    if let Err(error) = give_up(&start.limits) {
        // Never run a program with more than it may have.
        drop(calls_tx);
        let _ = writer.join();
        let told = Told::Done(failed(
            format!("Could not start the interpreter: {error}"),
            None,
        ));
        return i32::from(write_line(&mut std::io::stdout().lock(), &told).is_err());
    }
    let outcome = runtime::run(Program {
        code: &start.code,
        prelude: &start.prelude,
        limits: start.limits,
        cancel,
        paused: Arc::new(move || Duration::from_millis(paused.load(Ordering::Relaxed))),
        calls: calls_tx,
    });
    // All calls are out before the end is told.
    if writer.join().is_err() {
        return 1;
    }
    i32::from(write_line(&mut std::io::stdout().lock(), &Told::Done(outcome)).is_err())
}

/// Lower this process's limits, which it cannot raise again. The files it has
/// are its three pipes, and its threads run already.
#[cfg(unix)]
fn give_up(limits: &Limits) -> Result<(), String> {
    use nix::sys::resource::{setrlimit, Resource};
    #[allow(unused_mut)]
    let mut all = vec![
        // No file, socket or pipe can be opened, whatever asks for it.
        (Resource::RLIMIT_NOFILE, 3),
        // Pipes are no files.
        (Resource::RLIMIT_FSIZE, 0),
        (Resource::RLIMIT_CORE, 0),
    ];
    // Not on macOS, where this build is only developed.
    #[cfg(target_os = "linux")]
    all.extend([
        // No process and no thread can be started.
        (Resource::RLIMIT_NPROC, 0),
        (Resource::RLIMIT_AS, MAX_MEMORY),
    ]);
    if let Some(busy) = limits.busy {
        all.push((Resource::RLIMIT_CPU, busy.as_secs() + 5));
    }
    for (what, most) in all {
        // At the first limit of processor time the kernel sends SIGXCPU, which
        // `ended` knows; at the second it only kills.
        let last = most + u64::from(what == Resource::RLIMIT_CPU);
        setrlimit(what, most, last).map_err(|error| format!("{what:?}: {error}"))?;
    }
    #[cfg(target_os = "linux")]
    allow_only_what_it_needs().map_err(|error| format!("seccomp: {error}"))?;
    Ok(())
}

/// A filter of system calls for all threads: everything that is not on the list
/// fails with `EPERM`. No signal, no `ptrace` and no `execve` either, which the
/// limits of a process do not cover.
#[cfg(target_os = "linux")]
fn allow_only_what_it_needs() -> std::io::Result<()> {
    use libc::{sock_filter, sock_fprog};

    const ALLOWED: &[libc::c_long] = &[
        // Its pipes, which are open.
        libc::SYS_read,
        libc::SYS_readv,
        libc::SYS_write,
        libc::SYS_writev,
        libc::SYS_close,
        // Memory.
        libc::SYS_brk,
        libc::SYS_mmap,
        libc::SYS_mremap,
        libc::SYS_munmap,
        libc::SYS_mprotect,
        libc::SYS_madvise,
        // Its threads, which run, and their end.
        libc::SYS_futex,
        libc::SYS_sched_yield,
        libc::SYS_gettid,
        libc::SYS_sigaltstack,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_exit,
        libc::SYS_exit_group,
        // Time and random numbers.
        libc::SYS_clock_gettime,
        libc::SYS_clock_nanosleep,
        libc::SYS_nanosleep,
        libc::SYS_restart_syscall,
        libc::SYS_getrandom,
    ];
    // linux/audit.h: the numbers above are only those of this architecture.
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xC000_00B7;

    let step = |code: u32, k: u32, yes: usize, no: usize| sock_filter {
        code: code as u16,
        jt: yes as u8,
        jf: no as u8,
        k,
    };
    let load = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
    let equals = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
    let answer = libc::BPF_RET | libc::BPF_K;
    // `struct seccomp_data` has the number at 0 and the architecture at 4.
    let mut filter = vec![
        step(load, 4, 0, 0),
        step(equals, ARCH, 1, 0),
        step(answer, libc::SECCOMP_RET_KILL_PROCESS, 0, 0),
        step(load, 0, 0, 0),
    ];
    for (at, number) in ALLOWED.iter().enumerate() {
        // Past the rest of the list and the refusal.
        filter.push(step(equals, *number as u32, ALLOWED.len() - at, 0));
    }
    let refused = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;
    filter.push(step(answer, refused, 0, 0));
    filter.push(step(answer, libc::SECCOMP_RET_ALLOW, 0, 0));
    let program = sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    // SAFETY: plain system calls; the kernel copies `program` and the filter it
    // points to, which live until after the call.
    let done = unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            libc::SECCOMP_FILTER_FLAG_TSYNC,
            &program as *const sock_fprog,
        )
    };
    match done {
        0 => Ok(()),
        // With this flag: the thread that could not take the filter.
        1.. => Err(std::io::Error::other("a thread has another filter")),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Windows has none of these limits for a process that runs already.
#[cfg(not(unix))]
fn give_up(_: &Limits) -> Result<(), String> {
    match cfg!(feature = "full") {
        true => Ok(()),
        false => Err("this build runs programs only on Unix".into()),
    }
}
