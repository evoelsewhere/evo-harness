//! Microsoft 365 built into Evo (docs/features/microsoft-365/spec.md;
//! plan 3; ADR 0030): the person's Microsoft sign-in and what their
//! organisation granted.
//!
//! * [`auth`]: sign-in, renewal, tokens' claims, refusals in plain words;
//! * [`apps`]: the 13 apps and their state for the granted permissions;
//! * [`graph`]: Microsoft Graph requests;
//! * [`tools`]: every tool and what it calls.
//!
//! [`Service`] holds the state. Tokens live only in a [`SecretStore`] (an
//! `evo-vault` sealed file whose key is in the keychain, [`VaultStore`]) and
//! in memory; the [`Profile`] (account, granted permissions, state) holds
//! no secret and is handed to the app to keep (`OnChange`), so the app knows
//! the state at start without opening the keychain.

pub mod apps;
pub mod auth;
mod connector;
#[cfg(test)]
pub(crate) mod fake;
pub mod graph;
pub mod tools;

pub use connector::{card, Microsoft365};

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use evo_vault::{KeyStore, Vault};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub use auth::{Account, AuthError, Endpoints};
pub use graph::GraphError;

/// The connector's name: its app server is `app:microsoft365`.
pub const NAME: &str = "microsoft365";
/// The vault (and keychain account) the sign-in is sealed in.
pub const VAULT: &str = "builtin:microsoft365";
/// Renew this long before the access token ends.
const RENEW_BEFORE: Duration = Duration::from_secs(5 * 60);

pub use crate::builtin::{CallCtx, State};

/// What the app keeps (no secret, NFR-1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub account: Account,
    pub scopes: Vec<String>,
    pub state: State,
}

/// The tokens, kept only sealed and in memory.
#[derive(Clone, Serialize, Deserialize)]
pub struct Secret {
    pub refresh_token: String,
    pub access_token: String,
    pub expires_at_ms: u64,
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Where the tokens are kept. Calls may block (the keychain).
pub trait SecretStore: Send + Sync {
    fn load(&self) -> Result<Option<Secret>, String>;
    fn save(&self, secret: &Secret) -> Result<(), String>;
    fn clear(&self) -> Result<(), String>;
}

/// The tokens sealed with `evo-vault` in `dir` (file and keychain account
/// [`VAULT`]).
pub struct VaultStore {
    keys: Arc<dyn KeyStore>,
    dir: PathBuf,
}

impl VaultStore {
    pub fn new(keys: Arc<dyn KeyStore>, dir: PathBuf) -> Self {
        Self { keys, dir }
    }

    fn vault(&self) -> Vault<'_> {
        Vault::new(self.keys.as_ref(), &self.dir, VAULT)
    }
}

impl SecretStore for VaultStore {
    fn load(&self) -> Result<Option<Secret>, String> {
        match self.vault().get("session")? {
            Some(value) => serde_json::from_value(value)
                .map(Some)
                .map_err(|_| "the Microsoft 365 sign-in is damaged".to_string()),
            None => Ok(None),
        }
    }

    fn save(&self, secret: &Secret) -> Result<(), String> {
        let value = serde_json::to_value(secret).map_err(|e| e.to_string())?;
        self.vault().set("session", value)
    }

    fn clear(&self) -> Result<(), String> {
        self.vault().clear()
    }
}

/// Tokens in memory, for tests.
#[derive(Default)]
pub struct MemoryStore(Mutex<Option<Secret>>);

impl MemoryStore {
    pub fn has(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }
}

impl SecretStore for MemoryStore {
    fn load(&self) -> Result<Option<Secret>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, secret: &Secret) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(secret.clone());
        Ok(())
    }
    fn clear(&self) -> Result<(), String> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

/// A problem for the page: words, and Microsoft's code under Details.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

/// What the page shows (FR-4).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    pub apps: Vec<apps::AppStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Problem>,
}

/// Why a call cannot get a token.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenError {
    NotConnected,
    SignInAgain,
    Offline(String),
}

