//! AWS credentials from the environment and the shared config files, for
//! Bedrock (EvoFlux leans on boto3's default chain for the same thing).
//!
//! A Bedrock credential of the form `aws-profile:<name>` (empty name: the
//! default chain) is resolved here at request time, in this order:
//!
//! 1. `AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY` / `AWS_SESSION_TOKEN`
//!    (default chain only);
//! 2. web identity: `AWS_WEB_IDENTITY_TOKEN_FILE` + `AWS_ROLE_ARN` (EKS IRSA),
//!    then the ECS/EKS container endpoint (`AWS_CONTAINER_CREDENTIALS_*`),
//!    default chain only;
//! 3. `~/.aws/credentials` (`AWS_SHARED_CREDENTIALS_FILE`): static keys;
//! 4. `~/.aws/config` (`AWS_CONFIG_FILE`): assume-role (`role_arn` with a
//!    `source_profile`, `credential_source` or `web_identity_token_file`),
//!    static keys, `credential_process`, or IAM Identity Center (SSO) — the
//!    token `aws sso login` cached under `~/.aws/sso/cache` (refreshed with
//!    its refresh token when it has expired), exchanged for role credentials.
//!
//! Temporary credentials are cached until five minutes before they expire;
//! static keys are read again on each request, so rotated keys apply at once.
//! The EC2 instance metadata service is not consulted (a desktop app).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

use super::bedrock::IamCredential;

/// Prefix of a Bedrock credential that names an AWS profile.
pub const PROFILE_CREDENTIAL_PREFIX: &str = "aws-profile:";

type Section = BTreeMap<String, String>;

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn aws_file(env: &str, name: &str) -> Option<PathBuf> {
    std::env::var_os(env)
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".aws").join(name)))
}

/// `[section]` → `key = value` pairs of an AWS INI file.
fn parse_ini(text: &str) -> HashMap<String, Section> {
    let mut sections: HashMap<String, Section> = HashMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let name = name.trim().to_string();
            sections.entry(name.clone()).or_default();
            current = Some(name);
        } else if let (Some(section), Some((key, value))) = (current.as_ref(), line.split_once('='))
        {
            sections
                .entry(section.clone())
                .or_default()
                .insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    sections
}

fn read_ini(path: Option<PathBuf>) -> HashMap<String, Section> {
    path.and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| parse_ini(&text))
        .unwrap_or_default()
}

fn static_keys(section: &Section) -> Option<IamCredential> {
    Some(IamCredential {
        access_key_id: section.get("aws_access_key_id")?.clone(),
        secret_access_key: section.get("aws_secret_access_key")?.clone(),
        session_token: section.get("aws_session_token").cloned(),
    })
}

/// Unix seconds of an RFC 3339 / ISO 8601 UTC time (`2026-11-05T10:00:00Z`).
fn parse_time(value: &str) -> Option<i64> {
    let value = value.trim();
    let (date, time) = value.split_once('T')?;
    let mut date = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (date.next()??, date.next()??, date.next()??);
    let time = time.trim_end_matches('Z');
    let time = time.split(['+', '.']).next()?;
    let mut hms = time.split(':').map(|p| p.parse::<i64>().ok());
    let (h, mi, s) = (
        hms.next()??,
        hms.next()??,
        hms.next().flatten().unwrap_or(0),
    );
    // Days from civil (Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + s)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// RFC 3339 UTC text for Unix seconds (`2026-11-05T10:00:00Z`).
fn format_time(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    // Civil from days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// The AWS region: `AWS_REGION`, `AWS_DEFAULT_REGION`, then the `region` of
/// `profile` (empty: `AWS_PROFILE` or `default`) in `~/.aws/config`.
pub fn region(profile: &str) -> Option<String> {
    env("AWS_REGION")
        .or_else(|| env("AWS_DEFAULT_REGION"))
        .or_else(|| {
            let name = if profile.is_empty() {
                env("AWS_PROFILE").unwrap_or_else(|| "default".into())
            } else {
                profile.to_string()
            };
            let config = read_ini(aws_file("AWS_CONFIG_FILE", "config"));
            config_section(&config, &name)?.get("region").cloned()
        })
}

fn config_section<'a>(config: &'a HashMap<String, Section>, name: &str) -> Option<&'a Section> {
    let section_name = if name == "default" {
        "default".to_string()
    } else {
        format!("profile {name}")
    };
    config.get(&section_name).or_else(|| config.get(name))
}

