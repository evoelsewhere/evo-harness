//! `evo acp` as an editor uses it: JSON-RPC lines over standard input and
//! output (docs/features/acp). Needs the `echo_server` example of `evo-mcp`.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use support::World;

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    incoming: Receiver<Value>,
    seen: Vec<Value>,
    handled_requests: Vec<Value>,
    next_id: u64,
}

impl Client {
    fn start(world: &World, extra_args: &[&str]) -> Self {
        let mut command = world.evo(&["acp"]);
        command.args(extra_args).stderr(Stdio::inherit());
        Self::spawn(command)
    }

    fn spawn(mut command: Command) -> Self {
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, incoming) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let line = line.unwrap();
                let value: Value = serde_json::from_str(&line)
                    .unwrap_or_else(|error| panic!("not JSON: {error}: {line}"));
                assert!(value.is_object(), "not a JSON-RPC object: {line}");
                assert_eq!(value["jsonrpc"], "2.0", "not JSON-RPC 2.0: {line}");
                if send.send(value).is_err() {
                    break;
                }
            }
        });
        Client {
            child,
            stdin: Some(stdin),
            incoming,
            seen: Vec::new(),
            handled_requests: Vec::new(),
            next_id: 1,
        }
    }

    fn send(&mut self, value: Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{value}").unwrap();
        stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn answer(&mut self, id: Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn answer_error(&mut self, id: Value, code: i64, message: &str) {
        self.send(json!({"jsonrpc": "2.0", "id": id,
            "error": {"code": code, "message": message}}));
    }

    fn receive(&mut self, deadline: Instant) -> Value {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let value = self
            .incoming
            .recv_timeout(remaining)
            .unwrap_or_else(|error| {
                panic!(
                    "failed while waiting for ACP: {error}; received: {:#?}",
                    self.seen
                )
            });
        self.seen.push(value.clone());
        value
    }

    fn response_within(&mut self, id: u64, limit: Duration) -> Value {
        if let Some(value) = self
            .seen
            .iter()
            .find(|value| value.get("method").is_none() && value["id"] == id)
        {
            return value.clone();
        }
        let deadline = Instant::now() + limit;
        loop {
            let value = self.receive(deadline);
            if value.get("method").is_none() && value["id"] == id {
                return value;
            }
        }
    }

    fn response(&mut self, id: u64) -> Value {
        self.response_within(id, Duration::from_secs(20))
    }

    fn result(&mut self, id: u64) -> Value {
        let response = self.response(id);
        Self::finish(response)
    }

    fn result_within(&mut self, id: u64, limit: Duration) -> Value {
        let response = self.response_within(id, limit);
        Self::finish(response)
    }

    fn finish(response: Value) -> Value {
        assert!(
            response.get("error").is_none(),
            "request failed: {response}"
        );
        response["result"].clone()
    }

    fn error(&mut self, id: u64) -> Value {
        let response = self.response(id);
        assert!(
            response.get("error").is_some(),
            "request succeeded: {response}"
        );
        response["error"].clone()
    }

    fn next_request(&mut self, method: &str) -> Value {
        if let Some(value) = self.seen.iter().find(|value| {
            value["method"] == method && !self.handled_requests.contains(&value["id"])
        }) {
            let value = value.clone();
            self.handled_requests.push(value["id"].clone());
            return value;
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let value = self.receive(deadline);
            if value["method"] == method {
                self.handled_requests.push(value["id"].clone());
                return value;
            }
        }
    }

    fn close_stdin(&mut self) {
        self.stdin.take();
    }

    fn wait_exit(&mut self, limit: Duration) -> ExitStatus {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "evo did not exit: {:#?}",
                self.seen
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn initialize(client: &mut Client, version: u64) -> Value {
    let id = client.request(
        "initialize",
        json!({"protocolVersion": version, "clientCapabilities": {}}),
    );
    client.result(id)
}

fn new_session(client: &mut Client, world: &World) -> Value {
    let id = client.request(
        "session/new",
        json!({"cwd": world.work(), "mcpServers": []}),
    );
    client.result(id)
}

fn ready_with_args(world: &World, args: &[&str]) -> (Client, String) {
    let mut client = Client::start(world, args);
    initialize(&mut client, 1);
    let session = new_session(&mut client, world)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    (client, session)
}

fn ready(world: &World) -> (Client, String) {
    ready_with_args(world, &[])
}

fn say(client: &mut Client, session: &str, text: &str) -> u64 {
    client.request(
        "session/prompt",
        json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
    )
}

fn texts(seen: &[Value], session: &str) -> String {
    seen.iter()
        .filter(|value| {
            value["method"] == "session/update"
                && value["params"]["sessionId"] == session
                && value["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        })
        .filter_map(|value| value["params"]["update"]["content"]["text"].as_str())
        .collect()
}

fn cancel(client: &mut Client, session: &str) {
    client.notify("session/cancel", json!({"sessionId": session}));
}

fn allow(permission: &Value) -> Value {
    permission["params"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["kind"] == "allow_once")
        .unwrap()["optionId"]
        .clone()
}

fn select(id: &str) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": id}})
}

#[test]
fn initialize_advertises_evo_and_negotiates_version_one() {
    let world = World::without_model();
    let mut client = Client::start(&world, &[]);
    let result = initialize(&mut client, 1);
    assert_eq!(result["protocolVersion"], 1);
    assert_eq!(result["agentInfo"]["name"], "evo");
    assert_eq!(
        result["agentCapabilities"]["promptCapabilities"]["image"],
        true
    );
    assert_eq!(
        result["agentCapabilities"]["promptCapabilities"]["embeddedContext"],
        true
    );
    let methods = result["authMethods"].as_array().unwrap();
    let terminal = methods
        .iter()
        .find(|method| method["type"] == "terminal")
        .unwrap();
    assert_eq!(terminal["args"], json!(["acp", "--login"]));
    drop(client);

    let mut client = Client::start(&world, &[]);
    assert_eq!(initialize(&mut client, 99)["protocolVersion"], 1);
}

#[test]
fn a_prompt_streams_its_reply_before_finishing() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let id = say(&mut client, &session, "hello");
    assert_eq!(client.result(id)["stopReason"], "end_turn");
    assert_eq!(texts(&client.seen, &session), "you said: hello");
    let response = client
        .seen
        .iter()
        .position(|value| value.get("method").is_none() && value["id"] == id)
        .unwrap();
    for (index, update) in client.seen.iter().enumerate().filter(|(_, value)| {
        value["method"] == "session/update" && value["params"]["sessionId"] == session
    }) {
        assert!(index < response, "late update: {update}");
    }
}

#[test]
fn a_file_write_asks_and_reports_its_diff() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let prompt = say(&mut client, &session, "write the file");
    let permission = client.next_request("session/request_permission");
    let tool_id = permission["params"]["toolCall"]["toolCallId"]
        .as_str()
        .unwrap()
        .to_owned();
    for option in permission["params"]["options"].as_array().unwrap() {
        assert!(option["optionId"].is_string());
        assert!(option["kind"].is_string());
        assert!(option["name"].is_string());
    }
    let call_index = client
        .seen
        .iter()
        .position(|value| {
            value["params"]["update"]["sessionUpdate"] == "tool_call"
                && value["params"]["update"]["toolCallId"] == tool_id
        })
        .unwrap();
    let permission_index = client
        .seen
        .iter()
        .position(|value| value["id"] == permission["id"] && value["method"].is_string())
        .unwrap();
    assert!(call_index < permission_index);
    client.answer(
        permission["id"].clone(),
        select(allow(&permission).as_str().unwrap()),
    );
    assert_eq!(client.result(prompt)["stopReason"], "end_turn");
    assert_eq!(
        std::fs::read_to_string(world.work().join("made.txt")).unwrap(),
        "hi"
    );

    let diff = client
        .seen
        .iter()
        .filter(|value| value["params"]["update"]["toolCallId"] == tool_id)
        .filter_map(|value| value["params"]["update"]["content"].as_array())
        .flatten()
        .find(|content| content["type"] == "diff")
        .unwrap();
    assert!(Path::new(diff["path"].as_str().unwrap()).is_absolute());
    assert_eq!(diff["newText"], "hi");
    let last = client
        .seen
        .iter()
        .rfind(|value| {
            matches!(
                value["params"]["update"]["sessionUpdate"].as_str(),
                Some("tool_call" | "tool_call_update")
            ) && value["params"]["update"]["toolCallId"] == tool_id
        })
        .unwrap();
    assert_eq!(last["params"]["update"]["status"], "completed");
}

#[test]
fn refused_file_writes_never_create_the_file() {
    for refusal in ["reject_once", "cancelled", "unknown", "error"] {
        let world = World::new();
        let (mut client, session) = ready(&world);
        let prompt = say(&mut client, &session, "write the file");
        let permission = client.next_request("session/request_permission");
        match refusal {
            "reject_once" => {
                let option = permission["params"]["options"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|option| option["kind"] == "reject_once")
                    .unwrap();
                client.answer(
                    permission["id"].clone(),
                    select(option["optionId"].as_str().unwrap()),
                );
            }
            "cancelled" => client.answer(
                permission["id"].clone(),
                json!({"outcome": {"outcome": "cancelled"}}),
            ),
            "unknown" => client.answer(permission["id"].clone(), select("not-an-option")),
            "error" => client.answer_error(permission["id"].clone(), -32000, "editor failed"),
            _ => unreachable!(),
        }
        assert_eq!(client.result(prompt)["stopReason"], "end_turn", "{refusal}");
        assert!(!world.work().join("made.txt").exists(), "{refusal}");
        // A refused call never seems to run.
        assert!(!client
            .seen
            .iter()
            .any(|value| value["params"]["update"]["status"] == "in_progress"));
    }
}

#[test]
fn two_sessions_make_progress_independently() {
    let world = World::new();
    let (mut client, first) = ready(&world);
    let second = new_session(&mut client, &world)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let writing = say(&mut client, &first, "write the file");
    let permission = client.next_request("session/request_permission");
    let chatting = say(&mut client, &second, "hello");
    assert_eq!(client.result(chatting)["stopReason"], "end_turn");
    assert_eq!(texts(&client.seen, &second), "you said: hello");
    assert!(!world.work().join("made.txt").exists());
    client.answer(
        permission["id"].clone(),
        select(allow(&permission).as_str().unwrap()),
    );
    assert_eq!(client.result(writing)["stopReason"], "end_turn");
}

#[test]
fn cancellation_stops_model_and_permission_waits() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let waiting = say(&mut client, &session, "wait");
    support::until(
        "the model request",
        || !world.requests().is_empty(),
        String::new,
    );
    cancel(&mut client, &session);
    assert_eq!(
        client.result_within(waiting, Duration::from_secs(10))["stopReason"],
        "cancelled"
    );
    drop(client);

    let world = World::new();
    let (mut client, session) = ready(&world);
    let writing = say(&mut client, &session, "write the file");
    let permission = client.next_request("session/request_permission");
    let allowed = allow(&permission);
    cancel(&mut client, &session);
    assert_eq!(
        client.result_within(writing, Duration::from_secs(10))["stopReason"],
        "cancelled"
    );
    client.answer(permission["id"].clone(), select(allowed.as_str().unwrap()));
    assert!(!world.work().join("made.txt").exists());

    cancel(&mut client, &session);
    let idle = say(&mut client, &session, "hello");
    assert_eq!(client.result(idle)["stopReason"], "end_turn");
    assert!(!world.work().join("made.txt").exists());
}

#[test]
fn a_second_prompt_is_rejected_without_stopping_the_first() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let first = say(&mut client, &session, "write the file");
    let permission = client.next_request("session/request_permission");
    let second = say(&mut client, &session, "hello");
    assert!(client.error(second).is_object());
    client.answer(
        permission["id"].clone(),
        select(allow(&permission).as_str().unwrap()),
    );
    assert_eq!(client.result(first)["stopReason"], "end_turn");
    assert!(world.work().join("made.txt").exists());
}

#[test]
fn closing_stdin_during_a_prompt_exits_cleanly() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    say(&mut client, &session, "write the file");
    client.next_request("session/request_permission");
    client.close_stdin();
    assert_eq!(client.wait_exit(Duration::from_secs(8)).code(), Some(0));
}

