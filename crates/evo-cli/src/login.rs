//! `evo login` and `evo logout`: connect and disconnect model providers.
//!
//! The engine does the sign-ins, checks and saving, as for the app's
//! Settings → Providers. This side shows the page or code and reads keys,
//! which are never shown, taken as an argument or printed (FR-12).

use std::io::{IsTerminal, Read};
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::cli::{LoginArgs, Options};
use crate::engine::{Engine, Session};
use crate::say;
use crate::{text, Failure};

/// What to do when no model is connected.
pub const HOW_TO_CONNECT: &str =
    "Connect a provider with `evo login`, or in the Evo app: Settings → Providers";

fn string<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

pub async fn login(options: &Options, args: LoginArgs) -> Result<u8, Failure> {
    let mut values = Map::new();
    for pair in &args.set {
        let (name, value) = pair
            .split_once('=')
            .ok_or_else(|| Failure::Usage("--set takes name=value".into()))?;
        values.insert(name.trim().into(), json!(value.trim()));
    }
    if args.key_stdin {
        let mut key = String::new();
        std::io::stdin()
            .read_to_string(&mut key)
            .map_err(|_| Failure::Usage("the key on standard input is not text".into()))?;
        let key = key.trim_start_matches('\u{feff}').trim();
        if key.is_empty() || key.contains(char::is_whitespace) {
            return Err(Failure::Usage(
                "--key-stdin needs exactly one key on standard input".into(),
            ));
        }
        values.insert("apiKey".into(), json!(key));
    }
    let person =
        !options.json && !args.key_stdin && (options.interactive || std::io::stdin().is_terminal());

    let mut engine = start(options).await?;
    let result = connect(&mut engine, &args, values, person).await;
    engine.stop().await;
    let row = result?;
    if options.json {
        text::print_json(&json!({
            "ok": true,
            "provider": row["id"],
            "label": row["label"],
            "account": row["account"],
            "modelCount": row["modelCount"],
        }));
    } else {
        eprintln!("{}", connected(&row));
        eprintln!(
            "{}",
            match crate::info::cannot_chat(&row) {
                true =>
                    "Its models make decisions and cannot chat, so `evo models` does not list them.",
                false => "The Evo app uses it too. `evo models` lists the models.",
            }
        );
    }
    Ok(0)
}

/// An engine that needs no model: the one asked for may be of the provider
/// that is not connected yet.
async fn start(options: &Options) -> Result<Engine, Failure> {
    let options = Options {
        model: None,
        provider: None,
        ..options.clone()
    };
    Engine::start(&options, &Session::None, &[]).await
}

/// `Connected: DeepSeek (12 models)`, or `(2 decision models)`.
fn connected(row: &Value) -> String {
    let account = match row["account"].as_str() {
        Some(account) => format!(" as {account}"),
        None => String::new(),
    };
    text::clean(&format!(
        "Connected: {}{account} ({} {}models)",
        string(row, "label"),
        row["modelCount"],
        if crate::info::cannot_chat(row) {
            "decision "
        } else {
            ""
        }
    ))
}

