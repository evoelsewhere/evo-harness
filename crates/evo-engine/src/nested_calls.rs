//! The calls of a `run_code` program as events of their own, for the client of the
//! keelgate build (docs/features/keelgate-build/spec.md, FR-18): whoever reads a
//! run sees what was done, not only the program that did it. The app shows them
//! from the result of `run_code` instead, and gets none of these.
//!
//! They go the way of the agent's other events, so they come after the start of
//! their `run_code` and before its end. That way drops the oldest events of a
//! client that is slow, and a program makes calls faster than a model. So a call
//! waits until the client has read most of what came before it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use evo_agent::events::{AgentEmitter, AgentEvent};
use evo_agent::tool_program_observation::{
    ToolProgramChild, ToolProgramObservation, ToolProgramObserver,
};
use evo_agent::types::AgentToolResult;
use futures::future::BoxFuture;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// Events the client has not read yet, past which a call waits. Well below the
/// size of the channels (256 and 1024).
const MAX_UNREAD: usize = 64;

/// Where the events go, and how many of them are unread.
#[derive(Clone)]
pub struct Sink {
    pub emit: Arc<dyn Fn(AgentEvent) + Send + Sync>,
    pub unread: Arc<dyn Fn() -> usize + Send + Sync>,
}

impl Sink {
    pub fn observer(&self) -> Arc<dyn ToolProgramObserver> {
        Arc::new(Observer(self.clone()))
    }

    async fn room(&self, signal: &CancellationToken) {
        while (self.unread)() >= MAX_UNREAD && !signal.is_cancelled() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// The session's emitter, with the calls of its programs.
pub struct WithNestedCalls {
    inner: Arc<dyn AgentEmitter>,
    sink: Sink,
}

impl WithNestedCalls {
    pub fn new(inner: Arc<dyn AgentEmitter>, unread: Arc<dyn Fn() -> usize + Send + Sync>) -> Self {
        let to = inner.clone();
        let emit = Arc::new(move |event| to.try_emit(event));
        Self {
            inner,
            sink: Sink { emit, unread },
        }
    }
}

impl AgentEmitter for WithNestedCalls {
    fn tool_program_observer(&self) -> Option<Arc<dyn ToolProgramObserver>> {
        Some(self.sink.observer())
    }

    fn emit(&self, event: AgentEvent) -> BoxFuture<'static, ()> {
        self.inner.emit(event)
    }

    fn emit_injected(&self, event: AgentEvent) -> BoxFuture<'static, ()> {
        self.inner.emit_injected(event)
    }

    fn try_emit(&self, event: AgentEvent) {
        self.inner.try_emit(event);
    }
}

struct Observer(Sink);

impl ToolProgramObserver for Observer {
    fn begin<'a>(
        &'a self,
        child: ToolProgramChild,
        arguments: &'a Value,
        signal: CancellationToken,
    ) -> BoxFuture<'a, Result<Arc<dyn ToolProgramObservation>, String>> {
        Box::pin(async move {
            self.0.room(&signal).await;
            let call = Call {
                // Request ids start again with each engine, call ids do not.
                id: format!("{}/{}", child.parent_id, child.request_id),
                parent: child.parent_id,
                tool: child.name,
                args: arguments.clone(),
                sink: self.0.clone(),
                signal,
                ended: AtomicBool::new(false),
            };
            call.tell(AgentEvent::ToolExecutionStart {
                tool_call_id: call.id.clone(),
                tool_name: call.tool.clone(),
                args: call.args.clone(),
            });
            Ok(Arc::new(call) as Arc<dyn ToolProgramObservation>)
        })
    }
}

struct Call {
    id: String,
    parent: String,
    tool: String,
    args: Value,
    sink: Sink,
    signal: CancellationToken,
    ended: AtomicBool,
}

impl Call {
    fn tell(&self, event: AgentEvent) {
        (self.sink.emit)(AgentEvent::ToolProgramCall {
            parent_id: self.parent.clone(),
            event: Box::new(event),
        });
    }

    fn end(&self, result: AgentToolResult, is_error: bool) {
        if !self.ended.swap(true, Ordering::SeqCst) {
            self.tell(AgentEvent::ToolExecutionEnd {
                tool_call_id: self.id.clone(),
                tool_name: self.tool.clone(),
                result,
                is_error,
            });
        }
    }
}

impl ToolProgramObservation for Call {
    fn id(&self) -> &str {
        &self.id
    }

    /// The client only needs to know that it runs, and knows since [`Self::prepared`].
    fn update(&self, _partial: Arc<AgentToolResult>) -> Result<(), String> {
        Ok(())
    }

    fn prepared<'a>(&'a self, _arguments: &'a Value) -> BoxFuture<'a, Result<(), String>> {
        self.tell(AgentEvent::ToolExecutionUpdate {
            tool_call_id: self.id.clone(),
            tool_name: self.tool.clone(),
            args: self.args.clone(),
            partial_result: Arc::default(),
        });
        Box::pin(async { Ok(()) })
    }

    fn finish<'a>(
        &'a self,
        result: &'a AgentToolResult,
        is_error: bool,
        _cancelled: bool,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.sink.room(&self.signal).await;
            self.end(result.clone(), is_error);
            Ok(())
        })
    }

    /// Every call that was told of has an end, also one that was cut short.
    fn close<'a>(&'a self, reason: Option<&'a str>) -> BoxFuture<'a, Result<(), String>> {
        let reason = reason.unwrap_or("The call did not finish.");
        self.end(AgentToolResult::text(reason), true);
        Box::pin(async { Ok(()) })
    }
}
