//! Mirrors `packages/ai/src/models.ts` — `Model<TApi>` + the compatibility structs.
//!
//! The compat structs (`AnthropicMessagesCompat`, etc.) are kept here rather than in
//! `types.rs` because they are model-layer configuration, not the core message
//! contract. Providers read them off `Model` to decide request shaping.

use crate::types::{Api, InputModality, ModelCost, ProviderId, ThinkingLevel, ThinkingLevelMap};
use serde::{Deserialize, Serialize};

/// Compatibility flags for Anthropic Messages-compatible APIs.
/// Mirrors TS `AnthropicMessagesCompat`. `Default` matches the documented defaults
/// at each field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AnthropicMessagesCompat {
    /// Default: true.
    pub supports_eager_tool_input_streaming: Option<bool>,
    /// Default: true.
    pub supports_long_cache_retention: Option<bool>,
    /// Default: false.
    pub send_session_affinity_headers: Option<bool>,
    /// Default: true.
    pub supports_cache_control_on_tools: Option<bool>,
    /// Default: true.
    pub supports_temperature: Option<bool>,
    /// Default: false.
    pub force_adaptive_thinking: Option<bool>,
    /// Default: false.
    pub allow_empty_signature: Option<bool>,
    /// Default: false.
    pub supports_strict_tools: Option<bool>,
    /// Default: true for first-party Anthropic (except Haiku / Claude ≤ 4.4); false otherwise.
    pub supports_tool_references: Option<bool>,
    /// `thinking.block_binding` (beta `thinking-binding-controls-2026-08-01`).
    /// Default: true only for the first-party API (`api.anthropic.com`);
    /// Anthropic-compatible endpoints elsewhere may reject the field.
    pub supports_thinking_block_binding: Option<bool>,
}

impl AnthropicMessagesCompat {
    /// Resolve a flag to its effective value given the documented default.
    pub fn eager_tool_input_streaming(&self) -> bool {
        self.supports_eager_tool_input_streaming.unwrap_or(true)
    }
    pub fn long_cache_retention(&self) -> bool {
        self.supports_long_cache_retention.unwrap_or(true)
    }
    pub fn cache_control_on_tools(&self) -> bool {
        self.supports_cache_control_on_tools.unwrap_or(true)
    }
    pub fn temperature(&self) -> bool {
        self.supports_temperature.unwrap_or(true)
    }
    pub fn adaptive_thinking(&self) -> bool {
        self.force_adaptive_thinking.unwrap_or(false)
    }
    pub fn empty_signature(&self) -> bool {
        self.allow_empty_signature.unwrap_or(false)
    }
    pub fn strict_tools(&self) -> bool {
        self.supports_strict_tools.unwrap_or(false)
    }
    pub fn tool_references(&self) -> bool {
        // Mirrors defaultSupportsToolReferences: true for first-party Anthropic
        // except Haiku and Claude ≤ 4.4. The model catalog overrides this for
        // non-Anthropic providers (false).
        self.supports_tool_references.unwrap_or(true)
    }
}

/// Whether the next request carries the model's own prior reasoning back to it.
///
/// This decides what the system prompt may claim about the working-state
/// channel: when reasoning *is* replayed, telling the model "reasoning is not
/// carried into your next turn" is simply false, and the instruction to restate
/// the plan every turn becomes busy-work (the re-plan symptom in
/// `docs/debugging/llm-repetition-forensics.md`).
///
/// - `openai-completions`: with `compat.requiresThinkingAsText` (text parts) or
///   `compat.requiresReasoningContent` (a separate reasoning_content field).
/// - `openai-responses`: visible thinking is replayed as input content.
/// - `anthropic-messages`: thinking blocks are echoed back with their signature.
/// - everything else: reasoning is dropped, so the model cannot see it again.
pub fn prior_reasoning_is_replayed(model: &Model) -> bool {
    match model.api {
        Api::OpenaiCompletions => matches!(
            model.compat.as_ref(),
            Some(StreamingProtocolCompat::OpenaiCompletions(compat))
                if compat.requires_thinking_as_text == Some(true)
                    || compat.requires_reasoning_content == Some(true)
        ),
        Api::OpenaiResponses | Api::AzureOpenaiResponses | Api::OpenaiCodexResponses => true,
        Api::AnthropicMessages => true,
        _ => false,
    }
}