async fn connect(
    engine: &mut Engine,
    args: &LoginArgs,
    mut values: Map<String, Value>,
    person: bool,
) -> Result<Value, Failure> {
    let answer = engine.request(json!({ "type": "get_providers" })).await?;
    let rows = answer["providers"].as_array().cloned().unwrap_or_default();
    let name = match &args.provider {
        Some(name) => name.clone(),
        None if person => pick(&rows, &answer["recommended"]).await?,
        None => {
            return Err(Failure::Usage(
                "which provider? `evo providers` lists them".into(),
            ))
        }
    };
    let row = find(&rows, &name)?;
    if row["supported"] != true {
        let why = row["unsupportedReason"].as_str();
        return Err(Failure::Failed(
            why.unwrap_or("Evo cannot use this provider yet").into(),
        ));
    }
    let fields = row["fields"].as_array().cloned().unwrap_or_default();
    check_values(row, &fields, &values, args.key_stdin)?;

    if values.is_empty() {
        let only_sign_in = row["login"].is_string();
        let sign_in = only_sign_in
            || row["keyLogin"].is_string()
                && (!person || {
                    eprintln!("  1. Sign in with the browser\n  2. Type an API key");
                    loop {
                        match read_line("Choose 1 or 2: ", false).await?.as_str() {
                            "1" => break true,
                            "2" => break false,
                            _ => {}
                        }
                    }
                });
        if sign_in {
            return browser(engine, row, args.no_browser).await;
        }
    }
    let label = string(row, "label");
    if person {
        eprintln!("{}", text::clean(&format!("{label} {}", key_page(row))));
        ask_fields(row, &fields, &mut values, args.no_browser).await?;
    }
    for field in &fields {
        let there = values.contains_key(string(field, "name"));
        if field["required"] == true && !there && !has_value(field) {
            let name = string(field, "name");
            let how = if field["secret"] == true {
                "pipe it to --key-stdin".to_string()
            } else {
                format!("--set {name}=…")
            };
            return Err(Failure::Usage(format!(
                "{label} needs: {} ({how})",
                string(field, "label")
            )));
        }
    }
    let command = json!({ "type": "set_provider", "provider": row["id"], "values": values });
    let saved = engine.request(command).await?;
    let row = &saved["provider"];
    if saved["discovery"]["ok"] == false {
        return Err(Failure::Failed(format!(
            "saved, but {label} does not answer: {}. Run `evo login {id}` again, or `evo logout {id}`",
            string(&saved["discovery"], "error"),
            id = string(row, "id"),
        )));
    }
    if row["connected"] != true {
        return Err(Failure::Failed(format!(
            "{label} is not connected: a key or another credential is missing"
        )));
    }
    Ok(row.clone())
}

/// The provider `name` means: its id, or a part of its label only it has.
fn find<'a>(rows: &'a [Value], name: &str) -> Result<&'a Value, Failure> {
    let name = name.trim().to_lowercase();
    if let Some(row) = rows.iter().find(|row| string(row, "id") == name) {
        return Ok(row);
    }
    let matches: Vec<&Value> = rows
        .iter()
        .filter(|row| {
            !name.is_empty()
                && (string(row, "id").contains(&name)
                    || string(row, "label").to_lowercase().contains(&name))
        })
        .collect();
    match matches[..] {
        [row] => Ok(row),
        [] => Err(Failure::Usage(format!(
            "no provider {name:?}. `evo providers` lists them"
        ))),
        _ => {
            let ids: Vec<&str> = matches.iter().map(|row| string(row, "id")).collect();
            Err(Failure::Usage(format!(
                "several providers match {name:?}: {}",
                ids.join(", ")
            )))
        }
    }
}

/// Refuse values the provider has no field for, and secrets in arguments:
/// other programs and the shell's history can read those.
fn check_values(
    row: &Value,
    fields: &[Value],
    values: &Map<String, Value>,
    key_stdin: bool,
) -> Result<(), Failure> {
    for name in values.keys() {
        let field = fields.iter().find(|field| string(field, "name") == name);
        let Some(field) = field else {
            let id = string(row, "id");
            return Err(Failure::Usage(if row["login"].is_string() {
                format!("{id} has a sign-in instead of settings: evo login {id}")
            } else {
                format!("{id} has no setting {name:?}")
            }));
        };
        if field["secret"] == true && !(name == "apiKey" && key_stdin) {
            return Err(Failure::Usage(format!(
                "{name} is a secret: type it when `evo login` asks, or use --key-stdin"
            )));
        }
    }
    Ok(())
}

fn has_value(field: &Value) -> bool {
    let set = |key: &str| field[key].as_str().is_some_and(|value| !value.is_empty());
    field["hasValue"] == true || set("fromEnv") || set("value")
}

async fn pick(rows: &[Value], recommended: &Value) -> Result<String, Failure> {
    let ids: Vec<&str> = recommended
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    for (at, id) in ids.iter().enumerate() {
        let row = rows.iter().find(|row| string(row, "id") == *id);
        let label = row.map_or(*id, |row| string(row, "label"));
        let on = row.is_some_and(|row| row["connected"] == true);
        let mark = if on { " (connected)" } else { "" };
        eprintln!("{:>3}. {}{mark}", at + 1, text::clean(label));
    }
    loop {
        let line = read_line("A number, or another provider's name: ", false).await?;
        match line.parse::<usize>() {
            Ok(number) => {
                if let Some(id) = number.checked_sub(1).and_then(|at| ids.get(at)) {
                    return Ok(id.to_string());
                }
            }
            Err(_) if !line.is_empty() => return Ok(line),
            Err(_) => {}
        }
    }
}

