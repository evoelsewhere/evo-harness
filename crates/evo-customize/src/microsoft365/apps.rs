//! The Microsoft 365 apps and what the organisation granted for each
//! (docs/features/microsoft-365/spec.md, FR-4 – FR-6): an app reads with
//! any of its read permissions and changes with any of its write ones; an
//! app without them is Tenant not supported.

use serde::Serialize;

/// One app: its read and write permissions (any of each).
#[derive(Debug, Clone, Copy)]
pub struct App {
    pub id: &'static str,
    pub name: &'static str,
    /// Its icon: the logo host's slug.
    pub logo: &'static str,
    pub read: &'static [&'static str],
    /// Empty: the app only reads.
    pub write: &'static [&'static str],
}

/// Every app, in the order the page lists them.
pub const APPS: [App; 13] = [
    App {
        id: "teams_chats",
        name: "Teams chats",
        logo: "microsoft_teams",
        read: &["Chat.ReadBasic", "Chat.Read"],
        write: &["ChatMessage.Send", "Chat.ReadWrite"],
    },
    App {
        id: "teams_channels",
        name: "Teams teams and channels",
        logo: "microsoft_teams",
        read: &["ChannelMessage.Read.All"],
        write: &["ChannelMessage.Send"],
    },
    App {
        id: "meetings",
        name: "Meetings",
        logo: "microsoft_teams",
        read: &["OnlineMeetingTranscript.Read.All"],
        write: &[],
    },
    App {
        id: "onedrive",
        name: "OneDrive",
        logo: "one_drive",
        read: &["Files.Read"],
        write: &["Files.ReadWrite"],
    },
    App {
        id: "sharepoint",
        name: "SharePoint",
        logo: "share_point",
        read: &["Sites.Read.All"],
        write: &["Sites.ReadWrite.All"],
    },
    App {
        id: "excel",
        name: "Excel",
        logo: "excel",
        read: &["Files.Read"],
        write: &["Files.ReadWrite"],
    },
    App {
        id: "mail",
        name: "Outlook Mail",
        logo: "outlook",
        read: &["Mail.ReadBasic", "Mail.Read"],
        write: &["Mail.Send"],
    },
    App {
        id: "calendar",
        name: "Outlook Calendar",
        logo: "outlook",
        read: &["Calendars.Read"],
        write: &["Calendars.ReadWrite"],
    },
    App {
        id: "todo",
        name: "To Do",
        logo: "microsoft_todo",
        read: &["Tasks.Read"],
        write: &["Tasks.ReadWrite"],
    },
    App {
        id: "planner",
        name: "Planner",
        logo: "microsoft_planner",
        read: &["Tasks.Read"],
        write: &["Tasks.ReadWrite"],
    },
    App {
        id: "onenote",
        name: "OneNote",
        logo: "onenote",
        read: &["Notes.Read"],
        write: &["Notes.Create"],
    },
    App {
        id: "presence",
        name: "Presence",
        logo: "microsoft_teams",
        read: &["Presence.Read"],
        write: &[],
    },
    App {
        id: "people",
        name: "People",
        logo: "microsoft_entra_id",
        read: &["User.Read"],
        write: &[],
    },
];

pub fn find(id: &str) -> Option<&'static App> {
    APPS.iter().find(|a| a.id == id)
}

/// `name` and whether it ends in `.All`.
fn split_all(scope: &str) -> (&str, bool) {
    match scope.strip_suffix(".All") {
        Some(base) => (base, true),
        None => (scope, false),
    }
}

/// Whether the granted permission `granted` allows what `needed` allows:
/// the same one, its `.All` form, or its `ReadWrite` form (also `.All`).
pub fn covers(granted: &str, needed: &str) -> bool {
    if granted.eq_ignore_ascii_case(needed) {
        return true;
    }
    let (g, g_all) = split_all(granted);
    let (n, n_all) = split_all(needed);
    if n_all && !g_all {
        return false;
    }
    if g.eq_ignore_ascii_case(n) {
        return true;
    }
    // `X.Read` is allowed by `X.ReadWrite` (and `X.Create` by `X.ReadWrite`).
    let lower_g = g.to_ascii_lowercase();
    let lower_n = n.to_ascii_lowercase();
    [".read", ".create"].iter().any(|kind| {
        lower_n
            .strip_suffix(kind)
            .is_some_and(|stem| lower_g == format!("{stem}.readwrite"))
    })
}