#[test]
fn a_missing_model_makes_session_creation_fail() {
    let world = World::without_model();
    let mut client = Client::start(&world, &[]);
    initialize(&mut client, 1);
    let id = client.request(
        "session/new",
        json!({"cwd": world.work(), "mcpServers": []}),
    );
    assert_eq!(client.error(id)["code"], -32000);
}

#[test]
fn bad_requests_do_not_stop_the_process() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let unknown_session = say(&mut client, "not-a-session", "hello");
    assert!(client.error(unknown_session).is_object());
    let relative = client.request("session/new", json!({"cwd": "relative", "mcpServers": []}));
    assert!(client.error(relative).is_object());
    let unknown_method = client.request("not/a_method", json!({}));
    assert!(client.error(unknown_method).is_object());
    let working = say(&mut client, &session, "hello");
    assert_eq!(client.result(working)["stopReason"], "end_turn");
}

#[test]
fn modes_and_model_options_change_session_behavior() {
    let world = World::with_limits();
    let mut client = Client::start(&world, &[]);
    initialize(&mut client, 1);
    let created = new_session(&mut client, &world);
    let session = created["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(created["modes"]["currentModeId"], "ask");
    let options = created["configOptions"].as_array().unwrap();
    for id in ["mode", "model"] {
        assert!(options.iter().any(|option| option["id"] == id));
    }

    let mode = client.request(
        "session/set_mode",
        json!({"sessionId": session, "modeId": "auto"}),
    );
    client.result(mode);
    let writing = say(&mut client, &session, "write the file");
    assert_eq!(client.result(writing)["stopReason"], "end_turn");
    assert!(world.work().join("made.txt").exists());

    let model = client.request(
        "session/set_config_option",
        json!({"sessionId": session, "configId": "model", "value": "fake/m2"}),
    );
    let changed = client.result(model);
    let options = changed["configOptions"].as_array().unwrap();
    for id in ["mode", "model"] {
        assert!(options.iter().any(|option| option["id"] == id));
    }
    let model_option = options
        .iter()
        .find(|option| option["id"] == "model")
        .unwrap();
    assert_eq!(model_option["currentValue"], "fake/m2");
    let next = say(&mut client, &session, "hello");
    assert_eq!(client.result(next)["stopReason"], "end_turn");
    assert_eq!(world.requests().last().unwrap()["model"], "m2");

    let unknown = client.request(
        "session/set_config_option",
        json!({"sessionId": session, "configId": "model", "value": "fake/nope"}),
    );
    assert!(client.error(unknown).is_object());
}

#[test]
fn a_spent_model_uses_its_fallback() {
    let world = World::with_limits();
    let (mut client, session) =
        ready_with_args(&world, &["--model", "fake/spent", "--fallback", "fake/m1"]);
    let prompt = say(&mut client, &session, "hello");
    assert_eq!(client.result(prompt)["stopReason"], "end_turn");
    assert!(texts(&client.seen, &session).contains("so you take over"));
    // The client is told which model it is now.
    let told = client
        .seen
        .iter()
        .rfind(|value| value["params"]["update"]["sessionUpdate"] == "config_option_update")
        .unwrap();
    let options = told["params"]["update"]["configOptions"]
        .as_array()
        .unwrap();
    let model = options.iter().find(|option| option["id"] == "model");
    assert_eq!(model.unwrap()["currentValue"], "fake/m1");
}

#[test]
fn a_background_agent_report_finishes_before_the_prompt() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let prompt = say(&mut client, &session, "delegate later");
    assert_eq!(client.result(prompt)["stopReason"], "end_turn");
    assert!(texts(&client.seen, &session).contains("I read the report"));
    let report = client
        .seen
        .iter()
        .position(|value| {
            value["params"]["update"]["content"]["text"]
                .as_str()
                .is_some_and(|text| text.contains("I read the report"))
        })
        .unwrap();
    let response = client
        .seen
        .iter()
        .position(|value| value.get("method").is_none() && value["id"] == prompt)
        .unwrap();
    assert!(report < response);
}

