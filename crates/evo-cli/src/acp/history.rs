//! The messages of an earlier session as updates, for `session/load`
//! (spec FR-13).

use agent_client_protocol::v1::schema::{ContentBlock, ContentChunk, ImageContent, SessionUpdate};
use serde_json::{json, Value};

use super::translate::Translator;

/// `messages` as the client would have seen them. `translator` must be a new
/// one: a call that never ended stays open in it.
pub fn updates(messages: &[Value], mut translator: Translator) -> Vec<SessionUpdate> {
    let mut updates = Vec::new();
    for message in messages {
        match message["role"].as_str().unwrap_or_default() {
            "user" => updates.extend(
                blocks(&message["content"])
                    .iter()
                    .filter_map(block)
                    .map(|block| SessionUpdate::UserMessageChunk(ContentChunk::new(block))),
            ),
            "assistant" => {
                for part in blocks(&message["content"]) {
                    updates.extend(translator.updates(&match part["type"].as_str() {
                        Some("text") => json!({ "type": "message_update",
                            "eventType": "text_delta", "delta": part["text"] }),
                        Some("thinking") => json!({ "type": "message_update",
                            "eventType": "thinking_delta", "delta": part["thinking"] }),
                        Some("toolCall") => json!({ "type": "tool_execution_start",
                            "toolCallId": part["id"], "toolName": part["name"],
                            "args": part["arguments"] }),
                        _ => continue,
                    }));
                }
            }
            "toolResult" => updates.extend(translator.updates(&json!({
                "type": "tool_execution_end",
                "toolCallId": message["toolCallId"], "toolName": message["toolName"],
                "isError": message["isError"],
                "result": { "content": message["content"], "details": message["details"] },
            }))),
            _ => {}
        }
    }
    updates
}

/// A message's content; a plain text is one block.
fn blocks(content: &Value) -> Vec<Value> {
    match content {
        Value::String(text) => vec![json!({ "type": "text", "text": text })],
        Value::Array(blocks) => blocks.clone(),
        _ => Vec::new(),
    }
}

fn block(block: &Value) -> Option<ContentBlock> {
    match block["type"].as_str()? {
        "text" => Some(ContentBlock::from(block["text"].as_str()?)),
        "image" => Some(ContentBlock::Image(ImageContent::new(
            block["data"].as_str()?,
            block["mimeType"].as_str()?,
        ))),
        _ => None,
    }
}