impl TokenError {
    pub fn message(&self) -> String {
        match self {
            TokenError::NotConnected => "Microsoft 365 is not connected. The person can connect it in Customize → Connectors → Browse apps.".into(),
            TokenError::SignInAgain => "Microsoft 365 needs signing in again: the person can do it on its page in Customize → Connectors.".into(),
            TokenError::Offline(why) => format!("Microsoft 365 cannot be reached: {why}"),
        }
    }
}

/// Told about every change: the profile to keep (`None`: forget it) and
/// the status to show.
pub type OnChange = Arc<dyn Fn(Option<&Profile>, &Status) + Send + Sync>;

struct Inner {
    http: reqwest::Client,
    endpoints: Endpoints,
    store: Arc<dyn SecretStore>,
    profile: Mutex<Option<Profile>>,
    /// The sign-in under way: its number and cancel token.
    signing_in: Mutex<Option<(u64, CancellationToken)>>,
    attempts: std::sync::atomic::AtomicU64,
    error: Mutex<Option<Problem>>,
    /// The tokens once loaded; also the renewal lock (one at a time).
    secret: tokio::sync::Mutex<Option<Secret>>,
    on_change: OnChange,
}

/// The Microsoft 365 connection.
#[derive(Clone)]
pub struct Service(Arc<Inner>);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("evo")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()
        .expect("an HTTP client")
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

impl Service {
    /// `profile`: what the app kept from last time.
    pub fn new(
        endpoints: Endpoints,
        store: Arc<dyn SecretStore>,
        profile: Option<Profile>,
        on_change: OnChange,
    ) -> Self {
        // A sign-in that was under way when the app stopped is not one.
        let profile =
            profile.filter(|p| p.state != State::SigningIn && p.state != State::Disconnected);
        Service(Arc::new(Inner {
            http: http_client(),
            endpoints,
            store,
            profile: Mutex::new(profile),
            signing_in: Mutex::new(None),
            attempts: std::sync::atomic::AtomicU64::new(0),
            error: Mutex::new(None),
            secret: tokio::sync::Mutex::new(None),
            on_change,
        }))
    }

    pub fn endpoints(&self) -> &Endpoints {
        &self.0.endpoints
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.0.http
    }

    pub fn profile(&self) -> Option<Profile> {
        self.0.profile.lock().unwrap().clone()
    }

    /// The granted permissions (empty when not connected).
    pub fn scopes(&self) -> Vec<String> {
        self.profile().map(|p| p.scopes).unwrap_or_default()
    }

    pub fn status(&self) -> Status {
        let profile = self.profile();
        let signing_in = self.0.signing_in.lock().unwrap().is_some();
        let state = match (&profile, signing_in) {
            (_, true) => State::SigningIn,
            (Some(p), false) => p.state,
            (None, false) => State::Disconnected,
        };
        Status {
            state,
            account: profile.as_ref().map(|p| p.account.clone()),
            apps: apps::statuses(&profile.map(|p| p.scopes).unwrap_or_default()),
            error: self.0.error.lock().unwrap().clone(),
        }
    }

    fn notify(&self) {
        let profile = self.profile();
        (self.0.on_change)(profile.as_ref(), &self.status());
    }

    fn set_error(&self, error: Option<Problem>) {
        *self.0.error.lock().unwrap() = error;
    }

    /// Sign in in the browser (`open` shows the page). Connecting again
    /// replaces the earlier sign-in (FR-10) once the new one succeeds.
    pub async fn sign_in(&self, open: impl FnOnce(String)) -> Result<Status, AuthError> {
        let cancel = CancellationToken::new();
        let attempt = self
            .0
            .attempts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some((_, old)) = self
            .0
            .signing_in
            .lock()
            .unwrap()
            .replace((attempt, cancel.clone()))
        {
            old.cancel();
        }
        self.set_error(None);
        self.notify();
        let result = self.sign_in_inner(open, &cancel).await;
        {
            let mut current = self.0.signing_in.lock().unwrap();
            // A newer attempt owns the flag now.
            if current.as_ref().is_some_and(|(n, _)| *n == attempt) {
                *current = None;
            }
        }
        match &result {
            Ok(()) => self.set_error(None),
            Err(AuthError::Cancelled) => {}
            Err(error) => self.set_error(Some(Problem {
                message: error.message(),
                details: error.details(),
            })),
        }
        self.notify();
        result.map(|()| self.status())
    }

