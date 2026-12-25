//! RPC settings: resources, customizations, providers and their sign-in, models, thinking, app tools and web settings.

use super::*;

/// Provider manifests declared by installed packages.
pub(super) fn rpc_package_manifests(
    snapshot: Option<&Arc<evo_extensions::RegistrySnapshot>>,
) -> Vec<evo_extensions::ProviderManifest> {
    snapshot.map_or_else(Vec::new, |snapshot| {
        snapshot
            .providers()
            .iter()
            .filter_map(|provider| snapshot.provider_manifest(&provider.provider_id).cloned())
            .collect()
    })
}

/// Run `UserPromptSubmit` (and pending `SessionStart`) hooks for a prompt:
/// `Err(reason)` blocks it; context rides after the prompt's text.
/// The log of this engine's mate, when it runs as one with a memory
/// (evo-mates FR-50).
pub(super) fn mate_brief_log() -> Option<std::path::PathBuf> {
    let role = crate::session_roles::current()?;
    role.mate.as_ref()?;
    let dir = role.memory_dir.as_deref()?;
    Some(crate::mates::brief::log_path(std::path::Path::new(dir)))
}

pub(super) async fn rpc_prompt_hooks(
    content: crate::rpc::prompt_content::ParsedPrompt,
    session: &str,
) -> Result<crate::rpc::prompt_content::ParsedPrompt, String> {
    use crate::rpc::prompt_content::ParsedPrompt;
    let text = match &content {
        ParsedPrompt::Legacy(text) => text.clone(),
        ParsedPrompt::Blocks(blocks) => blocks
            .iter()
            .filter_map(|b| match b {
                evo_ai::Content::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    };
    let mut context = crate::hooks::prompt_submit(&text).await?;
    // A mate's turn knows what it did in its other places (FR-50).
    if let Some(log) = mate_brief_log() {
        let entries = crate::mates::brief::read(&log);
        if let Some(brief) = crate::mates::brief::brief(&entries, session, rpc_now_ms()) {
            context.push(brief);
        }
    }
    // `/name args` for a skill: count it; a skill with shell lines is
    // expanded here, where they can run (the harness expands the rest).
    let cwd = crate::hooks::cwd()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let content = match crate::skill_runtime::on_prompt(text.trim_start(), &cwd).await {
        Some(expanded) => match content {
            ParsedPrompt::Legacy(_) => ParsedPrompt::Legacy(expanded),
            ParsedPrompt::Blocks(mut blocks) => {
                if let Some(evo_ai::Content::Text(first)) = blocks
                    .iter_mut()
                    .find(|b| matches!(b, evo_ai::Content::Text(_)))
                {
                    first.text = expanded;
                }
                ParsedPrompt::Blocks(blocks)
            }
        },
        None => content,
    };
    let Some(block) = crate::hooks::context_block(&context) else {
        return Ok(content);
    };
    Ok(match content {
        ParsedPrompt::Legacy(text) => ParsedPrompt::Legacy(format!("{text}\n\n{block}")),
        ParsedPrompt::Blocks(mut blocks) => {
            blocks.push(evo_ai::Content::Text(evo_ai::types::TextContent {
                kind: evo_ai::types::TextContentType,
                text: block,
                text_signature: None,
            }));
            ParsedPrompt::Blocks(blocks)
        }
    })
}

/// Whether this chat uses memory: false when it was started with
/// `--no-memory` or `--incognito`.
pub(super) fn rpc_chat_memory(providers: &RpcProviders<'_>) -> bool {
    providers.reload.is_none_or(|ctx| !ctx.args.no_memory)
}

/// What this session brings to the roles of the sessions it starts: its
/// folder, its models, model and thinking level, and whether it is itself
/// read-only (docs/features/session-roles-and-mail/spec.md, FR-1 – FR-4).
pub(super) fn role_source(
    harness: &AgentHarness,
    cwd: std::path::PathBuf,
) -> crate::rpc::external_tools::RoleSource {
    let weak = harness.downgrade();
    Arc::new(move || {
        let weak = weak.clone();
        let cwd = cwd.clone();
        Box::pin(async move {
            let harness = weak
                .upgrade()
                .ok_or_else(|| "the session is closing".to_string())?;
            let lane = harness.lane("main");
            Ok(crate::session_roles::Parent {
                cwd,
                models: harness.available_models(),
                model: lane.get_model().await.ok(),
                thinking: lane.get_thinking_level().await.ok(),
                read_only: crate::session_roles::current_is_read_only(),
            })
        })
    })
}

/// The session's folder for RPC handlers.
pub(super) fn rpc_cwd(providers: &RpcProviders<'_>) -> std::path::PathBuf {
    providers
        .reload
        .map(|ctx| ctx.cwd.clone())
        .or_else(crate::hooks::cwd)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
}

pub(super) async fn rpc_list_customizations(
    harness: &AgentHarness,
    providers: &RpcProviders<'_>,
) -> Result<serde_json::Value, String> {
    let resources = harness.get_resources().await.map_err(|e| e.to_string())?;
    let cwd = match providers.reload {
        Some(ctx) => ctx.cwd.clone(),
        None => std::env::current_dir().map_err(|e| e.to_string())?,
    };
    Ok(crate::customize::describe(
        &cwd,
        resources.skills.as_deref().unwrap_or(&[]),
        resources.prompt_templates.as_deref().unwrap_or(&[]),
    ))
}

/// Reload skills, templates and extensions in place; without a reload
/// context (tests, embedded hosts) the change applies on the next start.
pub(super) async fn rpc_reload_resources(
    harness: &AgentHarness,
    providers: &RpcProviders<'_>,
) -> serde_json::Value {
    match providers.reload {
        Some(ctx) => {
            let outcome = crate::session::reload_extension_resources(harness, ctx).await;
            serde_json::json!({
                "summary": outcome.summary,
                "hadWarnings": outcome.had_warnings,
                "hadErrors": outcome.had_errors,
                "details": outcome.details,
            })
        }
        None => serde_json::json!({"requiresRestart": true}),
    }
}

/// Swap in provider runtimes for the current credentials. Never fails the
/// command that saved them: the outcome is reported alongside its result.
pub(super) async fn rpc_reload_providers(
    harness: &AgentHarness,
    providers: &RpcProviders<'_>,
) -> serde_json::Value {
    match providers.reload {
        Some(ctx) => match crate::session::reload_providers(harness, ctx).await {
            Ok(reloaded) => serde_json::to_value(reloaded).unwrap_or_default(),
            Err(error) => serde_json::json!({"error": error}),
        },
        None => serde_json::json!({"requiresRestart": true}),
    }
}

pub(super) fn rpc_provider_id(msg: &serde_json::Value) -> Result<&str, String> {
    msg.get("provider")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "a provider id is required".to_string())
}

/// The settings row for one provider, as `get_providers` lists it.
pub(super) fn rpc_provider_row(
    snapshot: Option<&Arc<evo_extensions::RegistrySnapshot>>,
    provider: &str,
) -> serde_json::Value {
    let list = crate::provider_settings::list(&rpc_package_manifests(snapshot));
    list["providers"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == provider).cloned())
        .unwrap_or(serde_json::Value::Null)
}