/// Ask for the key; for cloud providers for every field, since which ones are
/// needed depends on the others.
async fn ask_fields(
    row: &Value,
    fields: &[Value],
    values: &mut Map<String, Value>,
    no_browser: bool,
) -> Result<(), Failure> {
    let cloud = row["kind"] == "cloud";
    let page = Some(key_page(row)).filter(|page| !cloud && !no_browser && is_page(page));
    for field in fields {
        let name = string(field, "name");
        let required = field["required"] == true;
        let secret = field["secret"] == true;
        if values.contains_key(name) || !(cloud || required) {
            continue;
        }
        let there = has_value(field);
        let hint = match (field["fromEnv"].as_str(), field["value"].as_str()) {
            (Some(variable), _) => format!(" [from {variable}; Enter keeps it]"),
            (_, Some(value)) if !value.is_empty() => format!(" [{value}]"),
            _ if there => " [saved; Enter keeps it]".into(),
            _ if !required => " [Enter to skip]".into(),
            _ if secret && page.is_some() => " [Enter opens the page above]".into(),
            _ => String::new(),
        };
        let hidden = if secret { " (not shown)" } else { "" };
        let question = format!("{}{hint}{hidden}: ", string(field, "label"));
        loop {
            let value = read_line(&question, secret).await?;
            if !value.is_empty() {
                values.insert(name.into(), json!(value));
            } else if required && !there {
                if let Some(page) = page.filter(|_| secret) {
                    open(page);
                }
                continue;
            }
            break;
        }
    }
    Ok(())
}

// ── the browser sign-in ──────────────────────────────────────────────────────

/// Run `row`'s sign-in to its end; the provider's row after it.
async fn browser(engine: &mut Engine, row: &Value, no_browser: bool) -> Result<Value, Failure> {
    let id = string(row, "id");
    let begun = engine
        .request(json!({ "type": "provider_login", "provider": id }))
        .await?;
    let url = string(&begun["login"], "url").to_string();
    let code = begun["login"]["userCode"].as_str();
    show_page_with(string(row, "label"), &url, code, no_browser)?;
    say!("Waiting… (Ctrl+C to stop)");
    let reason = loop {
        let message = tokio::select! {
            message = engine.next() => message?,
            () = crate::pane::stopped() => {
                let cancel = json!({ "type": "provider_login_cancel", "provider": id });
                let _ = tokio::time::timeout(Duration::from_secs(2), engine.request(cancel)).await;
                return Err(Failure::Stopped);
            }
        };
        if message["type"] == "providers_changed" && message["provider"] == id {
            break string(&message, "reason").to_string();
        }
    };
    let answer = engine.request(json!({ "type": "get_providers" })).await?;
    let rows = answer["providers"].as_array().cloned().unwrap_or_default();
    let row = find(&rows, id)?;
    if reason == "login" && row["connected"] == true {
        return Ok(row.clone());
    }
    let error = row["loginState"]["error"].as_str();
    Err(Failure::Failed(
        error.unwrap_or("the sign-in did not finish").into(),
    ))
}

fn is_page(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url.contains(|c: char| c.is_control() || c.is_whitespace())
}

/// Where a person gets a key for `row`'s provider.
fn key_page(row: &Value) -> &str {
    match string(row, "id") {
        // The catalog has its manual; the key comes after a sign-in here.
        "opencode-go" => "https://opencode.ai/auth",
        _ => string(row, "docsUrl"),
    }
}

/// Show the sign-in page `url` of `label`, and open it.
pub fn show_page(label: &str, url: &str, no_browser: bool) -> Result<(), Failure> {
    show_page_with(label, url, None, no_browser)?;
    say!("Waiting… (Ctrl+C to stop)");
    Ok(())
}

