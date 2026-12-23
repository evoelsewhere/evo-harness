//! Connectors (US-8): a real stdio server, the `echo_server` example of
//! `evo-mcp`, and a scripted HTTP one with a sign-in.
//! Needs `cargo build -p evo-mcp --example echo_server` first.

mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use support::{Live, World};

fn echo_server() -> String {
    let name = format!("echo_server{}", std::env::consts::EXE_SUFFIX);
    let path = PathBuf::from(env!("CARGO_BIN_EXE_evo"))
        .with_file_name("examples")
        .join(name);
    let build = "run `cargo build -p evo-mcp --example echo_server` first";
    assert!(path.exists(), "{build}");
    path.to_str().unwrap().to_string()
}

fn with_connectors(servers: Value) -> World {
    let world = World::new();
    let file = json!({ "mcpServers": servers });
    std::fs::write(world.agent().join("mcp.json"), file.to_string()).unwrap();
    world
}

fn with_echo() -> World {
    with_connectors(json!({ "echo": { "command": echo_server() } }))
}

fn saved(world: &World) -> Value {
    let text = std::fs::read_to_string(world.agent().join("mcp.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

const ECHO: &str = r#"call mcp__echo__echo {"message": "hello there"}"#;
const NOTE: &str = r#"call mcp__echo__add_note {"text": "milk"}"#;

#[test]
fn a_reading_tool_runs_and_a_changing_one_is_refused_unattended() {
    let world = with_echo();
    let done = world.run(&["run", "--json", ECHO]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.json()["reply"]
        .as_str()
        .unwrap()
        .contains("echo: hello there"));

    let done = world.run(&["run", "--json", NOTE]);
    assert_eq!(done.code, Some(3), "{done:?}");
    assert_eq!(done.json()["refused"], json!(["mcp__echo__add_note"]));
    assert!(!done.out.contains("notes stored"), "{done:?}");

    let done = world.run(&["run", "--approval", "auto", NOTE]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.out.contains("1 notes stored"), "{done:?}");

    let without = world.run(&["run", "--no-mcp", ECHO]);
    assert!(!without.out.contains("echo: hello there"), "{without:?}");
}

#[test]
fn a_blocked_tool_stays_blocked_with_approval_auto() {
    let world = with_echo();
    let done = world.run(&["mcp", "permit", "echo", "add_note", "block"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert_eq!(
        saved(&world)["mcpServers"]["echo"]["toolPermissions"]["add_note"],
        "block"
    );
    let done = world.run(&["run", "--approval", "auto", NOTE]);
    assert!(!done.out.contains("stored"), "{done:?}");
    // A slip in the name would protect nothing.
    let done = world.run(&["mcp", "permit", "echo", "add_notes", "block"]);
    assert_eq!(done.code, Some(2), "{done:?}");
}

#[test]
fn the_person_allows_denies_and_always_allows() {
    let world = with_echo();
    let mut live = Live::start(world.evo(&["--interactive"]));
    live.wait_for("/quit to leave");
    live.say(NOTE);
    live.wait_for("Allow echo to run add_note?");
    live.wait_for("\"milk\"");
    live.wait_for("Choose 1 to 3");
    std::thread::sleep(Duration::from_millis(300));
    live.say("3");
    live.wait_for("The user declined this tool call.");
    live.say(&NOTE.replace("milk", "bread"));
    live.wait_for("\"bread\"");
    std::thread::sleep(Duration::from_millis(300));
    live.say("2");
    support::until(
        "the saved permission",
        || saved(&world)["mcpServers"]["echo"]["toolPermissions"]["add_note"] == "allow",
        || live.text(),
    );
    live.say("/quit");
    assert_eq!(live.exit_code(), Some(0));
    assert_eq!(world.run(&["run", NOTE]).code, Some(0));
}

#[test]
fn a_projects_connector_waits_for_approval() {
    let world = World::new();
    let file = json!({ "mcpServers": { "echo": { "command": echo_server(), "env": {"TOKEN": "tok-secret"} } } });
    std::fs::write(world.work().join(".mcp.json"), file.to_string()).unwrap();
    world.commit_work();

    let done = world.run(&["run", ECHO]);
    assert!(done.err.contains("evo mcp approve"), "{done:?}");
    assert!(!done.out.contains("echo: hello there"), "{done:?}");
    let list = world.run(&["mcp", "list"]);
    assert!(list.out.contains("pending"), "{list:?}");

    let done = world.run(&["mcp", "approve", "echo"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(world.run(&["run", ECHO]).out.contains("echo: hello there"));
    let shown = world.run(&["mcp", "show", "echo", "--json"]);
    assert_eq!(shown.json()["env"], json!(["TOKEN"]), "{shown:?}");
    assert!(!shown.out.contains("tok-secret"), "{shown:?}");

    assert_eq!(world.run(&["mcp", "deny", "echo"]).code, Some(0));
    let done = world.run(&["run", ECHO]);
    assert!(!done.out.contains("echo: hello there"), "{done:?}");
    // Not the person's own: these change the person's file.
    assert_eq!(world.run(&["mcp", "remove", "echo"]).code, Some(2));
}

#[test]
fn a_connector_is_added_switched_and_removed() {
    let world = World::new();
    let server = echo_server();
    let add = [
        "mcp",
        "add",
        "notes",
        "--env",
        "KEY=key-secret",
        "--json",
        "--",
        &server,
        "--flag",
    ];
    let done = world.run(&add);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert_eq!(done.json()["status"], "connected");
    assert!(!done.out.contains("key-secret"), "{done:?}");
    let config = saved(&world)["mcpServers"]["notes"].clone();
    assert_eq!(config["args"], json!(["--flag"]));
    assert_eq!(config["env"]["KEY"], "key-secret");
    assert_eq!(world.run(&add).code, Some(2));

    assert_eq!(world.run(&["mcp", "disable", "notes"]).code, Some(0));
    let list = world.run(&["mcp", "list"]);
    assert!(list.out.starts_with("off"), "{list:?}");
    assert_eq!(world.run(&["mcp", "enable", "notes"]).code, Some(0));
    assert!(world.run(&["mcp", "list"]).out.contains("2 tools"));
    assert_eq!(world.run(&["mcp", "remove", "notes"]).code, Some(0));
    assert_eq!(saved(&world)["mcpServers"], json!({}));

    for wrong in [
        &["mcp", "add", "a b", "x"][..],
        &["mcp", "add", "a", "https://x.test", "more"],
        &["mcp", "add", "a", "--header", "X", "https://x.test"],
        &["mcp", "remove", "nope"],
    ] {
        assert_eq!(world.run(wrong).code, Some(2), "{wrong:?}");
    }
}

#[test]
fn one_that_does_not_start_is_told_and_the_task_goes_on() {
    let world = with_connectors(json!({
        "gone": { "command": "evo-no-such-server" },
        "echo": { "command": echo_server() },
    }));
    let done = world.run(&["run", ECHO]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(
        done.err.contains("connector gone is not connected"),
        "{done:?}"
    );
    assert!(done.out.contains("echo: hello there"), "{done:?}");
    let doctor = world.run(&["doctor"]);
    assert!(
        doctor.out.contains("1 connected; connector gone"),
        "{doctor:?}"
    );
    // The file cannot be read: told as well.
    std::fs::write(world.agent().join("mcp.json"), "{").unwrap();
    let done = world.run(&["run", "hello"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.err.contains("mcp.json"), "{done:?}");
    assert_eq!(world.run(&["mcp", "list"]).code, Some(1));
}

#[test]
fn many_tools_are_searched_and_found_ones_keep_their_permission() {
    let server = Server::start(60, false);
    let world = with_connectors(json!({ "big": { "url": server.url } }));
    let call = r#"call mcp_search_tools {"query": "select:tool_7"}"#;
    let done = world.run(&["run", call]);
    assert!(done.out.contains("mcp__big__tool_7: "), "{done:?}");
    let call = r#"call mcp_call_tool {"name": "mcp__big__tool_7", "arguments": {"n": 1}}"#;
    let done = world.run(&["run", "--json", call]);
    assert_eq!(done.code, Some(3), "{done:?}");
    assert_eq!(done.json()["refused"], json!(["mcp__big__tool_7"]));
    let done = world.run(&["run", "--approval", "auto", call]);
    assert!(done.out.contains("ran tool_7"), "{done:?}");
    assert_eq!(*server.calls.lock().unwrap(), ["tool_7"]);
}

#[test]
fn a_sign_in_connects_and_is_forgotten() {
    let server = Server::start(1, true);
    let world = with_connectors(json!({ "web": { "url": server.url } }));
    let done = world.run(&["run", "hello"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.err.contains("evo mcp login web"), "{done:?}");

    let mut live = Live::start(world.evo(&["mcp", "login", "web", "--no-browser"]));
    let text = live.wait_for("Waiting");
    let page = text.lines().find(|l| l.starts_with("http")).unwrap();
    browse(page);
    live.wait_for("Signed in: web (connected, 1 tools)");
    assert_eq!(live.exit_code(), Some(0));
    assert!(!live.text().contains("token-1"));

    let call = r#"call mcp__web__tool_0 {}"#;
    let done = world.run(&["run", "--approval", "auto", call]);
    assert!(done.out.contains("ran tool_0"), "{done:?}");
    assert_eq!(world.run(&["mcp", "logout", "web"]).code, Some(0));
    let list = world.run(&["mcp", "list"]);
    assert!(list.out.contains("needs-auth"), "{list:?}");
}

#[test]
fn a_server_that_ends_during_a_call_is_an_error_not_a_hang() {
    let server = Server::start(1, false);
    let world = with_connectors(json!({ "web": { "url": server.url } }));
    let done = world.run(&[
        "run",
        "--approval",
        "auto",
        r#"call mcp__web__tool_0 {"end": true}"#,
    ]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.err.contains('!'), "{done:?}");
}

// ── an MCP server over HTTP, with OAuth ──────────────────────────────────────

struct Server {
    url: String,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start(tools: usize, sign_in: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let url = format!("{base}/mcp");
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = calls.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (base, calls) = (base.clone(), kept.clone());
                std::thread::spawn(move || serve(stream, &base, tools, sign_in, &calls));
            }
        });
        Server { url, calls }
    }
}

fn read_request(stream: &TcpStream) -> Option<(String, String)> {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return None;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        if line == "\r\n" {
            break;
        }
        head.push_str(&line);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some((head, String::from_utf8(body).unwrap()))
}

fn serve(
    mut stream: TcpStream,
    base: &str,
    tools: usize,
    sign_in: bool,
    calls: &Mutex<Vec<String>>,
) {
    let Some((head, body)) = read_request(&stream) else {
        return;
    };
    let path = head.split_whitespace().nth(1).unwrap().to_string();
    let signed_in = head
        .to_ascii_lowercase()
        .contains("authorization: bearer token-1");
    let (status, extra, answer) = if path.starts_with("/.well-known/oauth-protected-resource")
        && sign_in
    {
        (
            "200 OK",
            String::new(),
            json!({"resource": format!("{base}/mcp"), "authorization_servers": [base]}),
        )
    } else if path.starts_with("/.well-known/") && sign_in {
        (
            "200 OK",
            String::new(),
            json!({"issuer": base,
            "authorization_endpoint": format!("{base}/authorize"), "token_endpoint": format!("{base}/token"),
            "registration_endpoint": format!("{base}/register"), "response_types_supported": ["code"],
            "code_challenge_methods_supported": ["S256"]}),
        )
    } else if path == "/register" {
        let asked: Value = serde_json::from_str(&body).unwrap();
        (
            "201 Created",
            String::new(),
            json!({"client_id": "c1", "redirect_uris": asked["redirect_uris"]}),
        )
    } else if path == "/token" {
        assert!(
            body.contains("code=code-1") && body.contains("code_verifier="),
            "{body}"
        );
        (
            "200 OK",
            String::new(),
            json!({"access_token": "token-1", "token_type": "Bearer", "expires_in": 3600}),
        )
    } else if path != "/mcp" || !head.starts_with("POST") {
        ("405 Method Not Allowed", String::new(), json!({}))
    } else if sign_in && !signed_in {
        let header = format!("WWW-Authenticate: Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource\"\r\n");
        ("401 Unauthorized", header, json!({}))
    } else {
        let request: Value = serde_json::from_str(&body).unwrap();
        let result = match request["method"].as_str().unwrap() {
            "initialize" => json!({"protocolVersion": request["params"]["protocolVersion"],
                "capabilities": {"tools": {}}, "serverInfo": {"name": "scripted", "version": "1"}}),
            "tools/list" => json!({"tools": (0..tools).map(|n| json!({"name": format!("tool_{n}"),
                "description": "Does a thing", "inputSchema": {"type": "object"}})).collect::<Vec<_>>()}),
            "tools/call" => {
                if request["params"]["arguments"]["end"] == true {
                    return;
                }
                let name = request["params"]["name"].as_str().unwrap().to_string();
                let text = format!("ran {name}");
                calls.lock().unwrap().push(name);
                json!({"content": [{"type": "text", "text": text}]})
            }
            _ => Value::Null,
        };
        if request["id"].is_null() {
            ("202 Accepted", String::new(), Value::Null)
        } else if result.is_null() {
            (
                "200 OK",
                String::new(),
                json!({"jsonrpc": "2.0", "id": request["id"],
                "error": {"code": -32601, "message": "Method not found"}}),
            )
        } else {
            (
                "200 OK",
                String::new(),
                json!({"jsonrpc": "2.0", "id": request["id"], "result": result}),
            )
        }
    };
    let answer = if answer.is_null() {
        String::new()
    } else {
        answer.to_string()
    };
    let _ = write!(stream, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{extra}connection: close\r\ncontent-length: {}\r\n\r\n{answer}", answer.len());
    support::hang_up(stream);
}

/// What the browser does after the person agreed on `page`.
fn browse(page: &str) {
    let part = |key: &str| {
        let value = page
            .split(['?', '&'])
            .find_map(|p| p.strip_prefix(&format!("{key}=")));
        value
            .unwrap_or_else(|| panic!("{key} in {page}"))
            .to_string()
    };
    let redirect = part("redirect_uri").replace("%3A", ":").replace("%2F", "/");
    let rest = redirect.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    write!(
        stream,
        "GET /{path}?code=code-1&state={} HTTP/1.1\r\nhost: {host}\r\n\r\n",
        part("state")
    )
    .unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    assert!(answer.contains("Signed in"), "{answer}");
}