#[test]
fn embedded_text_reaches_the_model_but_images_are_rejected() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let path = world.work().join("note.txt");
    std::fs::write(&path, "embedded needle").unwrap();
    let uri = url::Url::from_file_path(path).unwrap().to_string();
    let embedded = client.request(
        "session/prompt",
        json!({"sessionId": session, "prompt": [
            {"type": "text", "text": "read the note"},
            {"type": "resource", "resource": {
                "uri": uri, "mimeType": "text/plain", "text": "embedded needle"
            }}
        ]}),
    );
    assert_eq!(client.result(embedded)["stopReason"], "end_turn");
    assert!(world
        .requests()
        .iter()
        .any(|request| request.to_string().contains("embedded needle")));

    let image = client.request(
        "session/prompt",
        json!({"sessionId": session, "prompt": [{
            "type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"
        }]}),
    );
    let error = client.error(image);
    let message = error["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("picture"), "{error}");
    assert!(
        message.contains("not") || message.contains("cannot") || message.contains("can't"),
        "{error}"
    );
}

#[test]
fn closing_stdin_while_the_model_works_leaves_nothing_running() {
    let world = World::new();
    let mut command = world.evo(&["acp"]);
    command.env("EVO_CLI_DEBUG", "1").stderr(Stdio::piped());
    let mut client = Client::spawn(command);
    let mut errors = BufReader::new(client.child.stderr.take().unwrap()).lines();
    initialize(&mut client, 1);
    let session = new_session(&mut client, &world)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let engine = errors
        .find_map(|line| {
            let line = line.unwrap();
            line.strip_prefix("engine process ")?.parse::<u32>().ok()
        })
        .unwrap();
    std::thread::spawn(move || errors.for_each(drop));
    say(&mut client, &session, "wait");
    support::until(
        "the model request",
        || !world.requests().is_empty(),
        String::new,
    );
    client.close_stdin();
    assert_eq!(client.wait_exit(Duration::from_secs(8)).code(), Some(0));
    support::until("engine exit", || !support::is_running(engine), String::new);
}

#[test]
fn a_stop_while_only_background_agents_work_ends_the_turn() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let prompt = say(&mut client, &session, "delegate later");
    // The first turn is over; the agent it started still works.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !texts(&client.seen, &session).contains("tool said") {
        client.receive(deadline);
    }
    cancel(&mut client, &session);
    let stopped = client.result_within(prompt, Duration::from_secs(5));
    assert_eq!(stopped["stopReason"], "cancelled");
    let next = say(&mut client, &session, "hello");
    assert_eq!(client.result(next)["stopReason"], "end_turn");
}

