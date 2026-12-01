//! Code mode's `models` (docs/features/code-mode/spec.md, FR-32; pi's
//! `models` global): two code-only tools a program reaches through the
//! bridge, so every call passes the same checks as any tool call (ADR 0025).
//!
//! - `model_list {type, provider?, available?}`: pi's `ModelInfo[]` for
//!   `chat` or `image` models. Image models are the models.dev models that
//!   output images, on a provider whose image API Evo has (`evo-ai`'s
//!   registry: OpenRouter). Chat models are listed but cannot run from code,
//!   as in pi. There are no classifier models (spec 6.2).
//! - `model_generate_images {provider, id, context, options?}`: pi's
//!   `ImagesResult`. A provider failure is a result with `stopReason:
//!   "error"`, not a thrown error. Its usage goes on the tool result, which
//!   the tool program adds to `run_code`'s.
//!
//! Neither tool is declared to the model, and a direct call to one fails.

use std::sync::Arc;

use async_trait::async_trait;
use evo_agent::agent_tool::AgentTool;
use evo_agent::error::AgentError;
use evo_agent::types::{AgentToolResult, ToolResultPartial};
use evo_ai::images::{
    generate_images, ImagesApi, ImagesContext, ImagesInputContent, ImagesModel, ImagesOptions,
    ImagesOutputContent, ImagesOutputModality, ImagesStopReason,
};
use evo_ai::types::{InputModality, Schema, Tool, Usage};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

pub const LIST: &str = "model_list";
pub const GENERATE: &str = "model_generate_images";

/// The image API Evo has for a provider.
fn image_api(provider: &str) -> Option<ImagesApi> {
    (provider == "openrouter").then_some(ImagesApi::OpenrouterImages)
}

/// The provider's key, as a chat request would use it.
fn key(provider: &str) -> Option<String> {
    crate::provider_settings::find(provider)
        .ok()
        .and_then(crate::provider_settings::request_key)
}

/// pi's `ModelUsage`.
fn usage_json(usage: &Usage) -> Value {
    json!({
        "input": usage.input, "output": usage.output, "totalTokens": usage.total_tokens,
        "cost": { "total": usage.cost.total },
    })
}

fn code_only(name: &str) -> AgentError {
    AgentError::Tool(format!("{name} can only be called from run_code"))
}

/// The image models (all of them, or those with a key), as `ModelInfo`.
fn image_models(provider: Option<&str>, available: bool) -> Vec<Value> {
    image_models_in(&crate::models_dev::current(), provider, available)
}

fn image_models_in(
    db: &evo_runtime::models_dev::ModelsDev,
    provider: Option<&str>,
    available: bool,
) -> Vec<Value> {
    let mut out = Vec::new();
    for dev in db.providers() {
        let Some(api) = image_api(&dev.id) else {
            continue;
        };
        if provider.is_some_and(|p| p != dev.id) || (available && key(&dev.id).is_none()) {
            continue;
        }
        for model in dev
            .models
            .iter()
            .filter(|m| m.output_image && !m.deprecated)
        {
            let mut input = vec!["text"];
            if model.vision {
                input.push("image");
            }
            out.push(json!({
                "type": "image", "provider": dev.id, "id": model.id, "name": model.name,
                "api": api.as_str(), "input": input,
            }));
        }
    }
    out
}

/// Chat models: the person's connected ones when `available`, else every
/// models.dev model that does not output images.
fn chat_models(provider: Option<&str>, available: bool) -> Vec<Value> {
    let keep = |p: &str| provider.is_none_or(|wanted| wanted == p);
    if available {
        let Ok(resolved) = crate::provider::resolve(None, None, None, None, None) else {
            return Vec::new();
        };
        return crate::provider::authenticated_catalog(&resolved)
            .into_iter()
            .filter(|model| keep(&model.provider))
            .map(|model| {
                let input: Vec<&str> = model
                    .input
                    .iter()
                    .map(|i| match i {
                        InputModality::Image => "image",
                        _ => "text",
                    })
                    .collect();
                json!({
                    "type": "chat", "provider": model.provider, "id": model.id, "name": model.name,
                    "api": model.api.as_str(), "input": input, "contextWindow": model.context_window,
                })
            })
            .collect();
    }
    let db = crate::models_dev::current();
    db.providers()
        .filter(|dev| keep(&dev.id))
        .flat_map(|dev| {
            dev.models
                .iter()
                .filter(|m| !m.output_image && !m.deprecated)
                .map(move |m| {
                    let mut input = vec!["text"];
                    if m.vision {
                        input.push("image");
                    }
                    json!({
                        "type": "chat", "provider": dev.id, "id": m.id, "name": m.name,
                        "api": dev.npm.clone().unwrap_or_default(), "input": input,
                        "contextWindow": m.context_window,
                    })
                })
        })
        .collect()
}

