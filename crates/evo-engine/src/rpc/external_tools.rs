//! Native-owned external tool execution; no backend protocol lives here.
use super::{
    client_requests::{ClientRequestBroker, MAX_TIMEOUT_MS},
    writer::RpcWriter,
};
use async_trait::async_trait;
use evo_agent::{
    error::AgentError,
    types::{AgentToolResult, TextContentOrImage},
};
use evo_ai::types::Content;
use evo_harness::agent_harness::AgentLane;
use evo_tools::tools::external::ExternalToolBackend;
use serde_json::{json, Value};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

/// What the parent session brings to a nested session's role, read when a
/// `start_session` call is made (docs/features/session-roles-and-mail/spec.md, FR-1).
pub(crate) type RoleSource = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<crate::session_roles::Parent, String>> + Send>>
        + Send
        + Sync,
>;

pub(crate) struct ExternalTools {
    pub broker: ClientRequestBroker,
    /// Resolves `start_session` roles; `None`: calls keep no `role`.
    roles: std::sync::Mutex<Option<RoleSource>>,
    writer: std::sync::Mutex<Option<RpcWriter>>,
    stop: CancellationToken,
    // The RPC owner retains the strong lane; registry -> backend must not cycle.
    lane: Option<Weak<dyn AgentLane>>,
}
impl ExternalTools {
    pub fn new(writer: RpcWriter, lane: Weak<dyn AgentLane>) -> Arc<Self> {
        Self::with_lane(writer, Some(lane))
    }
    /// One request to the host as it is, and its raw result (`{content,
    /// structuredContent?, isError?}`): for the engine's own calls (a
    /// channel's coordinator), which no model makes.
    pub(crate) async fn request_raw(
        &self,
        name: &str,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<Value, AgentError> {
        let writer = self
            .writer
            .lock()
            .unwrap()
            .clone()
            .ok_or(AgentError::Abort)?;
        let request = self.broker.register().map_err(AgentError::Tool)?;
        let mut close = CloseRequest {
            writer: writer.clone(),
            id: request.id.clone(),
            closed: false,
        };
        let event = json!({"type":"external_tool_request", "requestId":request.id, "toolName":name, "arguments":arguments});
        if event.to_string().len() + 1 > super::protocol::MAX_FRAME_BYTES {
            close.close();
            if writer.failure().is_cancelled() {
                self.abort_foreground().await;
            }
            return Err(AgentError::Validation(
                "external arguments exceed frame limit".into(),
            ));
        }
        let failure = writer.failure();
        let operation = async {
            if writer.write_bounded(&event).await.is_err() {
                // Signal the ROOT, not the tool's child token, before this
                // operation drops its captured request or returns to the loop.
                self.abort_foreground().await;
                return Err(AgentError::Abort);
            }
            request
                .wait(Duration::from_millis(MAX_TIMEOUT_MS), &cancel)
                .await
                .map_err(AgentError::Tool)
        };
        // Keep the losing operation alive until the failure branch has awaited
        // root cancellation; select's temporary futures otherwise drop too soon.
        // Its deadline is the request's own: the write is bounded, and the
        // wait pauses while the client asks the person (FR-9 of
        // docs/features/shell-hosted-engines/spec.md).
        tokio::pin!(operation);
        let raw = tokio::select! {
            biased;
            _ = self.stop.cancelled() => Err(AgentError::Abort),
            _ = cancel.cancelled() => Err(AgentError::Abort),
            _ = failure.cancelled() => {
                self.abort_foreground().await;
                Err(AgentError::Abort)
            },
            result = &mut operation => result,
        };
        // Closing a successful or failed request can itself overflow stdout.
        // Do it explicitly before returning; Drop is cancellation-only fallback.
        close.close();
        if failure.is_cancelled() {
            self.abort_foreground().await;
            return Err(AgentError::Abort);
        }
        raw
    }
    #[cfg(test)]
    pub fn detached(writer: RpcWriter) -> Arc<Self> {
        Self::with_lane(writer, None)
    }
    fn with_lane(writer: RpcWriter, lane: Option<Weak<dyn AgentLane>>) -> Arc<Self> {
        Arc::new(Self {
            broker: ClientRequestBroker::default(),
            roles: std::sync::Mutex::new(None),
            writer: std::sync::Mutex::new(Some(writer)),
            stop: CancellationToken::new(),
            lane,
        })
    }
    async fn abort_foreground(&self) {
        if let Some(lane) = self.lane.as_ref().and_then(Weak::upgrade) {
            let _ = lane.abort().await;
        }
    }
    pub fn abort(&self) {
        self.broker.cancel_all();
    }
    /// Resolve `start_session` roles with what `source` says of the parent.
    pub fn set_role_source(&self, source: RoleSource) {
        *self.roles.lock().unwrap() = Some(source);
    }
    /// A `start_session` call's arguments with its role resolved here, so the
    /// hub never takes a role the model wrote (FR-1, FR-4).
    async fn resolve_role(&self, arguments: Value) -> Result<Value, AgentError> {
        let source = self.roles.lock().unwrap().clone();
        let Some(source) = source else {
            let mut arguments = arguments;
            if let Some(object) = arguments.as_object_mut() {
                object.remove("role");
            }
            return Ok(arguments);
        };
        let parent = source().await.map_err(AgentError::Tool)?;
        let types = crate::agents::load(&parent.cwd);
        crate::session_roles::enrich(arguments, &parent, &types).map_err(AgentError::Validation)
    }
    pub fn shutdown(&self) {
        self.stop.cancel();
        self.abort();
        // Registry entries can outlive RPC. They must not keep its writer open.
        self.writer.lock().unwrap().take();
    }
    /// `external_tool_waiting`: the client is (or is no longer) asking the
    /// person about request `requestId`, so its deadline pauses (or starts
    /// again). `false`: no such pending request.
    pub fn waiting(&self, message: &Value) -> Result<bool, String> {
        let id = message
            .get("requestId")
            .and_then(Value::as_str)
            .ok_or("external_tool_waiting requires requestId")?;
        let waiting = message
            .get("waiting")
            .and_then(Value::as_bool)
            .ok_or("external_tool_waiting requires waiting: true or false")?;
        Ok(self.broker.set_waiting(id, waiting))
    }

    pub fn respond(&self, message: &Value) -> Result<bool, String> {
        let id = message
            .get("requestId")
            .and_then(Value::as_str)
            .ok_or("external_tool_response requires requestId")?;
        if message
            .get("cancelled")
            .is_some_and(|value| value != &Value::Bool(true))
        {
            return Err("cancelled must be true when present".into());
        }
        let forms = usize::from(message.get("result").is_some())
            + usize::from(message.get("error").is_some())
            + usize::from(message.get("cancelled") == Some(&Value::Bool(true)));
        if forms != 1 {
            return Err(
                "external_tool_response requires exactly one result, error, or cancelled:true"
                    .into(),
            );
        }
        let reply = if message.get("cancelled") == Some(&Value::Bool(true)) {
            Err("external tool cancelled".into())
        } else if let Some(error) = message.get("error") {
            Err(error
                .as_str()
                .ok_or("external error must be a string")?
                .to_owned())
        } else {
            let result = message["result"].clone();
            validate_result(&result).map_err(|e| e.to_string())?;
            Ok(result)
        };
        Ok(self.broker.resolve(id, reply))
    }
}

// Preserve the complete unmodified result alongside its model-facing native
// content. Unknown backend metadata is never truncated or converted to text.
fn validate_result(raw: &Value) -> Result<(), AgentError> {
    if raw.get("isError").is_some_and(|value| !value.is_boolean()) {
        return Err(AgentError::Validation(
            "external result isError must be boolean".into(),
        ));
    }
    if raw
        .get("structuredContent")
        .is_some_and(|value| !value.is_object())
    {
        return Err(AgentError::Validation(
            "external result structuredContent must be an object".into(),
        ));
    }
    decode_content(raw).map(|_| ())
}

fn decode_content(raw: &Value) -> Result<Vec<TextContentOrImage>, AgentError> {
    let blocks = raw
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| AgentError::Validation("external result requires a content array".into()))?;
    let mut content = Vec::with_capacity(blocks.len());
    for block in blocks {
        let parsed: Content = serde_json::from_value(block.clone())
            .map_err(|e| AgentError::Validation(e.to_string()))?;
        content.push(match parsed {
            Content::Text(mut t) => {
                // Signatures and annotations are controller metadata, not
                // provider authority. Keep them only in the raw details.
                t.text_signature = None;
                TextContentOrImage::Text(t)
            }
            Content::Image(i) => {
                use base64::Engine;
                if !i.mime_type.starts_with("image/")
                    || i.mime_type.len() <= 6
                    || base64::engine::general_purpose::STANDARD
                        .decode(&*i.data)
                        .is_err()
                {
                    return Err(AgentError::Validation(
                        "external image requires image MIME type and base64 data".into(),
                    ));
                }
                TextContentOrImage::Image(i)
            }
            _ => {
                return Err(AgentError::Validation(
                    "external tool content must be native text or image blocks".into(),
                ));
            }
        });
    }
    Ok(content)
}

