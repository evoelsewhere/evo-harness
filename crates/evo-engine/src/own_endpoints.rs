//! Model endpoints of the person's own: a server or gateway Evo's catalog
//! does not know, added in Settings → Providers.
//!
//! Spec: `docs/features/own-endpoints/spec.md`. They are stored where every
//! provider's settings are: name, address, API and models in `evo.db`, the key
//! and the header values in `auth.json` (FR-4). `models.json` stays the
//! person's file: it is read, shown and never written (FR-6).
//!
//! An endpoint becomes a [`CatalogProvider`] made at run time, so its models
//! are declared, authorized, listed and called like any other provider's.

use std::collections::BTreeMap;

use evo_runtime::models_dev::ModelsDev;
use evo_runtime::provider_catalog::{self, CatalogProvider, DiscoveredModel, ProviderState};
use serde_json::{json, Value};

use crate::config::{self, Credential};
use crate::provider_settings::{self, ProviderStore};

/// The APIs an endpoint can speak.
pub const APIS: [&str; 3] = [
    "openai-completions",
    "openai-responses",
    "anthropic-messages",
];

/// Where a pasted request address ends that is not part of the base address.
const REQUEST_PATHS: [&str; 4] = ["/chat/completions", "/responses", "/messages", "/models"];

/// Names that select a protocol or a built-in provider on the command line.
const RESERVED: [&str; 4] = [
    "anthropic",
    "openai",
    "openai-completions",
    "openai-responses",
];

/// Headers the HTTP client owns; setting one breaks the request.
const OWNED_HEADERS: [&str; 5] = [
    "connection",
    "content-length",
    "content-type",
    "host",
    "transfer-encoding",
];

const TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// A saved endpoint, without its secrets.
#[derive(Clone, Debug)]
struct Endpoint {
    id: String,
    name: String,
    api: String,
    base_url: String,
    models: Vec<DiscoveredModel>,
}

// Deliberately no Debug: these are secrets.
#[derive(Clone, Default, PartialEq)]
struct Secrets {
    key: Option<String>,
    headers: BTreeMap<String, String>,
}

/// What the form sends. Secrets only travel this way, never back: an absent
/// `apiKey` keeps the saved one and an empty one removes it; a header without
/// a `value` keeps its saved value and one that is not listed is removed.
// Deliberately no Debug: it can hold secrets.
#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    /// The saved endpoint this changes; absent for a new one.
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
    base_url: String,
    api: String,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    headers: Vec<HeaderDraft>,
    #[serde(default)]
    models: Vec<DiscoveredModel>,
}

#[derive(Clone, serde::Deserialize)]
struct HeaderDraft {
    name: String,
    #[serde(default)]
    value: Option<String>,
}

/// The draft in a command. The message never repeats what was sent: serde's
/// own error can quote a value, which here may be a key.
pub fn draft(msg: &Value) -> Result<Draft, String> {
    serde_json::from_value(msg.get("endpoint").cloned().unwrap_or_default())
        .map_err(|_| "the endpoint is incomplete or malformed".to_string())
}

/// `value` as the credential store reads it back: `$` and a leading `!` are
/// syntax there (a variable, a command), and a pasted secret is neither.
fn literal(value: &str) -> String {
    let escaped = value.replace('$', "$$");
    match escaped.strip_prefix('!') {
        Some(rest) => format!("$!{rest}"),
        None => escaped,
    }
}

fn unliteral(stored: &str) -> Option<String> {
    evo_runtime::values::resolve_template(stored, None, &BTreeMap::new())
}

fn secrets_of(auth: &config::AuthStore, id: &str) -> Secrets {
    match auth.get(id) {
        Some(Credential::ApiKey { key, headers, .. }) => Secrets {
            key: key
                .as_deref()
                .and_then(unliteral)
                .filter(|key| !key.trim().is_empty()),
            headers: headers.clone().unwrap_or_default(),
        },
        _ => Secrets::default(),
    }
}

fn save_secrets(id: &str, secrets: &Secrets) -> Result<(), String> {
    if secrets.key.is_none() && secrets.headers.is_empty() {
        config::delete_credential(id).map(|_| ())
    } else {
        config::upsert_credential(
            id,
            Credential::ApiKey {
                key: secrets.key.as_deref().map(literal),
                env: None,
                headers: Some(secrets.headers.clone()),
            },
        )
    }
    .map_err(|error| error.to_string())
}

