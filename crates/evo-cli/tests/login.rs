//! `evo login` and `logout` (docs/features/command-line/spec.md, US-5).
//! The provider and its sign-in page are stand-ins on 127.0.0.1.

mod support;

use std::io::{BufRead, BufReader, Read, Write};

use base64::Engine as _;
use ring::rand::SecureRandom;
use serde_json::Value;
use sha2::Digest;
use support::{Live, World};

fn login(world: &World, more: &[&str], key: &str) -> support::Done {
    let url = format!("baseUrl={}", world.url);
    let mut args = vec!["login", "deepseek", "--key-stdin", "--set", &url];
    args.extend(more);
    world.run_with(&args, key.as_bytes())
}

fn row(world: &World, id: &str) -> Value {
    let providers = world.run(&["providers", "--json"]).json();
    let rows = providers["providers"].as_array().unwrap();
    rows.iter().find(|row| row["id"] == id).unwrap().clone()
}

fn saved(world: &World) -> String {
    std::fs::read_to_string(world.agent().join("auth.json")).unwrap_or_default()
}

#[test]
fn a_piped_key_connects_and_logout_forgets_it() {
    let world = World::new();
    let done = login(&world, &["--json"], "good-key\r\n");
    assert_eq!(done.code, Some(0), "{done:?}");
    let value = done.json();
    assert_eq!(value["ok"], true);
    assert_eq!(value["provider"], "deepseek");
    assert!(!format!("{done:?}").contains("good-key"));
    assert!(saved(&world).contains("good-key"));
    assert_eq!(row(&world, "deepseek")["connected"], true);

    let done = world.run(&["logout", "deepseek"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(!saved(&world).contains("good-key"));
    assert_eq!(row(&world, "deepseek")["connected"], false);
}

#[test]
fn a_decision_provider_connects_but_is_no_choice_of_model() {
    let world = World::new();
    let url = format!("baseUrl={}", world.url);
    let args = ["login", "typesafe", "--key-stdin", "--set", &url];
    let done = world.run_with(&args, b"good-key");
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.err.contains("(1 decision models)"), "{done:?}");
    assert_eq!(row(&world, "typesafe")["modelKind"], "decision");
    assert_eq!(row(&world, "deepseek")["modelKind"], "chat");
    assert!(!world.run(&["models"]).out.contains("typesafe"));
    let done = world.run(&["run", "--model", "typesafe/deepseek-chat", "hello"]);
    assert_ne!(done.code, Some(0), "{done:?}");
}

/// docs/features/own-endpoints/spec.md, FR-5: what the app's form saves over
/// the engine's protocol is a provider like any other here.
#[test]
fn an_endpoint_added_in_the_app_works_here() {
    let world = World::new();
    let save = serde_json::json!({"id": "1", "type": "save_endpoint", "endpoint": {
        "name": "Lab server", "baseUrl": world.url, "api": "openai-completions",
        "apiKey": "first-key", "models": [{"id": "llama"}]}});
    let mut child = world
        .evo(&["--mode", "rpc", "--no-session"])
        .env("EVO_CLI_ENGINE", "1")
        .env("EVO_CLI_PARENT", std::process::id().to_string())
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.as_mut().unwrap(), "{save}").unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut messages = lines.map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap());
    let answer = messages.find(|message| message["type"] == "response");
    // An engine does not exit by itself.
    child.kill().unwrap();
    child.wait().unwrap();
    let answer = answer.expect("an answer to save_endpoint");
    assert_eq!(answer["data"]["provider"]["id"], "lab-server", "{answer}");
    assert!(!answer.to_string().contains("first-key"), "{answer}");

    assert!(world.run(&["models"]).out.contains("lab-server/llama"));
    let done = world.run(&["run", "--json", "--model", "lab-server/llama", "hello"]);
    assert_eq!(done.json()["ok"], true, "{done:?}");
    assert_eq!(world.requests().last().unwrap()["model"], "llama");
    // The entry written by hand is still there, and listed.
    assert_eq!(row(&world, "fake")["connected"], true);

    let done = world.run_with(&["login", "lab-server", "--key-stdin"], b"second-key");
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(saved(&world).contains("second-key") && !saved(&world).contains("first-key"));
    let done = world.run(&["logout", "lab-server"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.err.contains("Lab server"), "{done:?}");
    assert!(!world.run(&["models"]).out.contains("lab-server"));
    assert!(!saved(&world).contains("second-key"));
}

#[test]
fn a_refused_key_is_an_error_that_does_not_show_it() {
    let world = World::new();
    let done = login(&world, &[], "wrong-key");
    assert_eq!(done.code, Some(1), "{done:?}");
    assert!(done.err.contains("does not answer"), "{done:?}");
    assert!(!format!("{done:?}").contains("wrong-key"));
}

#[test]
fn a_person_types_the_key() {
    let world = World::new();
    let url = format!("baseUrl={}", world.url);
    let args = ["login", "deepseek", "--interactive", "--set", &url];
    let mut live = Live::start(world.evo(&args));
    live.wait_for("not shown");
    live.say("");
    live.say("good-key");
    assert_eq!(live.exit_code(), Some(0), "{}", live.text());
    live.wait_for("Connected: DeepSeek");
    assert!(saved(&world).contains("good-key"));
}

