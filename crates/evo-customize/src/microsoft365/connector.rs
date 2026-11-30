//! Microsoft 365 as a built-in connector (ADR 0030): its card, its page's
//! status, sign-in and calls through [`BuiltIn`], so the app needs no code
//! of its own for it (docs/features/microsoft-365/spec.md, FR-1, FR-4).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use super::{
    apps, profile_from, profile_value, tools, CallError as M365Error, GraphError, Service, State,
    Status as M365Status, VaultStore, NAME,
};
use crate::builtin::{self, BuiltIn, CallCtx, CallError, Card, Field, Host, Item, Problem, Tone};

const ABOUT: &str = "Built into Evo: it signs in with your work or school Microsoft account in your browser and talks to Microsoft directly; nothing goes through Composio. Your organisation decides which apps it may use. Anything that sends, posts or changes something asks you every time.";

pub struct Microsoft365 {
    service: Service,
}

impl Microsoft365 {
    pub fn new(host: Host) -> Self {
        let key = host.name(NAME);
        let profile = profile_from(host.settings.get(&key));
        let store = Arc::new(VaultStore::new(host.keys.clone(), host.dir.clone()));
        let settings = host.settings.clone();
        let on_change = host.on_change.clone();
        let service = Service::new(
            super::Endpoints::microsoft(),
            store,
            profile,
            Arc::new(move |profile, status| {
                settings.set(&key, profile_value(profile));
                on_change(NAME, &to_status(status));
            }),
        );
        Self { service }
    }

    /// For tests: a service of its own.
    pub fn with(service: Service) -> Self {
        Self { service }
    }
}

/// The page's status from the service's.
pub fn to_status(s: &M365Status) -> builtin::Status {
    let kept = matches!(s.state, State::Connected | State::SignInAgain);
    let allowed = s
        .apps
        .iter()
        .filter(|a| a.state != apps::AppState::Tenant)
        .count();
    let items = s
        .apps
        .iter()
        .map(|a| {
            let (tone, label) = match (kept, a.state) {
                (false, _) => (Tone::Ok, String::new()),
                (true, apps::AppState::Available) => (Tone::Ok, "Available".into()),
                (true, apps::AppState::ReadOnly) => (Tone::Limited, "Read only".into()),
                (true, apps::AppState::Tenant) => (Tone::Off, "Tenant not supported".into()),
            };
            let note = (kept && !a.missing.is_empty()).then(|| {
                let what = if a.state == apps::AppState::ReadOnly {
                    "Changing needs"
                } else {
                    "Needs"
                };
                format!(
                    "{what} {}, which your organisation has not granted.",
                    a.missing.join(" or ")
                )
            });
            Item {
                id: a.id.clone(),
                name: a.name.clone(),
                tone,
                label,
                note,
                logo_slug: apps::find(&a.id).map(|app| app.logo.to_string()),
            }
        })
        .collect();
    let account = s
        .account
        .as_ref()
        .map(|a| {
            vec![
                Field {
                    label: "Account".into(),
                    value: if a.name.is_empty() {
                        a.email.clone()
                    } else {
                        a.name.clone()
                    },
                },
                Field {
                    label: "Email".into(),
                    value: a.email.clone(),
                },
                Field {
                    label: "Organisation".into(),
                    value: a.tenant.clone(),
                },
            ]
        })
        .unwrap_or_default();
    builtin::Status {
        state: s.state,
        signed_in_as: s
            .account
            .as_ref()
            .map(|a| a.email.clone())
            .filter(|e| !e.is_empty()),
        summary: match s.state {
            State::Connected => Some(format!("{allowed} of {} apps allowed", s.apps.len())),
            State::SignInAgain => Some("Needs signing in again".into()),
            _ => None,
        },
        about: ABOUT.into(),
        account,
        items_title: "Apps".into(),
        items,
        items_hint: (!kept).then(|| "Sign in to see which apps your organisation allows.".into()),
        error: s.error.as_ref().map(|e| Problem {
            message: e.message.clone(),
            details: e.details.clone(),
        }),
    }
}

/// Microsoft 365's card in Browse apps.
pub fn card() -> Card {
    Card {
            id: NAME.into(),
            name: "Microsoft 365".into(),
            description: "Teams, Outlook, OneDrive, SharePoint, Excel, OneNote, Planner and To Do, built into Evo: your organisation decides which apps it may use.".into(),
            category: "productivity".into(),
            keywords: [
                "teams", "outlook", "mail", "email", "calendar", "onedrive", "sharepoint", "excel", "word",
                "powerpoint", "onenote", "planner", "to do", "todo", "office", "office 365", "m365",
            ]
            .iter()
            .map(|k| k.to_string())
            .collect(),
            logo_slug: "microsoft_365".into(),
            tools_count: tools::all().len(),
        }
}

