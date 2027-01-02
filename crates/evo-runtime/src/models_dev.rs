//! models.dev — evo's model database.
//!
//! Which models a provider serves and everything known about each — context
//! window, output cap, pricing (including long-context tiers), vision input,
//! the reasoning controls it accepts, and which wire protocol and endpoint a
//! gateway uses for it — come from https://models.dev/api.json. Nothing about
//! individual models is written in code.
//!
//! Hosts download the document, persist it and hand the text to [`ModelsDev::parse`]
//! (the desktop engine caches it in its application database and refreshes
//! it in the background). [`ModelsDev::bundled`] is a trimmed snapshot that
//! only seeds a machine that has never been online
//! (`scripts/gen_models_dev_snapshot.py`).

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use evo_ai::model::AnthropicMessagesCompat;
use evo_ai::{
    InputModality, ModelCost, ModelCostRates, ModelCostTier, ThinkingLevel, ThinkingLevelMap,
};
use serde_json::Value;

const SNAPSHOT: &str = include_str!("../data/models_dev_snapshot.json");

/// Where hosts download the database from.
pub const MODELS_DEV_URL: &str = "https://models.dev/api.json";

/// One model as models.dev describes it, reduced to what evo uses.
#[derive(Clone, Debug, Default)]
pub struct DevModel {
    pub id: String,
    pub name: String,
    pub reasoning: bool,
    pub tool_call: bool,
    pub vision: bool,
    pub context_window: u64,
    pub max_tokens: u64,
    pub cost: Option<ModelCost>,
    /// Reasoning ladder from `reasoning_options`, weakest first.
    pub efforts: Vec<ThinkingLevel>,
    /// Reasoning can be switched off.
    pub can_disable: bool,
    /// The effort ladder itself names `none`: the wire switches reasoning off
    /// by sending that effort, not by leaving it out.
    pub none_effort: bool,
    /// Named efforts (adaptive thinking) rather than only a token budget.
    pub effort_control: bool,
    /// models.dev lists `reasoning_options: []`: the model reasons and takes
    /// no control at all (no effort, toggle or budget).
    pub no_controls: bool,
    /// The largest thinking budget it takes (`budget_tokens.max`).
    pub budget_max: Option<u64>,
    /// Ways of serving it (`experimental.modes`): fast, flex, … (spec
    /// docs/features/model-speed-modes, FR-1).
    pub modes: Vec<evo_ai::model::ModelMode>,
    /// Prior reasoning must be replayed in this field (`reasoning_content`).
    pub interleaved_field: Option<String>,
    /// Per-model adapter override (`provider.npm`).
    pub npm: Option<String>,
    /// Per-model endpoint override (`provider.api`).
    pub api: Option<String>,
    /// The request shape that endpoint speaks (`provider.shape`:
    /// `responses` or `completions`), for adapters evo does not know by name.
    pub shape: Option<String>,
    pub deprecated: bool,
    /// It outputs images (`modalities.output` has `image`): an image model
    /// for code mode's `models` (docs/features/code-mode/spec.md, FR-32).
    pub output_image: bool,
    /// It outputs text too (`modalities.output` has `text`, or no output
    /// modalities are listed).
    pub output_text: bool,
}

/// One provider's envelope.
#[derive(Clone, Debug, Default)]
pub struct DevProvider {
    pub id: String,
    pub name: String,
    pub api: Option<String>,
    pub npm: Option<String>,
    pub env: Vec<String>,
    pub doc: Option<String>,
    pub models: Vec<DevModel>,
}

/// The parsed database.
#[derive(Clone, Debug, Default)]
pub struct ModelsDev {
    providers: BTreeMap<String, DevProvider>,
}

fn level(name: &str) -> Option<ThinkingLevel> {
    match name {
        "minimal" => Some(ThinkingLevel::Minimal),
        "low" => Some(ThinkingLevel::Low),
        "medium" => Some(ThinkingLevel::Medium),
        "high" => Some(ThinkingLevel::High),
        "xhigh" => Some(ThinkingLevel::Xhigh),
        "max" => Some(ThinkingLevel::Max),
        _ => None,
    }
}

