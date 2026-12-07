use crate::ResolvedModel;

/// Full routing identity; display labels are never parsed to identify a model.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ModelIdentity {
    pub provider: String,
    pub api: evo_ai::Api,
    pub model: String,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    pub identity: ModelIdentity,
    pub requested_thinking: evo_ai::ThinkingLevel,
    /// Model-supported preference. Hosts pass this level into stream options;
    /// the provider maps it to its protocol's controls. Non-reasoning models use Off.
    pub effective_thinking: evo_ai::ThinkingLevel,
}

impl ResolvedModel {
    pub fn selection(&self) -> ModelSelection {
        ModelSelection {
            identity: ModelIdentity {
                provider: self.model.provider.clone(),
                api: self.model.api.clone(),
                model: self.model.id.clone(),
            },
            requested_thinking: self.thinking_level,
            effective_thinking: if self.model.reasoning {
                self.model.clamp_thinking_level(self.thinking_level)
            } else {
                evo_ai::ThinkingLevel::Off
            },
        }
    }
}