pub(super) fn rpc_discovery_json(
    outcome: Result<Option<Vec<evo_runtime::provider_catalog::DiscoveredModel>>, String>,
) -> serde_json::Value {
    match outcome {
        Ok(Some(models)) => serde_json::json!({"ok": true, "modelCount": models.len()}),
        Ok(None) => serde_json::json!({"ok": true, "skipped": true}),
        Err(error) => serde_json::json!({"ok": false, "error": error}),
    }
}

/// `set_provider {provider, apiKey?, baseUrl?}`: save, verify by listing the
/// provider's models, and hot-swap runtimes. An empty `apiKey` removes the
/// saved key; an empty `baseUrl` clears the override.
pub(super) async fn rpc_set_provider(
    harness: &AgentHarness,
    providers: &RpcProviders<'_>,
    snapshot: Option<&Arc<evo_extensions::RegistrySnapshot>>,
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let id = rpc_provider_id(msg)?;
    // Field values arrive under `values`; `apiKey`/`baseUrl` at the top level
    // are accepted too. A JSON null clears a field like an empty string.
    let mut change = crate::provider_settings::ProviderChange::new();
    let mut take = |object: &serde_json::Map<String, serde_json::Value>| {
        for (name, value) in object {
            if matches!(name.as_str(), "type" | "id" | "provider" | "values") {
                continue;
            }
            if let Some(text) = value.as_str() {
                change.insert(name.clone(), text.to_string());
            } else if value.is_null() {
                change.insert(name.clone(), String::new());
            }
        }
    };
    if let Some(object) = msg.as_object() {
        take(object);
    }
    if let Some(values) = msg.get("values").and_then(serde_json::Value::as_object) {
        take(values);
    }
    if crate::own_endpoints::is_own(&crate::provider_settings::load_store(), id) {
        // `evo login <endpoint>`: only its key; the rest is `save_endpoint`.
        if let Some(key) = change.get("apiKey") {
            crate::own_endpoints::set_key(id, key)?;
        }
        let reload = rpc_reload_providers(harness, providers).await;
        return Ok(serde_json::json!({
            "provider": rpc_provider_row(snapshot, id),
            "reload": reload,
        }));
    }
    let provider = crate::provider_settings::find(id)?;
    crate::provider_settings::apply(provider, &change)?;
    let discovery = rpc_discovery_json(crate::provider_settings::discover(provider).await);
    let reload = rpc_reload_providers(harness, providers).await;
    Ok(serde_json::json!({
        "provider": rpc_provider_row(snapshot, &provider.id),
        "discovery": discovery,
        "reload": reload,
    }))
}