/// The text of the first `<tag>` element of an AWS XML response.
fn xml_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    Some(xml[start..end].trim())
}

/// Credentials from an STS `AssumeRole*` response.
fn sts_credentials(xml: &str) -> Result<(IamCredential, Option<i64>), String> {
    if let Some(message) = xml_text(xml, "Message") {
        return Err(format!("AWS STS refused the role: {message}"));
    }
    let credential = IamCredential {
        access_key_id: xml_text(xml, "AccessKeyId")
            .ok_or("AWS STS returned no AccessKeyId")?
            .to_string(),
        secret_access_key: xml_text(xml, "SecretAccessKey")
            .ok_or("AWS STS returned no SecretAccessKey")?
            .to_string(),
        session_token: xml_text(xml, "SessionToken").map(str::to_string),
    };
    Ok((credential, xml_text(xml, "Expiration").and_then(parse_time)))
}

/// STS's endpoint and signing region: regional when a region is known.
fn sts_endpoint(region: Option<&str>) -> (String, String) {
    match region {
        Some(region) => (
            format!("https://sts.{region}.amazonaws.com/"),
            region.to_string(),
        ),
        None => ("https://sts.amazonaws.com/".into(), "us-east-1".into()),
    }
}

fn form(params: &[(&str, &str)]) -> String {
    reqwest::Url::parse_with_params("http://form/", params)
        .ok()
        .and_then(|url| url.query().map(str::to_string))
        .unwrap_or_default()
}

/// `AssumeRole` with `source` credentials (signed with SigV4).
async fn assume_role(
    http: &reqwest::Client,
    source: &IamCredential,
    role: &Section,
    region: Option<&str>,
) -> Result<(IamCredential, Option<i64>), String> {
    let role_arn = role.get("role_arn").ok_or("no role_arn")?;
    let session = role
        .get("role_session_name")
        .map(String::as_str)
        .unwrap_or("evo");
    let mut params = vec![
        ("Action", "AssumeRole"),
        ("Version", "2011-06-15"),
        ("RoleArn", role_arn.as_str()),
        ("RoleSessionName", session),
    ];
    if let Some(external) = role.get("external_id") {
        params.push(("ExternalId", external));
    }
    if let Some(seconds) = role.get("duration_seconds") {
        params.push(("DurationSeconds", seconds));
    }
    let body = form(&params);
    let (endpoint, signing_region) = sts_endpoint(region);
    let url = reqwest::Url::parse(&endpoint).map_err(|error| error.to_string())?;
    let mut request = http
        .post(url.clone())
        .header("content-type", "application/x-www-form-urlencoded");
    for (name, value) in super::bedrock::sigv4_headers(
        source,
        &signing_region,
        "sts",
        "POST",
        &url,
        body.as_bytes(),
        now(),
    ) {
        request = request.header(name, value);
    }
    let text = request
        .body(body)
        .send()
        .await
        .map_err(|error| format!("Could not reach AWS STS: {error}"))?
        .text()
        .await
        .map_err(|error| error.to_string())?;
    sts_credentials(&text)
}

/// `AssumeRoleWithWebIdentity` with the token in `token_file` (unsigned).
async fn web_identity(
    http: &reqwest::Client,
    role_arn: &str,
    token_file: &str,
    session: &str,
    region: Option<&str>,
) -> Result<(IamCredential, Option<i64>), String> {
    let token = std::fs::read_to_string(token_file)
        .map_err(|error| format!("Could not read the web identity token: {error}"))?;
    let body = form(&[
        ("Action", "AssumeRoleWithWebIdentity"),
        ("Version", "2011-06-15"),
        ("RoleArn", role_arn),
        ("RoleSessionName", session),
        ("WebIdentityToken", token.trim()),
    ]);
    let (endpoint, _) = sts_endpoint(region);
    let text = http
        .post(endpoint)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|error| format!("Could not reach AWS STS: {error}"))?
        .text()
        .await
        .map_err(|error| error.to_string())?;
    sts_credentials(&text)
}

