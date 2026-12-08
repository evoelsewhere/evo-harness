//! `evo auth` subcommand — persistent credential management. Mirrors the
//! Rust-relevant slice of the TS `packages/coding-agent/src/cli/auth-command.ts`
//! + `main.ts:runAuthCommand` + `core/auth-check.ts`.
//!
//! The host owns credential storage and standard login/check/logout/refresh
//! commands. Packages own provider-specific policy and OAuth implementations.
//!
//! - `evo auth login`  — legacy API-key prompt (no echo, via `rpassword`) for
//!   the default provider and persist it to `~/.evo/auth.json`.
//!   Mirrors the upstream `/login` TUI's `type:"secret"` prompt + `modify`.
//! - `evo auth check`  — local-only probe of `auth.json`, models.json and the
//!   provider's declared policy; reports `ready`/`not_ready` (no network call — the upstream
//!   `--no-refresh` equivalent). `--json` emits a structured result.
//! - `evo auth logout` — drop the selected provider entry from `auth.json`
//!   (env vars are left untouched).
//!
//! # Not ported (deferred — see the initial port notes (retired))
//!
//! Provider-specific OAuth implementations belong in extensions. The host only
//! understands the standard OAuth action response and scoped credential format.

use std::sync::Arc;

use crate::config::{self, Credential};
use evo_runtime::credentials::{oauth_needs_refresh, OAuthRefresher, RefreshedOAuth};

/// Refresh errors must never put provider output or credential JSON in a transcript.
enum RefreshError {
    NotStored,
    Read,
    Plugin(evo_extensions::OAuthExtensionError),
    Invalid,
    Save,
}

impl std::fmt::Display for RefreshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotStored => f.write_str("no stored OAuth credentials"),
            Self::Read => f.write_str("could not read stored OAuth credentials"),
            Self::Plugin(evo_extensions::OAuthExtensionError::PluginStatus(status, _)) => {
                write!(f, "the provider package returned status {status}")
            }
            Self::Plugin(_) => f.write_str("the provider package could not refresh the login"),
            Self::Invalid => f.write_str("OAuth refresh returned an invalid or expired credential"),
            Self::Save => f.write_str("could not save refreshed OAuth credentials"),
        }
    }
}

/// Renewal lock for one provider id, created on first use. Renewals of the same
/// provider serialize on it, so the second waits and then re-reads the store
/// the first one saved. Renewals of different providers never share a lock.
fn renewal_lock(provider: &str) -> Arc<std::sync::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Arc<std::sync::Mutex<()>>>>,
    > = std::sync::OnceLock::new();
    let locks = LOCKS.get_or_init(Default::default);
    let mut locks = locks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(locks.entry(provider.to_owned()).or_default())
}

/// Refresh `provider`'s stored OAuth credential through its package and save
/// the result. Shared by `evo auth refresh` and request-time renewal.
fn refresh_stored_oauth(
    snapshot: &Arc<evo_extensions::RegistrySnapshot>,
    provider: &str,
    only_if_needed: bool,
) -> Result<RefreshedOAuth, RefreshError> {
    // Serialize renewal of this provider across independently resolved sessions
    // and manual refresh. The lock is held across the package callback, which may
    // hang, so it is per provider and never shared with another one. It serializes
    // one process only: auth.json has no cross-process lock, so two processes may
    // still both refresh, as two `evo auth refresh` runs can.
    let renewal = renewal_lock(provider);
    let _renewing = renewal
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(Credential::Oauth {
        access,
        refresh,
        expires,
    }) = config::read_oauth_token(provider).map_err(|_| RefreshError::Read)?
    else {
        return Err(RefreshError::NotStored);
    };
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(i64::MAX, |duration| duration.as_secs() as i64)
    };
    // A different binding or process may have renewed the credential already.
    if only_if_needed && !access.trim().is_empty() && !oauth_needs_refresh(expires, now()) {
        return Ok(RefreshedOAuth { access, expires });
    }
    if refresh.trim().is_empty() {
        return Err(RefreshError::Invalid);
    }
    let started_from = (access.clone(), refresh.clone(), expires);
    let response = evo_extensions::request_oauth(
        snapshot,
        provider,
        "refresh",
        serde_json::json!({"credential": {"access": access, "refresh": refresh, "expires_at": expires}}),
    )
    .map_err(RefreshError::Plugin)?;
    let response =
        evo_extensions::OAuthActionResponse::parse(response).map_err(|_| RefreshError::Invalid)?;
    if response
        .payload
        .get("expires_at")
        .is_some_and(|value| value.as_i64().is_none())
        || response
            .payload
            .get("refresh")
            .is_some_and(|value| !value.is_string())
    {
        return Err(RefreshError::Invalid);
    }
    let token = response
        .credential()
        .map_err(|_| RefreshError::Invalid)?
        .ok_or(RefreshError::Invalid)?;
    if token.access.trim().is_empty() || (token.expires_at != 0 && token.expires_at <= now()) {
        return Err(RefreshError::Invalid);
    }
    // Providers need not rotate the refresh token on every renewal.
    let refresh = if token.refresh.trim().is_empty() {
        refresh
    } else {
        token.refresh
    };
    let committed = config::replace_oauth_token_if_unchanged(
        provider,
        (&started_from.0, &started_from.1, started_from.2),
        token.access.clone(),
        refresh,
        token.expires_at,
    )
    .map_err(|_| RefreshError::Save)?;
    if !committed {
        // Login and logout don't take the renewal lock, so they can land while
        // the package call runs. Keep what the user did and drop this result.
        return match config::read_oauth_token(provider).map_err(|_| RefreshError::Read)? {
            Some(Credential::Oauth {
                access, expires, ..
            }) => Ok(RefreshedOAuth { access, expires }),
            _ => Err(RefreshError::NotStored),
        };
    }
    Ok(RefreshedOAuth {
        access: token.access,
        expires: token.expires_at,
    })
}

/// Renews stored OAuth credentials through the loaded provider packages before
/// a request sends them.
pub(crate) struct PackageOAuthRefresher {
    snapshot: Arc<evo_extensions::RegistrySnapshot>,
    _keepalive: Arc<evo_extensions::PluginKeepalive>,
}

impl PackageOAuthRefresher {
    pub(crate) fn new(session: &evo_extensions::ExtensionSession) -> Option<Self> {
        Some(Self {
            snapshot: session.snapshot_arc()?,
            _keepalive: session.keepalive(),
        })
    }
}

impl OAuthRefresher for PackageOAuthRefresher {
    fn supports(&self, provider: &str) -> bool {
        self.snapshot.oauth_provider(provider).is_some()
    }

    fn refresh(&self, provider: &str) -> Result<RefreshedOAuth, String> {
        refresh_stored_oauth(&self.snapshot, provider, true).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn standard_oauth_credential_response_is_parsed() {
        let response = evo_extensions::OAuthActionResponse::parse(serde_json::json!({
            "version": 1,
            "kind": "credential",
            "payload": {
                "access": "access",
                "refresh": "refresh",
                "expires_at": 123
            }
        }))
        .unwrap();
        let credential = response.credential().unwrap().unwrap();
        assert_eq!(credential.access, "access");
        assert_eq!(credential.refresh, "refresh");
        assert_eq!(credential.expires_at, 123);
    }
}
