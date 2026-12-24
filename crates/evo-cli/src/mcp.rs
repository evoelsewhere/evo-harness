//! `evo mcp`: the connectors, in the app's own files (FR-22).

use std::cell::RefCell;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Duration;

use evo_mcp::{auth, config::valid_name, ConfigFile, Permission, Pool, ServerConfig};
use serde_json::{json, Value};

use crate::cli::{AddArgs, McpCommand, Options, Permit};
use crate::ui::{self, Style};
use crate::{connectors, engine, login, text, Failure, EXIT_FAILED};

struct Files {
    agent_dir: PathBuf,
    folder: PathBuf,
    /// What was started, to end it also after a Ctrl+C.
    pools: RefCell<Vec<Pool>>,
}

/// Where a connector the person names comes from.
enum Found {
    Own(Box<ServerConfig>),
    /// Of the project's `.mcp.json`: its key in the pool.
    Project(String),
}

pub async fn mcp(options: &Options, command: McpCommand) -> Result<u8, Failure> {
    let files = Files {
        agent_dir: engine::agent_dir()?,
        folder: engine::work_dir(options)?,
        pools: RefCell::default(),
    };
    let work = async {
        match command {
            McpCommand::List => files.list(options).await,
            McpCommand::Show { name } => files.show(options, &name).await,
            McpCommand::Add(args) => files.add(options, args).await,
            McpCommand::Remove { name } => files.remove(options, &name),
            McpCommand::Enable { name } => files.switch(options, &name, true),
            McpCommand::Disable { name } => files.switch(options, &name, false),
            McpCommand::Permit {
                name,
                tool,
                permission,
            } => files.permit(options, &name, &tool, permission).await,
            McpCommand::Approve { name } => files.decide(options, &name, true).await,
            McpCommand::Deny { name } => files.decide(options, &name, false).await,
            McpCommand::Login { name, no_browser } => files.login(options, &name, no_browser).await,
            McpCommand::Logout { name } => files.logout(options, &name),
        }
    };
    let done = tokio::select! {
        done = work => done,
        _ = tokio::signal::ctrl_c() => Err(Failure::Stopped),
    };
    for pool in files.pools.take() {
        let _ = tokio::time::timeout(Duration::from_secs(5), pool.shutdown()).await;
    }
    done
}

fn say(options: &Options, name: &str, done: &str) -> Result<u8, Failure> {
    if options.json {
        text::print_json(&json!({ "ok": true, "name": name }));
    } else {
        text::print(&format!("{}\n", text::clean(done)));
        note();
    }
    Ok(0)
}

/// A server of a snapshot without the values of its variables and headers,
/// and of what looks like a key in its command line or address.
fn shown(server: &Value) -> Value {
    let names = |key: &str| -> Vec<String> {
        let values = server["config"][key].as_object();
        values
            .into_iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect()
    };
    let tools: Vec<Value> = server["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|tool| {
            json!({ "name": tool["name"], "exposedName": tool["exposedName"],
                "description": tool["description"], "readOnly": tool["readOnly"],
                "permission": tool["permission"] })
        })
        .collect();
    json!({
        "name": server["name"],
        "from": if server["project"].is_null() { "you" } else { "project" },
        "kind": server["kind"],
        "summary": without_keys(string(server, "summary")),
        "status": server["status"],
        "error": server["error"].as_str().map(without_keys),
        "signedIn": server["signedIn"],
        "env": names("env"),
        "headers": names("headers"),
        "tools": tools,
    })
}