/// The ECS/EKS container credential endpoint, when the environment names one.
async fn container_credentials(
    http: &reqwest::Client,
) -> Option<Result<(IamCredential, Option<i64>), String>> {
    let url = env("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI")
        .map(|path| format!("http://169.254.170.2{path}"))
        .or_else(|| env("AWS_CONTAINER_CREDENTIALS_FULL_URI"))?;
    let token = env("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE")
        .and_then(|file| std::fs::read_to_string(file).ok())
        .or_else(|| env("AWS_CONTAINER_AUTHORIZATION_TOKEN"));
    Some(
        async {
            let mut request = http.get(&url);
            if let Some(token) = token {
                request = request.header("authorization", token.trim());
            }
            let json: Value = request
                .send()
                .await
                .map_err(|error| format!("Could not reach the container credentials: {error}"))?
                .json()
                .await
                .map_err(|error| error.to_string())?;
            let get = |name: &str| json.get(name).and_then(Value::as_str).map(str::to_string);
            Ok((
                IamCredential {
                    access_key_id: get("AccessKeyId").ok_or("container: no AccessKeyId")?,
                    secret_access_key: get("SecretAccessKey")
                        .ok_or("container: no SecretAccessKey")?,
                    session_token: get("Token"),
                },
                get("Expiration").and_then(|at| parse_time(&at)),
            ))
        }
        .await,
    )
}

/// Run a profile's `credential_process` and read its JSON (version 1).
async fn credential_process(command: &str) -> Result<(IamCredential, Option<i64>), String> {
    let command = command.to_string();
    let output = tokio::task::spawn_blocking(move || {
        #[cfg(windows)]
        let mut process = {
            let mut process = std::process::Command::new("cmd");
            process.args(["/C", &command]);
            process
        };
        #[cfg(not(windows))]
        let mut process = {
            let mut process = std::process::Command::new("sh");
            process.args(["-c", &command]);
            process
        };
        process.output()
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| format!("credential_process could not start: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "credential_process failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let json: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "credential_process printed no credentials JSON".to_string())?;
    let get = |name: &str| json.get(name).and_then(Value::as_str).map(str::to_string);
    let credential = IamCredential {
        access_key_id: get("AccessKeyId").ok_or("credential_process: no AccessKeyId")?,
        secret_access_key: get("SecretAccessKey")
            .ok_or("credential_process: no SecretAccessKey")?,
        session_token: get("SessionToken"),
    };
    Ok((credential, get("Expiration").and_then(|e| parse_time(&e))))
}

/// The access token `aws sso login` cached for `start_url`; an expired one is
/// renewed with the cached refresh token (and written back, as the AWS CLI
/// does), so a session lasts as long as its refresh token.
async fn sso_token(http: &reqwest::Client, start_url: &str) -> Result<String, String> {
    let dir = home()
        .map(|home| home.join(".aws").join("sso").join("cache"))
        .ok_or("no home directory")?;
    let entries = std::fs::read_dir(&dir).map_err(|_| sso_login_hint())?;
    let mut best: Option<(i64, String)> = None;
    let mut refreshable: Option<(i64, PathBuf, Value)> = None;
    for entry in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if json
            .get("startUrl")
            .and_then(Value::as_str)
            .map(|u| u.trim_end_matches('/'))
            != Some(start_url.trim_end_matches('/'))
        {
            continue;
        }
        let (Some(token), Some(expires)) = (
            json.get("accessToken").and_then(Value::as_str),
            json.get("expiresAt")
                .and_then(Value::as_str)
                .and_then(parse_time),
        ) else {
            continue;
        };
        if best.as_ref().is_none_or(|(at, _)| expires > *at) {
            best = Some((expires, token.to_string()));
            refreshable = json
                .get("refreshToken")
                .is_some()
                .then(|| (expires, entry.path(), json.clone()));
        }
    }
    match best {
        Some((expires, token)) if expires > now() + 60 => Ok(token),
        Some(_) => match refreshable {
            Some((_, path, json)) => refresh_sso_token(http, &path, json).await.map_err(|error| {
                format!(
                    "The AWS SSO session expired ({error}). {}",
                    sso_login_hint()
                )
            }),
            None => Err(format!("The AWS SSO session expired. {}", sso_login_hint())),
        },
        None => Err(sso_login_hint()),
    }
}

/// Renew a cached SSO token with its refresh token (SSO OIDC `CreateToken`).
async fn refresh_sso_token(
    http: &reqwest::Client,
    path: &std::path::Path,
    mut json: Value,
) -> Result<String, String> {
    let field = |name: &str| {
        json.get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or(format!("no {name}"))
    };
    let (client_id, client_secret, refresh_token, region) = (
        field("clientId")?,
        field("clientSecret")?,
        field("refreshToken")?,
        field("region")?,
    );
    let response = http
        .post(format!("https://oidc.{region}.amazonaws.com/token"))
        .json(&serde_json::json!({
            "clientId": client_id,
            "clientSecret": client_secret,
            "grantType": "refresh_token",
            "refreshToken": refresh_token,
        }))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("refresh refused: {}", response.status()));
    }
    let renewed: Value = response.json().await.map_err(|error| error.to_string())?;
    let token = renewed
        .get("accessToken")
        .and_then(Value::as_str)
        .ok_or("no accessToken")?
        .to_string();
    let lifetime = renewed
        .get("expiresIn")
        .and_then(Value::as_i64)
        .unwrap_or(3600);
    json["accessToken"] = Value::String(token.clone());
    json["expiresAt"] = Value::String(format_time(now() + lifetime));
    if let Some(next) = renewed.get("refreshToken").and_then(Value::as_str) {
        json["refreshToken"] = Value::String(next.to_string());
    }
    if let Ok(text) = serde_json::to_string(&json) {
        let _ = std::fs::write(path, text);
    }
    Ok(token)
}

