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