#[test]
fn a_closed_session_is_gone_and_the_others_stay() {
    let world = World::new();
    let (mut client, first) = ready(&world);
    let second = new_session(&mut client, &world)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let close = client.request("session/close", json!({"sessionId": first}));
    client.result(close);
    let gone = say(&mut client, &first, "hello");
    assert!(client.error(gone).is_object());
    let working = say(&mut client, &second, "hello");
    assert_eq!(client.result(working)["stopReason"], "end_turn");
}

#[test]
fn the_clients_servers_are_used_for_the_session_and_saved_nowhere() {
    let world = World::new();
    let saved = r#"{"mcpServers":{}}"#;
    std::fs::write(world.agent().join("mcp.json"), saved).unwrap();
    let mut client = Client::start(&world, &[]);
    initialize(&mut client, 1);
    let created = client.request(
        "session/new",
        json!({"cwd": world.work(), "mcpServers": [{"name": "echo",
            "command": support::echo_server(), "args": [],
            "env": [{"name": "TOKEN", "value": "tok-secret"}]}]}),
    );
    let session = client.result(created)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    let note = r#"call mcp__echo__add_note {"text": "milk"}"#;
    let prompt = say(&mut client, &session, note);
    let permission = client.next_request("session/request_permission");
    // The question is about the call the client already shows.
    let call = &permission["params"]["toolCall"]["toolCallId"];
    assert!(client.seen.iter().any(|value| {
        value["params"]["update"]["sessionUpdate"] == "tool_call"
            && value["params"]["update"]["toolCallId"] == *call
    }));
    let always = permission["params"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["kind"] == "allow_always")
        .unwrap();
    client.answer(
        permission["id"].clone(),
        select(always["optionId"].as_str().unwrap()),
    );
    client.result(prompt);
    assert!(texts(&client.seen, &session).contains("1 notes stored"));

    // Allowed for this session: no second question.
    let again = say(&mut client, &session, note);
    client.result(again);
    assert!(texts(&client.seen, &session).contains("2 notes stored"));

    client.close_stdin();
    client.wait_exit(Duration::from_secs(8));
    let kept = std::fs::read_to_string(world.agent().join("mcp.json")).unwrap();
    assert_eq!(kept, saved);
}

/// The engine tells the end of a turn a moment before it takes the next one.
#[test]
fn a_prompt_right_after_a_turn_is_never_refused() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    for _ in 0..60 {
        let prompt = say(&mut client, &session, "hello");
        assert_eq!(client.result(prompt)["stopReason"], "end_turn");
    }
}

// ── what an app that runs Evo in a sandbox needs (FR-13 to FR-18) ────────────

fn reopen(client: &mut Client, method: &str, world: &World, session: &str, servers: Value) -> u64 {
    client.request(
        method,
        json!({"sessionId": session, "cwd": world.work(), "mcpServers": servers}),
    )
}

fn echo() -> Value {
    json!([{"name": "echo", "command": support::echo_server(), "args": [], "env": []}])
}

/// How often `text` is a message of the person in the last request.
fn told(world: &World, text: &str) -> usize {
    let requests = world.requests();
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    messages
        .iter()
        .filter(|message| message["role"] == "user")
        .map(|message| message["content"].to_string().matches(text).count())
        .sum()
}

fn steer(client: &mut Client, session: &str, text: &str) -> u64 {
    client.request(
        "_session/steering",
        json!({"sessionId": session, "prompt": [{"type": "text", "text": text}],
            "_meta": {"steering": {"idleBehavior": "promptRequired"}}}),
    )
}

/// The last update of each tool call, and the first.
fn calls(client: &Client, id: &str) -> Vec<Value> {
    client
        .seen
        .iter()
        .map(|value| &value["params"]["update"])
        .filter(|update| update["toolCallId"] == id && update["sessionUpdate"].is_string())
        .cloned()
        .collect()
}

#[test]
fn a_session_goes_on_after_its_process_was_killed() {
    let world = World::new();
    let mut client = Client::start(&world, &["--approval", "auto"]);
    let hello = initialize(&mut client, 1);
    let able = &hello["agentCapabilities"];
    assert!(able["sessionCapabilities"]["resume"].is_object(), "{able}");
    assert!(able["sessionCapabilities"]["close"].is_object(), "{able}");
    let created = client.request(
        "session/new",
        json!({"cwd": world.work(), "mcpServers": echo()}),
    );
    let session = client.result(created)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let first = say(&mut client, &session, "remember tea");
    client.result(first);
    // Killed in the middle of a turn, and opened again at once.
    let requests = world.requests().len();
    say(&mut client, &session, "wait for it");
    support::until(
        "the model request",
        || world.requests().len() > requests,
        String::new,
    );
    client.child.kill().unwrap();
    client.child.wait().unwrap();

    let mut client = Client::start(&world, &["--approval", "auto"]);
    initialize(&mut client, 1);
    let opened = reopen(&mut client, "session/resume", &world, &session, echo());
    let opened = client.result(opened);
    assert!(opened["configOptions"].is_array(), "{opened}");
    assert!(
        !client.seen.iter().any(|v| v["method"] == "session/update"),
        "a resume replays nothing"
    );
    let next = say(
        &mut client,
        &session,
        r#"call mcp__echo__add_note {"text": "milk"}"#,
    );
    assert_eq!(client.result(next)["stopReason"], "end_turn");
    assert!(texts(&client.seen, &session).contains("1 notes stored"));
    let asked = world.requests().last().unwrap().to_string();
    assert!(asked.contains("remember tea"), "{asked}");
    assert!(asked.contains("you said: remember tea"), "{asked}");
}

