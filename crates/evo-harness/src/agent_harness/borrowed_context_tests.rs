
use super::*;
use std::sync::Mutex;

struct Probe(Arc<Mutex<(usize, Option<String>)>>);
#[async_trait::async_trait]
impl evo_ai::Provider for Probe {
    fn id(&self) -> &str {
        "probe"
    }
    fn models(&self) -> &[Model] {
        &[]
    }
    async fn stream_simple(
        &self,
        model: &Model,
        context: &evo_ai::Context,
        _: &evo_ai::SimpleStreamOptions,
    ) -> evo_ai::AssistantMessageEventStream {
        *self.0.lock().unwrap() = (
            context.messages.as_ptr() as usize,
            context.system_prompt.clone(),
        );
        let (mut producer, stream) = evo_ai::event_stream::create_assistant_message_event_stream();
        producer
            .push(evo_ai::AssistantMessageEvent::Done {
                reason: evo_ai::DoneReason::Stop,
                message: AssistantMessage::empty(model.api.clone(), "probe", "m", 0),
            })
            .await;
        stream
    }
}
struct Hook(u8);
impl evo_ai::ProviderHooks for Hook {
    fn transform_context(&self, _: &Model, _: &evo_ai::Context) -> Option<evo_ai::ContextPatch> {
        match self.0 {
            0 => None,
            1 => Some(Default::default()),
            _ => Some(evo_ai::ContextPatch {
                system_prompt: Some("patched".into()),
            }),
        }
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn observational_hooks_borrow_history_and_mutating_hooks_are_isolated() {
    for hook in [None, Some(0), Some(1), Some(2)] {
        let observed = Arc::new(Mutex::new((0, None)));
        let provider = Arc::new(Probe(Arc::clone(&observed)));
        let stream_fn = AgentHarness::build_stream_fn(
            vec![provider],
            hook.map(|kind| Arc::new(Hook(kind)) as Arc<dyn evo_ai::ProviderHooks>),
            Default::default(),
            Default::default(),
            None,
        )
        .unwrap();
        let mut context =
            evo_ai::Context::new(vec![
                evo_ai::UserMessage::new("history".repeat(4096), 0).into()
            ]);
        context.system_prompt = Some("original".into());
        let model = Model::new("m", "M", evo_ai::Api::Faux, "probe", "http://localhost");
        stream_fn(&model, &context, &Default::default())
            .result()
            .await
            .unwrap();
        let (pointer, prompt) = observed.lock().unwrap().clone();
        if hook == Some(2) {
            assert_ne!(pointer, context.messages.as_ptr() as usize);
            assert_eq!(prompt.as_deref(), Some("patched"));
        } else {
            assert_eq!(pointer, context.messages.as_ptr() as usize);
            assert_eq!(prompt.as_deref(), Some("original"));
        }
        assert_eq!(context.system_prompt.as_deref(), Some("original"));
    }
}
