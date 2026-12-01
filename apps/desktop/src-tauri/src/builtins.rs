//! Built-in connectors in the running app (ADR 0030), plug and play: this
//! module knows only `evo_customize`'s registry and [`BuiltIn`] — never a
//! particular service (docs/features/microsoft-365/spec.md is the first).
//!
//! It sets every connector up with the keychain, a sealed-sign-in folder and
//! `app_settings` (each build its own), gives the windows their cards and
//! statuses (`builtin_*` commands, the `builtin-changed` event), hands the
//! pool a local app server for each one with a kept sign-in, and gates a
//! call: the connector's own check first (asks nothing), a local file
//! checked against the chat's places, then the call with the chat's folder.

use std::sync::Arc;

use evo_customize::builtin::{self, BuiltIn, CallCtx, CallError, Card, Host, Status};
use evo_mcp::{AppServer, ServerConfig};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

use crate::agent_tools::{ToolCtx, ToolOutput};
use crate::connected_apps::app::{build_keys, build_suffix, sync_pool};
use crate::connected_apps::files::{self, Places};
use crate::connected_apps::key::{DbSettings, Settings};

/// The event every window listens to: `{id, status}`.
pub const CHANGED: &str = "builtin-changed";

pub struct Builtins(pub Vec<Arc<dyn BuiltIn>>);

/// The app's settings as a connector's.
struct AppSettings(Arc<dyn Settings>);

impl builtin::Settings for AppSettings {
    fn get(&self, key: &str) -> Option<Value> {
        self.0.get(key)
    }
    fn set(&self, key: &str, value: Value) {
        self.0.set(key, value);
    }
}

pub fn setup(app: &AppHandle) {
    let suffix = build_suffix(app);
    let emitter = app.clone();
    let host = Host {
        keys: Arc::new(build_keys(app)),
        dir: crate::mcp::agent_dir().join(match &suffix {
            Some(id) => format!("builtin@{id}"),
            None => "builtin".to_string(),
        }),
        settings: Arc::new(AppSettings(Arc::new(DbSettings(app.clone())))),
        suffix,
        on_change: Arc::new(move |id, status| {
            let _ = emitter.emit(CHANGED, json!({"id": id, "status": status}));
        }),
    };
    app.manage(Builtins(evo_customize::all(&host)));
}

pub fn find(app: &AppHandle, id: &str) -> Option<Arc<dyn BuiltIn>> {
    let state = app.try_state::<Builtins>()?;
    state.0.iter().find(|b| b.card().id == id).cloned()
}

/// The connector of a pool key (`app:<id>`), if it is a built-in one.
pub fn id_of_server(key: &str) -> Option<&str> {
    key.strip_prefix("app:")
        .filter(|id| evo_customize::is_builtin(id))
}

/// A local app server for a connector: its tools, its writes always asking.
fn server_of(connector: &dyn BuiltIn) -> AppServer {
    AppServer {
        name: connector.card().id,
        config: ServerConfig::default(),
        defaults: Default::default(),
        tools: Some(connector.tools()),
        ask_by_default: connector.write_tools(),
    }
}

/// The pool's local app servers: every connector with a kept sign-in.
pub fn app_servers(app: &AppHandle) -> Vec<AppServer> {
    let Some(state) = app.try_state::<Builtins>() else {
        return Vec::new();
    };
    state
        .0
        .iter()
        .filter(|b| b.status().kept())
        .map(|b| server_of(b.as_ref()))
        .collect()
}

#[derive(Serialize)]
pub struct Entry {
    card: Card,
    status: Status,
}

fn connector(app: &AppHandle, id: &str) -> Result<Arc<dyn BuiltIn>, String> {
    find(app, id).ok_or_else(|| format!("No built-in connector \"{id}\"."))
}