fn saved_in(store: &ProviderStore) -> Vec<Endpoint> {
    store
        .providers
        .iter()
        .filter_map(|(id, saved)| {
            let endpoint = saved.options.get("endpoint")?;
            Some(Endpoint {
                id: id.clone(),
                name: endpoint["name"].as_str()?.to_string(),
                api: endpoint["api"].as_str()?.to_string(),
                base_url: saved.base_url.clone()?,
                models: saved.models.clone().unwrap_or_default(),
            })
        })
        .collect()
}

/// Whether `id` is an endpoint of the person's own.
pub fn is_own(store: &ProviderStore, id: &str) -> bool {
    store
        .providers
        .get(id)
        .is_some_and(|saved| saved.options.get("endpoint").is_some())
}

impl Endpoint {
    fn provider(&self, keyless: bool) -> CatalogProvider {
        CatalogProvider::own(&self.id, &self.name, &self.api, &self.base_url, keyless)
    }

    /// The declaration the shared resolver runs on. Its models are the ones
    /// in the list and nothing else: another provider's facts about a model
    /// of the same name do not describe this server.
    fn declaration(&self, secrets: &Secrets) -> evo_runtime::ProviderDeclaration {
        let none = ModelsDev::default();
        let state = ProviderState {
            discovered: Some(&self.models),
            headers: Some(&secrets.headers),
            models_dev: Some(&none),
            ..Default::default()
        };
        self.provider(secrets.key.is_none())
            .declaration(&state, &crate::provider::CliValues)
            .expect("an endpoint of one's own is always supported")
    }
}

/// Provider manifests of the saved endpoints.
pub fn manifests(store: &ProviderStore) -> Vec<evo_extensions::ProviderManifest> {
    let endpoints = saved_in(store);
    if endpoints.is_empty() {
        return Vec::new();
    }
    let auth = config::read_auth().unwrap_or_default();
    endpoints
        .iter()
        .map(|endpoint| {
            let declaration = endpoint.declaration(&secrets_of(&auth, &endpoint.id));
            evo_extensions::ProviderManifest {
                id: declaration.id,
                models: declaration.models,
                api_key_env: declaration.api_key_env,
                requires_auth: declaration.requires_auth,
            }
        })
        .collect()
}

/// `scheme://host[:port]/path`, without what a hand-written address may hide
/// (a password, a token in the query).
fn shown(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(mut url) => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.set_query(None);
            url.set_fragment(None);
            url.as_str().trim_end_matches('/').to_string()
        }
        Err(_) => String::new(),
    }
}

/// The settings page's rows: the saved endpoints, then the entries a person
/// wrote in `models.json` for providers the catalog does not have.
pub fn rows(
    store: &ProviderStore,
    auth: &config::AuthStore,
    models_cfg: &config::ModelsConfig,
    states: &BTreeMap<String, evo_runtime::credentials::AuthState>,
) -> Vec<Value> {
    let row = |id: &str, name: &str, api: &str, base_url: &str, models: &[DiscoveredModel]| {
        let state = states.get(id);
        json!({
            "id": id,
            "label": name,
            "description": base_url,
            "kind": "api_key",
            "api": api,
            "recommended": false,
            "rank": provider_catalog::rank(id),
            "docsUrl": "",
            "modelsDocUrl": "",
            "baseUrl": base_url,
            "connected": state.is_some_and(|state| state.is_ready()),
            "status": state.map(|state| state.status),
            "credentialSource": state.map(|state| state.source.as_json_str().to_string()),
            "modelCount": models.len(),
            "modelKind": "chat",
            "endpoint": {"models": models},
        })
    };
    let own = saved_in(store).into_iter().map(|endpoint| {
        let secrets = secrets_of(auth, &endpoint.id);
        let mut row = row(
            &endpoint.id,
            &endpoint.name,
            &endpoint.api,
            &endpoint.base_url,
            &endpoint.models,
        );
        row["source"] = json!("own");
        row["supported"] = json!(true);
        row["endpoint"]["hasKey"] = json!(secrets.key.is_some());
        // Names only: a value is never sent back.
        row["endpoint"]["headers"] = json!(secrets.headers.keys().collect::<Vec<_>>());
        // What `evo login <id>` can set.
        row["fields"] = json!([{
            "name": "apiKey", "label": "API key", "secret": true, "required": false,
            "env": null, "hasValue": secrets.key.is_some(), "fromEnv": null,
        }]);
        row
    });
    let written = models_cfg
        .providers
        .iter()
        .filter(|(id, _)| provider_catalog::find(id).is_none() && !is_own(store, id))
        .map(|(id, entry)| {
            let vision = |m: &evo_runtime::config::ModelDefinition| {
                m.input
                    .as_ref()
                    .map(|input| input.iter().any(|kind| kind.eq_ignore_ascii_case("image")))
            };
            let models: Vec<DiscoveredModel> = entry
                .models
                .iter()
                .map(|m| DiscoveredModel {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    context_window: m.context_window,
                    max_tokens: m.max_tokens,
                    vision: vision(m),
                    reasoning: m.reasoning,
                    ..Default::default()
                })
                .collect();
            let api = entry.api.as_deref().filter(|api| !api.is_empty());
            let mut row = row(
                id,
                entry.name.as_deref().unwrap_or(id),
                api.unwrap_or("anthropic-messages"),
                &shown(entry.base_url.as_deref().unwrap_or_default()),
                &models,
            );
            row["source"] = json!("models.json");
            row["supported"] = json!(false);
            row["unsupportedReason"] =
                json!("Written by hand in models.json. Change it in that file.");
            row["fields"] = json!([]);
            row
        });
    own.chain(written).collect()
}