/// A command line or an address without the values that may be secret.
pub fn without_keys(summary: &str) -> String {
    let secret = |name: &str| {
        let name = name.to_lowercase();
        [
            "key",
            "token",
            "secret",
            "password",
            "auth",
            "bearer",
            "credential",
        ]
        .iter()
        .any(|word| name.contains(word))
    };
    // A long run of letters and digits is a key wherever it stands.
    let random = |word: &str| {
        word.len() >= 20
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '=' | '+' | '~'))
            && word.chars().any(|c| c.is_ascii_digit())
            && word.chars().any(|c| c.is_ascii_alphabetic())
    };
    let mut hide_next = false;
    let mut shown = Vec::new();
    for word in summary.split_whitespace() {
        let hide = std::mem::take(&mut hide_next);
        shown.push(if let Some((scheme, rest)) = word.split_once("://") {
            let (address, query) = rest
                .split_once(['?', '#'])
                .map_or((rest, ""), |(a, _)| (a, "?…"));
            let (host, path) = address.split_at(address.find('/').unwrap_or(address.len()));
            let host = host.rsplit('@').next().unwrap_or(host);
            let path: Vec<&str> = path
                .split('/')
                .map(|part| if random(part) { "…" } else { part })
                .collect();
            format!("{scheme}://{host}{}{query}", path.join("/"))
        } else if let Some((name, _)) = word.split_once('=').filter(|(name, _)| secret(name)) {
            format!("{name}=…")
        } else if (hide && !word.starts_with('-')) || random(word) {
            "…".to_string()
        } else {
            let header = word.eq_ignore_ascii_case("bearer");
            hide_next = header || word.starts_with('-') && secret(word);
            word.to_string()
        });
    }
    shown.join(" ")
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

impl Files {
    fn path(&self) -> PathBuf {
        self.agent_dir.join("mcp.json")
    }

    fn auth_path(&self) -> PathBuf {
        self.agent_dir.join("mcp-auth.json")
    }

    fn load(&self) -> Result<ConfigFile, Failure> {
        Ok(ConfigFile::load(&self.path())?)
    }

    fn pool(&self) -> (Pool, tokio::sync::watch::Receiver<u64>) {
        let (pool, changes) = connectors::pool(&self.agent_dir);
        self.pools.borrow_mut().push(pool.clone());
        (pool, changes)
    }

    fn find(&self, name: &str) -> Result<Found, Failure> {
        if let Some(config) = self.load()?.servers.remove(name) {
            return Ok(Found::Own(Box::new(config)));
        }
        let project = self.pool().0.project_state(&self.folder);
        let mut servers = project["servers"].as_array().into_iter().flatten();
        match servers.find(|server| server["name"] == name) {
            Some(server) => Ok(Found::Project(string(server, "key").into())),
            None => Err(Failure::Usage(format!(
                "no connector {name} here. evo mcp list shows them"
            ))),
        }
    }

    /// Change the server `name` of the person's own file.
    fn change(
        &self,
        name: &str,
        change: impl FnOnce(&mut ConfigFile),
        project: &str,
    ) -> Result<(), Failure> {
        if let Found::Project(_) = self.find(name)? {
            return Err(Failure::Usage(format!(
                "{name} is in the project's .mcp.json. {project}"
            )));
        }
        let mut file = self.load()?;
        change(&mut file);
        Ok(file.save(&self.path())?)
    }

    /// Every server, connected if it can be; then those of the project that
    /// are not approved.
    async fn servers(&self) -> Result<Vec<Value>, Failure> {
        let (pool, mut changes) = self.pool();
        pool.start()?;
        pool.open_project(&self.folder).await?;
        connectors::settle(&pool, &mut changes).await;
        let snapshot = pool.snapshot();
        let project = pool.project_state(&self.folder);
        pool.shutdown().await;
        let connected = snapshot["servers"].as_array().into_iter().flatten();
        let mut servers: Vec<Value> = connected.map(shown).collect();
        for server in project["servers"].as_array().into_iter().flatten() {
            if server["approval"] != "approved" {
                servers.push(json!({ "name": server["name"], "from": "project",
                    "kind": server["kind"], "summary": server["summary"],
                    "status": server["approval"], "tools": [] }));
            }
        }
        Ok(servers)
    }