fn positive(value: Option<&Value>) -> Option<u64> {
    value
        .and_then(Value::as_f64)
        .filter(|v| *v > 0.0)
        .map(|v| v as u64)
}

fn rates(value: &Value) -> Option<ModelCostRates> {
    let number = |name: &str| value.get(name).and_then(Value::as_f64);
    if number("input").is_none() && number("output").is_none() {
        return None;
    }
    Some(ModelCostRates {
        input: number("input").unwrap_or(0.0),
        output: number("output").unwrap_or(0.0),
        cache_read: number("cache_read").unwrap_or(0.0),
        cache_write: number("cache_write").unwrap_or(0.0),
    })
}

fn cost(value: &Value) -> Option<ModelCost> {
    let base = rates(value)?;
    let mut tiers: Vec<ModelCostTier> = Vec::new();
    if let Some(list) = value.get("tiers").and_then(Value::as_array) {
        for tier in list {
            let (Some(rates), Some(size)) = (rates(tier), positive(tier.pointer("/tier/size")))
            else {
                continue;
            };
            tiers.push(ModelCostTier {
                rates,
                input_tokens_above: size as i64,
            });
        }
    }
    if let Some(over) = value.get("context_over_200k").and_then(rates) {
        if !tiers.iter().any(|tier| tier.input_tokens_above == 200_000) {
            tiers.push(ModelCostTier {
                rates: over,
                input_tokens_above: 200_000,
            });
        }
    }
    tiers.sort_by_key(|tier| tier.input_tokens_above);
    Some(ModelCost { rates: base, tiers })
}