/// The base address of what was typed: a pasted request address loses its
/// last part.
fn base_url(typed: &str) -> Result<String, String> {
    let typed = typed.trim().trim_end_matches('/');
    if typed.is_empty() {
        return Err("Enter the address".into());
    }
    let url = reqwest::Url::parse(typed)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or("The address must start with http:// or https://")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Put the credential in the key or a header, not in the address".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("The address cannot have a part after ? or #".into());
    }
    let base = REQUEST_PATHS
        .iter()
        .find_map(|path| typed.strip_suffix(path))
        .unwrap_or(typed);
    Ok(base.trim_end_matches('/').to_string())
}

fn headers(
    drafts: &[HeaderDraft],
    saved: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::<String, String>::new();
    for draft in drafts {
        let name = draft.name.trim();
        if reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err() {
            return Err(format!("{name:?} is not a header name"));
        }
        if OWNED_HEADERS.iter().any(|h| name.eq_ignore_ascii_case(h)) {
            return Err(format!("Evo sets the header {name} itself"));
        }
        if out.keys().any(|known| known.eq_ignore_ascii_case(name)) {
            return Err(format!("The header {name} is there twice"));
        }
        let typed = draft.value.as_deref().map(str::trim);
        let value = match typed.filter(|value| !value.is_empty()) {
            Some(value) => value.to_string(),
            None => saved
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
                .ok_or_else(|| format!("Enter a value for the header {name}"))?,
        };
        if reqwest::header::HeaderValue::from_str(&value).is_err() {
            return Err(format!("The value of the header {name} cannot be sent"));
        }
        out.insert(name.to_string(), value);
    }
    Ok(out)
}

fn models(drafts: &[DiscoveredModel]) -> Result<Vec<DiscoveredModel>, String> {
    let mut out: Vec<DiscoveredModel> = Vec::new();
    for draft in drafts {
        let id = draft.id.trim();
        if id.is_empty() {
            return Err("Every model needs its id".into());
        }
        if out.iter().any(|known| known.id.eq_ignore_ascii_case(id)) {
            return Err(format!("The model {id} is there twice"));
        }
        let context_window = draft.context_window.filter(|n| *n > 0);
        let max_tokens = draft.max_tokens.filter(|n| *n > 0);
        let window = context_window.unwrap_or(provider_catalog::FALLBACK_CONTEXT_WINDOW);
        if max_tokens.is_some_and(|max| max > window) {
            return Err(format!(
                "The output limit of {id} is larger than its context window"
            ));
        }
        let name = draft.name.as_deref().map(str::trim);
        out.push(DiscoveredModel {
            id: id.to_string(),
            name: name.filter(|n| !n.is_empty() && *n != id).map(Into::into),
            context_window,
            max_tokens,
            vision: draft.vision,
            reasoning: draft.reasoning,
            efforts: draft.efforts.clone().filter(|e| !e.is_empty()),
            // The endpoint's own API serves all of its models.
            api: None,
        });
    }
    Ok(out)
}