    async fn sign_in_inner(
        &self,
        open: impl FnOnce(String),
        cancel: &CancellationToken,
    ) -> Result<(), AuthError> {
        let ret = auth::Return::bind().await?;
        let redirect = ret.redirect.clone();
        let pkce = auth::pkce();
        let state = auth::random_state();
        open(auth::authorize_url(
            &self.0.endpoints,
            &redirect,
            &state,
            &pkce.challenge,
        ));
        let code = tokio::time::timeout(auth::SIGN_IN_TIMEOUT, ret.code(&state, cancel))
            .await
            .map_err(|_| AuthError::TimedOut)??;
        let answer = auth::exchange(
            &self.0.http,
            &self.0.endpoints,
            &code,
            &redirect,
            &pkce.verifier,
        )
        .await?;
        let refresh_token = answer
            .refresh_token
            .clone()
            .ok_or_else(|| AuthError::Refused {
                message: "Microsoft gave no renewal token, so the sign-in cannot last.".into(),
                details: String::new(),
            })?;
        let secret = Secret {
            refresh_token,
            access_token: answer.access_token.clone(),
            expires_at_ms: now_ms() + answer.expires_in.unwrap_or(3600) * 1000,
        };
        let store = self.0.store.clone();
        let saved = secret.clone();
        blocking(move || store.save(&saved))
            .await
            .map_err(AuthError::Failed)?;
        let profile = Profile {
            account: auth::account_of(answer.id_token.as_deref(), &answer.access_token),
            scopes: auth::scopes_of(&answer.access_token),
            state: State::Connected,
        };
        *self.0.secret.lock().await = Some(secret);
        *self.0.profile.lock().unwrap() = Some(profile);
        Ok(())
    }

    /// Stop a sign-in under way.
    pub fn cancel_sign_in(&self) {
        if let Some((_, cancel)) = self.0.signing_in.lock().unwrap().take() {
            cancel.cancel();
        }
        self.notify();
    }

    /// Forget the sign-in on this computer (FR-10).
    pub async fn disconnect(&self) -> Result<Status, String> {
        if let Some((_, cancel)) = self.0.signing_in.lock().unwrap().take() {
            cancel.cancel();
        }
        *self.0.secret.lock().await = None;
        *self.0.profile.lock().unwrap() = None;
        self.set_error(None);
        let store = self.0.store.clone();
        let cleared = blocking(move || store.clear()).await;
        self.notify();
        cleared.map(|()| self.status())
    }

    fn sign_in_again(&self) {
        if let Some(profile) = self.0.profile.lock().unwrap().as_mut() {
            profile.state = State::SignInAgain;
        }
        self.notify();
    }