pub struct ModelList {
    schema: Tool,
}

pub struct GenerateImages {
    schema: Tool,
}

pub fn create_model_list() -> Arc<dyn AgentTool> {
    Arc::new(ModelList {
        schema: Tool {
            name: LIST.into(),
            description: "List models for run_code's `models` (chat or image).".into(),
            parameters: Schema::new(json!({
                "type": "object",
                "properties": {
                    "type": { "enum": ["chat", "image"] },
                    "provider": { "type": "string" },
                    "available": { "type": "boolean" }
                },
                "required": ["type"]
            })),
            constrained_sampling: None,
        },
    })
}

pub fn create_generate_images() -> Arc<dyn AgentTool> {
    Arc::new(GenerateImages {
        schema: Tool {
            name: GENERATE.into(),
            description: "Generate images for run_code's `models.generateImages`.".into(),
            parameters: Schema::new(json!({
                "type": "object",
                "properties": {
                    "provider": { "type": "string" },
                    "id": { "type": "string" },
                    "context": { "type": "object" },
                    "options": { "type": "object" }
                },
                "required": ["provider", "id", "context"]
            })),
            constrained_sampling: None,
        },
    })
}

#[async_trait]
impl AgentTool for ModelList {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "Models"
    }
    fn declared(&self) -> bool {
        false
    }
    fn prepare_arguments(&self, args: Value) -> Result<Value, AgentError> {
        if evo_agent::tool_program::nested_parent().is_none() {
            return Err(code_only(LIST));
        }
        Ok(args)
    }
    async fn execute(
        &self,
        _: &str,
        params: Value,
        _: CancellationToken,
        _: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let provider = params["provider"].as_str();
        let available = params["available"] == true;
        let list = match params["type"].as_str() {
            Some("image") => image_models(provider, available),
            Some("chat") => chat_models(provider, available),
            _ => return Err(AgentError::Tool("type must be chat or image".into())),
        };
        Ok(AgentToolResult {
            details: Value::Array(list.clone()),
            ..AgentToolResult::text(format!("{} model(s)", list.len()))
        })
    }
}

/// pi's `ImagesResult` for an error before any request.
fn failed(provider: &str, model: &str, message: String) -> AgentToolResult {
    let value = json!({
        "provider": provider, "model": model, "output": [], "stopReason": "error",
        "errorMessage": message,
    });
    AgentToolResult {
        details: value,
        ..AgentToolResult::text(message)
    }
}