/// `save_endpoint {endpoint}`: add or change an endpoint of the person's own.
pub(super) async fn rpc_save_endpoint(
    harness: &AgentHarness,
    providers: &RpcProviders<'_>,
    snapshot: Option<&Arc<evo_extensions::RegistrySnapshot>>,
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let draft = crate::own_endpoints::draft(msg)?;
    let id = crate::own_endpoints::save(&draft, &rpc_package_manifests(snapshot))?;
    let reload = rpc_reload_providers(harness, providers).await;
    Ok(serde_json::json!({
        "provider": rpc_provider_row(snapshot, &id),
        "reload": reload,
    }))
}

/// `find_endpoint_models` and `test_endpoint`: ask the endpoint, save nothing.
pub(super) async fn rpc_ask_endpoint(
    kind: &str,
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let draft = crate::own_endpoints::draft(msg)?;
    if kind == "test_endpoint" {
        let model = msg.get("model").and_then(serde_json::Value::as_str);
        return crate::own_endpoints::test(&draft, model).await;
    }
    let models = crate::own_endpoints::find_models(&draft).await?;
    Ok(serde_json::json!({"models": models}))
}

/// `remove_provider {provider}`: forget its key and settings.
pub(super) async fn rpc_remove_provider(
    harness: &AgentHarness,
    providers: &RpcProviders<'_>,
    snapshot: Option<&Arc<evo_extensions::RegistrySnapshot>>,
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let id = match rpc_provider_id(msg)? {
        id if crate::own_endpoints::is_own(&crate::provider_settings::load_store(), id) => id,
        id => crate::provider_settings::find(id)?.id.as_str(),
    };
    crate::provider_settings::remove(id)?;
    let reload = rpc_reload_providers(harness, providers).await;
    Ok(serde_json::json!({
        "provider": rpc_provider_row(snapshot, id),
        "reload": reload,
    }))
}