    /// A usable access token: renewed when due, one renewal at a time
    /// (FR-11). A refused renewal asks to sign in again.
    pub async fn access_token(&self) -> Result<String, TokenError> {
        match self.profile().map(|p| p.state) {
            None => return Err(TokenError::NotConnected),
            Some(State::SignInAgain) => return Err(TokenError::SignInAgain),
            _ => {}
        }
        let mut guard = self.0.secret.lock().await;
        if guard.is_none() {
            let store = self.0.store.clone();
            let loaded = blocking(move || store.load())
                .await
                .map_err(TokenError::Offline)?;
            match loaded {
                Some(secret) => *guard = Some(secret),
                None => {
                    drop(guard);
                    self.sign_in_again();
                    return Err(TokenError::SignInAgain);
                }
            }
        }
        let secret = guard.as_ref().expect("loaded").clone();
        if now_ms() + (RENEW_BEFORE.as_millis() as u64) < secret.expires_at_ms {
            return Ok(secret.access_token);
        }
        match auth::renew(&self.0.http, &self.0.endpoints, &secret.refresh_token).await {
            Ok(answer) => {
                let fresh = Secret {
                    refresh_token: answer.refresh_token.clone().unwrap_or(secret.refresh_token),
                    access_token: answer.access_token.clone(),
                    expires_at_ms: now_ms() + answer.expires_in.unwrap_or(3600) * 1000,
                };
                let store = self.0.store.clone();
                let saved = fresh.clone();
                if let Err(error) = blocking(move || store.save(&saved)).await {
                    // Still usable now; the next start signs in again if it is lost.
                    self.set_error(Some(Problem {
                        message: format!("The renewed sign-in could not be kept: {error}"),
                        details: None,
                    }));
                }
                *guard = Some(fresh);
                drop(guard);
                // An administrator's change shows without signing in again.
                let scopes = auth::scopes_of(&answer.access_token);
                let changed = {
                    let mut profile = self.0.profile.lock().unwrap();
                    match profile.as_mut() {
                        Some(p) if p.scopes != scopes && !scopes.is_empty() => {
                            p.scopes = scopes;
                            true
                        }
                        _ => false,
                    }
                };
                if changed {
                    self.notify();
                }
                Ok(answer.access_token)
            }
            Err(AuthError::Refused { .. }) => {
                *guard = None;
                drop(guard);
                let store = self.0.store.clone();
                let _ = blocking(move || store.clear()).await;
                self.sign_in_again();
                Err(TokenError::SignInAgain)
            }
            Err(error) => Err(TokenError::Offline(error.message())),
        }
    }
}

/// Why a call did not run or failed.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    Unknown(String),
    /// The organisation did not grant what the tool needs (FR-6).
    Tenant {
        app: String,
        tool: String,
        missing: Vec<String>,
    },
    Token(TokenError),
    Graph(GraphError),
}

impl CallError {
    pub fn message(&self) -> String {
        match self {
            CallError::Unknown(name) => format!("{name} is not a Microsoft 365 tool."),
            CallError::Tenant { app, tool, missing } => format!(
                "Tenant not supported: {app} ({tool}) needs {}, which your organisation has not granted. Only your administrator can change this.",
                missing.join(" or ")
            ),
            CallError::Token(error) => error.message(),
            CallError::Graph(error) => error.message(),
        }
    }
}

impl Service {
    /// Whether `name` may run now: connected, and granted (FR-6). Asks
    /// Microsoft nothing.
    pub fn check(&self, name: &str) -> Result<&'static tools::Tool, CallError> {
        let tool = tools::find(name).ok_or_else(|| CallError::Unknown(name.to_string()))?;
        let profile = self
            .profile()
            .ok_or(CallError::Token(TokenError::NotConnected))?;
        if profile.state == State::SignInAgain {
            return Err(CallError::Token(TokenError::SignInAgain));
        }
        let missing = tools::missing(tool, &profile.scopes);
        if !missing.is_empty() {
            return Err(CallError::Tenant {
                app: apps::find(tool.app)
                    .map(|a| a.name)
                    .unwrap_or(tool.app)
                    .to_string(),
                tool: tool.name.to_string(),
                missing,
            });
        }
        Ok(tool)
    }

    /// Run tool `name` with `args` (FR-5): checked, with a fresh token; a
    /// refused token is renewed once, then the person signs in again.
    pub async fn call(&self, name: &str, args: &Value, ctx: &CallCtx) -> Result<Value, CallError> {
        let tool = self.check(name)?;
        let token = self.access_token().await.map_err(CallError::Token)?;
        match self.run_with(tool, args, ctx, token).await {
            Err(GraphError::Unauthorized) => {
                if let Some(secret) = self.0.secret.lock().await.as_mut() {
                    secret.expires_at_ms = 0;
                }
                let token = self.access_token().await.map_err(CallError::Token)?;
                match self.run_with(tool, args, ctx, token).await {
                    Err(GraphError::Unauthorized) => {
                        self.sign_in_again();
                        Err(CallError::Token(TokenError::SignInAgain))
                    }
                    other => other.map_err(CallError::Graph),
                }
            }
            other => other.map_err(CallError::Graph),
        }
    }

    async fn run_with(
        &self,
        tool: &tools::Tool,
        args: &Value,
        ctx: &CallCtx,
        token: String,
    ) -> Result<Value, GraphError> {
        let g = graph::Graph {
            http: &self.0.http,
            endpoints: &self.0.endpoints,
            token,
            cancel: ctx.cancel.clone(),
        };
        tools::run(tool, args, &g, &ctx.folder).await
    }
}

