//! Microsoft sign-in (docs/features/microsoft-365/spec.md, FR-2, FR-3,
//! FR-11, FR-13, NFR-1; plan 3.5, 3.6): PKCE, the authorize address, the
//! one-time return on `http://localhost:<port>`, the code exchange and
//! renewal, what the tokens say (account, granted permissions), and
//! Microsoft's refusals in plain words.
//!
//! The client is Microsoft's public "Microsoft Graph Command Line Tools"
//! (spec 6.2). Its registered redirect is `http://localhost` (any port, no
//! path), so the return listens on both `127.0.0.1` and `[::1]`.

use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// The sign-in app (spec 6.2).
pub const CLIENT_ID: &str = "14d82eec-204b-4c2f-b7e8-296a70dab67e";
/// Work and school accounts only.
pub const AUTHORITY: &str = "https://login.microsoftonline.com/organizations";
/// Only the basics (FR-3): what each app may do comes from the token.
pub const SCOPES: &str = "openid profile offline_access User.Read";
/// How long the browser has to finish.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Where sign-in and Graph live (Microsoft's, or a fake in tests).
#[derive(Debug, Clone, PartialEq)]
pub struct Endpoints {
    pub authorize: String,
    pub token: String,
    /// Graph's base, `https://graph.microsoft.com/v1.0`.
    pub graph: String,
    /// Hosts (with port when not the default) a page link or upload address
    /// may point to (NFR-2).
    pub graph_hosts: Vec<String>,
}

impl Endpoints {
    pub fn microsoft() -> Self {
        Self {
            authorize: format!("{AUTHORITY}/oauth2/v2.0/authorize"),
            token: format!("{AUTHORITY}/oauth2/v2.0/token"),
            graph: "https://graph.microsoft.com/v1.0".into(),
            graph_hosts: vec!["graph.microsoft.com".into()],
        }
    }
}

/// Why a sign-in or renewal did not work.
#[derive(Debug, Clone, PartialEq)]
pub enum AuthError {
    /// Microsoft refused, for good: sign in again (or ask the organisation).
    /// `details` holds Microsoft's code and words, never a token.
    Refused { message: String, details: String },
    /// Microsoft could not be reached, or failed for now.
    Offline(String),
    /// The person cancelled.
    Cancelled,
    /// The browser did not come back in time.
    TimedOut,
    /// Evo could not keep the sign-in (the keychain refused).
    Failed(String),
}

impl AuthError {
    pub fn message(&self) -> String {
        match self {
            AuthError::Refused { message, .. } => message.clone(),
            AuthError::Offline(why) => format!("Microsoft cannot be reached: {why}"),
            AuthError::Cancelled => "The sign-in was cancelled.".into(),
            AuthError::TimedOut => "The sign-in was not finished.".into(),
            AuthError::Failed(why) => format!("The sign-in could not be kept: {why}"),
        }
    }

    pub fn details(&self) -> Option<String> {
        match self {
            AuthError::Refused { details, .. } if !details.is_empty() => Some(details.clone()),
            _ => None,
        }
    }
}

/// The PKCE pair (RFC 7636).
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

fn random_text(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    SystemRandom::new()
        .fill(&mut buffer)
        .expect("a random source");
    URL_SAFE_NO_PAD.encode(buffer)
}

pub fn pkce() -> Pkce {
    let verifier = random_text(32);
    let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()));
    Pkce {
        verifier,
        challenge,
    }
}

/// A fresh `state` for one sign-in.
pub fn random_state() -> String {
    random_text(16)
}

/// The page the browser opens.
pub fn authorize_url(
    endpoints: &Endpoints,
    redirect: &str,
    state: &str,
    challenge: &str,
) -> String {
    let mut url = reqwest::Url::parse(&endpoints.authorize).expect("a valid authorize address");
    url.query_pairs_mut()
        .append_pair("client_id", CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect)
        .append_pair("response_mode", "query")
        .append_pair("scope", SCOPES)
        .append_pair("state", state)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("prompt", "select_account");
    url.to_string()
}

// ── The return ──────────────────────────────────────────────────────────────

/// The one-time return of the browser.
pub struct Return {
    v4: TcpListener,
    v6: Option<TcpListener>,
    pub port: u16,
    /// `http://localhost:<port>`.
    pub redirect: String,
}

