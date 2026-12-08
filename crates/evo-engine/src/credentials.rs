//! CLI adapter for the shared provider-scoped credential resolver.
use crate::config::AuthStore;
use evo_extensions::ProviderManifest;

pub(crate) fn statuses(
    models: &crate::config::ModelsConfig,
    store: &AuthStore,
    manifests: &[ProviderManifest],
) -> std::collections::BTreeMap<String, evo_runtime::credentials::AuthState> {
    let mut providers = evo_runtime::ProviderRegistry::default();
    for manifest in manifests {
        providers.declare(crate::provider::declaration(manifest));
    }
    evo_runtime::RuntimeConfig {
        models: models.clone(),
        credentials: store.clone(),
        ..Default::default()
    }
    .auth_states(&providers, &crate::provider::CliValues)
}