fn sso_login_hint() -> String {
    "Sign in with `aws sso login --profile <profile>` and try again.".into()
}

/// IAM Identity Center: exchange the cached SSO token for role credentials.
async fn sso_credentials(
    http: &reqwest::Client,
    profile: &Section,
    sessions: &HashMap<String, Section>,
) -> Result<(IamCredential, Option<i64>), String> {
    let session = profile
        .get("sso_session")
        .and_then(|name| sessions.get(&format!("sso-session {name}")));
    let field = |name: &str| {
        profile
            .get(name)
            .or_else(|| session.and_then(|s| s.get(name)))
            .cloned()
    };
    let start_url = field("sso_start_url").ok_or("SSO profile has no sso_start_url")?;
    let region = field("sso_region").ok_or("SSO profile has no sso_region")?;
    let account = field("sso_account_id").ok_or("SSO profile has no sso_account_id")?;
    let role = field("sso_role_name").ok_or("SSO profile has no sso_role_name")?;
    let token = sso_token(http, &start_url).await?;
    let url = reqwest::Url::parse_with_params(
        &format!("https://portal.sso.{region}.amazonaws.com/federation/credentials"),
        &[
            ("role_name", role.as_str()),
            ("account_id", account.as_str()),
        ],
    )
    .map_err(|_| format!("Invalid SSO region: {region}"))?;
    let response = http
        .get(url)
        .header("x-amz-sso_bearer_token", token)
        .send()
        .await
        .map_err(|error| format!("Could not reach AWS SSO: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "AWS SSO refused the role ({}). {}",
            response.status(),
            sso_login_hint()
        ));
    }
    let json: Value = response.json().await.map_err(|error| error.to_string())?;
    let role = json
        .get("roleCredentials")
        .ok_or("AWS SSO returned no role credentials")?;
    let get = |name: &str| role.get(name).and_then(Value::as_str).map(str::to_string);
    let credential = IamCredential {
        access_key_id: get("accessKeyId").ok_or("AWS SSO: no accessKeyId")?,
        secret_access_key: get("secretAccessKey").ok_or("AWS SSO: no secretAccessKey")?,
        session_token: get("sessionToken"),
    };
    let expires = role
        .get("expiration")
        .and_then(Value::as_i64)
        .map(|ms| ms / 1000);
    Ok((credential, expires))
}