/// Compatibility flags for OpenAI Completions-compat APIs. Only a subset is
/// modeled for v1 (we have no OpenAI provider yet); the rest live here as
/// `Option`s for forward-compat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct OpenaiCompletionsCompat {
    pub supports_store: Option<bool>,
    pub supports_developer_role: Option<bool>,
    pub supports_reasoning_effort: Option<bool>,
    pub supports_usage_in_streaming: Option<bool>,
    pub supports_finish_reason: Option<bool>,
    pub max_tokens_field: Option<MaxTokensField>,
    pub requires_tool_result_name: Option<bool>,
    pub requires_assistant_after_tool_result: Option<bool>,
    pub requires_thinking_as_text: Option<bool>,
    /// Replay prior assistant thinking in the wire reasoning_content field.
    /// Opt-in per model; ordinary OpenAI endpoints keep their existing shape.
    #[serde(alias = "requiresReasoningContentOnAssistantMessages")]
    pub requires_reasoning_content: Option<bool>,
    /// Request format for thinking. Unset keeps the OpenAI request shape.
    pub thinking_format: Option<OpenaiThinkingFormat>,
    /// Whether the endpoint counts hidden reasoning tokens against the same
    /// completion budget `max_tokens` describes (DeepSeek v4 reasoning models,
    /// several OpenAI-compat relays). When set, a request that enables thinking
    /// reserves the level's reasoning budget on top of `Model::max_tokens` so a
    /// long chain of thought cannot starve the answer into
    /// `finish_reason: "length"` with an empty or clipped message.
    /// Opt-in per model; unset keeps the previous single-budget behaviour.
    pub reasoning_counts_toward_max_tokens: Option<bool>,
    pub supports_strict_mode: Option<bool>,
    pub send_session_affinity_headers: Option<bool>,
    pub supports_long_cache_retention: Option<bool>,
    /// The endpoint takes Anthropic-style `cache_control` breakpoints on
    /// message content (OpenRouter), for models that bill cache writes.
    pub supports_cache_control: Option<bool>,
    /// Send `preserve_thinking: true` once the history carries reasoning, so
    /// the endpoint keeps earlier reasoning in context (QwenCloud's newer
    /// families).
    pub preserve_thinking: Option<bool>,
}

/// Supported thinking request formats for OpenAI-compatible endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenaiThinkingFormat {
    /// Send `reasoning_effort` when supported.
    Openai,
    /// Also send `thinking: { type: "enabled" | "disabled" }`.
    Deepseek,
    /// `thinking: { type: "enabled", budget_tokens }` plus `reasoning_effort`
    /// (Xiaomi MiMo).
    Budget,
    /// `thinking: { type: "enabled", clear_thinking: false }`, no effort
    /// (Z.ai / Zhipu GLM).
    Glm,
    /// `enable_thinking: true | false`, and `reasoning_effort` only for models
    /// with named efforts (QwenCloud / DashScope).
    Qwen,
    /// `reasoning_effort` for models with named efforts, `thinking: disabled`
    /// to switch them off; nothing for models whose thinking is fixed
    /// (Kimi / Moonshot).
    Kimi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaxTokensField {
    MaxCompletionTokens,
    MaxTokens,
}

/// Compatibility flags for OpenAI Responses-compat APIs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct OpenaiResponsesCompat {
    pub supports_developer_role: Option<bool>,
    pub supports_long_cache_retention: Option<bool>,
    pub supports_strict_mode: Option<bool>,
    /// Whether this endpoint accepts OpenAI custom tools with Lark/regex
    /// grammar formats. Grammar tools fall back to ordinary function tools
    /// when this is unset or false.
    #[serde(rename = "supportsOpenAIGrammarTools")]
    pub supports_openai_grammar_tools: Option<bool>,
    /// `false` for endpoints that reject `max_output_tokens` (the ChatGPT
    /// Codex endpoint). Unset sends it as OpenAI does.
    pub supports_max_output_tokens: Option<bool>,
}

/// Compatibility flags for Bedrock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct BedrockCompat {
    pub supports_strict_mode: Option<bool>,
    /// Claude takes adaptive thinking with a named effort rather than a token
    /// budget (models.dev lists named efforts for it).
    pub adaptive_thinking: Option<bool>,
}

/// Compatibility flags for the Gemini API, from models.dev.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct GoogleCompat {
    /// Named thinking levels (`thinkingLevel`, Gemini 3 and later) rather
    /// than a token budget (`thinkingBudget`).
    pub thinking_levels: Option<bool>,
    /// The largest `thinkingBudget` the model takes.
    pub thinking_budget_max: Option<u64>,
}

