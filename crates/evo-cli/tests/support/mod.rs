//! A scripted model on 127.0.0.1 and an agent folder of its own, so tests
//! drive the real `evo` binary without a provider or the person's data.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// The program under test: `evo`, or `evo-keelgate` in the build that has it.
#[cfg(feature = "full")]
pub const PROGRAM: &str = env!("CARGO_BIN_EXE_evo");
#[cfg(not(feature = "full"))]
pub const PROGRAM: &str = env!("CARGO_BIN_EXE_evo-keelgate");

pub struct World {
    pub dir: tempfile::TempDir,
    requests: Arc<Mutex<Vec<Value>>>,
    /// The scripted model's address, as a base URL.
    pub url: String,
}

/// What the model does with the person's last message.
fn script(request: &Value) -> Value {
    let last = request["messages"].as_array().unwrap().last().unwrap();
    let text = match &last["content"] {
        Value::String(text) => text.clone(),
        blocks => blocks
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    let tool = |name: &str, args: Value| {
        json!({"tool_calls": [{"index": 0, "id": "c1", "type": "function",
            "function": {"name": name, "arguments": args.to_string()}}]})
    };
    let forever = request["messages"].to_string().contains("delegate forever");
    if text.contains("<background-agents-done>") && !forever {
        return json!({ "content": "I read the report" });
    }
    if last["role"] == "tool" {
        return json!({ "content": format!("tool said: {text}") });
    }
    // `call <tool> <arguments>`
    if let Some((name, args)) = text.strip_prefix("call ").and_then(|c| c.split_once(' ')) {
        tool(name, serde_json::from_str(args).unwrap())
    } else if let Some(command) = text.strip_prefix("run: ") {
        tool("bash", json!({ "command": command }))
    } else if let Some(kind) = text
        .strip_prefix("delegate ")
        .or(forever.then_some("forever"))
    {
        tool(
            "agent",
            json!({"description": "Look around", "prompt": "child: read the notes",
                "agentType": "explore", "background": kind != "now"}),
        )
    } else if let Some(command) = text.strip_prefix("child runs: ") {
        tool(
            "agent",
            json!({"description": "Run it", "prompt": format!("child, run: {command}")}),
        )
    } else if let Some(command) = text.strip_prefix("child apart runs: ") {
        tool(
            "agent",
            json!({"description": "Run it", "prompt": format!("child, run: {command}"),
                "isolation": "worktree"}),
        )
    } else if let Some((_, command)) = text.split_once("child, run: ") {
        // The engine can put its own words around a child's task.
        tool("bash", json!({ "command": command.lines().next() }))
    } else if let Some((_, call)) = text.split_once("child, call ") {
        let (name, args) = call.lines().next().unwrap().split_once(' ').unwrap();
        tool(name, serde_json::from_str(args).unwrap())
    } else if text.contains("child: read the notes") {
        std::thread::sleep(Duration::from_secs(2));
        tool("read", json!({"path": "notes.txt"}))
    } else if text.contains("write the file") {
        tool("write", json!({"path": "made.txt", "content": "hi"}))
    } else if text.contains("read the secret") {
        tool("read", json!({"path": ".env"}))
    } else if text.contains("ask me twice") {
        let options = json!([{"label": "SQLite"}, {"label": "Postgres"}]);
        tool(
            "ask_user",
            json!({"questions": [{"question": "First?", "options": options},
                {"question": "Second?", "options": options}]}),
        )
    } else if text.contains("ask me") {
        tool(
            "ask_user",
            json!({"questions": [{"question": "Which database?",
                "options": [{"label": "SQLite"}, {"label": "Postgres"}]}]}),
        )
    } else if text.contains("escape codes") {
        json!({"content": "red \u{1b}[31mtext\u{7} end"})
    } else if text.contains("wait") {
        std::thread::sleep(Duration::from_secs(60));
        json!({"content": "late"})
    } else {
        json!({ "content": format!("you said: {text}") })
    }
}

/// A request of any of the three APIs with its messages as Chat Completions
/// has them, and the `path` it came to.
fn as_chat(mut request: Value, path: &str) -> Value {
    let list = match path.ends_with("/responses") {
        true => request["input"].take(),
        false => request["messages"].take(),
    };
    let mut messages = Vec::new();
    for item in list.as_array().into_iter().flatten() {
        if item["type"] == "function_call_output" {
            messages.push(json!({"role": "tool", "content": item["output"]}));
            continue;
        }
        // Messages has the results of tools inside a message of the person.
        let blocks = item["content"].as_array();
        let results = blocks.into_iter().flatten();
        let results: Vec<_> = results.filter(|b| b["type"] == "tool_result").collect();
        match results.is_empty() {
            true => messages.push(item.clone()),
            false => messages.extend(
                results
                    .iter()
                    .map(|result| json!({"role": "tool", "content": result["content"]})),
            ),
        }
    }
    request["messages"] = json!(messages);
    request["path"] = json!(path);
    request
}

/// The call in a `delta` of [`script`]: its name and its arguments as text.
fn call_of(delta: &Value) -> Option<(&str, &str)> {
    let function = &delta["tool_calls"][0]["function"];
    Some((function["name"].as_str()?, function["arguments"].as_str()?))
}

/// `delta` in the events of Anthropic's Messages API.
fn messages_events(delta: &Value) -> Vec<Value> {
    let (block, piece, stop) = match call_of(delta) {
        Some((name, arguments)) => (
            json!({"type": "tool_use", "id": "c1", "name": name, "input": {}}),
            json!({"type": "input_json_delta", "partial_json": arguments}),
            "tool_use",
        ),
        None => (
            json!({"type": "text", "text": ""}),
            json!({"type": "text_delta", "text": delta["content"]}),
            "end_turn",
        ),
    };
    vec![
        json!({"type": "message_start", "message": {"id": "x", "type": "message",
            "role": "assistant", "content": [], "model": "m",
            "usage": {"input_tokens": 10, "output_tokens": 0}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": block}),
        json!({"type": "content_block_delta", "index": 0, "delta": piece}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "delta": {"stop_reason": stop},
            "usage": {"output_tokens": 2}}),
        json!({"type": "message_stop"}),
    ]
}

/// `delta` in the events of OpenAI's Responses API.
fn responses_events(delta: &Value, id: &str) -> Vec<Value> {
    let item = match call_of(delta) {
        Some((name, arguments)) => json!({"type": "function_call", "id": format!("fc_{id}"),
            "call_id": id, "name": name, "arguments": arguments, "status": "completed"}),
        None => json!({"type": "message", "id": format!("msg_{id}"), "role": "assistant",
            "status": "completed", "content": [
                {"type": "output_text", "text": delta["content"], "annotations": []}]}),
    };
    let mut started = item.clone();
    let piece = match call_of(delta) {
        Some((_, arguments)) => {
            started["arguments"] = json!("");
            json!({"type": "response.function_call_arguments.delta", "output_index": 0,
                "item_id": item["id"], "delta": arguments})
        }
        None => {
            started["content"] = json!([]);
            json!({"type": "response.output_text.delta", "output_index": 0,
                "content_index": 0, "item_id": item["id"], "delta": delta["content"]})
        }
    };
    vec![
        json!({"type": "response.created", "response": {"id": "x", "status": "in_progress"}}),
        json!({"type": "response.output_item.added", "output_index": 0, "item": started}),
        piece,
        json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
        json!({"type": "response.completed", "response": {"id": "x", "status": "completed",
            "output": [item],
            "usage": {"input_tokens": 10, "output_tokens": 2, "total_tokens": 12}}}),
    ]
}

/// End a reply. Closing at once can reset the connection on Windows, and the
/// client then loses a reply it has not read yet: wait until it hangs up.
pub fn hang_up(mut stream: TcpStream) {
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = std::io::copy(&mut stream, &mut std::io::sink());
}

fn answer(mut stream: TcpStream, requests: &Mutex<Vec<Value>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut length = 0;
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        head.push_str(&line);
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        if line == "\r\n" {
            break;
        }
    }
    if head.starts_with("GET ") {
        // The list of models, for the one good key.
        let (status, body) = if head.contains("Bearer good-key\r\n") {
            (
                "200 OK",
                r#"{"data":[{"id":"deepseek-chat","object":"model"}]}"#,
            )
        } else {
            ("401 Unauthorized", r#"{"error":{"message":"bad key"}}"#)
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        hang_up(stream);
        return;
    }
    let mut body = vec![0; length];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let Ok(request) = serde_json::from_slice::<Value>(&body) else {
        return;
    };
    let path = head.split(' ').nth(1).unwrap_or_default().to_string();
    let request = as_chat(request, &path);
    let last = request["messages"].as_array().and_then(|all| all.last());
    let last = last.map(Value::to_string).unwrap_or_default();
    let too_long = {
        let mut requests = requests.lock().unwrap();
        // Refused once: the engine makes the conversation shorter and asks again.
        let refused = |earlier: &Value| earlier.to_string().contains("too long once");
        let too_long = last.contains("too long once") && !requests.iter().any(refused);
        requests.push(request.clone());
        too_long
    };
    if too_long {
        let body = r#"{"error":{"message":"prompt is too long: 9 tokens > 8 maximum"}}"#;
        let _ = write!(
            stream,
            "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        hang_up(stream);
        return;
    }
    // Models whose usage is used up: `spent` always, `tired` after its first
    // step, `busy` as one that only has too much to do.
    let model = request["model"].as_str().unwrap_or_default();
    // A provider that refuses for good.
    if model == "denied" || last.contains("deny this") {
        let body = r#"{"error":{"message":"budget exceeded: the run's limit is 2 USD"}}"#;
        let _ = write!(
            stream,
            "HTTP/1.1 403 Forbidden\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        hang_up(stream);
        return;
    }
    let mid_task = request["messages"]
        .to_string()
        .contains("\"role\":\"tool\"");
    if model == "spent" || model == "busy" || model == "tired" && mid_task {
        let body = if model == "busy" {
            r#"{"error":{"message":"slow down"}}"#
        } else {
            r#"{"error":{"message":"Weekly usage limit reached. Resets in 2 hours"}}"#
        };
        let _ = write!(
            stream,
            "HTTP/1.1 429 Too Many Requests\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        hang_up(stream);
        return;
    }
    let delta = script(&request);
    let said = delta["content"].as_str().unwrap_or_default();
    let finish = if delta.get("tool_calls").is_some() {
        "tool_calls"
    } else if said.ends_with("answer at length") {
        "length"
    } else if said.ends_with("answer something forbidden") {
        "content_filter"
    } else {
        "stop"
    };
    if path.ends_with("/messages") || path.ends_with("/responses") {
        let events = match path.ends_with("/messages") {
            true => messages_events(&delta),
            false => {
                // Ids of this API are matched over the whole conversation.
                let length = request["messages"].as_array().map_or(0, Vec::len);
                responses_events(&delta, &format!("call_{length}"))
            }
        };
        let events: String = events
            .iter()
            .map(|event| {
                let kind = event["type"].as_str().unwrap();
                format!("event: {kind}\ndata: {event}\n\n")
            })
            .collect();
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{events}"
        );
        hang_up(stream);
        return;
    }
    let first = json!({"id": "x", "choices": [{"index": 0, "delta": delta}]});
    let last = json!({"id": "x", "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12}});
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n\
         data: {first}\n\ndata: {last}\n\ndata: [DONE]\n\n"
    );
    hang_up(stream);
}

/// The example server of `evo-mcp`.
pub fn echo_server() -> String {
    let name = format!("echo_server{}", std::env::consts::EXE_SUFFIX);
    let path = PathBuf::from(PROGRAM).with_file_name("examples").join(name);
    let build = "run `cargo build -p evo-mcp --example echo_server` first";
    assert!(path.exists(), "{build}");
    path.to_str().unwrap().to_string()
}

impl World {
    /// An agent folder whose only provider is the scripted model.
    pub fn new() -> Self {
        let mut world = Self::without_model();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        world.url = format!("http://127.0.0.1:{port}/v1");
        let requests = world.requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let requests = requests.clone();
                std::thread::spawn(move || answer(stream, &requests));
            }
        });
        let models = json!({"providers": {"fake": {
            "baseUrl": world.url,
            "api": "openai-completions", "apiKey": "k",
            "models": [{"id": "m1", "name": "M1", "contextWindow": 100000, "maxTokens": 1000}]}}});
        std::fs::write(world.agent().join("models.json"), models.to_string()).unwrap();
        world
    }

    /// Like [`World::new`], with models whose usage is used up as well.
    pub fn with_limits() -> Self {
        let world = Self::new();
        let models: Vec<Value> = ["m1", "m2", "spent", "tired", "busy", "denied"]
            .iter()
            .map(|id| json!({"id": id, "name": id, "contextWindow": 100000, "maxTokens": 1000}))
            .collect();
        let models = json!({"providers": {"fake": {"baseUrl": world.url,
            "api": "openai-completions", "apiKey": "k", "models": models}}});
        std::fs::write(world.agent().join("models.json"), models.to_string()).unwrap();
        let quick = json!({"retry": {"baseDelayMs": 20, "maxRetries": 4}});
        std::fs::write(world.agent().join("settings.json"), quick.to_string()).unwrap();
        world
    }

    pub fn without_model() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("agent")).unwrap();
        std::fs::create_dir(dir.path().join("work")).unwrap();
        World {
            dir,
            requests: Arc::default(),
            url: String::new(),
        }
    }

    pub fn agent(&self) -> PathBuf {
        self.dir.path().join("agent")
    }

    pub fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    /// `program` in the work folder, away from the person's data and keys.
    pub fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(self.work())
            .env("EVO_CODING_AGENT_DIR", self.agent())
            .env_remove("EVO_CODING_AGENT_SESSION_DIR")
            .env_remove("CLICOLOR_FORCE")
            // The temporary folder can be inside a repository (a home folder
            // kept in git): turn checkpoints would then read all of it.
            .env("GIT_CEILING_DIRECTORIES", self.dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, _) in std::env::vars() {
            if name.ends_with("_API_KEY") || name.ends_with("_AUTH_TOKEN") {
                command.env_remove(name);
            }
        }
        command
    }

    pub fn evo(&self, args: &[&str]) -> Command {
        let mut command = self.command(Path::new(PROGRAM));
        command.args(args);
        command
    }

    pub fn run(&self, args: &[&str]) -> Done {
        Done::of(self.evo(args).output().unwrap())
    }

    /// Run with `input` as standard input, closed after it.
    pub fn run_with(&self, args: &[&str], input: &[u8]) -> Done {
        let mut child = self.evo(args).stdin(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        Done::of(child.wait_with_output().unwrap())
    }

    /// Make the work folder a repository with one commit.
    pub fn commit_work(&self) {
        std::fs::write(self.work().join("a.txt"), "one\n").unwrap();
        self.git(&["init", "-q"]);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "first"]);
    }

    pub fn git(&self, args: &[&str]) -> String {
        let output = self
            .command(Path::new("git"))
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Put `settings` in the app's database.
    pub fn save_setting(&self, key: &str, value: Value) {
        let connection = evo_store::open_at(&self.agent().join("evo.db")).unwrap();
        evo_store::settings::set(&connection, key, &value).unwrap();
    }
}

#[derive(Debug)]
pub struct Done {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

impl Done {
    pub fn of(output: Output) -> Self {
        Done {
            code: output.status.code(),
            out: String::from_utf8(output.stdout).unwrap(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// Standard output as the one JSON value it must be.
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("{e}: {self:?}"))
    }
}

/// A running `evo` whose output can be waited for.
pub struct Live {
    pub child: Child,
    seen: Arc<Mutex<String>>,
}

impl Live {
    pub fn start(mut command: Command) -> Self {
        let mut child = command.stdin(Stdio::piped()).spawn().unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let pipes: [Box<dyn Read + Send>; 2] = [
            Box::new(child.stdout.take().unwrap()),
            Box::new(child.stderr.take().unwrap()),
        ];
        for mut pipe in pipes {
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut buffer = [0; 4096];
                while let Ok(n @ 1..) = pipe.read(&mut buffer) {
                    seen.lock()
                        .unwrap()
                        .push_str(&String::from_utf8_lossy(&buffer[..n]));
                }
            });
        }
        Live { child, seen }
    }

    pub fn text(&self) -> String {
        self.seen.lock().unwrap().clone()
    }

    pub fn wait_for(&self, needle: &str) -> String {
        until(needle, || self.text().contains(needle), || self.text());
        self.text()
    }

    pub fn say(&mut self, line: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
    }

    /// The engine's process id, from the `EVO_CLI_DEBUG` line.
    pub fn engine_pid(&self) -> u32 {
        let text = self.wait_for("engine process ");
        until(
            "the whole id",
            || self.text().contains('\n'),
            || self.text(),
        );
        let rest = text.split("engine process ").nth(1).unwrap();
        rest.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap()
    }

    pub fn exit_code(&mut self) -> Option<i32> {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            assert!(Instant::now() < end, "evo did not end: {}", self.text());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn until(what: &str, mut ready: impl FnMut() -> bool, seen: impl Fn() -> String) {
    let end = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < end, "no {what:?} in: {}", seen());
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn is_running(pid: u32) -> bool {
    if cfg!(windows) {
        let output = Command::new("tasklist")
            .args(["/NH", "/FI", &format!("PID eq {pid}")])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).contains(&pid.to_string())
    } else {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }
}

pub fn end_process(pid: u32) {
    let pid = pid.to_string();
    let mut command = if cfg!(windows) {
        let mut command = Command::new("taskkill");
        command.args(["/F", "/PID", &pid]);
        command
    } else {
        let mut command = Command::new("kill");
        command.args(["-9", &pid]);
        command
    };
    assert!(command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success());
}