fn parse_model(id: &str, value: &Value) -> DevModel {
    let text = |name: &str| value.get(name).and_then(Value::as_str).map(str::to_string);
    let flag = |name: &str| value.get(name).and_then(Value::as_bool);
    let mut model = DevModel {
        id: text("id").unwrap_or_else(|| id.to_string()),
        name: text("name").unwrap_or_else(|| id.to_string()),
        reasoning: flag("reasoning").unwrap_or(false),
        tool_call: flag("tool_call").unwrap_or(true),
        vision: value
            .pointer("/modalities/input")
            .and_then(Value::as_array)
            .is_some_and(|inputs| inputs.iter().any(|i| i == "image"))
            || (flag("attachment") == Some(true) && value.pointer("/modalities/input").is_none()),
        context_window: positive(value.pointer("/limit/context")).unwrap_or(0),
        max_tokens: positive(value.pointer("/limit/output")).unwrap_or(0),
        cost: value.get("cost").and_then(cost),
        npm: value
            .pointer("/provider/npm")
            .and_then(Value::as_str)
            .map(str::to_string),
        api: value
            .pointer("/provider/api")
            .and_then(Value::as_str)
            .map(str::to_string),
        shape: value
            .pointer("/provider/shape")
            .and_then(Value::as_str)
            .map(str::to_string),
        modes: value
            .pointer("/experimental/modes")
            .and_then(Value::as_object)
            .map(|modes| {
                modes
                    .iter()
                    .map(|(name, mode)| evo_ai::model::ModelMode {
                        name: name.clone(),
                        body: mode
                            .pointer("/provider/body")
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default(),
                        headers: mode
                            .pointer("/provider/headers")
                            .and_then(Value::as_object)
                            .map(|headers| {
                                headers
                                    .iter()
                                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        cost: mode.get("cost").and_then(cost),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        deprecated: text("status").as_deref() == Some("deprecated"),
        output_image: value
            .pointer("/modalities/output")
            .and_then(Value::as_array)
            .is_some_and(|outputs| outputs.iter().any(|o| o == "image")),
        output_text: value
            .pointer("/modalities/output")
            .and_then(Value::as_array)
            .is_none_or(|outputs| outputs.iter().any(|o| o == "text")),
        ..Default::default()
    };
    model.interleaved_field = match value.get("interleaved") {
        Some(Value::Bool(true)) => Some("reasoning_content".into()),
        Some(Value::Object(object)) => object
            .get("field")
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    };
    // `reasoning_options` lists every control a model accepts at once:
    // named efforts, an off toggle, a token budget (EvoFlux's
    // `_thinking_from_model`).
    if let Some(options) = value.get("reasoning_options").and_then(Value::as_array) {
        model.no_controls = options.is_empty();
        let mut budget = false;
        for option in options {
            match option.get("type").and_then(Value::as_str) {
                Some("effort") => {
                    model.effort_control = true;
                    for name in option
                        .get("values")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        if name == "none" {
                            model.can_disable = true;
                            model.none_effort = true;
                        } else if let Some(level) = level(name) {
                            model.efforts.push(level);
                        }
                    }
                }
                Some("toggle") => model.can_disable = true,
                Some("budget_tokens") => {
                    budget = true;
                    model.budget_max = option.get("max").and_then(Value::as_u64);
                    if option.get("min").and_then(Value::as_u64) == Some(0) {
                        model.can_disable = true;
                    }
                }
                _ => {}
            }
        }
        if model.efforts.is_empty() && budget {
            model.efforts = vec![
                ThinkingLevel::Low,
                ThinkingLevel::Medium,
                ThinkingLevel::High,
            ];
        }
        model.efforts.sort();
        model.efforts.dedup();
    }
    model
}

impl ModelsDev {
    /// Parse a models.dev `api.json` document (or the trimmed snapshot).
    pub fn parse(text: &str) -> Result<Self, String> {
        let document: Value = serde_json::from_str(text)
            .map_err(|error| format!("invalid models.dev JSON: {error}"))?;
        let object = document
            .as_object()
            .ok_or_else(|| "models.dev JSON is not an object".to_string())?;
        let mut providers = BTreeMap::new();
        for (key, value) in object {
            let Some(provider) = value.as_object() else {
                continue;
            };
            let text = |name: &str| {
                provider
                    .get(name)
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            let id = text("id")
                .unwrap_or_else(|| key.clone())
                .to_ascii_lowercase();
            let mut models: Vec<DevModel> = provider
                .get("models")
                .and_then(Value::as_object)
                .map(|models| {
                    models
                        .iter()
                        .map(|(id, model)| parse_model(id, model))
                        .collect()
                })
                .unwrap_or_default();
            models.sort_by(|a, b| a.id.cmp(&b.id));
            providers.insert(
                id.clone(),
                DevProvider {
                    id,
                    name: text("name").unwrap_or_else(|| key.clone()),
                    api: text("api"),
                    npm: text("npm"),
                    env: provider
                        .get("env")
                        .and_then(Value::as_array)
                        .map(|env| {
                            env.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                    doc: text("doc"),
                    models,
                },
            );
        }
        if providers.is_empty() {
            return Err("models.dev JSON lists no providers".into());
        }
        Ok(Self { providers })
    }

    /// The offline seed, parsed once.
    pub fn bundled() -> Arc<ModelsDev> {
        static BUNDLED: OnceLock<Arc<ModelsDev>> = OnceLock::new();
        BUNDLED
            .get_or_init(|| {
                Arc::new(Self::parse(SNAPSHOT).expect("bundled models.dev snapshot parses"))
            })
            .clone()
    }

    pub fn provider(&self, id: &str) -> Option<&DevProvider> {
        self.providers.get(&id.to_ascii_lowercase())
    }

    pub fn providers(&self) -> impl Iterator<Item = &DevProvider> {
        self.providers.values()
    }

    pub fn model(&self, provider: &str, model: &str) -> Option<&DevModel> {
        self.provider(provider)?
            .models
            .iter()
            .find(|candidate| candidate.id.eq_ignore_ascii_case(model))
    }

    pub fn model_count(&self) -> usize {
        self.providers
            .values()
            .map(|provider| provider.models.len())
            .sum()
    }
}

impl DevModel {
    /// Usable by an agent: tool calling, not deprecated.
    pub fn usable(&self) -> bool {
        self.tool_call && !self.deprecated
    }

    pub fn input(&self) -> Vec<InputModality> {
        if self.vision {
            vec![InputModality::Text, InputModality::Image]
        } else {
            vec![InputModality::Text]
        }
    }

    /// evo's per-level map: listed efforts map to their wire names, absent
    /// ones are unsupported (`None`), and `off` is unsupported unless the
    /// model can stop reasoning. `None` when models.dev states no controls.
    pub fn thinking_level_map(&self) -> Option<ThinkingLevelMap> {
        if self.reasoning && self.no_controls {
            // It always reasons and takes no control: every level, off
            // included, is unsupported, so no adapter sends one.
            return Some(
                [
                    ThinkingLevel::Off,
                    ThinkingLevel::Minimal,
                    ThinkingLevel::Low,
                    ThinkingLevel::Medium,
                    ThinkingLevel::High,
                    ThinkingLevel::Xhigh,
                    ThinkingLevel::Max,
                ]
                .into_iter()
                .map(|level| (level, None))
                .collect(),
            );
        }
        if !self.reasoning || self.efforts.is_empty() {
            return None;
        }
        let all = [
            ThinkingLevel::Minimal,
            ThinkingLevel::Low,
            ThinkingLevel::Medium,
            ThinkingLevel::High,
            ThinkingLevel::Xhigh,
            ThinkingLevel::Max,
        ];
        let mut map = ThinkingLevelMap::new();
        for level in all {
            let supported = self.efforts.contains(&level);
            map.insert(
                level,
                supported
                    .then(|| {
                        serde_json::to_value(level)
                            .ok()?
                            .as_str()
                            .map(str::to_string)
                    })
                    .flatten(),
            );
        }
        if self.none_effort {
            // Leaving the effort out runs the endpoint's default (usually
            // medium), so "off" has to be sent as the `none` effort.
            map.insert(ThinkingLevel::Off, Some("none".into()));
        } else if !self.can_disable {
            map.insert(ThinkingLevel::Off, None);
        }
        Some(map)
    }

    /// Anthropic Messages flags models.dev implies: named efforts mean
    /// adaptive thinking. (evo never sends a temperature, so that flag is moot.)
    pub fn anthropic_compat(&self) -> AnthropicMessagesCompat {
        let mut compat = AnthropicMessagesCompat::default();
        if self.effort_control {
            compat.force_adaptive_thinking = Some(true);
        }
        compat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_parses_with_reasoning_controls_and_tiers() {
        let db = ModelsDev::bundled();
        assert!(db.model_count() > 1000);
        let anthropic = db.provider("anthropic").expect("anthropic is listed");
        let reasoning = anthropic
            .models
            .iter()
            .find(|model| model.effort_control)
            .expect("an anthropic model with named efforts");
        let map = reasoning.thinking_level_map().unwrap();
        assert!(map.values().any(Option::is_some));
        assert!(reasoning.anthropic_compat().force_adaptive_thinking == Some(true));
    }

    /// The snapshot keeps every field read here, so a machine that has never
    /// been online also has speed modes and image models.
    #[test]
    fn snapshot_keeps_speed_modes_and_image_models() {
        let db = ModelsDev::bundled();
        let any = |test: fn(&DevModel) -> bool| db.providers().any(|p| p.models.iter().any(test));
        assert!(any(|m| !m.modes.is_empty()));
        assert!(any(|m| m.output_image && !m.tool_call));
        assert!(!any(|m| m.deprecated));
    }

    // docs/features/code-mode/spec.md (FR-32): image models are the ones
    // whose output modalities include images.
    #[test]
    fn output_modalities_mark_image_models() {
        let both = parse_model(
            "i",
            &serde_json::json!({ "modalities": { "input": ["text"], "output": ["image", "text"] } }),
        );
        assert!(both.output_image && both.output_text);
        let image = parse_model(
            "i",
            &serde_json::json!({ "modalities": { "output": ["image"] } }),
        );
        assert!(image.output_image && !image.output_text);
        let chat = parse_model("c", &serde_json::json!({}));
        assert!(!chat.output_image && chat.output_text);
    }

    #[test]
    fn parses_reasoning_options_like_evoflux() {
        let model = parse_model(
            "m",
            &serde_json::json!({
                "reasoning": true,
                "reasoning_options": [{"type": "toggle"}, {"type": "budget_tokens", "min": 1024}],
                "interleaved": {"field": "reasoning_content"},
                "cost": {"input": 1, "output": 2, "context_over_200k": {"input": 2, "output": 4}},
                "modalities": {"input": ["text", "image"]},
                "provider": {"npm": "@ai-sdk/anthropic", "api": "https://x/anthropic/v1"}
            }),
        );
        assert_eq!(
            model.efforts,
            [
                ThinkingLevel::Low,
                ThinkingLevel::Medium,
                ThinkingLevel::High
            ]
        );
        assert!(model.can_disable && !model.effort_control && model.vision);
        assert_eq!(
            model.interleaved_field.as_deref(),
            Some("reasoning_content")
        );
        assert_eq!(
            model.cost.as_ref().unwrap().tiers[0].input_tokens_above,
            200_000
        );
        assert_eq!(model.npm.as_deref(), Some("@ai-sdk/anthropic"));
        let map = model.thinking_level_map().unwrap();
        assert_eq!(map[&ThinkingLevel::Medium].as_deref(), Some("medium"));
        assert_eq!(map[&ThinkingLevel::Max], None);
        assert!(!map.contains_key(&ThinkingLevel::Off));
    }

    #[test]
    fn modes_carry_their_fields_headers_and_rates() {
        let model = parse_model(
            "m",
            &serde_json::json!({"experimental": {"modes": {
                "fast": {"cost": {"input": 10, "output": 50},
                         "provider": {"body": {"speed": "fast"}, "headers": {"anthropic-beta": "fast-mode"}}},
                "pro": {"provider": {"body": {"reasoning": {"mode": "pro"}}}}
            }}}),
        );
        let fast = model.modes.iter().find(|m| m.name == "fast").unwrap();
        assert_eq!(fast.body["speed"], "fast");
        assert_eq!(fast.headers["anthropic-beta"], "fast-mode");
        assert_eq!(fast.cost.as_ref().unwrap().rates.input, 10.0);
        let pro = model.modes.iter().find(|m| m.name == "pro").unwrap();
        assert!(pro.cost.is_none());
        assert!(parse_model("m", &serde_json::json!({})).modes.is_empty());
    }

    #[test]
    fn a_model_without_controls_supports_no_level() {
        let model = parse_model(
            "m",
            &serde_json::json!({"reasoning": true, "reasoning_options": []}),
        );
        let map = model.thinking_level_map().unwrap();
        assert!(map.values().all(Option::is_none));
        assert!(map.contains_key(&ThinkingLevel::Off));

        // No `reasoning_options` at all says nothing: the adapter default stays.
        let unknown = parse_model("m", &serde_json::json!({"reasoning": true}));
        assert!(unknown.thinking_level_map().is_none());
    }

    #[test]
    fn a_none_effort_maps_off_to_none() {
        let model = parse_model(
            "m",
            &serde_json::json!({
                "reasoning": true,
                "reasoning_options": [{"type": "effort", "values": ["none", "low", "high"]}]
            }),
        );
        assert!(model.none_effort && model.can_disable);
        let map = model.thinking_level_map().unwrap();
        assert_eq!(map[&ThinkingLevel::Off].as_deref(), Some("none"));

        let toggle = parse_model(
            "m",
            &serde_json::json!({
                "reasoning": true,
                "reasoning_options": [{"type": "toggle"}, {"type": "effort", "values": ["low", "high"]}]
            }),
        );
        assert!(!toggle.none_effort);
        assert!(!toggle
            .thinking_level_map()
            .unwrap()
            .contains_key(&ThinkingLevel::Off));
    }
}