/// Per-API compat blob. Matches the TS `compat?` discriminator on `Model`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub enum StreamingProtocolCompat {
    AnthropicMessages(AnthropicMessagesCompat),
    OpenaiCompletions(OpenaiCompletionsCompat),
    OpenaiResponses(OpenaiResponsesCompat),
    Bedrock(BedrockCompat),
    Google(GoogleCompat),
    /// Custom / unknown API compat (opaque passthrough).
    Other(serde_json::Value),
    /// No compat configured (default for faux and simple providers).
    #[default]
    None,
}

impl StreamingProtocolCompat {
    pub fn as_anthropic(&self) -> Option<&AnthropicMessagesCompat> {
        match self {
            StreamingProtocolCompat::AnthropicMessages(c) => Some(c),
            _ => None,
        }
    }
}

/// A model entry. Mirrors TS `Model<TApi>`; the generic is erased to a runtime
/// `Api` field so a single `Model` works for every provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub api: Api,
    pub provider: ProviderId,
    pub base_url: String,
    pub reasoning: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level_map: Option<ThinkingLevelMap>,
    pub input: Vec<InputModality>,
    pub cost: ModelCost,
    /// Whether pricing was explicitly supplied, including intentionally free models.
    #[serde(default)]
    pub cost_configured: bool,
    pub context_window: u64,
    pub max_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampling_params: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compat: Option<StreamingProtocolCompat>,
    /// The modes models.dev lists for this model (fast, flex, …): spec
    /// docs/features/model-speed-modes, FR-1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<ModelMode>,
    /// The mode applied to this model, when one is (FR-3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The maker's own web tools its endpoint offers (provider catalog
    /// `nativeWeb`; docs/features/web-search-and-fetch, FR-11, FR-13).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_web: Option<NativeWeb>,
}

/// Which of Evo's web tools a request swaps for the maker's own
/// (web-search-and-fetch FR-11, FR-13): only tools the request offers, only
/// where the endpoint has the maker's tool, and only with `native_web` on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NativeWebPlan {
    pub search: bool,
    pub fetch: bool,
}

impl NativeWebPlan {
    pub fn for_request(
        model: &Model,
        tools: &[crate::types::Tool],
        opts: &crate::provider::SimpleStreamOptions,
    ) -> Self {
        let offered = |name: &str| tools.iter().any(|tool| tool.name == name);
        match (&model.native_web, opts.native_web) {
            (Some(native), true) => Self {
                search: native.search && offered("web_search"),
                fetch: native.fetch && offered("web_fetch"),
            },
            _ => Self::default(),
        }
    }

    /// Whether Evo's own tool `name` stays in the request.
    pub fn keeps(&self, name: &str) -> bool {
        !(self.search && name == "web_search" || self.fetch && name == "web_fetch")
    }
}

/// The maker's own web tools on a model's endpoint, and the search price.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NativeWeb {
    #[serde(default)]
    pub search: bool,
    #[serde(default)]
    pub fetch: bool,
    /// USD per 1,000 searches, billed on top of tokens.
    #[serde(default)]
    pub search_cost_per1k: f64,
}

/// One way of serving a model (models.dev `experimental.modes`): request
/// fields and headers to add, and its own rates when it has them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelMode {
    pub name: String,
    #[serde(default)]
    pub body: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<ModelCost>,
}

/// Merge `source` into `target`: objects merge key by key, anything else
/// replaces. Request fields a model adds (its sampling params, a mode) never
/// drop the keys an adapter already set in the same object.
pub fn merge_json(
    target: &mut serde_json::Map<String, serde_json::Value>,
    source: &serde_json::Map<String, serde_json::Value>,
) {
    for (key, value) in source {
        match (target.get_mut(key), value) {
            (Some(serde_json::Value::Object(have)), serde_json::Value::Object(more)) => {
                merge_json(have, more)
            }
            _ => {
                target.insert(key.clone(), value.clone());
            }
        }
    }
}

