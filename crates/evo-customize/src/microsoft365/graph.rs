//! Microsoft Graph requests (docs/features/microsoft-365/spec.md, FR-9,
//! FR-12, FR-13, NFR-2, NFR-3, NFR-5; plan 3.6, 3.7).
//!
//! Every address starts at Graph's base; ids go into paths
//! percent-encoded ([`seg`]); a page link must start at the same base and an
//! upload address must be on Graph's or SharePoint's hosts. Throttling is
//! waited out once as Microsoft asks. Bodies come back as plain text.

use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::auth::Endpoints;

/// The most a download may be.
pub const MAX_DOWNLOAD: u64 = 100 * 1024 * 1024;
/// The most an upload may be.
pub const MAX_UPLOAD: u64 = 100 * 1024 * 1024;
/// Larger uploads go through an upload session.
pub const SIMPLE_UPLOAD: u64 = 4 * 1024 * 1024;
/// One upload session chunk (a multiple of 320 KiB).
const CHUNK: usize = 320 * 1024 * 16;
/// The longest throttling wait.
const MAX_WAIT: Duration = Duration::from_secs(30);

/// Why a Graph call failed, in words for the agent and the person.
#[derive(Debug, Clone, PartialEq)]
pub enum GraphError {
    /// The token was refused (renew, else sign in again).
    Unauthorized,
    /// The organisation does not allow it (consent, policy).
    Tenant(String),
    /// The account has no such service (no mailbox, no Teams licence).
    NoService(String),
    NotFound(String),
    /// Microsoft is throttling, after one wait.
    Busy,
    Offline(String),
    /// The request itself was wrong (a bad id, a bad argument).
    Invalid(String),
    Cancelled,
    Other(String),
}

impl GraphError {
    pub fn message(&self) -> String {
        match self {
            GraphError::Unauthorized => "Microsoft refused the sign-in for this call.".into(),
            GraphError::Tenant(why) => format!("Tenant not supported: your organisation does not allow this ({why}). Only your administrator can change this."),
            GraphError::NoService(why) => why.clone(),
            GraphError::NotFound(why) => format!("Not found: {why}"),
            GraphError::Busy => "Microsoft is busy; try again shortly.".into(),
            GraphError::Offline(why) => format!("Microsoft 365 cannot be reached: {why}"),
            GraphError::Invalid(why) => format!("Microsoft refused the request: {why}"),
            GraphError::Cancelled => String::new(),
            GraphError::Other(why) => why.clone(),
        }
    }
}

/// One path segment, percent-encoded (an id never changes the path).
pub fn seg(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for b in id.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A Graph client for one call: the base, the token, the cancel token.
pub struct Graph<'a> {
    pub http: &'a reqwest::Client,
    pub endpoints: &'a Endpoints,
    pub token: String,
    pub cancel: CancellationToken,
}

/// A page of results: the items and the link to the next page.
pub struct Page {
    pub items: Vec<Value>,
    pub next: Option<String>,
}