/// `refresh_provider_models {provider}`: re-read its `/models` endpoint.
pub(super) async fn rpc_refresh_provider_models(
    harness: &AgentHarness,
    providers: &RpcProviders<'_>,
    snapshot: Option<&Arc<evo_extensions::RegistrySnapshot>>,
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let provider = crate::provider_settings::find(rpc_provider_id(msg)?)?;
    let discovery = rpc_discovery_json(crate::provider_settings::discover(provider).await);
    let reload = rpc_reload_providers(harness, providers).await;
    Ok(serde_json::json!({
        "provider": rpc_provider_row(snapshot, &provider.id),
        "discovery": discovery,
        "reload": reload,
    }))
}

pub(super) fn rpc_oauth(
    snapshot: &Option<Arc<evo_extensions::RegistrySnapshot>>,
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let snapshot = snapshot
        .as_ref()
        .ok_or_else(|| "OAuth is unavailable without an extension provider".to_string())?;
    let provider = msg
        .get("provider")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "oauth requires a provider".to_string())?;
    let action = msg
        .get("action")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| matches!(*value, "begin" | "exchange" | "refresh" | "revoke"))
        .ok_or_else(|| "oauth requires a valid action".to_string())?;
    let input = msg
        .get("input")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let raw = evo_extensions::request_oauth(snapshot, provider, action, input)
        .map_err(|_| "OAuth provider request failed".to_string())?;
    let response = evo_extensions::OAuthActionResponse::parse(raw)
        .map_err(|_| "OAuth provider returned an invalid response".to_string())?;
    match response.kind {
        evo_extensions::OAuthResponseKind::Credential => {
            let credential = response
                .credential()
                .map_err(|_| "OAuth provider returned an invalid credential".to_string())?
                .ok_or_else(|| "OAuth provider returned no credential".to_string())?;
            crate::config::upsert_oauth_token(
                provider,
                credential.access,
                credential.refresh,
                credential.expires_at,
            )
            .map_err(|_| "OAuth credentials could not be saved".to_string())?;
            Ok(serde_json::json!({
                "provider": provider,
                "status": "authenticated"
            }))
        }
        evo_extensions::OAuthResponseKind::Interaction => Ok(serde_json::json!({
            "provider": provider,
            "status": "interaction",
            "display": oauth_display(&response.payload)
        })),
        evo_extensions::OAuthResponseKind::Success => Ok(serde_json::json!({
            "provider": provider,
            "status": "success"
        })),
        evo_extensions::OAuthResponseKind::Error => {
            Err("OAuth provider rejected the request".to_string())
        }
    }
}

/// Keep provider-defined OAuth UI data deliberately narrow. In particular,
/// token-like fields never cross the RPC boundary, even if a plugin includes
/// them in an interaction payload by mistake.
pub(super) fn oauth_display(payload: &serde_json::Value) -> serde_json::Value {
    let display = payload.get("display").unwrap_or(payload);
    let Some(object) = display.as_object() else {
        return serde_json::json!({});
    };
    let mut safe = serde_json::Map::new();
    for key in [
        "title",
        "url",
        "instructions",
        "user_code",
        "verification_uri",
    ] {
        if let Some(value) = object.get(key) {
            safe.insert(key.to_string(), value.clone());
        }
    }
    serde_json::Value::Object(safe)
}