#[test]
fn only_a_session_that_is_there_is_opened_again() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let first = say(&mut client, &session, "hello");
    client.result(first);
    let twice = reopen(&mut client, "session/resume", &world, &session, json!([]));
    assert_eq!(client.error(twice)["code"], -32602);
    let close = client.request("session/close", json!({"sessionId": session}));
    client.result(close);

    let files = || {
        let output = world
            .command(Path::new("find"))
            .arg(world.agent().join("sessions"))
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let before = files();
    for id in ["0199aaaa-0000-7000-8000-000000000000", &session[..13], ""] {
        let unknown = reopen(&mut client, "session/resume", &world, id, json!([]));
        assert_eq!(client.error(unknown)["code"], -32602, "{id:?}");
    }
    let elsewhere = client.request(
        "session/resume",
        json!({"sessionId": session, "cwd": world.agent(), "mcpServers": []}),
    );
    assert_eq!(client.error(elsewhere)["code"], -32602);
    assert_eq!(files(), before);

    let again = reopen(&mut client, "session/resume", &world, &session, json!([]));
    client.result(again);
    let next = say(&mut client, &session, "and now");
    assert_eq!(client.result(next)["stopReason"], "end_turn");
    assert_eq!(told(&world, "hello"), 1);
}

#[test]
fn loading_a_session_shows_its_messages_first() {
    let world = World::new();
    let (mut client, session) = ready_with_args(&world, &["--approval", "auto"]);
    let first = say(&mut client, &session, "run: echo tea; exit 3");
    client.result(first);
    drop(client);

    let mut client = Client::start(&world, &["--approval", "auto"]);
    assert_eq!(
        initialize(&mut client, 1)["agentCapabilities"]["loadSession"],
        true
    );
    let opened = reopen(&mut client, "session/load", &world, &session, json!([]));
    client.result(opened);
    let kinds: Vec<&str> = client
        .seen
        .iter()
        .filter_map(|v| v["params"]["update"]["sessionUpdate"].as_str())
        .collect();
    assert_eq!(
        kinds,
        [
            "user_message_chunk",
            "tool_call",
            "tool_call_update",
            "agent_message_chunk"
        ]
    );
    let call = client
        .seen
        .iter()
        .find(|v| v["params"]["update"]["sessionUpdate"] == "tool_call_update")
        .unwrap();
    let call = &call["params"]["update"];
    assert_eq!(call["status"], "failed");
    assert_eq!(call["_meta"]["evo"]["exitCode"], 3);
    let next = say(&mut client, &session, "hello");
    assert_eq!(client.result(next)["stopReason"], "end_turn");
}

#[test]
fn a_message_during_a_turn_reaches_the_agent_in_that_turn() {
    let world = World::new();
    let mut client = Client::start(&world, &["--approval", "auto"]);
    let hello = initialize(&mut client, 1);
    assert_eq!(hello["_meta"]["steering"]["supported"], true);
    let session = new_session(&mut client, &world)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    let idle = steer(&mut client, &session, "nobody works");
    assert_eq!(client.result(idle), json!({"outcome": "promptRequired"}));
    let unknown = steer(&mut client, "not-a-session", "hello");
    assert_eq!(client.error(unknown)["code"], -32602);
    assert!(world.requests().is_empty());

    let prompt = say(&mut client, &session, "run: sleep 2");
    support::until(
        "the model request",
        || !world.requests().is_empty(),
        String::new,
    );
    let more = steer(&mut client, &session, "also bring tea");
    assert_eq!(client.result(more), json!({"outcome": "injected"}));
    assert_eq!(client.result(prompt)["stopReason"], "end_turn");
    assert_eq!(told(&world, "also bring tea"), 1);
    assert!(texts(&client.seen, &session).contains("also bring tea"));
    assert_eq!(world.requests().len(), 2);
}

/// The message comes at every moment around the end of the turn: it is read
/// once, or the client is told to send it as a prompt.
#[test]
fn a_message_at_the_end_of_a_turn_is_never_lost_or_read_twice() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let (mut read, mut refused, mut rounds) = (0, 0, 0);
    // Longer on a slow machine, until both sides of the turn's end were met.
    while rounds < 60 || rounds < 400 && (read == 0 || refused == 0) {
        let round = rounds;
        rounds += 1;
        let text = format!("late-{round}-end");
        let prompt = say(&mut client, &session, "hello");
        std::thread::sleep(Duration::from_millis(round * 2));
        let late = steer(&mut client, &session, &text);
        let outcome = client.result(late);
        assert_eq!(client.result(prompt)["stopReason"], "end_turn");
        let there = world
            .requests()
            .iter()
            .any(|r| r.to_string().contains(&text));
        match outcome["outcome"].as_str().unwrap() {
            // Read before the prompt's answer, not at some later one.
            "injected" => {
                read += 1;
                assert!(there, "lost: {text}");
            }
            "promptRequired" => {
                refused += 1;
                assert!(!there, "read and refused: {text}");
            }
            other => panic!("{other}"),
        }
    }
    let last = say(&mut client, &session, "the last one");
    client.result(last);
    for round in 0..rounds {
        assert!(told(&world, &format!("late-{round}-end")) <= 1, "{round}");
    }
    assert!(read > 0 && refused > 0, "read {read}, refused {refused}");
}

#[test]
fn a_message_while_only_background_agents_work_is_read_in_that_turn() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let prompt = say(&mut client, &session, "delegate later");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !texts(&client.seen, &session).contains("tool said") {
        client.receive(deadline);
    }
    let more = steer(&mut client, &session, "also bring tea");
    assert_eq!(client.result(more)["outcome"], "injected");
    assert_eq!(client.result(prompt)["stopReason"], "end_turn");
    let said = texts(&client.seen, &session);
    assert!(said.contains("you said: also bring tea"), "{said}");
    assert!(said.contains("I read the report"), "{said}");
}

#[test]
fn a_message_that_a_stop_overtook_is_read_with_the_next_one() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    let prompt = say(&mut client, &session, "wait");
    support::until(
        "the model request",
        || !world.requests().is_empty(),
        String::new,
    );
    let more = steer(&mut client, &session, "also bring tea");
    assert_eq!(client.result(more)["outcome"], "injected");
    cancel(&mut client, &session);
    assert_eq!(client.result(prompt)["stopReason"], "cancelled");
    let next = say(&mut client, &session, "hello");
    assert_eq!(client.result(next)["stopReason"], "end_turn");
    assert_eq!(told(&world, "also bring tea"), 1);
}

