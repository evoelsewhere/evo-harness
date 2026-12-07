use evo_ai::{Api, ThinkingLevel};
use evo_runtime::{
    credentials::CredentialSource, ModelRequest, ProviderRegistry, RuntimeConfig, ValueSource,
};
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Default)]
struct CountingValues {
    commands: Mutex<Vec<String>>,
}
impl ValueSource for CountingValues {
    fn env(&self, _: &str) -> Option<String> {
        None
    }
    fn command(&self, command: &str, _: bool) -> Option<String> {
        self.commands.lock().unwrap().push(command.into());
        Some("Bearer fixture-header".into())
    }
}

fn config(value: serde_json::Value) -> RuntimeConfig {
    RuntimeConfig {
        models: serde_json::from_value(value).unwrap(),
        ..Default::default()
    }
}
fn request() -> ModelRequest<'static> {
    ModelRequest {
        provider: Some("account"),
        model: Some("model"),
        ..Default::default()
    }
}

#[test]
fn auth_queries_only_expand_headers_for_the_provider_that_needs_them() {
    let config = config(serde_json::json!({"providers":{
        "account":{"api":"openai-completions", "apiKey":"configured-key", "headers":{"Authorization":"!unused-account"}, "models":[{"id":"model"}]},
        "header-account":{"api":"openai-completions", "headers":{"Authorization":"!needed-header"}, "models":[{"id":"model"}]}
    }}));
    let values = CountingValues::default();
    let providers = ProviderRegistry::default();
    assert!(config
        .auth_status("account", &providers, &values)
        .is_ready());
    assert!(!config
        .auth_status("unknown", &providers, &values)
        .is_ready());
    assert!(values.commands.lock().unwrap().is_empty());
    let states = config.auth_states(&providers, &values);
    assert_eq!(states["header-account"].source, CredentialSource::Headers);
    assert_eq!(*values.commands.lock().unwrap(), ["needed-header"]);
}

#[test]
fn non_reasoning_models_always_report_thinking_off_without_losing_requested_level() {
    let config = config(serde_json::json!({"providers":{
        "account":{"api":"openai-completions", "apiKey":"fixture", "models":[{"id":"model", "reasoning":false}]}
    }}));
    for thinking in [
        ThinkingLevel::Off,
        ThinkingLevel::Medium,
        ThinkingLevel::Max,
    ] {
        let mut selection = request();
        selection.thinking = Some(thinking);
        let result = config
            .resolve(
                &selection,
                &ProviderRegistry::default(),
                &BTreeMap::<String, String>::new(),
            )
            .unwrap();
        assert_eq!(result.selection().requested_thinking, thinking);
        assert_eq!(result.selection().effective_thinking, ThinkingLevel::Off);
    }
}

#[test]
fn reasoning_models_clamp_to_their_declared_supported_levels() {
    let config = config(serde_json::json!({"providers":{
        "account":{"api":"openai-completions", "apiKey":"fixture", "models":[{"id":"model", "reasoning":true,"thinkingLevelMap":{"max":null,"xhigh":null,"high":null}}]}
    }}));
    let mut selection = request();
    selection.api = Some(Api::OpenaiCompletions);
    selection.thinking = Some(ThinkingLevel::Max);
    let result = config
        .resolve(
            &selection,
            &ProviderRegistry::default(),
            &BTreeMap::<String, String>::new(),
        )
        .unwrap();
    assert_eq!(result.selection().effective_thinking, ThinkingLevel::Medium);
}