pub(super) async fn rpc_set_api_key(msg: &serde_json::Value) -> Result<serde_json::Value, String> {
    let provider = msg
        .get("provider")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "set_api_key requires a provider".to_string())?;
    let api_key = msg
        .get("apiKey")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "set_api_key requires a non-empty apiKey".to_string())?;
    if crate::own_endpoints::is_own(&crate::provider_settings::load_store(), provider) {
        // Its secret headers are kept beside the key.
        crate::own_endpoints::set_key(provider, api_key)?;
    } else {
        crate::config::upsert_credential(
            provider,
            crate::config::Credential::ApiKey {
                key: Some(api_key.to_string()),
                env: None,
                headers: None,
            },
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(serde_json::json!({
        "provider": provider,
        "ready": true,
        "source": "auth.json",
    }))
}

pub(super) fn rpc_get_available_models(catalog: &[evo_ai::Model]) -> serde_json::Value {
    let models = catalog
        .iter()
        .map(crate::rpc::protocol::model_descriptor)
        .collect::<Vec<_>>();
    serde_json::json!({"models": models})
}

pub(super) async fn rpc_get_available_thinking_levels(
    lane: &Arc<dyn AgentLane>,
) -> serde_json::Value {
    let levels = lane
        .get_model()
        .await
        .map(|model| model.supported_thinking_levels())
        .unwrap_or_default();
    serde_json::json!({"levels": levels})
}

pub(super) async fn rpc_configure_external_tools(
    lane: &Arc<dyn AgentLane>,
    harness: &AgentHarness,
    run_active: bool,
    backend: &Arc<crate::rpc::external_tools::ExternalTools>,
    old_names: &mut Vec<String>,
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    use evo_harness::types::HarnessTool;
    use evo_tools::tools::external::{
        create_external_tool, validate_external_tool_definitions, ExternalToolDefinition,
    };
    // `active_operation`, not `snapshot`: a snapshot reads every entry's
    // label, and on a long chat this took longer than the app waits for the
    // answer, so the chat ran without the session tools (run_guard_tests.rs).
    if run_active
        || lane
            .active_operation()
            .await
            .map_err(|e| e.to_string())?
            .is_some()
    {
        return Err("cannot configure external tools while a run is active".into());
    }
    // Code mode's fields ride beside each definition (docs/features/code-mode/
    // spec.md, FR-23, FR-26); the definition itself takes no unknown field.
    let (raw_tools, exposure, namespaces) = crate::code_mode::split_external(&msg["tools"]);
    let mut definitions: Vec<ExternalToolDefinition> =
        serde_json::from_value(raw_tools).map_err(|e| e.to_string())?;
    // A stable order, whatever order the app sends them in, so the prompt
    // prefix does not change with it (docs/features/prompt-cache/spec.md, FR-5).
    definitions.sort_by(|a, b| a.name.cmp(&b.name));
    // A session's role narrows the app's tools too (session_roles.rs, FR-1).
    definitions.retain(|def| crate::session_roles::allows_external(&def.name));
    let mut registry = harness.get_tools().await.map_err(|e| e.to_string())?;
    registry.retain(|tool| !old_names.contains(&tool.tool.schema().name));
    // Reserve security/native names even when unavailable or disabled at launch.
    let mut reserved = crate::tools::info::reserved_names()
        .map(str::to_string)
        .collect::<Vec<_>>();
    reserved.extend(registry.iter().map(|tool| tool.tool.schema().name.clone()));
    validate_external_tool_definitions(&definitions, &reserved).map_err(|e| e.to_string())?;
    let names = definitions
        .iter()
        .map(|def| def.name.clone())
        .collect::<Vec<_>>();
    let mut active = lane.get_active_tools().await.map_err(|e| e.to_string())?;
    active.retain(|name| !old_names.contains(name));
    active.extend(names.clone());
    registry.extend(
        definitions
            .into_iter()
            .map(|def| HarnessTool::new(create_external_tool(def, backend.clone()))),
    );
    crate::code_mode::set_external(exposure, namespaces);
    let (registry, active) = crate::code_mode::shape(registry, active);
    harness
        .set_tools_for(
            registry,
            Some(active.clone()),
            evo_harness::prompt_prefix::PrefixChange::AppTools,
        )
        .await
        .map_err(|e| e.to_string())?;
    *old_names = names.clone();
    crate::code_mode::tell_connectors(harness).await;
    // The app gates the tools it runs (approval modes spec, section 2.2).
    crate::approval::global().set_external_tools(names.clone());
    Ok(serde_json::json!({"tools": names, "activeTools": active}))
}

pub(super) async fn rpc_set_model(
    lane: &Arc<dyn AgentLane>,
    catalog: &[evo_ai::Model],
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let id = msg
        .get("modelId")
        .or_else(|| msg.get("model"))
        .and_then(|v| v.as_str())
        .ok_or("set_model requires `modelId`")?;
    let provider = msg.get("provider").and_then(|v| v.as_str());
    let model = catalog
        .iter()
        .find(|m| {
            m.id.eq_ignore_ascii_case(id)
                && provider.is_none_or(|provider| m.provider.eq_ignore_ascii_case(provider))
        })
        .cloned()
        .ok_or_else(|| format!("unknown model: {id}"))?;
    let model = with_requested_mode(model, msg)?;
    let mode = model.mode.clone();
    lane.set_model(model).await.map_err(|e| e.to_string())?;
    Ok(serde_json::json!({"modelId": id, "provider": provider, "mode": mode}))
}

/// The web settings as saved: Evo's web tools on, and the model's own search.
pub(super) fn rpc_web_settings() -> serde_json::Value {
    let settings = crate::settings::load_settings().unwrap_or_default();
    serde_json::json!({
        "webTools": settings.web_tools.unwrap_or(true),
        "nativeSearch": settings.web_native_search.unwrap_or(true),
    })
}

/// The catalog model in the speed mode `set_model` asks for: absent or null
/// is Standard (so switching model resets the choice, FR-5); a mode the model
/// does not list is refused (docs/features/model-speed-modes, FR-2, FR-3).
pub(super) fn with_requested_mode(
    model: evo_ai::Model,
    msg: &serde_json::Value,
) -> Result<evo_ai::Model, String> {
    match msg
        .get("mode")
        .and_then(|v| v.as_str())
        .filter(|m| !m.is_empty())
    {
        None => Ok(model),
        Some(mode) => model
            .with_mode(mode)
            .ok_or_else(|| format!("unknown mode \"{mode}\" for model {}", model.id)),
    }
}

/// The model new sessions start with, as saved in `~/.evo/agent/settings.json`
/// (`defaultProvider` / `defaultModel` / `defaultThinkingLevel`). All `null`
/// when nothing is saved: the engine then picks one automatically.
pub(super) fn rpc_get_default_model() -> Result<serde_json::Value, String> {
    let settings = crate::settings::load_settings().map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "provider": settings.default_provider,
        "modelId": settings.default_model,
        "thinkingLevel": settings.default_thinking_level,
    }))
}