impl Return {
    /// Listen on a free port of `127.0.0.1`, and the same port of `[::1]`
    /// when the machine has it.
    pub async fn bind() -> Result<Return, AuthError> {
        let v4 = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| AuthError::Failed(format!("no local port for the sign-in: {e}")))?;
        let port = v4
            .local_addr()
            .map_err(|e| AuthError::Failed(e.to_string()))?
            .port();
        let v6 = TcpListener::bind(("::1", port)).await.ok();
        Ok(Return {
            v4,
            v6,
            port,
            redirect: format!("http://localhost:{port}"),
        })
    }

    pub fn has_v6(&self) -> bool {
        self.v6.is_some()
    }

    /// Wait for the return carrying `state`: the code, or Microsoft's
    /// refusal. Requests without it (a favicon, a forged return) are
    /// answered and ignored.
    pub async fn code(self, state: &str, cancel: &CancellationToken) -> Result<String, AuthError> {
        loop {
            let accepted = tokio::select! {
                a = self.v4.accept() => a,
                a = accept_maybe(self.v6.as_ref()) => a,
                _ = cancel.cancelled() => return Err(AuthError::Cancelled),
            };
            let Ok((mut stream, _)) = accepted else {
                continue;
            };
            let Some(query) = read_query(&mut stream).await else {
                continue;
            };
            let get = |name: &str| {
                query
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
            };
            if get("state").as_deref() != Some(state) {
                answer(
                    &mut stream,
                    404,
                    "This is not the sign-in Evo is waiting for.",
                )
                .await;
                continue;
            }
            if let Some(error) = get("error") {
                answer(
                    &mut stream,
                    200,
                    "The sign-in did not finish. You can close this tab and return to Evo.",
                )
                .await;
                let description = get("error_description").unwrap_or_default();
                return Err(refused(&error, &description));
            }
            if let Some(code) = get("code") {
                answer(
                    &mut stream,
                    200,
                    "Signed in to Microsoft 365. You can close this tab and return to Evo.",
                )
                .await;
                return Ok(code);
            }
            answer(&mut stream, 400, "The sign-in's answer is incomplete.").await;
        }
    }
}

async fn accept_maybe(
    listener: Option<&TcpListener>,
) -> std::io::Result<(TcpStream, std::net::SocketAddr)> {
    match listener {
        Some(listener) => listener.accept().await,
        None => std::future::pending().await,
    }
}

async fn read_query(stream: &mut TcpStream) -> Option<Vec<(String, String)>> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    while !buffer.windows(4).any(|w| w == b"\r\n\r\n") && buffer.len() < 16 * 1024 {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&buffer);
    let target = head.lines().next()?.split_whitespace().nth(1)?.to_string();
    let url = reqwest::Url::parse(&format!("http://localhost{target}")).ok()?;
    Some(url.query_pairs().into_owned().collect())
}

async fn answer(stream: &mut TcpStream, status: u16, text: &str) {
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Evo</title><body style=\"font-family:system-ui;padding:3rem\"><p>{text}</p></body>"
    );
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

// ── Tokens ──────────────────────────────────────────────────────────────────

/// What the token endpoint answers.
#[derive(Clone, Deserialize)]
pub struct TokenAnswer {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: Option<u64>,
    #[serde(default)]
    pub id_token: Option<String>,
}

impl std::fmt::Debug for TokenAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenAnswer(..)")
    }
}

pub async fn exchange(
    http: &reqwest::Client,
    endpoints: &Endpoints,
    code: &str,
    redirect: &str,
    verifier: &str,
) -> Result<TokenAnswer, AuthError> {
    token_request(
        http,
        &endpoints.token,
        &[
            ("client_id", CLIENT_ID),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
            ("code_verifier", verifier),
            ("scope", SCOPES),
        ],
    )
    .await
}

pub async fn renew(
    http: &reqwest::Client,
    endpoints: &Endpoints,
    refresh_token: &str,
) -> Result<TokenAnswer, AuthError> {
    token_request(
        http,
        &endpoints.token,
        &[
            ("client_id", CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", SCOPES),
        ],
    )
    .await
}

fn form(pairs: &[(&str, &str)]) -> String {
    let mut url = reqwest::Url::parse("http://x/").expect("valid");
    url.query_pairs_mut().extend_pairs(pairs);
    url.query().unwrap_or("").to_string()
}

async fn token_request(
    http: &reqwest::Client,
    url: &str,
    pairs: &[(&str, &str)],
) -> Result<TokenAnswer, AuthError> {
    let response = http
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form(pairs))
        .send()
        .await
        .map_err(|e| AuthError::Offline(e.without_url().to_string()))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| AuthError::Offline(e.without_url().to_string()))?;
    if status.is_success() {
        return serde_json::from_str(&text)
            .map_err(|_| AuthError::Offline("Microsoft's answer could not be read".into()));
    }
    if status.is_server_error() || status.as_u16() == 429 {
        return Err(AuthError::Offline(format!(
            "Microsoft's sign-in answered {status}"
        )));
    }
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let error = body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("refused");
    let description = body
        .get("error_description")
        .and_then(Value::as_str)
        .unwrap_or("");
    Err(refused(error, description))
}