impl Model {
    /// This model served in mode `name` (FR-3, FR-4): its request fields
    /// merged into `sampling_params`, its headers added (never credentials),
    /// its rates in place of the standard ones when it has them. `None` when
    /// the model lists no such mode.
    pub fn with_mode(&self, name: &str) -> Option<Model> {
        let mode = self
            .modes
            .iter()
            .find(|mode| mode.name.eq_ignore_ascii_case(name))?;
        let mut model = self.clone();
        let mut params = model.sampling_params.take().unwrap_or_default();
        merge_json(&mut params, &mode.body);
        model.sampling_params = (!params.is_empty()).then_some(params);
        let headers = model.headers.get_or_insert_with(Default::default);
        for (header, value) in &mode.headers {
            let credential = ["authorization", "x-api-key", "x-goog-api-key"]
                .iter()
                .any(|name| header.eq_ignore_ascii_case(name));
            if !credential {
                headers.insert(header.clone(), value.clone());
            }
        }
        if headers.is_empty() {
            model.headers = None;
        }
        if let Some(cost) = &mode.cost {
            model.cost = cost.clone();
            model.cost_configured = true;
        }
        model.mode = Some(mode.name.clone());
        Some(model)
    }

    /// Construct a minimal model with empty cost + zeroed windows.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        api: Api,
        provider: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            api,
            provider: provider.into(),
            base_url: base_url.into(),
            reasoning: false,
            thinking_level_map: None,
            input: vec![InputModality::Text],
            cost: ModelCost::default(),
            cost_configured: false,
            context_window: 0,
            max_tokens: 0,
            sampling_params: None,
            headers: None,
            compat: None,
            modes: Vec::new(),
            mode: None,
            native_web: None,
        }
    }

    /// Explicit zero rates and built-in nonzero rates both count as known pricing.
    pub fn has_pricing(&self) -> bool {
        self.cost_configured || self.cost != ModelCost::default()
    }

    /// Returns the supported thinking levels for this model. Mirrors
    /// `getSupportedThinkingLevels`: `xhigh`/`max` are only listed when their map
    /// entry is a non-null string; other levels are supported unless mapped to `null`.
    pub fn supported_thinking_levels(&self) -> Vec<crate::types::ThinkingLevel> {
        use crate::types::ThinkingLevel::*;
        let map = self.thinking_level_map.as_ref();
        let supported = |lvl: crate::types::ThinkingLevel| -> bool {
            match map.and_then(|m| m.get(&lvl)) {
                Some(None) => false,   // explicitly null → unsupported
                Some(Some(_)) => true, // mapped → supported
                None => true,          // absent → use provider default (supported)
            }
        };
        let mut levels = vec![Off, Minimal, Low, Medium, High];
        // xhigh/max only when their map entry is a non-null string.
        if matches!(map.and_then(|m| m.get(&Xhigh)), Some(Some(_))) {
            levels.push(Xhigh);
        }
        if matches!(map.and_then(|m| m.get(&Max)), Some(Some(_))) {
            levels.push(Max);
        }
        levels.retain(|&lvl| supported(lvl));
        levels
    }

    /// Clamp a requested thinking level to a supported one. Mirrors
    /// `clampThinkingLevel`: walks the ordered list and accepts if supported,
    /// otherwise falls back to the nearest lower supported level.
    pub fn clamp_thinking_level(
        &self,
        requested: crate::types::ThinkingLevel,
    ) -> crate::types::ThinkingLevel {
        use crate::types::ThinkingLevel::*;
        let order = [Off, Minimal, Low, Medium, High, Xhigh, Max];
        let supported: std::collections::HashSet<_> =
            self.supported_thinking_levels().into_iter().collect();
        let req_idx = order
            .iter()
            .position(|l| *l == requested)
            .unwrap_or(order.len() - 1);
        // Walk from requested down to find nearest supported.
        for i in (0..=req_idx).rev() {
            if supported.contains(&order[i]) {
                return order[i];
            }
        }
        Off
    }
}

/// Default per-level thinking budgets (tokens). minimal..high mirror the
/// `defaultBudgets` literal in `adjustMaxTokensForThinking`; xhigh and max
/// double upward from high.
pub fn default_thinking_budgets() -> crate::types::ThinkingBudgets {
    crate::types::ThinkingBudgets {
        minimal: Some(1024),
        low: Some(2048),
        medium: Some(8192),
        high: Some(16384),
        xhigh: Some(32768),
        max: Some(65536),
    }
}