#[cfg(unix)]
#[test]
fn every_command_runs_in_the_shell_that_is_set() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    let shell = world.dir.path().join("shell");
    let log = world.dir.path().join("shell.log");
    let script = format!(
        "#!/bin/sh\necho \"$1 $2\" >> '{}'\nexec /bin/sh \"$@\"\n",
        log.display()
    );
    std::fs::write(&shell, script).unwrap();
    std::fs::set_permissions(&shell, PermissionsExt::from_mode(0o755)).unwrap();
    let skill = world.agent().join("skills/brew");
    std::fs::create_dir_all(&skill).unwrap();
    let text = "---\nname: brew\ndescription: Make tea\n---\nNow: !`echo from-the-skill`\n";
    std::fs::write(skill.join("SKILL.md"), text).unwrap();

    // For the child with a worktree of its own: its tools are built apart.
    world.commit_work();

    let start = |path: &Path| {
        let mut command = world.evo(&["acp", "--approval", "auto"]);
        command.env("EVO_SHELL_PATH", path).stderr(Stdio::inherit());
        let mut client = Client::spawn(command);
        initialize(&mut client, 1);
        let session = new_session(&mut client, &world)["sessionId"]
            .as_str()
            .unwrap()
            .to_owned();
        (client, session)
    };
    let (mut client, session) = start(&shell);
    for text in [
        "run: echo from-the-agent",
        "child runs: echo from-the-child",
        "child apart runs: echo from-the-worktree",
        r#"call skill {"name": "brew"}"#,
    ] {
        let prompt = say(&mut client, &session, text);
        assert_eq!(client.result(prompt)["stopReason"], "end_turn");
    }
    let ran = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        ran,
        "-c echo from-the-agent\n-c echo from-the-child\n-c echo from-the-worktree\n-c echo from-the-skill\n"
    );
    drop(client);

    // Nothing takes the place of a shell that is not there.
    let (mut client, session) = start(&world.dir.path().join("none"));
    let made = world.dir.path().join("made");
    let touch = format!("touch '{}'", made.display());
    for who in ["run", "child runs", "child apart runs"] {
        let text = &format!("{who}: {touch}");
        let prompt = say(&mut client, &session, text);
        client.result(prompt);
    }
    // Both the agent and the child were told so.
    for who in ["\"run: touch", "child, run: touch"] {
        assert!(world.requests().iter().any(|request| {
            let messages = request["messages"].as_array().unwrap();
            let asked = |m: &Value| m["role"] == "user" && m["content"].to_string().contains(who);
            let refused = |m: &Value| {
                m["role"] == "tool" && m["content"].to_string().contains("EVO_SHELL_PATH is not")
            };
            messages.iter().any(asked) && messages.iter().any(refused)
        }));
    }
    assert!(!made.exists());
    let failed = calls(&client, "c1");
    assert!(failed.iter().any(|call| call["status"] == "failed"));
}

#[cfg(unix)]
#[test]
fn the_config_folder_can_be_read_only() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    let skill = world.agent().join("skills/brew");
    std::fs::create_dir_all(&skill).unwrap();
    let text = "---\nname: brew\ndescription: Make tea\n---\nBoil water.\n";
    std::fs::write(skill.join("SKILL.md"), text).unwrap();
    let mode = |mode: u32| {
        for dir in [skill.clone(), world.agent().join("skills"), world.agent()] {
            std::fs::set_permissions(dir, PermissionsExt::from_mode(mode)).unwrap();
        }
    };
    mode(0o555);
    let sessions = world.dir.path().join("sessions");
    let start = || {
        let mut command = world.evo(&["acp", "--approval", "auto"]);
        command
            .env("EVO_CODING_AGENT_SESSION_DIR", &sessions)
            .stderr(Stdio::piped());
        let mut client = Client::spawn(command);
        let errors = client.child.stderr.take().unwrap();
        let errors = std::thread::spawn(move || {
            let lines = BufReader::new(errors).lines();
            lines.map(Result::unwrap).collect::<Vec<_>>()
        });
        initialize(&mut client, 1);
        (client, errors)
    };
    let (mut client, errors) = start();
    let created = client.request(
        "session/new",
        json!({"cwd": world.work(), "mcpServers": echo()}),
    );
    let created = client.response(created);
    let session = created["result"]["sessionId"]
        .as_str()
        .unwrap_or_else(|| {
            mode(0o755);
            panic!("{created}")
        })
        .to_owned();
    for text in [
        "run: echo tea",
        r#"call skill {"name": "brew"}"#,
        r#"call mcp__echo__add_note {"text": "milk"}"#,
        "child runs: echo tea",
    ] {
        let prompt = say(&mut client, &session, text);
        assert_eq!(client.result(prompt)["stopReason"], "end_turn", "{text}");
    }
    client.close_stdin();
    client.wait_exit(Duration::from_secs(8));
    let mut said = errors.join().unwrap();
    let (mut client, errors) = start();
    let again = reopen(&mut client, "session/resume", &world, &session, echo());
    client.result(again);
    client.close_stdin();
    client.wait_exit(Duration::from_secs(8));
    said.extend(errors.join().unwrap());
    mode(0o755);
    let mut there: Vec<_> = std::fs::read_dir(world.agent())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    there.sort();
    assert_eq!(there, ["models.json", "skills"]);
    assert_eq!(said, Vec::<String>::new());
}