/// The profile as an app setting, and back.
pub fn profile_value(profile: Option<&Profile>) -> Value {
    profile
        .and_then(|p| serde_json::to_value(p).ok())
        .unwrap_or(Value::Null)
}

pub fn profile_from(value: Option<Value>) -> Option<Profile> {
    value.and_then(|v| serde_json::from_value(v).ok())
}

#[cfg(test)]
mod tests {
    use super::fake::{jwt, Fake, Response};
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn access(scp: &str) -> String {
        jwt(json!({"scp": scp, "tid": "t-1", "upn": "hung@x.com", "name": "Hung"}))
    }

    struct Seen {
        changes: AtomicUsize,
        last: Mutex<Option<Value>>,
    }

    fn service(
        fake: &Fake,
        store: Arc<MemoryStore>,
        profile: Option<Profile>,
    ) -> (Service, Arc<Seen>) {
        let seen = Arc::new(Seen {
            changes: AtomicUsize::new(0),
            last: Mutex::new(None),
        });
        let s = seen.clone();
        let on_change: OnChange = Arc::new(move |profile, _status| {
            s.changes.fetch_add(1, Ordering::SeqCst);
            *s.last.lock().unwrap() = Some(profile_value(profile));
        });
        (
            Service::new(fake.endpoints(), store, profile, on_change),
            seen,
        )
    }

    fn connected(scopes: &[&str]) -> Profile {
        Profile {
            account: Account {
                name: "Hung".into(),
                email: "hung@x.com".into(),
                tenant: "t-1".into(),
            },
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
            state: State::Connected,
        }
    }

    /// The browser: follow the authorize address back to Evo with a code.
    fn browser(url: String) {
        let parsed = reqwest::Url::parse(&url).unwrap();
        let q: std::collections::HashMap<String, String> =
            parsed.query_pairs().into_owned().collect();
        let back = format!("{}/?code=code-1&state={}", q["redirect_uri"], q["state"]);
        tokio::spawn(async move {
            let _ = reqwest::get(back.replace("localhost", "127.0.0.1")).await;
        });
    }

    #[tokio::test]
    async fn signing_in_keeps_the_tokens_sealed_and_the_profile_plain() {
        let fake = Fake::start(|r| {
            assert_eq!(r.form()["grant_type"], "authorization_code");
            Response::json(200, json!({
                "access_token": access("User.Read Chat.ReadWrite Mail.Read"),
                "refresh_token": "rt-SECRET-1",
                "expires_in": 3600,
                "id_token": jwt(json!({"name": "Hung", "preferred_username": "hung@x.com", "tid": "t-1"})),
            }))
        })
        .await;
        let store = Arc::new(MemoryStore::default());
        let (svc, seen) = service(&fake, store.clone(), None);
        let status = svc.sign_in(browser).await.unwrap();
        assert_eq!(status.state, State::Connected);
        assert_eq!(status.account.as_ref().unwrap().email, "hung@x.com");
        let mail = status.apps.iter().find(|a| a.id == "mail").unwrap();
        assert_eq!(mail.state, apps::AppState::ReadOnly);
        assert!(store.has());
        // What the app keeps holds no token.
        let kept = seen.last.lock().unwrap().clone().unwrap().to_string();
        assert!(kept.contains("hung@x.com"), "{kept}");
        assert!(
            !kept.contains("rt-SECRET-1") && !kept.contains("access"),
            "{kept}"
        );
        assert!(
            seen.changes.load(Ordering::SeqCst) >= 2,
            "signing in, then connected"
        );
        // The token is usable without a renewal.
        assert!(svc.access_token().await.is_ok());
        assert_eq!(fake.count("/token"), 1);
    }