/// The thinking budget for one level, custom budgets first. Mirrors
/// `thinkingBudgetForLevel`, except that `xhigh` and `max` keep their own
/// budgets on models whose `thinkingLevelMap` offers them; collapsing them onto
/// `high` made the extra levels identical to `high` on budget-based models.
/// Models that don't offer them still clamp to `high` (`clampReasoning`).
/// `0` when thinking is off.
pub fn thinking_budget_for_level(
    model: &Model,
    level: ThinkingLevel,
    custom_budgets: Option<&crate::types::ThinkingBudgets>,
) -> u64 {
    let defaults = default_thinking_budgets();
    let custom = custom_budgets.copied().unwrap_or_default();
    let level = match level {
        ThinkingLevel::Xhigh | ThinkingLevel::Max => model.clamp_thinking_level(level),
        other => other,
    };
    match level {
        ThinkingLevel::Off => None,
        ThinkingLevel::Minimal => custom.minimal.or(defaults.minimal),
        ThinkingLevel::Low => custom.low.or(defaults.low),
        ThinkingLevel::Medium => custom.medium.or(defaults.medium),
        ThinkingLevel::High => custom.high.or(defaults.high),
        ThinkingLevel::Xhigh => custom.xhigh.or(defaults.xhigh),
        ThinkingLevel::Max => custom.max.or(defaults.max),
    }
    .unwrap_or(0)
}

#[cfg(test)]
mod mode_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn with_mode_merges_fields_headers_and_rates() {
        let mut model = Model::new("m", "M", Api::OpenaiResponses, "p", "https://x/v1");
        model.sampling_params = json!({"reasoning": {"summary": "auto"}})
            .as_object()
            .cloned();
        let mut fast_cost = ModelCost::default();
        fast_cost.rates.input = 10.0;
        model.modes = vec![
            ModelMode {
                name: "fast".into(),
                body: json!({"service_tier": "priority", "reasoning": {"mode": "pro"}})
                    .as_object()
                    .cloned()
                    .unwrap(),
                headers: [
                    ("anthropic-beta".to_string(), "fast-mode".to_string()),
                    ("Authorization".to_string(), "Bearer stolen".to_string()),
                ]
                .into(),
                cost: Some(fast_cost),
            },
            ModelMode {
                name: "pro".into(),
                body: Default::default(),
                headers: Default::default(),
                cost: None,
            },
        ];
        let fast = model.with_mode("fast").unwrap();
        assert_eq!(
            serde_json::Value::Object(fast.sampling_params.clone().unwrap()),
            json!({"service_tier": "priority", "reasoning": {"summary": "auto", "mode": "pro"}})
        );
        let headers = fast.headers.clone().unwrap();
        assert_eq!(
            headers.get("anthropic-beta").map(String::as_str),
            Some("fast-mode")
        );
        assert!(
            !headers.contains_key("Authorization"),
            "a mode never sets credentials"
        );
        assert_eq!(fast.cost.rates.input, 10.0);
        assert_eq!(fast.mode.as_deref(), Some("fast"));

        // A mode without rates keeps the standard ones.
        let pro = model.with_mode("pro").unwrap();
        assert_eq!(pro.cost, model.cost);
        assert!(model.with_mode("slow").is_none());
    }
}

#[cfg(test)]
mod native_web_tests {
    use super::*;
    use crate::provider::SimpleStreamOptions;
    use crate::types::{Schema, Tool};

    fn tool(name: &str) -> Tool {
        Tool {
            name: name.into(),
            description: String::new(),
            parameters: Schema::new(serde_json::json!({"type": "object"})),
            constrained_sampling: None,
        }
    }

    #[test]
    fn only_offered_tools_on_a_native_endpoint_with_the_switch_on_are_swapped() {
        let mut model = Model::new("m", "M", Api::AnthropicMessages, "anthropic", "https://x");
        model.native_web = Some(NativeWeb {
            search: true,
            fetch: false,
            search_cost_per1k: 10.0,
        });
        let tools = [tool("web_search"), tool("web_fetch"), tool("read")];
        let mut opts = SimpleStreamOptions::default();
        assert_eq!(
            NativeWebPlan::for_request(&model, &tools, &opts),
            NativeWebPlan::default()
        );
        opts.native_web = true;
        let plan = NativeWebPlan::for_request(&model, &tools, &opts);
        assert!(plan.search && !plan.fetch);
        assert!(!plan.keeps("web_search") && plan.keeps("web_fetch") && plan.keeps("read"));
        // Web tools off: nothing to swap.
        assert_eq!(
            NativeWebPlan::for_request(&model, &[tool("read")], &opts),
            NativeWebPlan::default()
        );
    }
}