    async fn list(&self, options: &Options) -> Result<u8, Failure> {
        let servers = self.servers().await?;
        if options.json {
            text::print_json(&json!({ "servers": servers }));
            return Ok(0);
        }
        if servers.is_empty() {
            eprintln!("No connectors. Add one with: evo mcp add <name> <URL or command>");
        }
        for server in &servers {
            let (name, status) = (string(server, "name"), string(server, "status"));
            let count = server["tools"].as_array().map_or(0, Vec::len);
            let detail = match status {
                "connected" => format!("{count} tools"),
                "needs-auth" => format!("evo mcp login {name}"),
                "connecting" => "it did not answer in time".to_string(),
                "pending" => format!("this project would use: {}", string(server, "summary")),
                "off" => format!("evo mcp enable {name}"),
                _ => text::short(string(server, "error"), 200),
            };
            let line = text::clean(&format!("{name:<20} {detail}"));
            text::print(&format!(
                "{} {}\n",
                ui::status(&text::clean(status), 11),
                line.trim_end()
            ));
        }
        Ok(0)
    }

    async fn show(&self, options: &Options, name: &str) -> Result<u8, Failure> {
        self.find(name)?;
        let servers = self.servers().await?;
        let Some(server) = servers.iter().find(|server| server["name"] == name) else {
            return Err(Failure::Failed(format!("{name} could not be read")));
        };
        if options.json {
            text::print_json(server);
            return Ok(0);
        }
        let mut lines = vec![format!(
            "{name} · {} · {}",
            string(server, "status"),
            string(server, "summary")
        )];
        if let Some(error) = server["error"].as_str() {
            lines.push(error.to_string());
        }
        for (key, what) in [("env", "Variables"), ("headers", "Headers")] {
            let names: Vec<&str> = server[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !names.is_empty() {
                lines.push(format!("{what}: {}", names.join(", ")));
            }
        }
        let mut tools = Vec::new();
        for tool in server["tools"].as_array().into_iter().flatten() {
            let permission = ui::status(string(tool, "permission"), 6);
            let about = text::short(string(tool, "description"), 200);
            let line = format!("{:<28} {about}", string(tool, "name"));
            tools.push(format!("{permission} {}", in_columns(&line, 7)));
        }
        for line in lines {
            text::print(&format!("{}\n", text::clean(line.trim_end())));
        }
        for tool in tools {
            text::print(&format!("{}\n", tool.trim_end()));
        }
        Ok(0)
    }

    async fn add(&self, options: &Options, args: AddArgs) -> Result<u8, Failure> {
        let name = &args.name;
        if !valid_name(name) {
            return Err(Failure::Usage(
                "the name may use letters, digits, - and _ (at most 48)".into(),
            ));
        }
        if self.load()?.servers.contains_key(name) {
            return Err(Failure::Usage(format!(
                "there is a connector {name} already. evo mcp remove {name} first"
            )));
        }
        let config = config_of(&args).map_err(Failure::Usage)?;
        let (pool, _) = self.pool();
        pool.upsert(name, config, None).await?;
        self.told(options, name, &pool, "Added").await
    }

    /// How `name` connected, after a change to it.
    async fn told(
        &self,
        options: &Options,
        name: &str,
        pool: &Pool,
        done: &str,
    ) -> Result<u8, Failure> {
        let snapshot = pool.snapshot();
        pool.shutdown().await;
        let mut servers = snapshot["servers"].as_array().into_iter().flatten();
        let Some(server) = servers.find(|server| server["name"] == name) else {
            return Err(Failure::Failed(format!("{name} is gone")));
        };
        let connected = server["status"] == "connected";
        // A new server that wants a sign-in is as it should be.
        let fine = connected || (done == "Added" && server["status"] == "needs-auth");
        let problem = connectors::problem(server);
        if options.json {
            text::print_json(
                &json!({ "ok": fine, "name": name, "status": server["status"],
                "error": if fine { None } else { problem }, "server": shown(server) }),
            );
        } else {
            let count = server["tools"].as_array().map_or(0, Vec::len);
            let state = if connected {
                format!("connected, {count} tools")
            } else {
                "not connected".into()
            };
            text::print(&format!("{done}: {name} ({state})\n"));
            if let Some(problem) = problem {
                ui::warn(&problem);
            }
            note();
        }
        Ok(if fine { 0 } else { EXIT_FAILED })
    }

    fn remove(&self, options: &Options, name: &str) -> Result<u8, Failure> {
        let remove = |file: &mut ConfigFile| {
            file.servers.remove(name);
        };
        self.change(
            name,
            remove,
            &format!("Stop using it with: evo mcp deny {name}"),
        )?;
        self.forget(name)?;
        say(options, name, &format!("Removed: {name}"))
    }

    fn switch(&self, options: &Options, name: &str, on: bool) -> Result<u8, Failure> {
        let switch = |file: &mut ConfigFile| {
            if let Some(server) = file.servers.get_mut(name) {
                server.disabled = !on;
            }
        };
        self.change(name, switch, "Use evo mcp approve or evo mcp deny")?;
        say(
            options,
            name,
            &format!("{name} is {}", if on { "on" } else { "off" }),
        )
    }

    async fn permit(
        &self,
        options: &Options,
        name: &str,
        tool: &str,
        permission: Permit,
    ) -> Result<u8, Failure> {
        let permission = match permission {
            Permit::Allow => Permission::Allow,
            Permit::Ask => Permission::Ask,
            Permit::Block => Permission::Block,
        };
        // Connected, to know the tool: a slip in a name would protect nothing.
        let found = self.find(name)?;
        let (pool, mut changes) = self.pool();
        let key = match found {
            Found::Own(config) => {
                pool.upsert(name, *config, Some(name)).await?;
                name.to_string()
            }
            Found::Project(key) => {
                pool.open_project(&self.folder).await?;
                connectors::settle(&pool, &mut changes).await;
                key
            }
        };
        let snapshot = pool.snapshot();
        let mut servers = snapshot["servers"].as_array().into_iter().flatten();
        let server = servers.find(|server| server["key"] == key.as_str());
        let tools = server.and_then(|server| server["tools"].as_array());
        let known = tools.is_some_and(|tools| tools.iter().any(|t| t["name"] == tool));
        let saved = if known {
            pool.set_permission(&key, tool, permission)
                .map_err(Failure::Failed)
        } else {
            let why = server.and_then(connectors::problem);
            Err(why.map_or_else(
                || Failure::Usage(format!("{name} has no tool {tool}. evo mcp show {name}")),
                Failure::Failed,
            ))
        };
        pool.shutdown().await;
        saved?;
        let word = json!(permission);
        say(
            options,
            name,
            &format!("{name} {tool}: {}", word.as_str().unwrap_or_default()),
        )
    }

    async fn decide(&self, options: &Options, name: &str, approved: bool) -> Result<u8, Failure> {
        let (pool, mut changes) = self.pool();
        let project = pool.project_state(&self.folder);
        let mut servers = project["servers"].as_array().into_iter().flatten();
        if !servers.any(|server| server["name"] == name) {
            return Err(Failure::Usage(format!(
                "this project's .mcp.json has no connector {name}"
            )));
        }
        pool.set_project_approval(&self.folder, name, approved)
            .await?;
        if !approved {
            return say(options, name, &format!("Denied: {name}"));
        }
        connectors::settle(&pool, &mut changes).await;
        self.told(options, name, &pool, "Approved").await
    }

    async fn login(&self, options: &Options, name: &str, no_browser: bool) -> Result<u8, Failure> {
        let found = self.find(name)?;
        let (pool, mut changes) = self.pool();
        let key = match found {
            Found::Own(config) if config.url.is_some() => {
                pool.upsert(name, *config, Some(name)).await?;
                name.to_string()
            }
            Found::Own(_) => {
                return Err(Failure::Usage(format!(
                    "{name} runs a command: it has no sign-in here"
                )))
            }
            Found::Project(key) => {
                pool.open_project(&self.folder).await?;
                connectors::settle(&pool, &mut changes).await;
                key
            }
        };
        let mut shown = Ok(());
        let done = pool
            .sign_in(&key, |url| shown = login::show_page(name, &url, no_browser))
            .await;
        shown?;
        match done {
            // `evo_mcp::auth::sign_in` completes the sign-in a second time,
            // which rmcp 3.9 refuses: the token is there, the connection not.
            Err(error)
                if error.ends_with("Not in session state")
                    && auth::signed_in(&self.auth_path(), &key) =>
            {
                pool.connect(&key).await;
            }
            done => done?,
        }
        self.told(options, name, &pool, "Signed in").await
    }

    fn logout(&self, options: &Options, name: &str) -> Result<u8, Failure> {
        let key = match self.find(name)? {
            Found::Own(_) => name.to_string(),
            Found::Project(key) => key,
        };
        self.forget(&key)?;
        say(options, name, &format!("Signed out: {name}"))
    }

    fn forget(&self, key: &str) -> Result<(), Failure> {
        Ok(auth::sign_out(&self.auth_path(), key)?)
    }
}

/// The connectors as a check of `evo doctor`.
pub async fn check(options: &Options) -> Result<(&'static str, String), Failure> {
    let files = Files {
        agent_dir: engine::agent_dir()?,
        folder: engine::work_dir(options)?,
        pools: RefCell::default(),
    };
    let servers = match files.servers().await {
        Ok(servers) => servers,
        Err(failure) => return Ok(("fail", failure.message())),
    };
    let is = |status: &'static str| {
        servers
            .iter()
            .filter(move |s| s["status"] == status)
            .count()
    };
    let connected = is("connected");
    let problems: Vec<String> = servers
        .iter()
        .filter(|server| !matches!(string(server, "status"), "pending" | "denied"))
        .filter_map(connectors::problem)
        .collect();
    let mut detail = format!("{connected} connected");
    if is("pending") > 0 {
        detail.push_str(&format!(", {} of this project not approved", is("pending")));
    }
    for problem in &problems {
        detail.push_str(&format!("; {problem}"));
    }
    Ok((if problems.is_empty() { "ok" } else { "warn" }, detail))
}