#[test]
fn a_person_chooses_the_provider_from_a_list() {
    let world = World::new();
    let mut live = Live::start(world.evo(&["login", "--interactive"]));
    live.wait_for("another provider's name");
    live.say("99");
    live.say("deepseek");
    live.wait_for("not shown");
}

#[test]
fn keys_never_come_as_arguments_and_scripts_are_told_what_is_missing() {
    let world = World::new();
    for (args, says) in [
        (
            &["login", "deepseek", "--set", "apiKey=k-123"][..],
            "secret",
        ),
        (&["login", "deepseek"], "--key-stdin"),
        (&["login", "deepseek", "--set", "nope=1"], "no setting"),
        (&["login", "nobody"], "no provider"),
        (&["login"], "which provider"),
        (&["logout", "nobody"], "no provider"),
    ] {
        let done = world.run(args);
        assert_eq!(done.code, Some(2), "{done:?}");
        assert!(done.err.contains(says), "{args:?}: {done:?}");
        assert!(!done.err.contains("k-123"));
    }
    assert_eq!(login(&world, &[], " \n").code, Some(2));
    assert_eq!(saved(&world), "");
}

#[test]
fn logout_says_when_the_environment_still_connects() {
    let world = World::new();
    let mut evo = world.evo(&["logout", "deepseek"]);
    let output = evo.env("DEEPSEEK_API_KEY", "from-env").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("DEEPSEEK_API_KEY"), "{said}");
    assert!(!said.contains("from-env"));
}

/// Answer the sign-in page `url` as the provider's site does: the key sealed
/// for the public key in the link (`xiaomi_begin` in the engine).
fn sign_in_at(url: &str, payload: &str) {
    let url = [("%5F", "_"), ("%2D", "-"), ("%3A", ":"), ("%2F", "/")]
        .iter()
        .fold(url.to_string(), |url, (code, c)| url.replace(code, c));
    let part = |name: &str| {
        let value = url.split(&format!("{name}=")).nth(1).unwrap();
        value.split('&').next().unwrap().trim().to_string()
    };
    let encoding = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let theirs = encoding.decode(part("pk")).unwrap();
    let rng = ring::rand::SystemRandom::new();
    let ours =
        ring::agreement::EphemeralPrivateKey::generate(&ring::agreement::X25519, &rng).unwrap();
    let mut blob = ours.compute_public_key().unwrap().as_ref().to_vec();
    let theirs = ring::agreement::UnparsedPublicKey::new(&ring::agreement::X25519, &theirs[12..]);
    let key = ring::agreement::agree_ephemeral(ours, &theirs, |shared| {
        sha2::Sha256::digest(shared).to_vec()
    })
    .unwrap();
    let mut nonce = [0; 12];
    rng.fill(&mut nonce).unwrap();
    blob.extend(nonce);
    let key = ring::aead::UnboundKey::new(&ring::aead::AES_256_GCM, &key).unwrap();
    let mut sealed = payload.as_bytes().to_vec();
    ring::aead::LessSafeKey::new(key)
        .seal_in_place_append_tag(
            ring::aead::Nonce::assume_unique_for_key(nonce),
            ring::aead::Aad::empty(),
            &mut sealed,
        )
        .unwrap();
    blob.extend(sealed);
    let redirect = part("redirect_uri");
    let port = redirect
        .trim_end_matches('/')
        .rsplit(':')
        .next()
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let u = encoding.encode(blob);
    // In one piece, as a browser does: the engine reads the request once.
    let request = format!("GET /?u={u} HTTP/1.1\r\nhost: localhost\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let _ = stream.read_to_end(&mut Vec::new());
}

fn start_sign_in(world: &World, args: &[&str]) -> (Live, String) {
    let mut evo = world.evo(args);
    evo.env("MIMO_PLATFORM_URL", "http://127.0.0.1:9")
        .env("XIAOMI_BASE_URL", &world.url);
    let live = Live::start(evo);
    let text = live.wait_for("Waiting…");
    let url = text.lines().find(|line| line.starts_with("http")).unwrap();
    let url = url.to_string();
    (live, url)
}

#[test]
fn a_browser_sign_in_is_waited_for() {
    let world = World::new();
    let (mut live, url) = start_sign_in(&world, &["login", "xiaomi", "--no-browser"]);
    sign_in_at(&url, r#"{"sk":"good-key","uid":"mina"}"#);
    assert_eq!(live.exit_code(), Some(0), "{}", live.text());
    let text = live.wait_for("Connected: Xiaomi MiMo as mina");
    assert!(!text.contains("good-key"), "{text}");
    assert!(saved(&world).contains("good-key"));
}

#[test]
fn a_failed_sign_in_says_why() {
    let world = World::new();
    let (mut live, url) = start_sign_in(&world, &["login", "xiaomi", "--no-browser"]);
    sign_in_at(&url, r#"{"uid":"mina"}"#);
    assert_eq!(live.exit_code(), Some(1), "{}", live.text());
    live.wait_for("no API key for this account");
    assert_eq!(saved(&world), "");
}

#[test]
fn the_chat_sends_keys_elsewhere() {
    let world = World::new();
    let mut live = Live::start(world.evo(&["--interactive"]));
    live.wait_for("/quit to leave");
    live.say("/login deepseek");
    live.wait_for("a key typed here would be shown");
    live.say("/login");
    live.wait_for("codex");
    live.say("/quit");
    assert_eq!(live.exit_code(), Some(0));
}
