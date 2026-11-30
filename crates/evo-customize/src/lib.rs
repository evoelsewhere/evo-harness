//! Built-in connectors: services Evo connects to itself, in native Rust,
//! one module each, plug and play (ADR 0030). The desktop shell and the UI
//! know only [`builtin::BuiltIn`] and [`all`]: they list every connector's
//! card in Browse apps, show its page from its [`builtin::Status`], list its
//! tools through the connector pool as a local app server, gate every call
//! (permissions, a mate's grants, the person's approval, local files) and
//! then call it with the chat's folder.
//!
//! This crate knows nothing of Tauri, chats or mates and runs no process.
//!
//! Adding a connector: a module that implements [`builtin::BuiltIn`], its
//! card in [`cards`] and its constructor in [`all`].
//!
//! * [`microsoft365`]: Microsoft 365 through Microsoft Graph
//!   (docs/features/microsoft-365/spec.md).

pub mod builtin;
pub mod microsoft365;

use std::sync::Arc;

pub use builtin::{BuiltIn, CallCtx, CallError, Card, Host};

/// Every built-in connector's card, for Browse apps (no sign-in needed).
pub fn cards() -> Vec<Card> {
    vec![microsoft365::card()]
}

/// Every built-in connector, set up for the app.
pub fn all(host: &Host) -> Vec<Arc<dyn BuiltIn>> {
    vec![Arc::new(microsoft365::Microsoft365::new(host.clone()))]
}

/// Whether `id` names a built-in connector (its app server is `app:<id>`).
pub fn is_builtin(id: &str) -> bool {
    cards().iter().any(|c| c.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Memory(Mutex<std::collections::HashMap<String, serde_json::Value>>);
    impl builtin::Settings for Memory {
        fn get(&self, key: &str) -> Option<serde_json::Value> {
            self.0.lock().unwrap().get(key).cloned()
        }
        fn set(&self, key: &str, value: serde_json::Value) {
            self.0.lock().unwrap().insert(key.into(), value);
        }
    }

    #[tokio::test]
    async fn every_connector_has_its_card_and_starts_disconnected() {
        let host = Host {
            keys: Arc::new(evo_vault::MemoryKeys::default()),
            dir: std::env::temp_dir().join("evo-customize-test"),
            settings: Arc::new(Memory::default()),
            suffix: Some("test".into()),
            on_change: Arc::new(|_, _| {}),
        };
        let all = all(&host);
        let cards = cards();
        assert_eq!(all.len(), cards.len());
        for (connector, card) in all.iter().zip(&cards) {
            assert_eq!(&connector.card(), card);
            assert!(is_builtin(&card.id));
            assert!(
                card.id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
                "{}",
                card.id
            );
            assert_eq!(connector.status().state, builtin::State::Disconnected);
            assert_eq!(connector.tools().len(), card.tools_count);
        }
        assert!(!is_builtin("zapier"));
        assert_eq!(host.name("microsoft365"), "microsoft365@test");
    }
}