#[async_trait]
impl BuiltIn for Microsoft365 {
    fn card(&self) -> Card {
        card()
    }

    fn status(&self) -> builtin::Status {
        to_status(&self.service.status())
    }

    async fn connect(&self, open: Box<dyn FnOnce(String) + Send>) -> builtin::Status {
        // A failure shows in the status (its error); cancelling is not one.
        let _ = self.service.sign_in(open).await;
        self.status()
    }

    fn cancel(&self) {
        self.service.cancel_sign_in();
    }

    async fn disconnect(&self) -> Result<builtin::Status, String> {
        self.service.disconnect().await.map(|s| to_status(&s))
    }

    fn tools(&self) -> Vec<Value> {
        tools::definitions()
    }

    fn write_tools(&self) -> Vec<String> {
        tools::write_names()
    }

    fn local_file_arg(&self, tool: &str) -> Option<&'static str> {
        (tool == "upload_file").then_some("path")
    }

    fn check(&self, tool: &str) -> Result<(), String> {
        self.service
            .check(tool)
            .map(|_| ())
            .map_err(|e| e.message())
    }

    async fn call(&self, tool: &str, args: &Value, ctx: &CallCtx) -> Result<Value, CallError> {
        self.service
            .call(tool, args, ctx)
            .await
            .map_err(|e| match e {
                M365Error::Graph(GraphError::Cancelled) => CallError::Cancelled,
                M365Error::Graph(other) => CallError::Failed(other.message()),
                refused => CallError::Refused(refused.message()),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft365::fake::{Fake, Response};
    use crate::microsoft365::{Account, MemoryStore, Profile};
    use serde_json::json;

    fn connected(scopes: &[&str]) -> Profile {
        Profile {
            account: Account {
                name: "Hung".into(),
                email: "hung@x.com".into(),
                tenant: "t-1".into(),
            },
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
            state: State::Connected,
        }
    }

    #[tokio::test]
    async fn microsoft_365_is_a_plug_and_play_connector() {
        let fake = Fake::start(|_| Response::json(200, json!({}))).await;
        let service = Service::new(
            fake.endpoints(),
            Arc::new(MemoryStore::default()),
            Some(connected(&["User.Read", "Chat.ReadWrite", "Mail.Read"])),
            Arc::new(|_, _| {}),
        );
        let m = Microsoft365::with(service);
        let card = m.card();
        assert_eq!(card.id, "microsoft365");
        assert_eq!(card.logo_slug, "microsoft_365");
        assert!(card.tools_count >= 50);
        let status = m.status();
        assert!(status.kept());
        assert_eq!(status.signed_in_as.as_deref(), Some("hung@x.com"));
        assert_eq!(status.items.len(), 13);
        assert!(
            status
                .items
                .iter()
                .all(|i| i.logo_slug.as_deref().is_some_and(|l| !l.is_empty())),
            "every app has its icon"
        );
        let mail = status.items.iter().find(|i| i.id == "mail").unwrap();
        assert_eq!(
            (mail.tone, mail.label.as_str()),
            (Tone::Limited, "Read only")
        );
        assert_eq!(
            mail.note.as_deref(),
            Some("Changing needs Mail.Send, which your organisation has not granted.")
        );
        assert!(status.summary.unwrap().ends_with("of 13 apps allowed"));
        assert_eq!(m.local_file_arg("upload_file"), Some("path"));
        assert!(m.write_tools().contains(&"send_mail".to_string()));
        assert!(m
            .check("send_mail")
            .unwrap_err()
            .starts_with("Tenant not supported"));
        let refused = m
            .call(
                "send_mail",
                &json!({}),
                &CallCtx {
                    folder: std::env::temp_dir(),
                    cancel: Default::default(),
                },
            )
            .await;
        assert!(matches!(refused, Err(CallError::Refused(_))));
        assert!(fake.hits().is_empty());
    }

    #[test]
    fn before_sign_in_the_apps_have_no_state() {
        let s = to_status(&M365Status {
            state: State::Disconnected,
            account: None,
            apps: apps::statuses(&[]),
            error: None,
        });
        assert!(!s.kept());
        assert!(s
            .items
            .iter()
            .all(|i| i.label.is_empty() && i.note.is_none()));
        assert!(s.items_hint.is_some());
    }
}