fn decode_result(raw: Value) -> Result<AgentToolResult, AgentError> {
    validate_result(&raw)?;
    let mut content = decode_content(&raw)?;
    if let Some(structured) = raw.get("structuredContent") {
        // Details do not reach providers. Project only the explicit structured
        // result, never backend metadata, and avoid repeating equivalent JSON.
        let represented = content.iter().any(|block| match block {
            TextContentOrImage::Text(text) => {
                serde_json::from_str::<Value>(&text.text).is_ok_and(|value| value == *structured)
            }
            _ => false,
        });
        if !represented {
            content.push(TextContentOrImage::text(structured.to_string()));
        }
    }
    if raw.get("isError") == Some(&Value::Bool(true)) {
        // A failed call: the model reads the backend's own words, as it reads
        // a successful result's, not a JSON dump of the reply. The details
        // keep the explicit result only; unknown raw metadata stays out.
        let mut kept = json!({ "content": raw["content"], "isError": true });
        if let Some(structured) = raw.get("structuredContent") {
            kept["structuredContent"] = structured.clone();
        }
        return Err(AgentError::StructuredTool(Box::new(AgentToolResult {
            content,
            details: json!({ "externalToolResult": kept }),
            ..Default::default()
        })));
    }
    Ok(AgentToolResult {
        content,
        details: json!({"externalToolResult":raw}),
        ..Default::default()
    })
}