/// An id for a new endpoint, from its name. It is what `--model` takes and
/// what a saved default points at, so it never changes afterwards, and it is
/// none that already means something: a provider of the catalog or models.dev,
/// an entry of `models.json`, or one that left a key behind.
fn new_id(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = match slug.trim_end_matches('-') {
        slug if slug.len() < 2 => "endpoint",
        slug => &slug[..slug.len().min(40)],
    };
    std::iter::once(slug.to_string())
        .chain((2..).map(|n| format!("{slug}-{n}")))
        .find(|id| !taken(id))
        .expect("an endless list of names has a free one")
}

/// What `draft` describes, checked, with the secrets it keeps.
fn check(draft: &Draft, store: &ProviderStore) -> Result<(Endpoint, Secrets), String> {
    let id = match draft.id.as_deref() {
        Some(id) if is_own(store, id) => id.to_string(),
        Some(_) => return Err("This endpoint is not there any more".into()),
        None => String::new(),
    };
    if !APIS.contains(&draft.api.as_str()) {
        return Err(format!("The API is one of: {}", APIS.join(", ")));
    }
    let saved = match id.is_empty() {
        true => Secrets::default(),
        false => secrets_of(
            &config::read_auth().map_err(|error| error.to_string())?,
            &id,
        ),
    };
    let key = match draft.api_key.as_deref().map(str::trim) {
        None => saved.key,
        Some("") => None,
        Some(key) if reqwest::header::HeaderValue::from_str(key).is_err() => {
            return Err(
                "The key cannot be sent: it has a line break or another odd character".into(),
            )
        }
        Some(key) => Some(key.to_string()),
    };
    let secrets = Secrets {
        key,
        headers: headers(&draft.headers, &saved.headers)?,
    };
    let endpoint = Endpoint {
        id,
        name: draft.name.trim().to_string(),
        api: draft.api.clone(),
        base_url: base_url(&draft.base_url)?,
        models: models(&draft.models)?,
    };
    Ok((endpoint, secrets))
}

/// Save `draft`; the endpoint's id.
pub fn save(
    draft: &Draft,
    packages: &[evo_extensions::ProviderManifest],
) -> Result<String, String> {
    let store = provider_settings::load_store();
    let (mut endpoint, secrets) = check(draft, &store)?;
    if endpoint.name.is_empty() {
        return Err("Give the endpoint a name".into());
    }
    if endpoint.models.is_empty() {
        return Err("Add at least one model".into());
    }
    let auth = config::read_auth().map_err(|error| error.to_string())?;
    if endpoint.id.is_empty() {
        let written = config::load_models_config().unwrap_or_default();
        let dev = crate::models_dev::current();
        endpoint.id = new_id(&endpoint.name, |id| {
            let is = |known: &str| known.eq_ignore_ascii_case(id);
            RESERVED.contains(&id)
                || provider_catalog::find(id).is_some()
                || dev.provider(id).is_some()
                || packages.iter().any(|package| is(&package.id))
                || written.providers.keys().any(|known| is(known))
                || store.providers.keys().any(|known| is(known))
                || auth.keys().any(|known| is(known))
        });
    }
    // The secrets first: an endpoint never exists without the key it was
    // given. If the rest cannot be saved, they go back to what they were.
    save_secrets(&endpoint.id, &secrets)?;
    provider_settings::write_endpoint(
        &endpoint.id,
        &endpoint.base_url,
        &json!({"endpoint": {"name": endpoint.name, "api": endpoint.api}}),
        &endpoint.models,
    )
    .inspect_err(|_| {
        let _ = save_secrets(&endpoint.id, &secrets_of(&auth, &endpoint.id));
    })?;
    Ok(endpoint.id)
}

/// Replace or (with an empty `key`) forget the key of `id` (`evo login`).
pub fn set_key(id: &str, key: &str) -> Result<(), String> {
    let auth = config::read_auth().map_err(|error| error.to_string())?;
    let mut secrets = secrets_of(&auth, id);
    secrets.key = Some(key.trim().to_string()).filter(|key| !key.is_empty());
    save_secrets(id, &secrets)
}