fn show_page_with(
    label: &str,
    url: &str,
    code: Option<&str>,
    no_browser: bool,
) -> Result<(), Failure> {
    if !is_page(url) {
        return Err(Failure::Failed("the sign-in gave no page to open".into()));
    }
    say!("Sign in to {} here:\n{url}", text::clean(label));
    if let Some(code) = code {
        say!("Code: {}", text::clean(code));
    }
    if let Some(port) = callback_port(url).filter(|_| std::env::var_os("SSH_CONNECTION").is_some())
    {
        say!(
            "The browser must reach this computer. On yours, first run: ssh -L {port}:localhost:{port} <this computer>"
        );
    }
    if !no_browser {
        open(url);
    }
    Ok(())
}

/// The local port the sign-in page answers to (`redirect_uri` in `url`).
fn callback_port(url: &str) -> Option<u16> {
    let rest = ["localhost%3A", "127.0.0.1%3A"]
        .iter()
        .find_map(|host| url.split(host).nth(1))?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Open `url` in the person's browser, without a shell. The link is on the
/// screen, so a failure needs no message.
fn open(url: &str) {
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else {
        std::process::Command::new("xdg-open")
    };
    let _ = command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// `/login` in the chat: a browser sign-in on the chat's own engine.
pub async fn in_chat(engine: &mut Engine, name: &str) -> Result<(), String> {
    let done = async {
        let answer = engine.request(json!({ "type": "get_providers" })).await?;
        let rows = answer["providers"].as_array().cloned().unwrap_or_default();
        let can = |row: &&Value| row["login"].is_string() || row["keyLogin"].is_string();
        if name.is_empty() {
            let ids: Vec<&str> = rows.iter().filter(can).map(|r| string(r, "id")).collect();
            return Err(Failure::Usage(format!(
                "which one? /login {}. For API keys: /quit, then evo login",
                ids.join(" | ")
            )));
        }
        let row = find(&rows, name)?;
        if !can(&row) {
            return Err(Failure::Usage(format!(
                "a key typed here would be shown. Use /quit, evo login {}, then evo --continue",
                string(row, "id")
            )));
        }
        browser(engine, row, false).await
    }
    .await;
    match done {
        Ok(row) => {
            say!("{}. Use it with /model", connected(&row));
            Ok(())
        }
        Err(Failure::Stopped) => {
            say!("(stopped)");
            Ok(())
        }
        Err(Failure::Usage(error) | Failure::Failed(error)) => Err(error),
    }
}

// ── logout ───────────────────────────────────────────────────────────────────

pub async fn logout(options: &Options, name: &str) -> Result<u8, Failure> {
    let mut engine = start(options).await?;
    let result = async {
        let answer = engine.request(json!({ "type": "get_providers" })).await?;
        let rows = answer["providers"].as_array().cloned().unwrap_or_default();
        let row = find(&rows, name)?;
        let answer = engine
            .request(json!({ "type": "remove_provider", "provider": row["id"] }))
            .await?;
        // An endpoint of the person's own is gone, so it has no row any more.
        let mut left = answer["provider"].clone();
        if left.is_null() {
            left = json!({ "id": row["id"], "label": row["label"] });
        }
        Ok::<Value, Failure>(left)
    }
    .await;
    engine.stop().await;
    let row = result?;
    let label = string(&row, "label");
    if row["connected"] == true {
        let fields = row["fields"].as_array().into_iter().flatten();
        let variable = fields.filter_map(|field| field["fromEnv"].as_str()).next();
        return Err(Failure::Failed(format!(
            "what was saved for {label} is gone, but it stays connected through {}",
            variable.unwrap_or("your environment")
        )));
    }
    if options.json {
        text::print_json(&json!({ "ok": true, "provider": row["id"] }));
    } else {
        eprintln!(
            "{}",
            text::clean(&format!("Disconnected: {label}, here and in the Evo app"))
        );
    }
    Ok(0)
}

// ── reading the terminal ─────────────────────────────────────────────────────

/// One line from the person, trimmed. The end of the input stops.
async fn read_line(question: &str, hidden: bool) -> Result<String, Failure> {
    eprint!("{}", text::clean(question));
    let echo = if hidden && std::io::stdin().is_terminal() {
        // Never read a key that would show.
        Some(terminal::Hidden::start().map_err(|error| {
            Failure::Failed(format!(
                "could not hide what is typed ({error}). Use --key-stdin"
            ))
        })?)
    } else {
        None
    };
    let read = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|n| (n, line))
    });
    let line = tokio::select! {
        line = read => line,
        _ = tokio::signal::ctrl_c() => {
            drop(echo);
            return Err(Failure::Stopped);
        }
    };
    if echo.is_some() {
        eprintln!();
    }
    drop(echo);
    match line {
        Ok(Ok((1.., line))) => Ok(line.trim().to_string()),
        _ => Err(Failure::Failed("the input ended before an answer".into())),
    }
}