type Cache = Mutex<HashMap<String, (IamCredential, Option<i64>)>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Resolve `profile` (empty: the default chain) to IAM credentials.
pub async fn resolve(http: &reqwest::Client, profile: &str) -> Result<IamCredential, String> {
    if profile.is_empty() {
        if let (Some(access_key_id), Some(secret_access_key)) =
            (env("AWS_ACCESS_KEY_ID"), env("AWS_SECRET_ACCESS_KEY"))
        {
            return Ok(IamCredential {
                access_key_id,
                secret_access_key,
                session_token: env("AWS_SESSION_TOKEN"),
            });
        }
        if let (Some(token_file), Some(role_arn)) =
            (env("AWS_WEB_IDENTITY_TOKEN_FILE"), env("AWS_ROLE_ARN"))
        {
            let session = env("AWS_ROLE_SESSION_NAME").unwrap_or_else(|| "evo".into());
            let region = region("");
            return cached("env:web-identity", || {
                web_identity(http, &role_arn, &token_file, &session, region.as_deref())
            })
            .await;
        }
        if env("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI").is_some()
            || env("AWS_CONTAINER_CREDENTIALS_FULL_URI").is_some()
        {
            return cached("env:container", || async {
                container_credentials(http)
                    .await
                    .unwrap_or_else(|| Err("no container credentials".into()))
            })
            .await;
        }
    }
    let name = if profile.is_empty() {
        env("AWS_PROFILE").unwrap_or_else(|| "default".into())
    } else {
        profile.to_string()
    };
    cached(&format!("profile:{name}"), || {
        resolve_uncached(http, name.clone(), 0)
    })
    .await
}

/// `resolve` through the cache: temporary credentials are kept until five
/// minutes before they expire; ones without an expiry (static keys) are not
/// kept, so a rotated key file applies on the next request.
async fn cached<F, Fut>(key: &str, resolve: F) -> Result<IamCredential, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(IamCredential, Option<i64>), String>>,
{
    if let Some((credential, Some(expires))) = cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(key).cloned())
    {
        if expires > now() + 300 {
            return Ok(credential);
        }
    }
    let (credential, expires) = resolve().await?;
    if let (Some(expires), Ok(mut cache)) = (expires, cache().lock()) {
        cache.insert(key.to_string(), (credential.clone(), Some(expires)));
    }
    Ok(credential)
}

type Resolved<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<(IamCredential, Option<i64>), String>> + Send + 'a>,
>;

