//! The provider says that the conversation no longer fits the model
//! (docs/features/auto-compact-threshold/spec.md, FR-8). It is the only sign there is when the
//! model's window is not known, or is smaller than said.

use evo_ai::types::{AssistantMessage, StopReason};

/// How providers say it, in lower case. Each API has words of its own and
/// gateways pass them on inside an error of theirs, so the whole text is
/// searched.
const SAID: &[&str] = &[
    // OpenAI Chat Completions, and the many servers that copy it.
    "context_length_exceeded",
    "maximum context length",
    "reduce the length of the messages",
    // OpenAI Responses.
    "exceeds the context window",
    // Anthropic Messages, and Bedrock's.
    "prompt is too long",
    "input is too long",
    "exceed context limit",
    // Google.
    "exceeds the maximum number of tokens allowed",
    // Gateways.
    "context_window_exceeded",
    "contextwindowexceeded",
    "context window exceeded",
    "context length exceeded",
    // Others behind an OpenAI-like API: llama.cpp, LM Studio, xAI, Moonshot,
    // MiniMax.
    "exceeds the available context size",
    "greater than the context length",
    "maximum prompt length",
    "exceeded model token limit",
    "context window exceeds limit",
];

pub fn is_context_overflow_text(error: &str) -> bool {
    let error = error.to_lowercase();
    SAID.iter().any(|said| error.contains(said))
}

/// Whether `message` is the provider's refusal of a too long conversation.
pub fn is_context_overflow(message: &AssistantMessage) -> bool {
    message.stop_reason == StopReason::Error
        && message
            .error_message
            .as_deref()
            .is_some_and(is_context_overflow_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_api_and_a_gateway_around_it_is_understood() {
        for error in [
            // Chat Completions
            r#"http error 400: {"error":{"message":"This model's maximum context length is 128000 tokens. However, your messages resulted in 130021 tokens. Please reduce the length of the messages.","type":"invalid_request_error","param":"messages","code":"context_length_exceeded"}}"#,
            // Responses
            r#"http error 400: {"error":{"message":"Your input exceeds the context window of this model. Please adjust your input and try again.","type":"invalid_request_error","param":"input"}}"#,
            // Messages
            r#"http error 400: {"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 205000 tokens > 200000 maximum"}}"#,
            "http error 400: input length and `max_tokens` exceed context limit: 188240 + 21333 > 200000",
            // Gateways
            r#"http error 502: {"error":{"code":"PROVIDER_ERROR","message":"openai: status 400: {\"error\":{\"message\":\"This model's maximum context length is 128000 tokens.\"}}"}}"#,
            r#"http error 413: {"error":{"code":"CONTEXT_WINDOW_EXCEEDED","message":"too large"}}"#,
            r#"http error 503: {"code":"provider_error","message":"no","details":{"error_code":"CONTEXT_WINDOW_EXCEEDED"}}"#,
            "The input token count (1200000) exceeds the maximum number of tokens allowed (1048575).",
        ] {
            assert!(is_context_overflow_text(error), "{error}");
        }
    }

    #[test]
    fn other_errors_are_not_taken_for_it() {
        for error in [
            "http error 429: Too many tokens per minute, please wait",
            "http error 429: Request too large for m on tokens per min (TPM): Limit 30000",
            "http error 403: budget exceeded: the run's limit is 2 USD",
            "http error 413: Request Entity Too Large",
            "http error 400: max_tokens is too large",
            "http error 500: internal error",
        ] {
            assert!(!is_context_overflow_text(error), "{error}");
        }
    }
}
