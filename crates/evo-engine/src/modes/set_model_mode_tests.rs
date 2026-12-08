use super::with_requested_mode;
use serde_json::json;

fn model() -> evo_ai::Model {
    let mut model = evo_ai::Model::new(
        "m",
        "M",
        evo_ai::Api::OpenaiResponses,
        "openai",
        "https://api.openai.com/v1",
    );
    model.modes = vec![evo_ai::model::ModelMode {
        name: "fast".into(),
        body: json!({"service_tier": "priority"})
            .as_object()
            .cloned()
            .unwrap(),
        headers: Default::default(),
        cost: None,
    }];
    model
}

#[test]
fn set_model_mode_applies_refuses_and_resets() {
    let fast = with_requested_mode(model(), &json!({"modelId": "m", "mode": "fast"})).unwrap();
    assert_eq!(fast.mode.as_deref(), Some("fast"));
    assert_eq!(
        fast.sampling_params.as_ref().unwrap()["service_tier"],
        "priority"
    );
    let error = with_requested_mode(model(), &json!({"modelId": "m", "mode": "slow"})).unwrap_err();
    assert!(error.contains("unknown mode"), "{error}");
    // No mode (a model switch from the picker) is Standard.
    let standard = with_requested_mode(model(), &json!({"modelId": "m"})).unwrap();
    assert!(standard.mode.is_none() && standard.sampling_params.is_none());
    let descriptor = crate::rpc::protocol::model_descriptor(&fast);
    assert_eq!(descriptor["mode"], "fast");
    assert_eq!(
        descriptor["modes"],
        json!([{"name": "fast", "priced": false}])
    );
}