    #[tokio::test]
    async fn two_callers_renew_once() {
        let fake = Fake::start(|r| {
            assert_eq!(r.form()["grant_type"], "refresh_token");
            std::thread::sleep(Duration::from_millis(150));
            Response::json(
                200,
                json!({
                    "access_token": access("User.Read Calendars.Read"),
                    "refresh_token": "rt-2",
                    "expires_in": 3600,
                }),
            )
        })
        .await;
        let store = Arc::new(MemoryStore::default());
        store
            .save(&Secret {
                refresh_token: "rt-1".into(),
                access_token: "old".into(),
                expires_at_ms: 0,
            })
            .unwrap();
        let (svc, seen) = service(&fake, store.clone(), Some(connected(&["User.Read"])));
        let (a, b) = tokio::join!(svc.access_token(), svc.access_token());
        assert_eq!(a.unwrap(), b.unwrap());
        assert_eq!(fake.count("/token"), 1, "one renewal for both");
        assert_eq!(
            store.load().unwrap().unwrap().refresh_token,
            "rt-2",
            "the rotated token is kept"
        );
        // The renewal's permissions update the apps.
        assert_eq!(svc.scopes(), ["Calendars.Read", "User.Read"]);
        assert!(seen.changes.load(Ordering::SeqCst) >= 1);
    }

    #[tokio::test]
    async fn a_refused_renewal_asks_to_sign_in_again() {
        let fake = Fake::start(|_| {
            Response::json(
                400,
                json!({"error": "invalid_grant", "error_description": "AADSTS700082: expired"}),
            )
        })
        .await;
        let store = Arc::new(MemoryStore::default());
        store
            .save(&Secret {
                refresh_token: "rt-1".into(),
                access_token: "old".into(),
                expires_at_ms: 0,
            })
            .unwrap();
        let (svc, seen) = service(&fake, store.clone(), Some(connected(&["User.Read"])));
        assert_eq!(svc.access_token().await, Err(TokenError::SignInAgain));
        assert_eq!(svc.status().state, State::SignInAgain);
        assert!(!store.has(), "the refused sign-in is forgotten");
        let kept = seen.last.lock().unwrap().clone().unwrap();
        assert_eq!(kept["state"], "sign_in_again");
        // The next call does not ask Microsoft again.
        assert_eq!(svc.access_token().await, Err(TokenError::SignInAgain));
        assert_eq!(fake.count("/token"), 1);
    }

    #[tokio::test]
    async fn disconnect_forgets_the_sign_in() {
        let fake = Fake::start(|_| Response::json(500, json!({}))).await;
        let store = Arc::new(MemoryStore::default());
        store
            .save(&Secret {
                refresh_token: "rt".into(),
                access_token: "at".into(),
                expires_at_ms: u64::MAX,
            })
            .unwrap();
        let (svc, seen) = service(&fake, store.clone(), Some(connected(&["User.Read"])));
        assert_eq!(svc.access_token().await.unwrap(), "at");
        let status = svc.disconnect().await.unwrap();
        assert_eq!(status.state, State::Disconnected);
        assert!(status.account.is_none());
        assert!(!store.has());
        assert_eq!(seen.last.lock().unwrap().clone().unwrap(), Value::Null);
        assert_eq!(svc.access_token().await, Err(TokenError::NotConnected));
        assert!(fake.hits().is_empty(), "nothing reached Microsoft");
    }

    #[tokio::test]
    async fn a_lost_vault_asks_to_sign_in_again() {
        let fake = Fake::start(|_| Response::json(500, json!({}))).await;
        let (svc, _) = service(
            &fake,
            Arc::new(MemoryStore::default()),
            Some(connected(&["User.Read"])),
        );
        assert_eq!(svc.access_token().await, Err(TokenError::SignInAgain));
        assert_eq!(svc.status().state, State::SignInAgain);
    }