#[async_trait]
impl ExternalToolBackend for ExternalTools {
    async fn execute(
        &self,
        name: &str,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<AgentToolResult, AgentError> {
        if cancel.is_cancelled() || self.stop.is_cancelled() {
            return Err(AgentError::Abort);
        }
        // Child requests have no trusted session routing in the external bridge.
        // Host task-local provenance, never caller arguments, controls this gate.
        // Fail before allocating a request or emitting any external event.
        // The keelgate build has no such tools of the session itself, only those
        // of the client's MCP servers, which answer a subagent as anybody.
        if cfg!(feature = "full") && evo_agent::tool_execution_scope::is_child_execution() {
            return Err(AgentError::Tool(
                "external tools are unsupported in child agents: the external bridge does not support child-session routing".into(),
            ));
        }
        let arguments = if name == "start_session" {
            self.resolve_role(arguments).await?
        } else {
            arguments
        };
        decode_result(self.request_raw(name, arguments, cancel).await?)
    }
}
struct CloseRequest {
    writer: RpcWriter,
    id: String,
    closed: bool,
}
impl CloseRequest {
    fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            let event = json!({"type":"external_tool_request_closed", "requestId":self.id});
            self.writer.try_write_line(&event);
        }
    }
}
impl Drop for CloseRequest {
    fn drop(&mut self) {
        // Best effort for externally cancelled futures. Normal exits close
        // explicitly and await foreground abort on authoritative queue failure.
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_result_is_preserved_and_unsupported_content_rejected() {
        let raw = json!({"content":[{"type":"text","text":"a","annotations":{"x":1}},{"type":"image","data":"AA==","mimeType":"image/png"}],"structuredContent":{"x":2}});
        let result = decode_result(raw.clone()).unwrap();
        assert_eq!(result.content.len(), 3);
        assert_eq!(result.content[2], TextContentOrImage::text(r#"{"x":2}"#));
        assert_eq!(result.details["externalToolResult"], raw);
        assert!(decode_result(json!({"content":[{"type":"resource"}]})).is_err());
    }

    // docs/features/session-roles-and-mail/spec.md (FR-1, FR-4, NFR-2).
    #[tokio::test]
    async fn start_session_calls_carry_only_a_role_this_engine_resolved() {
        let (writer, _task, _) =
            crate::rpc::writer::start_rpc_writer(std::io::sink(), Default::default());
        let tools = ExternalTools::detached(writer);
        let forged = json!({"title": "T", "prompt": "P", "role": {"access": "full"}});
        // Without a source of roles a written role is dropped.
        let out = tools.resolve_role(forged.clone()).await.unwrap();
        assert!(out.get("role").is_none(), "{out}");
        let dir = tempfile::tempdir().unwrap();
        let agents = dir.path().join(".evo").join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("reviewer.md"),
            "---
name: reviewer
description: Reviews
access: read-only
---
Review only.
",
        )
        .unwrap();
        let cwd = dir.path().to_path_buf();
        tools.set_role_source(Arc::new(move || {
            let cwd = cwd.clone();
            Box::pin(async move {
                Ok(crate::session_roles::Parent {
                    cwd,
                    ..Default::default()
                })
            })
        }));
        let out = tools.resolve_role(forged).await.unwrap();
        assert!(out.get("role").is_none(), "no role asked: none sent");
        let out = tools
            .resolve_role(json!({"title": "T", "prompt": "P", "agentType": "reviewer", "role": {"access": "full"}}))
            .await
            .unwrap();
        assert_eq!(out["role"]["name"], "reviewer");
        assert_eq!(
            out["role"]["access"], "read-only",
            "the model's role was replaced"
        );
        let error = tools
            .resolve_role(json!({"agentType": "nobody"}))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("unknown agent type"), "{error}");
    }

    include!("external_tools_result_tests.rs");
    include!("external_tools_broker_tests.rs");
    #[cfg(feature = "full")]
    include!("external_tools_child_tests.rs");
    include!("external_tools_failure_ordering_tests.rs");
}
