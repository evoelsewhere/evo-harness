//! What every built-in connector is to the app (ADR 0030): plug and play.
//! The shell and the UI know only this interface and [`crate::all`]: a new
//! connector is a module of this crate that implements [`BuiltIn`] and is
//! added to the registry — no shell or UI code.
//!
//! A connector gives its card for Browse apps, its status for its page (an
//! account, a list of items such as apps with their state, an error), its
//! sign-in, and its tools; the shell lists the tools through the pool,
//! gates every call (the person's permission, a mate's grants, approval,
//! local files) and then calls [`BuiltIn::call`].

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use evo_vault::KeyStore;
use serde::Serialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// The card in Browse apps.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    /// Also its app server's name: `app:<id>`, and a mate's Apps entry.
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    /// More names it is found by.
    pub keywords: Vec<String>,
    /// The logo host's slug.
    pub logo_slug: String,
    pub tools_count: usize,
}

/// Where the connection is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Disconnected,
    SigningIn,
    Connected,
    /// The sign-in was refused later: sign in again.
    SignInAgain,
}

/// One line of the account (`Email`: `a@x.com`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Field {
    pub label: String,
    pub value: String,
}

/// How an item stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    /// Usable.
    Ok,
    /// Partly usable (read only).
    Limited,
    /// Not usable (not granted).
    Off,
}

/// One item of the page's list (an app, a workspace…).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub tone: Tone,
    /// The state in words (`Available`, `Read only`, `Tenant not supported`).
    pub label: String,
    /// Why, when not fully usable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Its icon: the logo host's slug.
    #[serde(rename = "logoSlug", skip_serializing_if = "Option::is_none")]
    pub logo_slug: Option<String>,
}

/// A problem: words, and the service's own code under Details.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

/// What the connector's page shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: State,
    /// Who is signed in, in short (an email).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_in_as: Option<String>,
    /// One line for lists (`8 of 13 apps allowed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// What it is and what it does with the person's data.
    pub about: String,
    pub account: Vec<Field>,
    /// The list's title (`Apps`) and its items.
    pub items_title: String,
    pub items: Vec<Item>,
    /// Shown above the list while nothing is known yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Problem>,
}

impl Status {
    /// A sign-in is kept (its tools are listed).
    pub fn kept(&self) -> bool {
        matches!(self.state, State::Connected | State::SignInAgain)
    }
}

/// What a call needs from its chat.
pub struct CallCtx {
    /// Where files are downloaded (the chat's or mate's folder).
    pub folder: PathBuf,
    pub cancel: CancellationToken,
}

/// Why a call did not run or failed.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// Not run: not connected, not granted, unknown… (asks nothing).
    Refused(String),
    Failed(String),
    /// The engine dropped the call.
    Cancelled,
}

impl CallError {
    pub fn message(&self) -> String {
        match self {
            CallError::Refused(m) | CallError::Failed(m) => m.clone(),
            CallError::Cancelled => String::new(),
        }
    }
}

/// Settings the app keeps for a connector (no secret): `evo.db`'s
/// `app_settings` in the app.
pub trait Settings: Send + Sync {
    fn get(&self, key: &str) -> Option<Value>;
    fn set(&self, key: &str, value: Value);
}

/// Told about every change of a connector: its id and status.
pub type OnChange = Arc<dyn Fn(&str, &Status) + Send + Sync>;

/// What the app hands every connector.
#[derive(Clone)]
pub struct Host {
    /// The keychain (with this build's account names).
    pub keys: Arc<dyn KeyStore>,
    /// Where sealed sign-ins are kept.
    pub dir: PathBuf,
    pub settings: Arc<dyn Settings>,
    /// Added to every settings key and vault name of a build other than the
    /// release one, so debug builds keep their own.
    pub suffix: Option<String>,
    pub on_change: OnChange,
}

impl Host {
    /// A settings key or vault name for this build.
    pub fn name(&self, base: &str) -> String {
        match &self.suffix {
            Some(id) => format!("{base}@{id}"),
            None => base.to_string(),
        }
    }
}

/// A built-in connector.
#[async_trait]
pub trait BuiltIn: Send + Sync {
    fn card(&self) -> Card;
    fn status(&self) -> Status;
    /// Sign in (`open` shows a page in the browser); resolves when it ends.
    async fn connect(&self, open: Box<dyn FnOnce(String) + Send>) -> Status;
    fn cancel(&self);
    async fn disconnect(&self) -> Result<Status, String>;
    /// MCP tool objects (`readOnlyHint` false for anything that changes something).
    fn tools(&self) -> Vec<Value>;
    /// Tools that always ask: they send, post or change something.
    fn write_tools(&self) -> Vec<String>;
    /// The argument of `tool` that names a local file to send (checked by
    /// the shell against the chat's places), if any.
    fn local_file_arg(&self, tool: &str) -> Option<&'static str>;
    /// Whether `tool` may run now, asking the service nothing.
    fn check(&self, tool: &str) -> Result<(), String>;
    async fn call(&self, tool: &str, args: &Value, ctx: &CallCtx) -> Result<Value, CallError>;

    /// The approval card: every argument, the text last and exact.
    fn describe(&self, tool: &str, args: &Value) -> String {
        describe(&self.card().name, tool, args)
    }
}

/// Every argument as `key: value`, then `text` or `body` exactly.
pub fn describe(name: &str, tool: &str, args: &Value) -> String {
    const TEXT: [&str; 2] = ["text", "body"];
    let mut lines = Vec::new();
    if let Some(map) = args.as_object() {
        for (key, value) in map.iter().filter(|(k, _)| !TEXT.contains(&k.as_str())) {
            let shown = match value {
                Value::String(s) => s.clone(),
                Value::Array(items) => items
                    .iter()
                    .map(|i| {
                        i.as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| i.to_string())
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                other => other.to_string(),
            };
            lines.push(format!("{key}: {shown}"));
        }
        for key in TEXT {
            if let Some(text) = map.get(key).and_then(Value::as_str) {
                lines.push(String::new());
                lines.push(text.to_string());
            }
        }
    }
    format!("{name} · {tool}\n{}", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_card_shows_the_exact_text_last() {
        let args = json!({"chat_id": "48:notes", "text": "Ship it\non Friday"});
        assert_eq!(
            describe("Microsoft 365", "send_chat_message", &args),
            "Microsoft 365 · send_chat_message\nchat_id: 48:notes\n\nShip it\non Friday"
        );
        let mail = json!({"to": ["a@x.com", "b@x.com"], "subject": "Q4", "body": "Hi"});
        assert!(describe("M", "send_mail", &mail).contains("to: a@x.com, b@x.com"));
    }
}