/// `evo mcp add`'s arguments as a server.
fn config_of(args: &AddArgs) -> Result<ServerConfig, String> {
    let mut config = ServerConfig::default();
    let (target, rest) = args.target.split_first().ok_or("which URL or command?")?;
    let pairs = |list: &[String], at: char, form: &str| {
        list.iter()
            .map(|pair| {
                let (key, value) = pair.split_once(at).ok_or(format!("write it as {form}"))?;
                Ok((key.trim().to_string(), value.trim_start().to_string()))
            })
            .collect::<Result<_, String>>()
    };
    if target.starts_with("https://") || target.starts_with("http://") {
        if !rest.is_empty() {
            return Err("options come before the URL, and nothing after it".into());
        }
        if !args.env.is_empty() {
            return Err("--env is for a command; use --header with a URL".into());
        }
        config.kind = args.sse.then(|| "sse".to_string());
        config.url = Some(target.clone());
        config.headers = pairs(&args.header, ':', "--header \"Name: value\"")?;
    } else {
        if args.sse || !args.header.is_empty() {
            return Err("--sse and --header are for a URL".into());
        }
        config.command = Some(target.clone());
        config.args = rest.to_vec();
        config.env = pairs(&args.env, '=', "--env NAME=value")?;
    }
    config.transport()?;
    Ok(config)
}