/// Microsoft's refusal in plain words, its code and first line as details.
pub fn refused(error: &str, description: &str) -> AuthError {
    let first = description.lines().next().unwrap_or("").trim();
    let details = if first.is_empty() {
        error.to_string()
    } else {
        format!("{error}: {first}")
    };
    AuthError::Refused {
        message: describe(error, description),
        details,
    }
}

/// The AADSTS code in Microsoft's words, if any.
pub fn aadsts(description: &str) -> Option<String> {
    let at = description.find("AADSTS")?;
    let digits: String = description[at + 6..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (!digits.is_empty()).then_some(digits)
}

/// A sentence for Microsoft's refusal (plan 3.6).
pub fn describe(error: &str, description: &str) -> String {
    match aadsts(description).as_deref() {
        Some("50020" | "9002331" | "500200") => {
            "Use a work or school account: Microsoft 365 in Evo does not sign in personal Microsoft accounts.".into()
        }
        Some("65001" | "65002" | "65004" | "90094" | "90095" | "90099") => {
            "Your organisation has not allowed this sign-in. Ask your administrator to allow \"Microsoft Graph Command Line Tools\".".into()
        }
        Some(
            "53000" | "53001" | "53002" | "53003" | "53004" | "53005" | "530002" | "530003",
        ) => "A Conditional Access policy of your organisation blocks this sign-in.".into(),
        Some("7000218" | "50105" | "7000112" | "700016") => {
            "Your organisation has disabled this sign-in app, or not assigned you to it.".into()
        }
        Some("70008" | "700082" | "50173" | "50132" | "50133" | "50089" | "70043" | "700084") => {
            "Your Microsoft sign-in has expired. Sign in again.".into()
        }
        _ if error == "invalid_grant" => "Microsoft no longer accepts this sign-in. Sign in again.".into(),
        _ if error == "access_denied" => "The sign-in was declined.".into(),
        _ => "Microsoft refused the sign-in.".into(),
    }
}

// ── What tokens say ─────────────────────────────────────────────────────────

/// A JWT's claims, unverified (Microsoft checks its own tokens; Evo only
/// reads who signed in and what was granted).
pub fn claims(jwt: &str) -> Option<Value> {
    let part = jwt.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The delegated permissions in an access token (`scp`), sorted.
pub fn scopes_of(access_token: &str) -> Vec<String> {
    let mut scopes: Vec<String> = claims(access_token)
        .and_then(|c| c.get("scp").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    scopes.sort();
    scopes.dedup();
    scopes
}

/// Who signed in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    pub email: String,
    pub tenant: String,
}

/// The account from the ID token, else from the access token.
pub fn account_of(id_token: Option<&str>, access_token: &str) -> Account {
    let from = |c: &Value, keys: &[&str]| {
        keys.iter()
            .find_map(|k| c.get(*k).and_then(Value::as_str))
            .unwrap_or("")
            .to_string()
    };
    let id = id_token.and_then(claims).unwrap_or(Value::Null);
    let access = claims(access_token).unwrap_or(Value::Null);
    let pick = |keys: &[&str]| {
        let value = from(&id, keys);
        if value.is_empty() {
            from(&access, keys)
        } else {
            value
        }
    };
    Account {
        name: pick(&["name"]),
        email: pick(&["preferred_username", "email", "upn", "unique_name"]),
        tenant: pick(&["tid"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft365::fake::{jwt, Fake, Response};
    use serde_json::json;

    #[test]
    fn the_authorize_address_asks_only_the_basics_with_pkce() {
        let endpoints = Endpoints::microsoft();
        let p = pkce();
        assert_ne!(p.verifier, p.challenge);
        assert_eq!(
            p.challenge,
            URL_SAFE_NO_PAD.encode(digest(&SHA256, p.verifier.as_bytes()))
        );
        let url = authorize_url(&endpoints, "http://localhost:5050", "st", &p.challenge);
        let parsed = reqwest::Url::parse(&url).unwrap();
        assert_eq!(parsed.host_str(), Some("login.microsoftonline.com"));
        assert_eq!(parsed.path(), "/organizations/oauth2/v2.0/authorize");
        let q: std::collections::HashMap<String, String> =
            parsed.query_pairs().into_owned().collect();
        assert_eq!(q["client_id"], CLIENT_ID);
        assert_eq!(q["scope"], "openid profile offline_access User.Read");
        assert_eq!(q["redirect_uri"], "http://localhost:5050");
        assert_eq!(q["code_challenge"], p.challenge);
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["state"], "st");
    }

    #[test]
    fn tokens_say_who_signed_in_and_what_was_granted() {
        let access = jwt(
            json!({"scp": "User.Read Chat.ReadWrite Files.ReadWrite.All Chat.ReadWrite", "tid": "t-1", "upn": "a@x.com"}),
        );
        assert_eq!(
            scopes_of(&access),
            ["Chat.ReadWrite", "Files.ReadWrite.All", "User.Read"]
        );
        let id = jwt(json!({"name": "Hung", "preferred_username": "hung@x.com", "tid": "t-1"}));
        assert_eq!(
            account_of(Some(&id), &access),
            Account {
                name: "Hung".into(),
                email: "hung@x.com".into(),
                tenant: "t-1".into()
            }
        );
        // No ID token: the access token's claims.
        assert_eq!(account_of(None, &access).email, "a@x.com");
        assert!(scopes_of("not a token").is_empty());
    }

    #[test]
    fn microsofts_refusals_read_as_sentences() {
        let cases = [
            (
                "AADSTS50020: User account from identity provider does not exist",
                "work or school account",
            ),
            (
                "AADSTS65001: The user or administrator has not consented",
                "not allowed this sign-in",
            ),
            (
                "AADSTS53003: Access has been blocked by Conditional Access policies",
                "Conditional Access",
            ),
            (
                "AADSTS7000218: The request body must contain client_assertion",
                "disabled this sign-in app",
            ),
            (
                "AADSTS70008: The provided authorization code or refresh token has expired",
                "expired",
            ),
        ];
        for (description, expected) in cases {
            let error = refused("invalid_grant", description);
            assert!(
                error.message().contains(expected),
                "{description}: {}",
                error.message()
            );
            assert!(error.details().unwrap().contains("AADSTS"), "{error:?}");
        }
        assert!(refused("invalid_grant", "")
            .message()
            .contains("Sign in again"));
        assert_eq!(aadsts("x AADSTS90094: y").as_deref(), Some("90094"));
    }

    #[tokio::test]
    async fn the_return_answers_on_localhost_both_loopbacks() {
        let ret = Return::bind().await.unwrap();
        assert_eq!(ret.redirect, format!("http://localhost:{}", ret.port));
        let port = ret.port;
        let v6 = ret.has_v6();
        let cancel = CancellationToken::new();
        let waiting = tokio::spawn(async move { ret.code("s1", &cancel).await });
        let http = reqwest::Client::new();
        // A request without the state is answered and ignored.
        let other = http
            .get(format!("http://127.0.0.1:{port}/favicon.ico"))
            .send()
            .await
            .unwrap();
        assert_eq!(other.status(), 404);
        let host = if v6 { "[::1]" } else { "127.0.0.1" };
        let back = http
            .get(format!("http://{host}:{port}/?code=c-1&state=s1"))
            .send()
            .await
            .unwrap();
        assert_eq!(back.status(), 200);
        assert_eq!(waiting.await.unwrap().unwrap(), "c-1");
    }

    #[tokio::test]
    async fn a_refusal_in_the_return_is_microsofts_words() {
        let ret = Return::bind().await.unwrap();
        let port = ret.port;
        let cancel = CancellationToken::new();
        let waiting = tokio::spawn(async move { ret.code("s2", &cancel).await });
        reqwest::get(format!(
            "http://127.0.0.1:{port}/?state=s2&error=access_denied&error_description=AADSTS65001%3A+no+consent"
        ))
        .await
        .unwrap();
        let error = waiting.await.unwrap().unwrap_err();
        assert!(error.message().contains("not allowed"), "{error:?}");
    }

    #[tokio::test]
    async fn the_exchange_sends_the_verifier_and_reads_the_tokens() {
        let fake = Fake::start(|_| {
            Response::json(
                200,
                json!({"access_token": "at", "refresh_token": "rt", "expires_in": 3600, "id_token": "it"}),
            )
        })
        .await;
        let http = reqwest::Client::new();
        let answer = exchange(&http, &fake.endpoints(), "c-9", "http://localhost:1", "ver")
            .await
            .unwrap();
        assert_eq!(answer.refresh_token.as_deref(), Some("rt"));
        let form = fake.hits()[0].form();
        assert_eq!(form["grant_type"], "authorization_code");
        assert_eq!(form["code_verifier"], "ver");
        assert_eq!(form["client_id"], CLIENT_ID);
        assert!(!format!("{answer:?}").contains("rt"), "tokens never print");
    }

    #[tokio::test]
    async fn a_refused_renewal_is_refused_and_a_busy_one_is_offline() {
        let fake = Fake::start(|r| {
            if r.form().get("refresh_token").map(String::as_str) == Some("busy") {
                Response::json(503, json!({}))
            } else {
                Response::json(400, json!({"error": "invalid_grant", "error_description": "AADSTS700082: The refresh token has expired due to inactivity."}))
            }
        })
        .await;
        let http = reqwest::Client::new();
        let refused = renew(&http, &fake.endpoints(), "old").await.unwrap_err();
        assert!(matches!(refused, AuthError::Refused { .. }), "{refused:?}");
        let busy = renew(&http, &fake.endpoints(), "busy").await.unwrap_err();
        assert!(matches!(busy, AuthError::Offline(_)), "{busy:?}");
    }
}