    #[tokio::test]
    async fn a_cancelled_sign_in_changes_nothing() {
        let fake = Fake::start(|_| Response::json(500, json!({}))).await;
        let (svc, _) = service(&fake, Arc::new(MemoryStore::default()), None);
        let other = svc.clone();
        let result = svc.sign_in(move |_| other.cancel_sign_in()).await;
        assert_eq!(result.unwrap_err(), AuthError::Cancelled);
        let status = svc.status();
        assert_eq!(status.state, State::Disconnected);
        assert!(status.error.is_none());
    }

    fn ctx(dir: &std::path::Path) -> CallCtx {
        CallCtx {
            folder: dir.to_path_buf(),
            cancel: CancellationToken::new(),
        }
    }

    #[tokio::test]
    async fn a_tool_the_tenant_did_not_grant_asks_microsoft_nothing() {
        let fake = Fake::start(|_| Response::json(200, json!({}))).await;
        let store = Arc::new(MemoryStore::default());
        let (svc, _) = service(&fake, store, Some(connected(&["User.Read", "Mail.Read"])));
        let dir = tempfile::tempdir().unwrap();
        let error = svc
            .call(
                "send_mail",
                &json!({"to": ["a@x.com"], "subject": "s", "body": "b"}),
                &ctx(dir.path()),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error.message(),
            "Tenant not supported: Outlook Mail (send_mail) needs Mail.Send, which your organisation has not granted. Only your administrator can change this."
        );
        assert!(fake.hits().is_empty());
        let (gone, _) = service(&fake, Arc::new(MemoryStore::default()), None);
        assert_eq!(
            gone.check("me").unwrap_err(),
            CallError::Token(TokenError::NotConnected)
        );
    }

    #[tokio::test]
    async fn a_refused_token_is_renewed_once() {
        let fake = Fake::start(|r| {
            if r.path_only() == "/token" {
                return Response::json(
                    200,
                    json!({"access_token": "fresh", "refresh_token": "rt-2", "expires_in": 3600}),
                );
            }
            if r.headers["authorization"] == "Bearer fresh" {
                Response::json(200, json!({"id": "u1", "displayName": "Hung"}))
            } else {
                Response::json(
                    401,
                    json!({"error": {"code": "InvalidAuthenticationToken"}}),
                )
            }
        })
        .await;
        let store = Arc::new(MemoryStore::default());
        store
            .save(&Secret {
                refresh_token: "rt-1".into(),
                access_token: "stale".into(),
                expires_at_ms: u64::MAX,
            })
            .unwrap();
        let (svc, _) = service(&fake, store, Some(connected(&["User.Read"])));
        let dir = tempfile::tempdir().unwrap();
        let me = svc.call("me", &json!({}), &ctx(dir.path())).await.unwrap();
        assert_eq!(me["name"], "Hung");
        assert_eq!(fake.count("/token"), 1);
    }

    #[test]
    fn the_vault_store_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let keys: Arc<dyn KeyStore> = Arc::new(evo_vault::MemoryKeys::default());
        let store = VaultStore::new(keys.clone(), dir.path().to_path_buf());
        assert!(store.load().unwrap().is_none());
        store
            .save(&Secret {
                refresh_token: "rt-SEALED".into(),
                access_token: "at".into(),
                expires_at_ms: 1,
            })
            .unwrap();
        let file = std::fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let raw = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&raw).contains("rt-SEALED"),
            "sealed on disk"
        );
        assert_eq!(store.load().unwrap().unwrap().refresh_token, "rt-SEALED");
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
        assert!(keys.get(VAULT).unwrap().is_none(), "the key is gone too");
    }

    #[test]
    fn a_stored_profile_round_trips_and_a_stale_sign_in_is_dropped() {
        let p = connected(&["User.Read"]);
        assert_eq!(profile_from(Some(profile_value(Some(&p)))), Some(p));
        assert_eq!(profile_from(Some(Value::Null)), None);
    }
}