#[cfg(windows)]
mod terminal {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE,
    };

    /// The terminal does not show what is typed until this is dropped.
    pub struct Hidden(u32);

    impl Hidden {
        pub fn start() -> std::io::Result<Self> {
            let mut mode = 0;
            // SAFETY: the handle is this process's own standard input and
            // `mode` outlives the call.
            unsafe {
                let input = GetStdHandle(STD_INPUT_HANDLE);
                if GetConsoleMode(input, &mut mode) == 0
                    || SetConsoleMode(input, mode & !ENABLE_ECHO_INPUT) == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(Hidden(mode))
        }
    }

    impl Drop for Hidden {
        fn drop(&mut self) {
            // SAFETY: as above; no pointers.
            unsafe {
                SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), self.0);
            }
        }
    }
}

#[cfg(unix)]
mod terminal {
    use std::process::Command;

    /// The terminal does not show what is typed until this is dropped.
    pub struct Hidden(String);

    fn stty(setting: &str) -> std::io::Result<String> {
        // It works on its standard input, which is this terminal.
        let output = Command::new("stty")
            .arg(setting)
            .stdin(std::process::Stdio::inherit())
            .output()?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        } else {
            Err(std::io::Error::other("stty failed"))
        }
    }

    impl Hidden {
        pub fn start() -> std::io::Result<Self> {
            let before = stty("-g")?;
            stty("-echo")?;
            Ok(Hidden(before))
        }
    }

    impl Drop for Hidden {
        fn drop(&mut self) {
            let _ = stty(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_usage(result: Result<impl Sized, Failure>) -> bool {
        matches!(result, Err(Failure::Usage(_)))
    }

    #[test]
    fn opencodes_key_page_is_where_a_person_signs_in() {
        let row = json!({"id": "opencode-go", "docsUrl": "https://opencode.ai/docs/go/"});
        assert_eq!(key_page(&row), "https://opencode.ai/auth");
        let row = json!({"id": "x", "docsUrl": "https://x.example"});
        assert_eq!(key_page(&row), "https://x.example");
        assert!(!is_page("file:///c:/x") && !is_page("https://a b"));
    }

    #[test]
    fn a_name_finds_one_provider() {
        let rows = [
            json!({"id": "openai", "label": "OpenAI"}),
            json!({"id": "codex", "label": "OpenAI Codex"}),
            json!({"id": "zai", "label": "Z.ai"}),
        ];
        assert_eq!(find(&rows, "OpenAI").unwrap()["id"], "openai");
        assert_eq!(find(&rows, "cod").unwrap()["id"], "codex");
        assert!(is_usage(find(&rows, "open")));
        assert!(is_usage(find(&rows, "nope")));
        assert!(is_usage(find(&rows, "")));
    }

    #[test]
    fn a_secret_is_refused_as_an_argument() {
        let row = json!({"id": "x"});
        let fields = [
            json!({"name": "apiKey", "secret": true}),
            json!({"name": "baseUrl", "secret": false}),
        ];
        let values = |name: &str| Map::from_iter([(name.to_string(), json!("v"))]);
        assert!(is_usage(check_values(
            &row,
            &fields,
            &values("apiKey"),
            false
        )));
        assert!(check_values(&row, &fields, &values("apiKey"), true).is_ok());
        assert!(check_values(&row, &fields, &values("baseUrl"), false).is_ok());
        assert!(is_usage(check_values(
            &row,
            &fields,
            &values("typo"),
            false
        )));
    }

    #[test]
    fn the_callback_port_is_read_from_the_page() {
        let url = "https://a.example/x?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth";
        assert_eq!(callback_port(url), Some(1455));
        assert_eq!(callback_port("https://github.com/login/device"), None);
    }
}