/// `text` without the secrets: a server's error may repeat what it was sent.
fn redact(text: &str, secrets: &Secrets) -> String {
    let mut values: Vec<&str> = secrets.headers.values().map(String::as_str).collect();
    values.extend(secrets.key.as_deref());
    // A header like `Bearer abc` can come back as `abc`.
    let words: Vec<&str> = values
        .iter()
        .flat_map(|v| v.split_whitespace())
        .filter(|word| word.len() >= 6)
        .collect();
    values.retain(|value| !value.is_empty());
    values.extend(words);
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    values
        .iter()
        .fold(text.to_string(), |text, value| text.replace(value, "•••"))
}

/// The models `draft`'s endpoint says it has. Nothing is saved.
pub async fn find_models(draft: &Draft) -> Result<Vec<DiscoveredModel>, String> {
    let (endpoint, secrets) = check(
        &Draft {
            models: Vec::new(),
            ..draft.clone()
        },
        &provider_settings::load_store(),
    )?;
    let mut provider = endpoint.provider(secrets.key.is_none());
    provider.label = "The endpoint".into();
    provider_settings::list_models(
        &provider,
        &endpoint.base_url,
        secrets.key.as_deref(),
        &secrets.headers,
    )
    .await
    .map_err(|error| {
        let hint = match error.contains(" 404 ") || error.contains(" 405 ") {
            true => ". Check the address (it often ends in /v1), or type the models yourself",
            false => "",
        };
        redact(&format!("{error}{hint}"), &secrets)
    })
}

/// Send one short message to a model of `draft`, the way a chat would.
/// Nothing is saved.
pub async fn test(draft: &Draft, model: Option<&str>) -> Result<Value, String> {
    let (mut endpoint, secrets) = check(draft, &provider_settings::load_store())?;
    let model = model
        .or(endpoint.models.first().map(|model| model.id.as_str()))
        .ok_or("Add a model to test")?
        .to_string();
    if endpoint.id.is_empty() {
        endpoint.id = "endpoint".into();
    }
    let started = std::time::Instant::now();
    let outcome = tokio::time::timeout(TEST_TIMEOUT, ask(&endpoint, &secrets, &model))
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "No answer within {} seconds",
                TEST_TIMEOUT.as_secs()
            ))
        });
    Ok(match outcome {
        Ok(()) => json!({"ok": true, "model": model, "ms": started.elapsed().as_millis() as u64}),
        // The transport's own words name the request, not what to do about it.
        Err(error) if error.contains("error sending request") => {
            let error = format!("Could not reach {}", endpoint.base_url);
            json!({"ok": false, "model": model, "error": error})
        }
        Err(error) => json!({"ok": false, "model": model, "error": redact(&error, &secrets)}),
    })
}

async fn ask(endpoint: &Endpoint, secrets: &Secrets, model: &str) -> Result<(), String> {
    use evo_ai::types::{Message, StopReason, UserMessage};
    let mut providers = evo_runtime::ProviderRegistry::default();
    providers.declare(endpoint.declaration(secrets));
    let mut config = evo_runtime::RuntimeConfig::default();
    if let Some(key) = &secrets.key {
        config.credentials.insert(
            endpoint.id.clone(),
            Credential::ApiKey {
                key: Some(literal(key)),
                env: None,
                headers: None,
            },
        );
    }
    let resolved = config
        .resolve(
            &evo_runtime::ModelRequest {
                provider: Some(&endpoint.id),
                model: Some(model),
                ..Default::default()
            },
            &providers,
            &crate::provider::CliValues,
        )
        .map_err(|error| error.to_string())?;
    let context = evo_ai::Context::new(vec![Message::User(UserMessage::new(
        "Reply with the word OK.",
        0,
    ))]);
    let options = evo_ai::SimpleStreamOptions {
        max_tokens: Some(64),
        max_retries: Some(0),
        timeout: Some(TEST_TIMEOUT),
        ..Default::default()
    };
    let answer = resolved
        .provider
        .stream_simple(&resolved.model, &context, &options)
        .await
        .result()
        .await
        .map_err(|error| error.to_string())?;
    match answer.stop_reason {
        StopReason::Error | StopReason::Aborted => Err(answer
            .error_message
            .unwrap_or_else(|| "The endpoint did not answer".into())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