/// Whether any granted permission allows any of `any_of`.
pub fn allowed(scopes: &[String], any_of: &[&str]) -> bool {
    any_of
        .iter()
        .any(|needed| scopes.iter().any(|granted| covers(granted, needed)))
}

/// What an app may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Available,
    /// The organisation did not grant it.
    Tenant,
    /// The app has no such action.
    None,
}

/// What the page shows for an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AppState {
    Available,
    ReadOnly,
    Tenant,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub id: String,
    pub name: String,
    pub state: AppState,
    pub read: Access,
    pub write: Access,
    /// The permissions missing for what is Tenant not supported.
    pub missing: Vec<String>,
}

pub fn status(app: &App, scopes: &[String]) -> AppStatus {
    let read = if allowed(scopes, app.read) {
        Access::Available
    } else {
        Access::Tenant
    };
    let write = if app.write.is_empty() {
        Access::None
    } else if allowed(scopes, app.write) {
        Access::Available
    } else {
        Access::Tenant
    };
    let mut missing: Vec<String> = Vec::new();
    if read == Access::Tenant {
        missing.extend(app.read.iter().map(|s| s.to_string()));
    }
    if write == Access::Tenant {
        missing.extend(app.write.iter().map(|s| s.to_string()));
    }
    let state = match (read, write) {
        (Access::Tenant, _) => AppState::Tenant,
        (_, Access::Tenant) => AppState::ReadOnly,
        _ => AppState::Available,
    };
    AppStatus {
        id: app.id.into(),
        name: app.name.into(),
        state,
        read,
        write,
        missing,
    }
}

/// Every app's status for the granted `scopes`.
pub fn statuses(scopes: &[String]) -> Vec<AppStatus> {
    APPS.iter().map(|a| status(a, scopes)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scopes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn apps_follow_the_granted_permissions() {
        // FPT-like: chats, files, sites, mail read, transcripts; no send, no calendar.
        let granted = scopes(&[
            "User.Read",
            "Chat.ReadWrite",
            "ChannelMessage.Read.All",
            "Files.ReadWrite.All",
            "Sites.ReadWrite.All",
            "Mail.Read",
            "OnlineMeetingTranscript.Read.All",
        ]);
        let all = statuses(&granted);
        assert_eq!(all.len(), 13);
        let of = |id: &str| all.iter().find(|a| a.id == id).unwrap().clone();
        assert_eq!(of("teams_chats").state, AppState::Available);
        assert_eq!(
            of("onedrive").state,
            AppState::Available,
            "Files.ReadWrite.All covers Files.Read and Files.ReadWrite"
        );
        assert_eq!(of("sharepoint").state, AppState::Available);
        assert_eq!(of("meetings").state, AppState::Available);
        let mail = of("mail");
        assert_eq!(mail.state, AppState::ReadOnly);
        assert_eq!(mail.read, Access::Available);
        assert_eq!(mail.write, Access::Tenant);
        assert_eq!(mail.missing, ["Mail.Send"]);
        let calendar = of("calendar");
        assert_eq!(calendar.state, AppState::Tenant);
        assert_eq!(calendar.missing, ["Calendars.Read", "Calendars.ReadWrite"]);
        assert_eq!(of("teams_channels").state, AppState::ReadOnly);
        assert_eq!(of("presence").write, Access::None);
        assert_eq!(of("people").state, AppState::Available);
    }

    #[test]
    fn wider_forms_cover_narrower_ones() {
        assert!(covers("Files.ReadWrite.All", "Files.Read"));
        assert!(covers("Files.ReadWrite.All", "Files.ReadWrite"));
        assert!(covers("Files.Read.All", "Files.Read"));
        assert!(!covers("Files.Read", "Files.Read.All"));
        assert!(!covers("Files.Read", "Files.ReadWrite"));
        assert!(covers("Calendars.ReadWrite", "Calendars.Read"));
        assert!(covers("Notes.ReadWrite", "Notes.Create"));
        assert!(covers("Notes.ReadWrite.All", "Notes.Read"));
        assert!(covers("chat.readwrite", "Chat.Read"));
        assert!(!covers("Mail.ReadWrite", "Mail.Send"));
        assert!(!covers("Sites.Read.All", "Files.Read"));
    }
}
