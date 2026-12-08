
use super::*;

/// A `StopRound` issued after the run is admitted but before the loop starts
/// must survive to the first turn boundary.
///
/// Admission makes the run visible (`active_run` is set), so a caller that
/// observes "this lane is busy" may legitimately issue `StopRound` for it.
/// The idle-request reset therefore has to happen while the run is still
/// invisible — inside `acquire_run_locked`, under `message_writes` — not
/// after admission, where it would erase exactly that request and cost an
/// extra provider call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_round_issued_between_admission_and_the_loop_is_honored() {
    // A tool call needs a second turn, so a lost request shows up as a
    // second provider call rather than as timing noise.
    let script = evo_ai::providers::faux::FauxScript::new()
        .with_tool_call("bash", serde_json::json!({ "command": "true" }));
    script.append_responses(vec![evo_ai::providers::faux::FauxStep::text("second turn")]);
    let provider = evo_ai::providers::faux::FauxProvider::new(script);
    let harness = AgentHarness::create(AgentHarnessOptions {
        model: provider.default_model().clone(),
        models: vec![provider.clone()],
        ..Default::default()
    })
    .await
    .unwrap();

    // Walk the production admission path by hand, then issue the request in
    // the gap before the loop runs.
    let admission = harness.acquire_run(OperationKind::Run).await.unwrap();
    harness.request_stop_round();
    let _ = harness
        .run_core_with_admission(Vec::new(), false, admission, None)
        .await;

    assert_eq!(
        provider
            .state()
            .call_count
            .load(std::sync::atomic::Ordering::SeqCst),
        1,
        "a StopRound issued in the admission window must stop before another turn"
    );
}