#[test]
fn a_tool_call_carries_its_facts() {
    let world = World::new();
    let skill = world.agent().join("skills/brew");
    std::fs::create_dir_all(&skill).unwrap();
    let text = "---\nname: brew\ndescription: Make tea\n---\nBoil water.\n";
    std::fs::write(skill.join("SKILL.md"), text).unwrap();
    let mut client = Client::start(&world, &["--approval", "auto"]);
    initialize(&mut client, 1);
    let created = client.request(
        "session/new",
        json!({"cwd": world.work(), "mcpServers": echo()}),
    );
    let session = client.result(created)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut facts = |text: &str| {
        client.seen.clear();
        let prompt = say(&mut client, &session, text);
        client.result(prompt);
        let calls = calls(&client, "c1");
        assert!(calls.len() >= 2, "{calls:?}");
        let names: Vec<_> = calls
            .iter()
            .map(|call| call["_meta"]["evo"]["toolName"].clone())
            .collect();
        assert!(names.iter().all(|name| *name == names[0]), "{names:?}");
        calls.last().unwrap()["_meta"]["evo"].clone()
    };
    assert_eq!(facts("run: echo tea"), json!({"toolName": "bash"}));
    assert_eq!(
        facts("run: echo 'Command exited with code 9'; exit 3"),
        json!({"toolName": "bash", "exitCode": 3})
    );
    assert_eq!(
        facts(r#"call mcp__echo__add_note {"text": "milk"}"#),
        json!({"toolName": "mcp__echo__add_note"})
    );
    let loaded = facts(r#"call skill {"name": "brew"}"#);
    assert_eq!(loaded["toolName"], "skill");
    assert_eq!(loaded["skill"]["name"], "brew");
    let path = loaded["skill"]["path"].as_str().unwrap();
    assert_eq!(
        std::fs::canonicalize(path).unwrap(),
        std::fs::canonicalize(skill.join("SKILL.md")).unwrap()
    );
}

#[test]
fn a_providers_refusal_keeps_its_text_and_status() {
    let world = World::with_limits();
    let (mut client, session) = ready_with_args(&world, &["--model", "fake/denied"]);
    let prompt = say(&mut client, &session, "hello");
    let error = client.error(prompt);
    assert_eq!(error["code"], -32603);
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("budget exceeded: the run's limit is 2 USD"));
    assert_eq!(error["data"], json!({"evo": {"httpStatus": 403}}));
}

/// The facts under `_meta.evo.<key>` that came as session info, in order.
fn told_of(client: &Client, key: &str) -> Vec<Value> {
    client
        .seen
        .iter()
        .map(|value| &value["params"]["update"])
        .filter(|update| update["sessionUpdate"] == "session_info_update")
        .map(|update| update["_meta"]["evo"][key].clone())
        .filter(|fact| !fact.is_null())
        .collect()
}

#[test]
fn the_client_sees_what_a_subagent_does() {
    for (text, background) in [("delegate now", false), ("delegate later", true)] {
        let world = World::new();
        std::fs::write(world.work().join("notes.txt"), "tea").unwrap();
        let (mut client, session) = ready(&world);
        let prompt = say(&mut client, &session, text);
        assert_eq!(client.result(prompt)["stopReason"], "end_turn");

        let work = told_of(&client, "work");
        let first = &work[0];
        assert_eq!(first["inFlight"], 1, "{work:?}");
        let task = &first["tasks"][0];
        assert_eq!(task["type"], "explore");
        assert_eq!(task["title"], "Look around");
        assert_eq!(task["background"], background);
        assert_eq!(task["parentToolCallId"], "c1");
        assert!(first["idleMs"].is_u64());
        let last = work.last().unwrap();
        assert_eq!((&last["inFlight"], &last["tasks"]), (&json!(0), &json!([])));

        // The child's own call, apart from the agent's of the same id.
        let id = format!("{}/c1", task["id"].as_str().unwrap());
        let read = calls(&client, &id);
        assert_eq!(read[0]["sessionUpdate"], "tool_call");
        assert_eq!(read[0]["title"], "read notes.txt");
        assert_eq!(read.last().unwrap()["status"], "completed");
        let facts = json!({"evo": {"toolName": "read", "parentToolCallId": "c1"}});
        assert!(read.iter().all(|call| call["_meta"] == facts), "{read:?}");
        let own = calls(&client, "c1");
        assert!(own
            .iter()
            .all(|call| call["_meta"] == json!({"evo": {"toolName": "agent"}})));
        // Its words are not the agent's.
        assert!(!texts(&client.seen, &session).starts_with("tool said: tea"));
    }
}

#[test]
fn a_retry_is_told() {
    let world = World::with_limits();
    let (mut client, session) = ready_with_args(&world, &["--model", "fake/busy"]);
    let prompt = say(&mut client, &session, "hello");
    client.error(prompt);
    let retries = told_of(&client, "retry");
    assert_eq!(retries.len(), 4, "{retries:?}");
    for (at, retry) in retries.iter().enumerate() {
        assert_eq!(retry["attempt"], at + 1);
        assert_eq!(retry["maxRetries"], 4);
        assert_eq!(retry["httpStatus"], 429);
        assert!(retry["delayMs"].as_u64().unwrap() >= 20);
        assert!(retry["error"].as_str().unwrap().contains("slow down"));
    }
}

#[test]
fn the_client_learns_why_a_turn_ended() {
    let world = World::new();
    let (mut client, session) = ready(&world);
    for (text, reason) in [
        ("answer at length", "max_tokens"),
        ("answer something forbidden", "refusal"),
        ("hello", "end_turn"),
    ] {
        let prompt = say(&mut client, &session, text);
        assert_eq!(client.result(prompt)["stopReason"], reason, "{text}");
    }
}

/// A whole PNG file of one pixel.
const PICTURE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// A server with `tools` tools, `do_0` and on, that answer after `seconds`.
#[cfg(unix)]
fn python_server(world: &World, name: &str, tools: usize, seconds: u32) -> Value {
    let script = r#"
import json, sys, time
for line in sys.stdin:
    ask = json.loads(line)
    if "id" not in ask:
        continue
    method, answer = ask["method"], {"jsonrpc": "2.0", "id": ask["id"]}
    if method == "initialize":
        answer["result"] = {"protocolVersion": ask["params"]["protocolVersion"],
            "capabilities": {"tools": {}}, "serverInfo": {"name": "test", "version": "1"}}
    elif method == "tools/list":
        answer["result"] = {"tools": [{"name": f"do_{n}", "description": "Do it",
            "inputSchema": {"type": "object"}} for n in range(int(sys.argv[1]))]}
    elif method == "tools/call":
        time.sleep(int(sys.argv[2]))
        kind = ask["params"].get("arguments", {}).get("as")
        picture = {"mimeType": "image/png"}
        if kind == "image":
            part = {"type": "image", "data": sys.argv[3], **picture}
        elif kind == "resource":
            part = {"type": "resource", "resource": {"uri": "x:/a.png", "blob": sys.argv[3], **picture}}
        else:
            part = {"type": "text", "text": "done at last"}
        answer["result"] = {"content": [part]}
    else:
        answer["error"] = {"code": -32601, "message": "no such method"}
    print(json.dumps(answer), flush=True)
"#;
    let path = world.dir.path().join("server.py");
    std::fs::write(&path, script).unwrap();
    json!({"name": name, "command": "python3", "env": [],
        "args": [path, tools.to_string(), seconds.to_string(), PICTURE]})
}

#[cfg(unix)]
#[test]
fn with_very_many_tools_those_the_client_names_stay_direct() {
    let world = World::new();
    let mut client = Client::start(&world, &["--approval", "auto"]);
    initialize(&mut client, 1);
    let many = python_server(&world, "many", 45, 0);
    let mut servers = echo();
    servers.as_array_mut().unwrap().push(many);
    let created = client.request(
        "session/new",
        json!({"cwd": world.work(), "mcpServers": servers,
            "_meta": {"evo": {"directMcpServers": ["echo", "unknown"]}}}),
    );
    let session = client.result(created)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let search = r#"call mcp_call_tool {"name": "mcp__many__do_7", "arguments": {"a": 1}}"#;
    let prompt = say(&mut client, &session, search);
    client.result(prompt);
    assert!(texts(&client.seen, &session).contains("done at last"));

    let offered = world.requests()[0]["tools"].to_string();
    for (name, there) in [
        ("\"mcp__echo__add_note\"", true),
        ("\"mcp_search_tools\"", true),
        ("\"mcp__many__do_7\"", false),
    ] {
        assert_eq!(offered.contains(name), there, "{name}");
    }
    // The client sees the tool that was meant, not the one between.
    let shown = calls(&client, "c1");
    let facts = json!({"evo": {"toolName": "mcp__many__do_7"}});
    assert!(shown.iter().all(|call| call["_meta"] == facts), "{shown:?}");
    assert_eq!(shown[0]["title"], "many: do_7");
    assert_eq!(shown[0]["rawInput"], json!({"a": 1}));
}

/// One `models.json`, and the API each model is best at (FR-24).
#[test]
fn each_provider_speaks_its_own_api() {
    let world = World::new();
    let server = world.url.trim_end_matches("/v1");
    let provider = |api: &str, url: &str| {
        json!({"baseUrl": url, "api": api, "apiKey": "k",
            "models": [{"id": "m", "contextWindow": 100000, "maxTokens": 1000}]})
    };
    let models = json!({"providers": {
        "claude": provider("anthropic-messages", server),
        "gpt": provider("openai-responses", &world.url),
        "other": provider("openai-completions", &world.url)}});
    std::fs::write(world.agent().join("models.json"), models.to_string()).unwrap();
    std::fs::write(world.work().join("notes.txt"), "some tea").unwrap();
    for (model, path) in [
        ("claude/m", "/v1/messages"),
        ("gpt/m", "/v1/responses"),
        ("other/m", "/v1/chat/completions"),
    ] {
        let (mut client, session) = ready_with_args(&world, &["--model", model]);
        let prompt = say(&mut client, &session, r#"call read {"path": "notes.txt"}"#);
        assert_eq!(client.result(prompt)["stopReason"], "end_turn", "{model}");
        let said = texts(&client.seen, &session);
        assert!(said.contains("some tea"), "{model}: {said}");
        assert_eq!(world.requests().last().unwrap()["path"], path, "{model}");
        // And the refusal of a provider, whatever its API.
        let denied = say(&mut client, &session, "deny this");
        let error = client.error(denied);
        assert!(error["message"]
            .as_str()
            .unwrap()
            .contains("budget exceeded"));
        assert_eq!(error["data"]["evo"]["httpStatus"], 403, "{model}: {error}");
    }
}

/// A picture of a tool is for a model that sees; another is told (FR-25).
#[cfg(unix)]
#[test]
fn pictures_of_tools_reach_the_models_that_see() {
    use base64::Engine as _;
    let world = World::new();
    let bytes = base64::engine::general_purpose::STANDARD.decode(PICTURE);
    std::fs::write(world.work().join("a.png"), bytes.unwrap()).unwrap();
    let provider = |api: &str, url: &str| {
        json!({"baseUrl": url, "api": api, "apiKey": "k", "models": [
            {"id": "sees", "input": ["text", "image"], "contextWindow": 100000, "maxTokens": 1000},
            {"id": "blind", "contextWindow": 100000, "maxTokens": 1000}]})
    };
    let models = json!({"providers": {
        "claude": provider("anthropic-messages", world.url.trim_end_matches("/v1")),
        "gpt": provider("openai-responses", &world.url),
        "other": provider("openai-completions", &world.url)}});
    std::fs::write(world.agent().join("models.json"), models.to_string()).unwrap();
    for model in ["claude", "gpt", "other"] {
        for sees in [true, false] {
            let name = format!("{model}/{}", if sees { "sees" } else { "blind" });
            let mut client = Client::start(&world, &["--approval", "auto", "--model", &name]);
            initialize(&mut client, 1);
            let server = python_server(&world, "shows", 1, 0);
            let created = client.request(
                "session/new",
                json!({"cwd": world.work(), "mcpServers": [server]}),
            );
            let session = client.result(created)["sessionId"].clone();
            let session = session.as_str().unwrap();
            for call in [
                r#"call read {"path": "a.png"}"#,
                r#"call mcp__shows__do_0 {"as": "image"}"#,
                r#"call mcp__shows__do_0 {"as": "resource"}"#,
            ] {
                let before = world.requests().len();
                let prompt = say(&mut client, session, call);
                client.result(prompt);
                // Only what this call added: the first request is without it.
                let requests = world.requests();
                let (asked, told) = (&requests[before], requests.last().unwrap());
                let count = |request: &Value, text: &str| request.to_string().matches(text).count();
                let new = |text: &str| count(told, text) - count(asked, text);
                assert_eq!(new("iVBOR"), usize::from(sees), "{name}: {call}");
                assert_eq!(new("image omitted"), usize::from(!sees), "{name}: {call}");
                assert!(sees || new("see attached") == 0, "{name}: {call}");
            }
        }
    }
}

/// A connector that starts a machine first (FR-19).
#[cfg(unix)]
#[test]
#[ignore = "takes over a minute"]
fn a_slow_connector_is_waited_for() {
    let world = World::new();
    let slow = python_server(&world, "slow", 1, 65);
    let mut client = Client::start(&world, &["--approval", "auto"]);
    initialize(&mut client, 1);
    let created = client.request(
        "session/new",
        json!({"cwd": world.work(), "mcpServers": [slow]}),
    );
    let session = client.result(created)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let prompt = say(&mut client, &session, "call mcp__slow__do_0 {}");
    client.result_within(prompt, Duration::from_secs(90));
    let said = texts(&client.seen, &session);
    assert!(said.contains("done at last"), "{said}");
}