#[async_trait]
impl AgentTool for GenerateImages {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "Generate images"
    }
    fn declared(&self) -> bool {
        false
    }
    fn prepare_arguments(&self, args: Value) -> Result<Value, AgentError> {
        if evo_agent::tool_program::nested_parent().is_none() {
            return Err(code_only(GENERATE));
        }
        Ok(args)
    }
    async fn execute(
        &self,
        _: &str,
        params: Value,
        signal: CancellationToken,
        _: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let provider = params["provider"].as_str().unwrap_or_default().to_owned();
        let id = params["id"].as_str().unwrap_or_default().to_owned();
        // pi: options go to the provider; any other key throws.
        let options = params["options"].as_object().cloned().unwrap_or_default();
        if let Some(other) = options
            .keys()
            .find(|k| !matches!(k.as_str(), "aspectRatio" | "size"))
        {
            return Err(AgentError::Tool(format!(
                "generateImages() does not take the option `{other}`; it takes aspectRatio and size"
            )));
        }
        let Some(api) = image_api(&provider) else {
            return Ok(failed(
                &provider,
                &id,
                format!("Evo has no image API for {provider}"),
            ));
        };
        let db = crate::models_dev::current();
        let Some(dev) = db.model(&provider, &id).filter(|m| m.output_image) else {
            return Ok(failed(
                &provider,
                &id,
                format!("{provider}/{id} is not an image model"),
            ));
        };
        let Some(api_key) = key(&provider) else {
            return Ok(failed(
                &provider,
                &id,
                format!("Add a key for {provider} first"),
            ));
        };
        let mut input = Vec::new();
        for part in params["context"]["input"].as_array().into_iter().flatten() {
            match part["type"].as_str() {
                Some("text") => input.push(ImagesInputContent::Text {
                    text: part["text"].as_str().unwrap_or_default().to_owned(),
                }),
                Some("image") => input.push(ImagesInputContent::Image {
                    mime_type: part["mimeType"].as_str().unwrap_or("image/png").to_owned(),
                    data: part["data"].as_str().unwrap_or_default().to_owned(),
                }),
                _ => {}
            }
        }
        let mut output = vec![ImagesOutputModality::Image];
        if dev.output_text {
            output.push(ImagesOutputModality::Text);
        }
        let model = ImagesModel {
            output,
            cost: dev.cost.clone().unwrap_or_default(),
            ..ImagesModel::openrouter(&id)
        };
        let model = ImagesModel { api, ..model };
        let options = ImagesOptions {
            api_key: Some(api_key),
            aspect_ratio: options
                .get("aspectRatio")
                .and_then(Value::as_str)
                .map(str::to_owned),
            size: options
                .get("size")
                .and_then(Value::as_str)
                .map(str::to_owned),
            ..Default::default()
        };
        let result = tokio::select! {
            result = generate_images(model, ImagesContext { input }, options) => result,
            _ = signal.cancelled() => {
                return Err(AgentError::Abort);
            }
        };
        let blocks: Vec<Value> = result
            .output
            .iter()
            .map(|part| match part {
                ImagesOutputContent::Text { text } => json!({ "type": "text", "text": text }),
                ImagesOutputContent::Image { mime_type, data } => {
                    json!({ "type": "image", "data": data, "mimeType": mime_type })
                }
            })
            .collect();
        let images = blocks.iter().filter(|b| b["type"] == "image").count();
        let mut value = json!({
            "provider": provider, "model": result.model, "output": blocks,
            "stopReason": match result.stop_reason {
                ImagesStopReason::Stop => "stop",
                ImagesStopReason::Error => "error",
                ImagesStopReason::Aborted => "aborted",
            },
        });
        if let Some(usage) = &result.usage {
            value["usage"] = usage_json(usage);
        }
        if let Some(id) = &result.response_id {
            value["responseId"] = json!(id);
        }
        if let Some(message) = &result.error_message {
            value["errorMessage"] = json!(message);
        }
        let summary = match &result.error_message {
            Some(message) => message.clone(),
            None => format!("{images} image(s)"),
        };
        Ok(AgentToolResult {
            details: value,
            usage: result.usage,
            ..AgentToolResult::text(summary)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // FR-32: the tools are not declared, and a direct call fails.
    #[test]
    fn model_tools_are_code_only() {
        for tool in [create_model_list(), create_generate_images()] {
            assert!(!tool.declared());
            let error = tool.prepare_arguments(json!({})).unwrap_err();
            assert!(
                error
                    .to_string()
                    .ends_with("can only be called from run_code"),
                "{error}"
            );
        }
    }

    // FR-32: image models come from models.dev, only on providers with an
    // image API; chat models leave image models out.
    #[test]
    fn image_models_are_listed_from_models_dev() {
        let db = evo_runtime::models_dev::ModelsDev::parse(
            &json!({
                "openrouter": { "id": "openrouter", "models": {
                    "vendor/painter": { "id": "vendor/painter", "name": "Painter",
                        "modalities": { "input": ["text", "image"], "output": ["image", "text"] } },
                    "vendor/chat": { "id": "vendor/chat", "name": "Chat" }
                } },
                "openai": { "id": "openai", "models": {
                    "gpt-image": { "id": "gpt-image", "modalities": { "output": ["image"] } }
                } }
            })
            .to_string(),
        )
        .unwrap();
        let images = image_models_in(&db, None, false);
        assert_eq!(
            images,
            [
                json!({ "type": "image", "provider": "openrouter", "id": "vendor/painter", "name": "Painter",
                "api": "openrouter-images", "input": ["text", "image"] })
            ]
        );
        assert!(image_models_in(&db, Some("openai"), false).is_empty());
    }

    // FR-32: an unknown option throws; a model that is not an image model, or
    // a provider without an image API, is an error result.
    #[tokio::test]
    async fn bad_calls_are_errors_or_error_results() {
        let tool = create_generate_images();
        let run = |params: Value| {
            let tool = tool.clone();
            async move {
                tool.execute("c", params, CancellationToken::new(), Arc::new(|_| {}))
                    .await
            }
        };
        let thrown = run(json!({ "provider": "openrouter", "id": "x", "context": { "input": [] }, "options": { "quality": "hd" } })).await;
        assert!(thrown
            .unwrap_err()
            .to_string()
            .contains("does not take the option `quality`"));
        let no_api = run(json!({ "provider": "openai", "id": "x", "context": { "input": [] } }))
            .await
            .unwrap();
        assert_eq!(no_api.details["stopReason"], "error");
        assert_eq!(
            no_api.details["errorMessage"],
            "Evo has no image API for openai"
        );
        let not_image = run(
            json!({ "provider": "openrouter", "id": "no-such-model", "context": { "input": [] } }),
        )
        .await
        .unwrap();
        assert_eq!(
            not_image.details["errorMessage"],
            "openrouter/no-such-model is not an image model"
        );
    }
}
