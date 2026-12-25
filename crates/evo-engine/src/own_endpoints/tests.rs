//! docs/features/own-endpoints/spec.md, against a server on 127.0.0.1 that
//! speaks each API.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};

use super::*;
use crate::config::test_support::AgentDirEnv;

/// A model server: it lists two models and streams "OK". `key` is the
/// credential it wants, as the header line it must see.
struct Server {
    url: String,
    asked: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Server {
    fn start(key: Option<&'static str>, lists: bool) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::<Mutex<Vec<(String, Value)>>>::default();
        let seen = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(stream, key, lists, &seen);
            }
        });
        Self { url, asked }
    }

    fn heads(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        asked.iter().map(|(head, _)| head.clone()).collect()
    }
}

fn answer(
    mut stream: std::net::TcpStream,
    key: Option<&str>,
    lists: bool,
    seen: &Mutex<Vec<(String, Value)>>,
) {
    let mut lines = BufReader::new(stream.try_clone().unwrap());
    let mut head = String::new();
    while lines.read_line(&mut head).unwrap_or(0) > 2 {}
    let head = head.to_ascii_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: ")?.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    lines.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    seen.lock().unwrap().push((head.clone(), body));
    let path = head.split(' ').nth(1).unwrap_or_default();
    let json = "application/json";
    let events = "text/event-stream";
    let (status, kind, body) = if key.is_some_and(|key| !head.contains(key)) {
        // Some servers repeat what they refuse.
        let sent = head.replace(['\r', '\n'], " ");
        let body = json!({"error": {"message": format!("bad credential in {sent}")}});
        ("401 Unauthorized", json, body.to_string())
    } else {
        match path {
            "/v1/models" if lists => (
                "200 OK",
                json,
                json!({"data": [{"id": "small", "max_model_len": 32000}, {"id": "big"}]})
                    .to_string(),
            ),
            "/v1/chat/completions" => (
                "200 OK",
                events,
                concat!(
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"}}]}\n\n",
                    "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                )
                .into(),
            ),
            "/v1/responses" => (
                "200 OK",
                events,
                concat!(
                    "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\"}}\n\n",
                    "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"m1\",\"role\":\"assistant\",\"content\":[]}}\n\n",
                    "event: response.content_part.added\ndata: {\"type\":\"response.content_part.added\",\"output_index\":0,\"content_index\":0,\"item_id\":\"m1\",\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
                    "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"item_id\":\"m1\",\"delta\":\"OK\"}\n\n",
                    "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"m1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"OK\",\"annotations\":[]}]}}\n\n",
                    "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n"
                )
                .into(),
            ),
            "/v1/messages" => (
                "200 OK",
                events,
                concat!(
                    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
                    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"OK\"}}\n\n",
                    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
                    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
                )
                .into(),
            ),
            _ => ("404 Not Found", json, r#"{"error":"no such page"}"#.into()),
        }
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\nconnection: close\r\n\
         content-length: {}\r\n\r\n{body}",
        body.len()
    );
}

fn make(value: Value) -> Draft {
    draft(&json!({ "endpoint": value })).unwrap_or_else(|error| panic!("{error}"))
}

fn local(url: &str, api: &str) -> Value {
    json!({"name": "My server", "baseUrl": format!("{url}/v1"), "api": api,
           "models": [{"id": "small"}]})
}

fn row(id: &str) -> Value {
    let list = provider_settings::list(&[]);
    let rows = list["providers"].as_array().unwrap();
    rows.iter()
        .find(|row| row["id"] == id)
        .cloned()
        .unwrap_or(Value::Null)
}

/// The request line and the credential each API is asked with.
const SHAPES: [(&str, &str, &str); 3] = [
    (
        "openai-completions",
        "post /v1/chat/completions ",
        "authorization: bearer k-$ecret-1",
    ),
    (
        "openai-responses",
        "post /v1/responses ",
        "authorization: bearer k-$ecret-1",
    ),
    (
        "anthropic-messages",
        "post /v1/messages ",
        "x-api-key: k-$ecret-1",
    ),
];

/// FR-1, FR-2, FR-5, FR-7: with a key and a header, each API is listed,
/// tested, saved and then answers a chat through the shared resolver.
#[tokio::test]
async fn every_api_is_found_tested_saved_and_used() {
    for (api, asks, credential) in SHAPES {
        let _env = AgentDirEnv::new();
        let server = Server::start(Some(credential), true);
        let mut form = local(&server.url, api);
        form["apiKey"] = json!("k-$ecret-1");
        form["headers"] = json!([{"name": "X-Team", "value": "!blue $5"}]);
        form["models"] = json!([
            {"id": "small", "contextWindow": 32000, "maxTokens": 4000, "vision": true},
            {"id": "big", "name": "Big one", "reasoning": true}
        ]);

        let found = find_models(&make(form.clone())).await.unwrap();
        assert_eq!(found.len(), 2, "{api}");
        assert_eq!(found[1].context_window, Some(32000));
        let tested = test(&make(form.clone()), Some("big")).await.unwrap();
        assert_eq!(tested["ok"], true, "{api}: {tested}");
        assert_eq!(row("my-server"), Value::Null, "nothing is saved yet");

        let id = save(&make(form), &[]).unwrap();
        assert_eq!(id, "my-server");
        let resolved =
            crate::provider::resolve(None, Some("my-server/small"), None, None, None).unwrap();
        let model = &resolved.model;
        assert_eq!((model.context_window, model.max_tokens), (32000, 4000));
        assert!(model.input.contains(&evo_ai::InputModality::Image));
        let answer = resolved
            .provider
            .stream_simple(
                model,
                &evo_ai::Context::new(vec![evo_ai::types::Message::User(
                    evo_ai::types::UserMessage::new("hi", 0),
                )]),
                &Default::default(),
            )
            .await
            .result()
            .await
            .unwrap();
        assert_eq!(answer.error_message, None, "{api}");
        let heads = server.heads();
        assert_eq!(heads.len(), 3, "{api}: {heads:?}");
        assert!(heads[0].starts_with("get /v1/models "), "{}", heads[0]);
        for head in &heads {
            assert!(head.contains("x-team: !blue $5\r\n"), "{api}: {head}");
        }
        assert!(heads[1].starts_with(asks) && heads[2].starts_with(asks));

        // Any chat can choose either model, with what was typed about it.
        let catalog = crate::provider::catalog_all().unwrap();
        let big = catalog.iter().find(|m| m.id == "big" && m.provider == id);
        let big = big.unwrap();
        assert!(big.reasoning && big.name == "Big one");
        assert!(big.context_window > 0 && big.max_tokens > 0);
    }
}

/// FR-3: an endpoint without a key is asked without one, over each API.
#[tokio::test]
async fn an_endpoint_without_a_key_needs_none() {
    for (api, asks, _) in SHAPES {
        let _env = AgentDirEnv::new();
        let server = Server::start(None, true);
        let form = make(local(&server.url, api));
        let tested = test(&form, None).await.unwrap();
        assert_eq!(tested["ok"], true, "{api}: {tested}");
        save(&form, &[]).unwrap();
        let row = row("my-server");
        assert_eq!(row["connected"], true, "{api}");
        assert_eq!(row["endpoint"]["hasKey"], false);
        crate::provider::resolve(None, Some("my-server/small"), None, None, None).unwrap();
        let head = &server.heads()[0];
        assert!(head.starts_with(asks), "{head}");
        assert!(!head.contains("authorization") && !head.contains("x-api-key"));
    }
}

/// FR-4, NFR-1: secrets are in `auth.json` and nowhere else: not in the rows,
/// the database, an error or a debug print of what the engine lists.
#[tokio::test]
async fn secrets_are_never_sent_back() {
    let env = AgentDirEnv::new();
    let server = Server::start(Some("authorization: bearer right"), true);
    let mut form = local(&server.url, "openai-completions");
    form["apiKey"] = json!("wrong-key-123");
    form["headers"] = json!([{"name": "X-Pass", "value": "Basic hidden-456"}]);
    let id = save(&make(form.clone()), &[]).unwrap();

    let secret = |text: &str| text.contains("wrong-key-123") || text.contains("hidden-456");
    let row = row(&id);
    assert_eq!(row["endpoint"]["hasKey"], true);
    assert_eq!(row["endpoint"]["headers"], json!(["X-Pass"]));
    assert!(!secret(&row.to_string()));
    let catalog = crate::provider::catalog_all().unwrap();
    assert!(!secret(&serde_json::to_string(&catalog).unwrap()));

    // This server repeats the refused request in its error.
    let tested = test(&make(form.clone()), None).await.unwrap();
    assert_eq!(tested["ok"], false);
    assert!(!secret(&tested.to_string()), "{tested}");
    let refused = find_models(&make(form)).await.unwrap_err();
    assert!(refused.contains("rejected the credential"), "{refused}");
    assert!(!secret(&refused));

    let kept = std::fs::read_to_string(env.path().join("auth.json")).unwrap();
    assert!(secret(&kept));
    for file in std::fs::read_dir(env.path()).unwrap().flatten() {
        if file.file_name() != "auth.json" && file.path().is_file() {
            let bytes = std::fs::read(file.path()).unwrap();
            assert!(!secret(&String::from_utf8_lossy(&bytes)), "{file:?}");
        }
    }
    let odd = draft(&json!({"endpoint": {"baseUrl": {"k": "wrong-key-123"}}}));
    assert!(!secret(&odd.err().unwrap()));
}

/// FR-1, FR-4: a change keeps the secrets it does not name, removes the ones
/// it empties or drops, and never changes the id.
#[test]
fn a_change_keeps_what_it_does_not_name() {
    let _env = AgentDirEnv::new();
    let mut form = local("http://127.0.0.1:9", "openai-completions");
    form["apiKey"] = json!("k1");
    form["headers"] = json!([{"name": "A", "value": "1"}, {"name": "B", "value": "2"}]);
    let id = save(&make(form.clone()), &[]).unwrap();
    let second = save(&make(form.clone()), &[]).unwrap();
    assert_eq!(second, "my-server-2", "several can have one name");

    let secrets = |id: &str| {
        let secrets = secrets_of(&config::read_auth().unwrap(), id);
        (secrets.key, secrets.headers)
    };
    form["id"] = json!(id);
    form["name"] = json!("Renamed");
    form.as_object_mut().unwrap().remove("apiKey");
    form["headers"] = json!([{"name": "a"}, {"name": "C", "value": "3"}]);
    assert_eq!(save(&make(form.clone()), &[]).unwrap(), id);
    let want = |list: &[(&str, &str)]| -> BTreeMap<String, String> {
        list.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    assert_eq!(
        secrets(&id),
        (Some("k1".into()), want(&[("C", "3"), ("a", "1")]))
    );
    assert_eq!(row(&id)["label"], "Renamed");

    // `evo login` changes the key and leaves the headers.
    set_key(&id, "k2").unwrap();
    assert_eq!(secrets(&id).0.as_deref(), Some("k2"));
    assert_eq!(secrets(&id).1.len(), 2);

    form["apiKey"] = json!("");
    form["headers"] = json!([]);
    save(&make(form.clone()), &[]).unwrap();
    assert!(!config::read_auth().unwrap().contains_key(&id));

    provider_settings::remove(&id).unwrap();
    assert_eq!(row(&id), Value::Null);
    assert_eq!(row(&second)["connected"], true, "the other one stays");
    assert!(save(&make(form), &[]).is_err(), "a removed one is not back");
}

/// FR-6: what a person wrote in `models.json` stays byte for byte, still
/// works, and is shown without what it may hide.
#[test]
fn entries_written_by_hand_survive() {
    let env = AgentDirEnv::new();
    let file = env.path().join("models.json");
    let written = r#"{ // mine
  "providers": { "my-server": {
    "baseUrl": "http://me:pass-word@127.0.0.1:9/v1?token=tok-en", "api": "openai-completions",
    "apiKey": "hand-key", "headers": {"X-A": "hand-value"}, "extra": 1,
    "models": [{"id": "m", "input": ["text", "image"]}] } }
}"#;
    std::fs::write(&file, written).unwrap();
    let id = save(
        &make(local("http://127.0.0.1:9", "openai-completions")),
        &[],
    )
    .unwrap();
    assert_eq!(id, "my-server-2", "the id of an entry is taken");
    provider_settings::remove(&id).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written);

    let row = row("my-server");
    assert_eq!(row["source"], "models.json");
    assert_eq!(row["connected"], true);
    assert_eq!(row["baseUrl"], "http://127.0.0.1:9/v1");
    assert_eq!(row["endpoint"]["models"][0]["vision"], true);
    let text = row.to_string();
    for hidden in ["pass-word", "tok-en", "hand-key", "hand-value"] {
        assert!(!text.contains(hidden), "{hidden}");
    }
    crate::provider::resolve(None, Some("my-server/m"), None, None, None).unwrap();
}

/// FR-1: what cannot work is refused with the reason.
#[test]
fn a_form_that_cannot_work_is_refused() {
    let _env = AgentDirEnv::new();
    let good = local("http://127.0.0.1:9", "openai-completions");
    let refused = |key: &str, value: Value| {
        let mut form = good.clone();
        form[key] = value;
        save(&make(form), &[]).unwrap_err()
    };
    for (key, value, says) in [
        ("name", json!(" "), "a name"),
        ("baseUrl", json!(""), "Enter the address"),
        ("baseUrl", json!("localhost:8000"), "http://"),
        ("baseUrl", json!("http://a:b@host/v1"), "not in the address"),
        ("baseUrl", json!("https://host/v1?key=1"), "after ?"),
        ("api", json!("systemone"), "one of"),
        ("models", json!([]), "at least one"),
        ("models", json!([{"id": "a"}, {"id": "A"}]), "twice"),
        (
            "models",
            json!([{"id": "a", "contextWindow": 10, "maxTokens": 11}]),
            "larger",
        ),
        (
            "headers",
            json!([{"name": "a b", "value": "1"}]),
            "not a header",
        ),
        ("headers", json!([{"name": "Host", "value": "1"}]), "itself"),
        ("headers", json!([{"name": "A"}]), "Enter a value"),
        (
            "headers",
            json!([{"name": "A", "value": "1"}, {"name": "a", "value": "2"}]),
            "twice",
        ),
        ("apiKey", json!("a\nb"), "cannot be sent"),
        ("id", json!("deepseek"), "not there any more"),
    ] {
        let error = refused(key, value.clone());
        assert!(error.contains(says), "{key} {value}: {error}");
    }
}

#[test]
fn a_pasted_request_address_becomes_the_base_address() {
    for typed in [
        "https://host/v1/",
        "https://host/v1/chat/completions",
        "https://host/v1/responses",
        " https://host/v1/messages ",
        "https://host/v1/models",
    ] {
        assert_eq!(base_url(typed).unwrap(), "https://host/v1", "{typed}");
    }
}

/// FR-8: an id is new, and none that already means something.
#[test]
fn ids_are_readable_and_free() {
    let taken = |id: &str| ["openai", "lab", "lab-2"].contains(&id);
    assert_eq!(new_id("My  Server (LAN)", taken), "my-server-lan");
    assert_eq!(new_id("Lab", taken), "lab-3");
    assert_eq!(new_id("OpenAI", taken), "openai-2");
    assert_eq!(new_id("模型", taken), "endpoint");
    let _env = AgentDirEnv::new();
    let mut form = local("http://127.0.0.1:9", "openai-completions");
    form["name"] = json!("DeepSeek");
    assert_eq!(save(&make(form), &[]).unwrap(), "deepseek-2");
}

/// FR-7: a server that lists no models can still be used with typed ones.
#[tokio::test]
async fn a_server_without_a_list_says_what_to_do() {
    let _env = AgentDirEnv::new();
    let server = Server::start(None, false);
    let form = make(local(&server.url, "openai-completions"));
    let error = find_models(&form).await.unwrap_err();
    assert!(error.contains("type the models yourself"), "{error}");
    assert_eq!(test(&form, None).await.unwrap()["ok"], true);

    // Nothing listens on a port that was just given back.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", free.local_addr().unwrap());
    drop(free);
    let gone = make(local(&url, "openai-completions"));
    let says = format!("Could not reach {url}/v1");
    assert_eq!(find_models(&gone).await.unwrap_err(), says);
    assert_eq!(test(&gone, None).await.unwrap()["error"], says);
}