impl Graph<'_> {
    /// `path` from Graph's base (`/me/chats`), with `query`.
    pub fn url(&self, path: &str, query: &[(&str, String)]) -> Result<reqwest::Url, GraphError> {
        let mut url = reqwest::Url::parse(&format!("{}{path}", self.endpoints.graph))
            .map_err(|e| GraphError::Invalid(e.to_string()))?;
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in query {
                pairs.append_pair(k, v);
            }
        }
        Ok(url)
    }

    /// A page link from an earlier answer: only on Graph's base (NFR-2).
    pub fn next_url(&self, link: &str) -> Result<reqwest::Url, GraphError> {
        let base = self.endpoints.graph.trim_end_matches('/');
        let ok = link.starts_with(&format!("{base}/")) || link.starts_with(&format!("{base}?"));
        if !ok {
            return Err(GraphError::Invalid(
                "`next` is not a Microsoft Graph page link from an earlier answer".into(),
            ));
        }
        reqwest::Url::parse(link).map_err(|e| GraphError::Invalid(e.to_string()))
    }

    /// Whether an upload address is on Graph's or SharePoint's hosts.
    fn upload_host_ok(&self, url: &reqwest::Url) -> bool {
        let host = match (url.host_str(), url.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            _ => return false,
        };
        let secure = url.scheme() == "https";
        self.endpoints.graph_hosts.contains(&host)
            || (secure && (host.ends_with(".sharepoint.com") || host.ends_with(".sharepoint.cn")))
    }

    async fn send(
        &self,
        method: Method,
        url: reqwest::Url,
        body: Option<&Value>,
        headers: &[(&str, &str)],
    ) -> Result<reqwest::Response, GraphError> {
        let mut waited = false;
        loop {
            let mut request = self
                .http
                .request(method.clone(), url.clone())
                .bearer_auth(&self.token);
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            if let Some(body) = body {
                request = request
                    .header("Content-Type", "application/json")
                    .body(body.to_string());
            }
            let response = tokio::select! {
                r = request.send() => r.map_err(|e| GraphError::Offline(e.without_url().to_string()))?,
                _ = self.cancel.cancelled() => return Err(GraphError::Cancelled),
            };
            let status = response.status();
            if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE
            {
                if waited {
                    return Err(GraphError::Busy);
                }
                waited = true;
                let wait = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .map(Duration::from_secs)
                    .unwrap_or(Duration::from_secs(2))
                    .min(MAX_WAIT);
                tokio::select! {
                    _ = tokio::time::sleep(wait) => continue,
                    _ = self.cancel.cancelled() => return Err(GraphError::Cancelled),
                }
            }
            if status.is_success() {
                return Ok(response);
            }
            let text = response.text().await.unwrap_or_default();
            return Err(error_of(status, &text));
        }
    }

    pub async fn json(
        &self,
        method: Method,
        url: reqwest::Url,
        body: Option<&Value>,
        headers: &[(&str, &str)],
    ) -> Result<Value, GraphError> {
        let response = self.send(method, url, body, headers).await?;
        let text = response
            .text()
            .await
            .map_err(|e| GraphError::Offline(e.without_url().to_string()))?;
        if text.trim().is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_str(&text)
            .map_err(|_| GraphError::Other("Microsoft's answer could not be read".into()))
    }

    pub async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value, GraphError> {
        self.json(Method::GET, self.url(path, query)?, None, &[])
            .await
    }

    pub async fn get_with(
        &self,
        path: &str,
        query: &[(&str, String)],
        headers: &[(&str, &str)],
    ) -> Result<Value, GraphError> {
        self.json(Method::GET, self.url(path, query)?, None, headers)
            .await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, GraphError> {
        self.json(Method::POST, self.url(path, &[])?, Some(body), &[])
            .await
    }

    /// POST a body that is not JSON (a OneNote page's HTML).
    pub async fn post_raw(
        &self,
        path: &str,
        content_type: &str,
        body: String,
    ) -> Result<Value, GraphError> {
        let url = self.url(path, &[])?;
        let response = tokio::select! {
            r = self.http.post(url).bearer_auth(&self.token).header("Content-Type", content_type).body(body).send() =>
                r.map_err(|e| GraphError::Offline(e.without_url().to_string()))?,
            _ = self.cancel.cancelled() => return Err(GraphError::Cancelled),
        };
        read_answer(response).await
    }

    pub async fn patch(
        &self,
        path: &str,
        body: &Value,
        headers: &[(&str, &str)],
    ) -> Result<Value, GraphError> {
        self.json(Method::PATCH, self.url(path, &[])?, Some(body), headers)
            .await
    }

    /// A list: the first page of `path` (at most `page_size`), or the page
    /// `next` points to.
    pub async fn page(
        &self,
        path: &str,
        mut query: Vec<(&str, String)>,
        page_size: Option<u64>,
        next: Option<&str>,
        headers: &[(&str, &str)],
    ) -> Result<Page, GraphError> {
        let url = match next {
            Some(link) => self.next_url(link)?,
            None => {
                if let Some(size) = page_size {
                    query.push(("$top", size.to_string()));
                }
                self.url(path, &query)?
            }
        };
        let value = self.json(Method::GET, url, None, headers).await?;
        Ok(Page {
            items: value
                .get("value")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            next: value
                .get("@odata.nextLink")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }

    /// Text content (a transcript, a page's HTML).
    pub async fn text(&self, path: &str, query: &[(&str, String)]) -> Result<String, GraphError> {
        let response = self
            .send(Method::GET, self.url(path, query)?, None, &[])
            .await?;
        response
            .text()
            .await
            .map_err(|e| GraphError::Offline(e.without_url().to_string()))
    }

    /// Download `path` (a `/content` address) into `folder` as `name`
    /// (a free name if taken); at most [`MAX_DOWNLOAD`].
    pub async fn download(
        &self,
        path: &str,
        folder: &Path,
        name: &str,
    ) -> Result<PathBuf, GraphError> {
        let mut response = self
            .send(Method::GET, self.url(path, &[])?, None, &[])
            .await?;
        if response.content_length().is_some_and(|n| n > MAX_DOWNLOAD) {
            return Err(GraphError::Invalid(format!(
                "too large to download ({} MB)",
                response.content_length().unwrap_or(0) / (1024 * 1024)
            )));
        }
        let mut bytes: Vec<u8> = Vec::new();
        loop {
            let chunk = tokio::select! {
                c = response.chunk() => c.map_err(|e| GraphError::Offline(e.without_url().to_string()))?,
                _ = self.cancel.cancelled() => return Err(GraphError::Cancelled),
            };
            let Some(chunk) = chunk else { break };
            bytes.extend_from_slice(&chunk);
            if bytes.len() as u64 > MAX_DOWNLOAD {
                return Err(GraphError::Invalid(
                    "too large to download (over 100 MB)".into(),
                ));
            }
        }
        let target = free_name(folder, name);
        let write_to = target.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(parent) = write_to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&write_to, bytes)
        })
        .await
        .map_err(|e| GraphError::Other(e.to_string()))?
        .map_err(|e| GraphError::Other(format!("could not save the file: {e}")))?;
        Ok(target)
    }

    /// Upload `bytes` to the drive item address `item` (`/me/drive/root:/a/b.docx:`):
    /// one request up to 4 MB, else an upload session.
    pub async fn upload(&self, item: &str, bytes: Vec<u8>) -> Result<Value, GraphError> {
        if bytes.len() as u64 > MAX_UPLOAD {
            return Err(GraphError::Invalid("the file is over 100 MB".into()));
        }
        if (bytes.len() as u64) <= SIMPLE_UPLOAD {
            let url = self.url(&format!("{item}/content"), &[])?;
            let response = tokio::select! {
                r = self.http.put(url).bearer_auth(&self.token).header("Content-Type", "application/octet-stream").body(bytes).send() =>
                    r.map_err(|e| GraphError::Offline(e.without_url().to_string()))?,
                _ = self.cancel.cancelled() => return Err(GraphError::Cancelled),
            };
            return read_answer(response).await;
        }
        let session = self
            .post(
                &format!("{item}/createUploadSession"),
                &json!({"item": {"@microsoft.graph.conflictBehavior": "replace"}}),
            )
            .await?;
        let upload = session
            .get("uploadUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| GraphError::Other("Microsoft gave no upload address".into()))?;
        let upload = reqwest::Url::parse(upload).map_err(|e| GraphError::Other(e.to_string()))?;
        if !self.upload_host_ok(&upload) {
            return Err(GraphError::Other(
                "Microsoft's upload address is not on its own hosts".into(),
            ));
        }
        let total = bytes.len();
        let mut start = 0;
        let mut last = json!({});
        while start < total {
            let end = (start + CHUNK).min(total);
            // The upload address carries its own authorisation: no token.
            let response = tokio::select! {
                r = self.http.put(upload.clone())
                    .header("Content-Range", format!("bytes {start}-{}/{total}", end - 1))
                    .body(bytes[start..end].to_vec())
                    .send() => r.map_err(|e| GraphError::Offline(e.without_url().to_string()))?,
                _ = self.cancel.cancelled() => return Err(GraphError::Cancelled),
            };
            last = read_answer(response).await?;
            start = end;
        }
        Ok(last)
    }
}