fn resolve_uncached(http: &reqwest::Client, name: String, depth: usize) -> Resolved<'_> {
    Box::pin(async move {
        if depth > 4 {
            return Err(format!(
                "AWS profile \"{name}\": source_profile chain is too long"
            ));
        }
        let credentials = read_ini(aws_file("AWS_SHARED_CREDENTIALS_FILE", "credentials"));
        let config = read_ini(aws_file("AWS_CONFIG_FILE", "config"));
        let section = config_section(&config, &name);
        if let Some(role) = section.filter(|section| section.contains_key("role_arn")) {
            let region = role.get("region").cloned().or_else(|| region(&name));
            if let Some(token_file) = role.get("web_identity_token_file") {
                let session = role
                    .get("role_session_name")
                    .map(String::as_str)
                    .unwrap_or("evo");
                return web_identity(
                    http,
                    &role["role_arn"],
                    token_file,
                    session,
                    region.as_deref(),
                )
                .await;
            }
            let source = match (role.get("source_profile"), role.get("credential_source")) {
                // A profile may hold the keys it assumes the role with.
                (Some(source), _) if *source == name => credentials
                    .get(&name)
                    .and_then(static_keys)
                    .or_else(|| static_keys(role))
                    .ok_or(format!("AWS profile \"{name}\" has no keys to assume its role with"))?,
                (Some(source), _) => resolve_uncached(http, source.clone(), depth + 1).await?.0,
                (None, Some(kind)) if kind == "Environment" => IamCredential {
                    access_key_id: env("AWS_ACCESS_KEY_ID").ok_or("AWS_ACCESS_KEY_ID is not set")?,
                    secret_access_key: env("AWS_SECRET_ACCESS_KEY")
                        .ok_or("AWS_SECRET_ACCESS_KEY is not set")?,
                    session_token: env("AWS_SESSION_TOKEN"),
                },
                (None, Some(kind)) if kind == "EcsContainer" => {
                    container_credentials(http)
                        .await
                        .ok_or("no container credentials endpoint is set")??
                        .0
                }
                (None, Some(kind)) => {
                    return Err(format!(
                        "AWS profile \"{name}\": credential_source {kind} is not supported"
                    ))
                }
                (None, None) => {
                    return Err(format!(
                        "AWS profile \"{name}\" has role_arn but no source_profile or credential_source"
                    ))
                }
            };
            return assume_role(http, &source, role, region.as_deref()).await;
        }
        if let Some(keys) = credentials.get(&name).and_then(static_keys) {
            return Ok((keys, None));
        }
        let Some(section) = section else {
            return Err(format!(
                "AWS profile \"{name}\" was not found in ~/.aws/credentials or ~/.aws/config"
            ));
        };
        if let Some(keys) = static_keys(section) {
            return Ok((keys, None));
        }
        if let Some(command) = section.get("credential_process") {
            return credential_process(command).await;
        }
        if section.contains_key("sso_session") || section.contains_key("sso_start_url") {
            return sso_credentials(http, section, &config).await;
        }
        Err(format!(
            "AWS profile \"{name}\" has no credentials Evo can use"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_sections_and_keys() {
        let ini = parse_ini(
            "[default]\naws_access_key_id = AK\naws_secret_access_key=SK\n\n[profile dev]\nsso_session = corp\n# comment\n[sso-session corp]\nsso_region = us-east-1\n",
        );
        assert_eq!(static_keys(&ini["default"]).unwrap().access_key_id, "AK");
        assert_eq!(ini["profile dev"]["sso_session"], "corp");
        assert_eq!(ini["sso-session corp"]["sso_region"], "us-east-1");
    }

    #[tokio::test]
    async fn resolves_a_named_profile_from_the_shared_files() {
        let dir = std::env::temp_dir().join(format!("evo-aws-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let credentials = dir.join("credentials");
        let config = dir.join("config");
        std::fs::write(
            &credentials,
            "[work]
aws_access_key_id = AKWORK
aws_secret_access_key = SKWORK
",
        )
        .unwrap();
        std::fs::write(
            &config,
            "[profile roles]
role_arn = arn:aws:iam::1:role/x
",
        )
        .unwrap();
        // Only this test reads these variables.
        std::env::set_var("AWS_SHARED_CREDENTIALS_FILE", &credentials);
        std::env::set_var("AWS_CONFIG_FILE", &config);
        let http = reqwest::Client::new();
        let work = resolve(&http, "work").await.unwrap();
        assert_eq!(
            (work.access_key_id.as_str(), work.secret_access_key.as_str()),
            ("AKWORK", "SKWORK")
        );
        let roles = resolve(&http, "roles").await.err().unwrap();
        assert!(roles.contains("no source_profile"), "{roles}");
        assert!(resolve(&http, "missing")
            .await
            .err()
            .unwrap()
            .contains("not found"));
        std::env::remove_var("AWS_SHARED_CREDENTIALS_FILE");
        std::env::remove_var("AWS_CONFIG_FILE");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_sts_credentials_and_errors() {
        let ok = "<AssumeRoleResponse><AssumeRoleResult><Credentials>\
            <AccessKeyId>ASIA</AccessKeyId><SecretAccessKey>SK</SecretAccessKey>\
            <SessionToken>TOK</SessionToken><Expiration>2026-10-26T07:33:20Z</Expiration>\
            </Credentials></AssumeRoleResult></AssumeRoleResponse>";
        let (credential, expires) = sts_credentials(ok).unwrap();
        assert_eq!(credential.access_key_id, "ASIA");
        assert_eq!(credential.session_token.as_deref(), Some("TOK"));
        assert_eq!(expires, Some(1_793_000_000));
        let refused = "<ErrorResponse><Error><Code>AccessDenied</Code>\
            <Message>not authorized</Message></Error></ErrorResponse>";
        assert!(sts_credentials(refused)
            .err()
            .unwrap()
            .contains("not authorized"));
    }

    #[test]
    fn formats_aws_times() {
        assert_eq!(format_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_time(1_793_000_000), "2026-10-26T07:33:20Z");
        assert_eq!(parse_time(&format_time(1_700_000_123)), Some(1_700_000_123));
    }

    #[test]
    fn parses_aws_times() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2026-10-26T07:33:20Z"), Some(1_793_000_000));
        assert_eq!(
            parse_time("2026-10-26T07:33:20.123+00:00"),
            Some(1_793_000_000)
        );
    }
}