/// Every connector with its status.
#[tauri::command]
pub fn builtin_list(app: AppHandle) -> Vec<Entry> {
    app.try_state::<Builtins>()
        .map(|s| {
            s.0.iter()
                .map(|b| Entry {
                    card: b.card(),
                    status: b.status(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Sign in in the browser; resolves when the sign-in ends.
#[tauri::command]
pub async fn builtin_connect(app: AppHandle, id: String) -> Result<Status, String> {
    let connector = connector(&app, &id)?;
    let opener = app.clone();
    let status = connector
        .connect(Box::new(move |url| {
            let _ = opener.opener().open_url(url, None::<&str>);
        }))
        .await;
    sync_pool(&app, false).await;
    Ok(status)
}

#[tauri::command]
pub fn builtin_cancel(app: AppHandle, id: String) -> Result<(), String> {
    connector(&app, &id)?.cancel();
    Ok(())
}

#[tauri::command]
pub async fn builtin_disconnect(app: AppHandle, id: String) -> Result<Status, String> {
    let status = connector(&app, &id)?.disconnect().await;
    sync_pool(&app, false).await;
    status
}

/// The local file argument `arg` of a call, checked against the chat's
/// places: its real path, or why it may not be sent.
fn local_file(args: &Value, arg: &str, places: &Places) -> Result<String, String> {
    let raw = args
        .get(arg)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("`{arg}` is required: the local file's full path."))?;
    let file = files::check(&format!("/{arg}"), raw, places)?;
    Ok(file.path.to_string_lossy().into_owned())
}

/// Before approval: the connector's own check (connected, granted; it asks
/// the service nothing) and a local file the call sends.
pub fn precheck(
    ctx: &ToolCtx,
    mate: Option<&evo_store::mates::Mate>,
    id: &str,
    tool: &str,
    args: &mut Value,
) -> Result<(), ToolOutput> {
    let connector = connector(&ctx.app, id).map_err(ToolOutput::error)?;
    connector.check(tool).map_err(ToolOutput::error)?;
    if let Some(arg) = connector.local_file_arg(tool) {
        let places = crate::connected_apps::run::places(ctx, mate);
        let path = local_file(args, arg, &places).map_err(ToolOutput::error)?;
        args[arg] = Value::String(path);
    }
    Ok(())
}

/// What the approval card shows.
pub fn describe(app: &AppHandle, id: &str, tool: &str, args: &Value) -> String {
    match find(app, id) {
        Some(connector) => connector.describe(tool, args),
        None => builtin::describe(id, tool, args),
    }
}

/// Run an approved call with the chat's folder.
pub async fn call(ctx: &ToolCtx, id: &str, tool: &str, args: &Value) -> ToolOutput {
    let connector = match connector(&ctx.app, id) {
        Ok(c) => c,
        Err(e) => return ToolOutput::error(e),
    };
    let call_ctx = CallCtx {
        folder: ctx.folder(),
        cancel: ctx.cancel.clone(),
    };
    match connector.call(tool, args, &call_ctx).await {
        Ok(result) => ToolOutput::text(result.to_string()),
        // The engine dropped the call: nobody waits for the answer.
        Err(CallError::Cancelled) => ToolOutput::text(""),
        Err(error) => ToolOutput::error(error.message()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_servers_are_known_by_their_pool_key() {
        assert_eq!(id_of_server("app:microsoft365"), Some("microsoft365"));
        assert_eq!(id_of_server("app:zapier"), None);
        assert_eq!(id_of_server("app:official_github"), None);
        assert_eq!(id_of_server("microsoft365"), None);
    }

    #[test]
    fn local_files_come_only_from_the_chats_places() {
        let chat = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let inside = chat.path().join("report.docx");
        let outside = elsewhere.path().join("secret.txt");
        std::fs::write(&inside, b"x").unwrap();
        std::fs::write(&outside, b"x").unwrap();
        let places = Places {
            roots: vec![chat.path().to_path_buf()],
            evo_data: vec![],
            mate_dir: None,
        };
        let ok = local_file(&json!({"path": inside.to_string_lossy()}), "path", &places).unwrap();
        assert!(ok.ends_with("report.docx"), "{ok}");
        assert!(local_file(&json!({"path": outside.to_string_lossy()}), "path", &places).is_err());
        assert!(local_file(&json!({}), "path", &places).is_err());
    }

    #[test]
    fn a_mate_gets_a_built_in_connector_only_when_its_apps_name_it() {
        use crate::agent_tools::mcp::ChatTool;
        use crate::connected_apps::gate::Apps;
        use crate::connected_apps::run::offered_to;
        let tool = ChatTool {
            name: "mcp__microsoft365__read_chat".into(),
            description: String::new(),
            input_schema: json!({}),
            permission: evo_mcp::Permission::Allow,
            server: "app:microsoft365".into(),
            tool: "read_chat".into(),
            read_only: true,
            instructions: None,
        };
        let named = vec![json!({"service": "microsoft365"})];
        let other = vec![json!({"service": "zapier"})];
        assert!(offered_to(&tool, &Apps::All, false));
        assert!(offered_to(&tool, &Apps::of_mate(Some(&named)), false));
        assert!(!offered_to(&tool, &Apps::of_mate(Some(&other)), false));
        assert!(
            !offered_to(&tool, &Apps::All, true),
            "a project that switched connected apps off"
        );
    }

    #[test]
    fn every_built_in_server_lists_its_tools_and_keeps_writes_asking() {
        use crate::connected_apps::key::MemorySettings;
        let host = Host {
            keys: Arc::new(evo_vault::MemoryKeys::default()),
            dir: std::env::temp_dir(),
            settings: Arc::new(AppSettings(Arc::new(MemorySettings::default()))),
            suffix: Some("test".into()),
            on_change: Arc::new(|_, _| {}),
        };
        for connector in evo_customize::all(&host) {
            let server = server_of(connector.as_ref());
            assert_eq!(server.name, connector.card().id);
            assert_eq!(
                server.tools.as_ref().map(Vec::len),
                Some(connector.card().tools_count)
            );
            assert_eq!(server.ask_by_default, connector.write_tools());
            // What the app keeps for it holds no secret.
            let kept = host.settings.get(&host.name(&connector.card().id));
            assert!(kept.is_none_or(|v| !v.to_string().contains("token")));
        }
    }
}