async fn read_answer(response: reqwest::Response) -> Result<Value, GraphError> {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(error_of(status, &text));
    }
    Ok(serde_json::from_str(&text).unwrap_or(json!({})))
}

/// `name` in `folder`, or `name (2)`, `name (3)`… when taken. The name
/// loses any path parts.
pub fn free_name(folder: &Path, name: &str) -> PathBuf {
    let clean: String = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("file")
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = if clean.trim().is_empty() || clean == "." || clean == ".." {
        "file".to_string()
    } else {
        clean
    };
    let first = folder.join(&clean);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    (2..)
        .map(|n| folder.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("a free name")
}

/// Graph's error answer as a [`GraphError`].
pub fn error_of(status: StatusCode, text: &str) -> GraphError {
    let body: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let code = body
        .pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let message = body
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let words = if message.is_empty() {
        code.clone()
    } else {
        message.clone()
    };
    let mailbox = code.contains("MailboxNotEnabled")
        || code == "MailboxNotEnabledForRESTAPI"
        || message.contains("mailbox is either inactive")
        || message.contains("MailboxNotEnabled");
    match status.as_u16() {
        401 => GraphError::Unauthorized,
        _ if mailbox => GraphError::NoService("Your account has no Outlook mailbox.".into()),
        403 if message.contains("Teams license") || message.contains("not licensed") => {
            GraphError::NoService("Your account has no Microsoft Teams licence.".into())
        }
        403 => GraphError::Tenant(if words.is_empty() {
            "access denied".into()
        } else {
            words
        }),
        404 => GraphError::NotFound(if words.is_empty() {
            "no such item".into()
        } else {
            words
        }),
        400 | 409 | 412 | 413 | 415 | 422 => GraphError::Invalid(words),
        s if s >= 500 => GraphError::Offline(format!("Microsoft answered {status}")),
        _ => GraphError::Other(format!("Microsoft answered {status}: {words}")),
    }
}

/// HTML (a Teams message, a mail, a OneNote page) as plain text: tags and
/// remote images dropped, breaks kept, entities decoded (NFR-3).
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut chars = html.chars().peekable();
    let mut skip_until: Option<&str> = None;
    while let Some(c) = chars.next() {
        if c != '<' {
            if skip_until.is_none() {
                out.push(c);
            }
            continue;
        }
        let mut tag = String::new();
        for t in chars.by_ref() {
            if t == '>' {
                break;
            }
            tag.push(t);
        }
        let lower = tag.trim().to_ascii_lowercase();
        let name: String = lower
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if let Some(end) = skip_until {
            if lower.starts_with('/') && name == end {
                skip_until = None;
            }
            continue;
        }
        match name.as_str() {
            "script" | "style" | "head" if !lower.starts_with('/') => {
                skip_until = Some(match name.as_str() {
                    "script" => "script",
                    "style" => "style",
                    _ => "head",
                })
            }
            "br" => out.push('\n'),
            "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" => {
                let closing = lower.starts_with('/');
                if (closing || name == "li") && !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                if name == "li" && !closing {
                    out.push_str("- ");
                }
            }
            "td" | "th" if lower.starts_with('/') => out.push('\t'),
            _ => {}
        }
    }
    let decoded = decode_entities(&out);
    let mut lines: Vec<&str> = Vec::new();
    let mut blank = 0;
    for line in decoded.lines().map(str::trim_end) {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        lines.push(line);
    }
    lines.join("\n").trim().to_string()
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" | "#160" => Some(' '),
            e if e.starts_with("#x") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft365::fake::{Fake, Response};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn graph<'a>(http: &'a reqwest::Client, endpoints: &'a Endpoints) -> Graph<'a> {
        Graph {
            http,
            endpoints,
            token: "tok".into(),
            cancel: CancellationToken::new(),
        }
    }

    #[test]
    fn ids_never_change_the_path() {
        assert_eq!(seg("19:abc@thread.v2"), "19:abc@thread.v2");
        assert_eq!(seg("a/b?c#d"), "a%2Fb%3Fc%23d");
        assert_eq!(seg("../x"), "..%2Fx");
        assert_eq!(seg("01AB!123"), "01AB!123");
        assert_eq!(seg("a b"), "a%20b");
    }

    #[tokio::test]
    async fn page_links_only_from_graph() {
        let fake =
            Fake::start(|_| Response::json(200, json!({"value": [], "@odata.nextLink": "x"})))
                .await;
        let http = reqwest::Client::new();
        let endpoints = fake.endpoints();
        let g = graph(&http, &endpoints);
        let elsewhere = g
            .page(
                "/me/chats",
                vec![],
                Some(5),
                Some("https://evil.example/v1.0/me/chats"),
                &[],
            )
            .await
            .err()
            .unwrap();
        assert!(matches!(elsewhere, GraphError::Invalid(_)), "{elsewhere:?}");
        let tricky = format!("{}.evil/me", endpoints.graph);
        assert!(g.next_url(&tricky).is_err(), "a look-alike base is refused");
        let page = g
            .page("/me/chats", vec![], Some(5), None, &[])
            .await
            .unwrap();
        assert_eq!(page.next.as_deref(), Some("x"));
        let hit = &fake.hits()[0];
        assert_eq!(hit.query()["$top"], "5");
        assert_eq!(hit.headers["authorization"], "Bearer tok");
        let link = format!("{}/me/chats?$skiptoken=abc", endpoints.graph);
        g.page("/ignored", vec![], Some(5), Some(&link), &[])
            .await
            .unwrap();
        assert_eq!(fake.hits()[1].path, "/v1.0/me/chats?$skiptoken=abc");
    }

    #[tokio::test]
    async fn throttling_is_waited_out_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let fake = Fake::start(move |_| {
            if c.fetch_add(1, Ordering::SeqCst) == 0 {
                Response::json(429, json!({"error": {"code": "TooManyRequests"}}))
                    .header("Retry-After", "1")
            } else {
                Response::json(200, json!({"ok": true}))
            }
        })
        .await;
        let http = reqwest::Client::new();
        let endpoints = fake.endpoints();
        let g = graph(&http, &endpoints);
        assert_eq!(g.get("/me", &[]).await.unwrap()["ok"], true);
        let always =
            Fake::start(|_| Response::json(503, json!({})).header("Retry-After", "0")).await;
        let endpoints = always.endpoints();
        let g = graph(&http, &endpoints);
        assert_eq!(g.get("/me", &[]).await.unwrap_err(), GraphError::Busy);
        assert_eq!(always.hits().len(), 2, "one wait, then busy");
    }

    #[test]
    fn graphs_errors_read_as_words() {
        let tenant = error_of(
            StatusCode::FORBIDDEN,
            r#"{"error":{"code":"Authorization_RequestDenied","message":"Insufficient privileges to complete the operation."}}"#,
        );
        assert!(
            tenant.message().starts_with("Tenant not supported"),
            "{tenant:?}"
        );
        let mailbox = error_of(
            StatusCode::NOT_FOUND,
            r#"{"error":{"code":"MailboxNotEnabledForRESTAPI","message":"The mailbox is either inactive, soft-deleted, or is hosted on-premise."}}"#,
        );
        assert_eq!(mailbox.message(), "Your account has no Outlook mailbox.");
        assert_eq!(
            error_of(StatusCode::UNAUTHORIZED, ""),
            GraphError::Unauthorized
        );
        assert!(matches!(
            error_of(
                StatusCode::NOT_FOUND,
                r#"{"error":{"code":"itemNotFound","message":"The resource could not be found."}}"#
            ),
            GraphError::NotFound(_)
        ));
        assert!(matches!(
            error_of(
                StatusCode::BAD_REQUEST,
                r#"{"error":{"message":"Invalid id"}}"#
            ),
            GraphError::Invalid(_)
        ));
        assert!(matches!(
            error_of(StatusCode::BAD_GATEWAY, ""),
            GraphError::Offline(_)
        ));
    }

    #[test]
    fn html_becomes_plain_text_without_images() {
        let html = r#"<div><p>Hi <b>team</b>&nbsp;&amp; all,</p><img src="https://evil.example/track.png"><p>Line&#39;2<br>next</p><ul><li>one</li><li>two</li></ul><script>alert(1)</script><attachment id="x"></attachment></div>"#;
        let text = html_to_text(html);
        assert_eq!(text, "Hi team & all,\nLine'2\nnext\n- one\n- two");
        assert!(!text.contains("evil"));
        assert_eq!(
            html_to_text("a &lt;b&gt; &#x41; &unknown; &"),
            "a <b> A &unknown; &"
        );
    }

    #[tokio::test]
    async fn downloads_land_in_the_folder_under_a_free_name() {
        let fake = Fake::start(|_| Response::bytes(200, b"hello".to_vec())).await;
        let http = reqwest::Client::new();
        let endpoints = fake.endpoints();
        let g = graph(&http, &endpoints);
        let dir = tempfile::tempdir().unwrap();
        let first = g
            .download("/me/drive/items/1/content", dir.path(), "../report.docx")
            .await
            .unwrap();
        assert_eq!(
            first,
            dir.path().join("report.docx"),
            "path parts are dropped"
        );
        let second = g
            .download("/me/drive/items/1/content", dir.path(), "report.docx")
            .await
            .unwrap();
        assert_eq!(second, dir.path().join("report (2).docx"));
        assert_eq!(std::fs::read(&second).unwrap(), b"hello");
    }

    #[tokio::test]
    async fn a_large_upload_goes_through_a_session_on_microsofts_hosts() {
        let base = Arc::new(std::sync::Mutex::new(String::new()));
        let b = base.clone();
        let fake = Fake::start(move |r| {
            if r.path_only().ends_with("/createUploadSession") {
                Response::json(
                    200,
                    json!({"uploadUrl": format!("{}/upload/abc", b.lock().unwrap())}),
                )
            } else if r.path_only() == "/upload/abc" {
                assert!(
                    !r.headers.contains_key("authorization"),
                    "the upload address needs no token"
                );
                Response::json(200, json!({"id": "item-1", "name": "big.bin"}))
            } else {
                Response::json(404, json!({}))
            }
        })
        .await;
        *base.lock().unwrap() = fake.base.clone();
        let http = reqwest::Client::new();
        let endpoints = fake.endpoints();
        let g = graph(&http, &endpoints);
        let bytes = vec![7u8; (SIMPLE_UPLOAD as usize) + 10];
        let done = g.upload("/me/drive/root:/big.bin:", bytes).await.unwrap();
        assert_eq!(done["id"], "item-1");
        assert!(fake.count("/upload/abc") >= 1);
        // An upload address elsewhere is refused.
        let evil =
            Fake::start(|_| Response::json(200, json!({"uploadUrl": "https://evil.example/up"})))
                .await;
        let endpoints = evil.endpoints();
        let g = graph(&http, &endpoints);
        let refused = g
            .upload(
                "/me/drive/root:/big.bin:",
                vec![0u8; (SIMPLE_UPLOAD as usize) + 1],
            )
            .await
            .unwrap_err();
        assert!(
            refused.message().contains("not on its own hosts"),
            "{refused:?}"
        );
    }
}
