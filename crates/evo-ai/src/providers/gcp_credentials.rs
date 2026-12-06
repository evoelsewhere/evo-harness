//! Google Cloud Application Default Credentials (ADC), for Vertex AI.
//!
//! A Vertex credential equal to [`ADC_CREDENTIAL`] is resolved here at request
//! time to an OAuth access token, from the first of:
//!
//! 1. the file `GOOGLE_APPLICATION_CREDENTIALS` names;
//! 2. the file `gcloud auth application-default login` writes
//!    (`%APPDATA%\gcloud\…` on Windows, `~/.config/gcloud/…` elsewhere).
//!
//! The file is an `authorized_user` (a refresh token, exchanged at Google's
//! token endpoint) or a `service_account` (a key that signs a JWT bearer
//! assertion). Tokens are cached until five minutes before they expire.
//! Workload identity federation (`external_account`) is not resolved.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;
use serde_json::Value;

/// The request credential that asks for ADC instead of an API key.
pub const ADC_CREDENTIAL: &str = "gcp-adc:";

const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// Where the ADC file is, when there is one.
pub fn adc_path() -> Option<PathBuf> {
    if let Some(path) = env("GOOGLE_APPLICATION_CREDENTIALS") {
        return Some(PathBuf::from(path));
    }
    let dir = if cfg!(windows) {
        env("APPDATA").map(|appdata| PathBuf::from(appdata).join("gcloud"))
    } else {
        env("CLOUDSDK_CONFIG")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|home| PathBuf::from(home).join(".config").join("gcloud")))
    }?;
    let path = dir.join("application_default_credentials.json");
    path.is_file().then_some(path)
}

fn adc_file() -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(adc_path()?).ok()?).ok()
}

/// Whether an ADC file Evo can use exists.
pub fn adc_available() -> bool {
    adc_file()
        .and_then(|file| file.get("type")?.as_str().map(str::to_string))
        .is_some_and(|kind| matches!(kind.as_str(), "authorized_user" | "service_account"))
}

/// The project the ADC file names (`project_id`, `quota_project_id`).
pub fn adc_project() -> Option<String> {
    let file = adc_file()?;
    ["project_id", "quota_project_id"]
        .into_iter()
        .find_map(|name| file.get(name)?.as_str().map(str::to_string))
        .filter(|project| !project.is_empty())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

type Cache = Mutex<Option<(String, i64)>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// An access token for the ADC, and the project to bill (`x-goog-user-project`)
/// for user credentials that name one.
pub async fn access_token(http: &reqwest::Client) -> Result<(String, Option<String>), String> {
    let file = adc_file().ok_or(
        "No Google Cloud credentials: run `gcloud auth application-default login` or set GOOGLE_APPLICATION_CREDENTIALS",
    )?;
    let quota_project = file
        .get("quota_project_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some((token, expires)) = cache().lock().ok().and_then(|cache| cache.clone()) {
        if expires > now() + 300 {
            return Ok((token, quota_project));
        }
    }
    let field = |name: &str| {
        file.get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or(format!("Google credentials file has no {name}"))
    };
    let form: Vec<(&str, String)> = match file.get("type").and_then(Value::as_str) {
        Some("authorized_user") => vec![
            ("grant_type", "refresh_token".into()),
            ("client_id", field("client_id")?),
            ("client_secret", field("client_secret")?),
            ("refresh_token", field("refresh_token")?),
        ],
        Some("service_account") => {
            let token_uri = field("token_uri").unwrap_or_else(|_| TOKEN_URI.into());
            let assertion =
                jwt_assertion(&field("client_email")?, &field("private_key")?, &token_uri)?;
            vec![
                (
                    "grant_type",
                    "urn:ietf:params:oauth:grant-type:jwt-bearer".into(),
                ),
                ("assertion", assertion),
            ]
        }
        Some(other) => {
            return Err(format!(
                "Google credentials of type {other} are not supported"
            ))
        }
        None => return Err("Google credentials file has no type".into()),
    };
    let token_uri = match file.get("type").and_then(Value::as_str) {
        Some("service_account") => field("token_uri").unwrap_or_else(|_| TOKEN_URI.into()),
        _ => TOKEN_URI.into(),
    };
    let body =
        reqwest::Url::parse_with_params("http://form/", form.iter().map(|(k, v)| (*k, v.as_str())))
            .ok()
            .and_then(|url| url.query().map(str::to_string))
            .unwrap_or_default();
    let response = http
        .post(token_uri)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|error| format!("Could not reach Google sign-in: {error}"))?;
    let status = response.status();
    let json: Value = response.json().await.map_err(|error| error.to_string())?;
    if !status.is_success() {
        let reason = json
            .get("error_description")
            .or_else(|| json.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("refused");
        return Err(format!(
            "Google refused the credentials ({reason}); run `gcloud auth application-default login` again"
        ));
    }
    let token = json
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or("Google returned no access token")?
        .to_string();
    let expires = now()
        + json
            .get("expires_in")
            .and_then(Value::as_i64)
            .unwrap_or(3600);
    if let Ok(mut cache) = cache().lock() {
        *cache = Some((token.clone(), expires));
    }
    Ok((token, quota_project))
}

/// A service account's signed JWT bearer assertion (RS256).
fn jwt_assertion(email: &str, private_key_pem: &str, audience: &str) -> Result<String, String> {
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let issued = now();
    let header = b64(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = b64(serde_json::json!({
        "iss": email,
        "scope": SCOPE,
        "aud": audience,
        "iat": issued,
        "exp": issued + 3600,
    })
    .to_string()
    .as_bytes());
    let signing_input = format!("{header}.{claims}");
    let der = pem_body(private_key_pem)?;
    let key = ring::signature::RsaKeyPair::from_pkcs8(&der)
        .map_err(|_| "The service account private key is not a PKCS#8 RSA key".to_string())?;
    let mut signature = vec![0u8; key.public().modulus_len()];
    key.sign(
        &ring::signature::RSA_PKCS1_SHA256,
        &ring::rand::SystemRandom::new(),
        signing_input.as_bytes(),
        &mut signature,
    )
    .map_err(|_| "Could not sign the service account assertion".to_string())?;
    Ok(format!("{signing_input}.{}", b64(&signature)))
}

/// The DER bytes of a PEM block.
fn pem_body(pem: &str) -> Result<Vec<u8>, String> {
    let body: String = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .map(str::trim)
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(|_| "The service account private key is not valid PEM".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pem_bodies_decode() {
        let pem = "-----BEGIN PRIVATE KEY-----\nAAEC\nAwQ=\n-----END PRIVATE KEY-----\n";
        assert_eq!(pem_body(pem).unwrap(), vec![0, 1, 2, 3, 4]);
        assert!(pem_body("-----BEGIN-----\n***\n").is_err());
    }

    #[test]
    fn a_bad_key_is_reported_not_panicked() {
        let pem = "-----BEGIN PRIVATE KEY-----\nAAEC\n-----END PRIVATE KEY-----\n";
        let error =
            jwt_assertion("sa@example.iam.gserviceaccount.com", pem, TOKEN_URI).unwrap_err();
        assert!(error.contains("PKCS#8"), "{error}");
    }
}