/// `line`, clean, on one row of a terminal after `used` columns; whole
/// anywhere else.
fn in_columns(line: &str, used: usize) -> String {
    if !ui::on_output() {
        return text::clean(line);
    }
    ui::fit_spaced(line, ui::width().saturating_sub(used))
}

/// Tell a person that a running app reads the file only when it starts.
pub fn note() {
    if std::io::stderr().is_terminal() {
        let note = "(an open Evo app sees this after a restart)";
        eprintln!("{}", ui::paint(Style::Dim, note));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_not_shown() {
        for (summary, shown) in [
            (
                "npx -y @scope/server --dir C:/work",
                "npx -y @scope/server --dir C:/work",
            ),
            (
                "srv --api-key SECRET --port 80",
                "srv --api-key … --port 80",
            ),
            ("srv --token=SECRET API_KEY=x", "srv --token=… API_KEY=…"),
            ("srv sk-0123456789abcdef0123456789", "srv …"),
            (
                "https://me:pw@a.test/mcp?token=SECRET",
                "https://a.test/mcp?…",
            ),
            (
                "https://a.test/s/0123456789abcdef0123456789/mcp",
                "https://a.test/s/…/mcp",
            ),
        ] {
            assert_eq!(without_keys(summary), shown);
        }
    }
}