/// Save the model new sessions start with. `modelId: null` clears it (back to
/// automatic). Takes effect for engines started afterwards; running sessions
/// keep their model.
pub(super) fn rpc_set_default_model(
    catalog: &[evo_ai::Model],
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let mut settings = crate::settings::load_settings().map_err(|e| e.to_string())?;
    match msg.get("modelId").and_then(|v| v.as_str()) {
        Some(id) => {
            let provider = msg.get("provider").and_then(|v| v.as_str());
            let model = catalog
                .iter()
                .find(|m| {
                    m.id.eq_ignore_ascii_case(id)
                        && provider.is_none_or(|p| m.provider.eq_ignore_ascii_case(p))
                })
                .ok_or_else(|| format!("unknown model: {id}"))?;
            settings.default_provider = Some(model.provider.clone());
            settings.default_model = Some(model.id.clone());
        }
        None => {
            settings.default_provider = None;
            settings.default_model = None;
        }
    }
    if let Some(level) = msg.get("thinkingLevel") {
        settings.default_thinking_level = level.as_str().map(str::to_owned);
    }
    crate::settings::save_settings(&settings)?;
    rpc_get_default_model()
}

pub(super) async fn rpc_set_thinking_level(
    lane: &Arc<dyn AgentLane>,
    msg: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let value = msg
        .get("level")
        .or_else(|| msg.get("thinkingLevel"))
        .ok_or("set_thinking_level requires `level`")?;
    let level: evo_ai::types::ThinkingLevel =
        serde_json::from_value(value.clone()).map_err(|_| {
            "invalid thinking level (off|minimal|low|medium|high|xhigh|max)".to_string()
        })?;
    lane.set_thinking_level(level)
        .await
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({"thinkingLevel": level}))
}
