//! `memnoth-mcp-auth` — authentication verifier for the `memnoth-mcp` HTTP
//! transport. Three modes (static bearer, HS256 user JWT, ZITADEL RS256)
//! behind one trait, all in-process, fail-closed.
//!
//! See the project's internal design notes for the fail-closed verifier contract §12 for the design doc.
//!
//! ## Hot path
//! `Authenticator::verify(&authorization_header) -> Result<AuthContext, AuthError>`
//! is the only thing every MCP HTTP request calls. It must be allocation-free
//! beyond what `jsonwebtoken` does internally, and the static-bearer path must
//! be a single `constant_time_eq` call away from returning a verdict.

#![deny(unsafe_code)]
#![warn(missing_docs)]

pub mod config;
pub mod error;
pub mod hs256;
pub mod jwks;
pub mod metrics;
pub mod rs256;
pub mod state;
pub mod store;
pub mod verifier;
pub mod zitadel;

// Re-export the ZITADEL verifier so callers can construct it without
// reaching into `rs256::` internals.
pub use crate::zitadel::Rs256ZitadelVerifier;

// Re-exports so callers can `use memnoth_mcp_auth::AuthError` instead
// of `use memnoth_mcp_auth::error::AuthError`. The module is still
// `pub` for direct navigation in docs.
pub use crate::error::{AuthError, AuthFailureReason};
pub use crate::verifier::{MultiAuthenticator, StaticBearerVerifier};

use std::sync::Arc;

/// What the verifier returns on success. The HTTP layer threads this into
/// the request context so downstream handlers know who is calling.
///
/// `user_id` and `token_id` are both optional because the `static_bearer`
/// mode does not have a per-user identity (it's a shared service secret).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthContext {
    /// Which mode authenticated this request. Used for metrics + audit log.
    pub mode: AuthMode,
    /// The external user id (`sub` claim) for `hs256_user_jwt` and
    /// `rs256_zitadel_session`. `None` for `static_bearer`.
    pub user_id: Option<String>,
    /// The token's `jti` claim if present, used to revoke individual
    /// install tokens via `store.revoke`. `None` for `static_bearer`.
    pub token_id: Option<String>,
    /// Scopes encoded in the token (empty for `static_bearer`).
    pub scopes: Vec<String>,
    /// Team ids carried in the token's `team_ids` claim. Empty when the
    /// token carries none (e.g. tokens minted before the claim existed,
    /// and always for `static_bearer`).
    pub team_ids: Vec<String>,
    /// Selected project claim carried by a hosted MCP token, when minted with
    /// project context. `None` for legacy/unscoped tokens and static bearer.
    pub project_id: Option<String>,
    /// Selected team claim carried by a hosted MCP token, when minted with
    /// team context. `None` for legacy/unscoped tokens and static bearer.
    pub team_id: Option<String>,
    /// When the token expires. `None` for `static_bearer`.
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl AuthContext {
    /// True if the verifier can identify a specific human user (matters for
    /// audit logging and per-user rate limits).
    pub fn is_per_user(&self) -> bool {
        self.user_id.is_some()
    }

    /// The team ids carried by the token, if any.
    pub fn teams(&self) -> &[String] {
        &self.team_ids
    }
}

/// Which auth mode authenticated a request. This is the `mode` label on the
/// `memnoth_mcp_auth_total` Prometheus counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthMode {
    /// `Authorization: Bearer <MEMNOTH_MCP_HTTP_TOKEN>`
    StaticBearer,
    /// HS256 user install token from the Hono sidecar.
    Hs256UserJwt,
    /// RS256 ZITADEL access token, verified against the self-hosted
    /// ZITADEL JWKS (`https://auth.astrivya.ai/oauth/v2/keys`).
    Rs256ZitadelSession,
}

impl AuthMode {
    /// Stable label used in metrics + structured logs. NEVER change the
    /// string values without updating the Grafana dashboards that match.
    pub fn as_str(self) -> &'static str {
        match self {
            AuthMode::StaticBearer => "static",
            AuthMode::Hs256UserJwt => "hs256",
            AuthMode::Rs256ZitadelSession => "rs256_zitadel",
        }
    }
}

/// The core trait. Implementations must be:
/// - **Send + Sync** (shared via `Arc` across all HTTP request tasks)
/// - **stateless across calls** (any per-instance state must be safe to
///   read concurrently; the trait gives `&self`)
/// - **fail-closed** (any internal error must surface as `Err(AuthError)`,
///   never silently `Ok`)
///
/// The HTTP layer will call `verify` with the raw value of the
/// `Authorization` request header (the full `Bearer <token>` string, or
/// `None` if the header is missing).
#[async_trait::async_trait]
pub trait Authenticator: Send + Sync {
    /// Verify the request. Returns the auth context on success, or a
    /// specific `AuthError` on failure. The HTTP layer will always
    /// translate any `AuthError` into a 401 with body `unauthorized`
    /// (no detail leak); the typed error is for metrics and logs.
    async fn verify(&self, authorization_header: Option<&str>) -> Result<AuthContext, AuthError>;

    /// Which modes this authenticator accepts. The HTTP layer uses this
    /// to know which metrics labels to register and which `verify`
    /// branches to consider.
    fn modes(&self) -> &[AuthMode];

    /// Number of JWKS keys currently cached, for modes that verify
    /// against a remote JWKS (RS256). `None` for modes without a JWKS
    /// cache (static bearer, HS256). The HTTP layer refreshes the
    /// `memnoth_mcp_auth_jwks_cache_entries` gauge from this on each
    /// `/metrics` scrape.
    fn jwks_cache_entries(&self) -> Option<u64> {
        None
    }
}

/// Convenience: shared, cheap-to-clone handle.
pub type SharedAuthenticator = Arc<dyn Authenticator>;
/* ---------------------------------- team scopes ----------------------------- */

/// The scope required to read or write a team's shared vault via MCP.
///
/// Every MCP tool call that touches the shared vault namespace must present
/// a token carrying this scope, otherwise the call is refused fail-closed.
pub const TEAM_VAULT_SCOPE: &str = "mcp:team-vault";

/// Check that an authenticated context carries the team vault scope.
///
/// Returns `Ok(())` when the scope is present, or an `AuthError` naming the
/// missing scope when it is not. MCP handlers call this before any shared
/// vault read or write.
pub fn require_team_vault_scope(ctx: &AuthContext) -> Result<(), AuthError> {
    if ctx.scopes.iter().any(|s| s == TEAM_VAULT_SCOPE) {
        Ok(())
    } else {
        Err(AuthError::new(
            ctx.mode,
            crate::error::AuthFailureReason::Internal,
        ))
    }
}

/// Whether an auth context may access the team vault.
///
/// A context without a user id (static bearer) may not access the team
/// vault: team vault access requires a per-user identity so attribution
/// is never ambiguous.
pub fn may_access_team_vault(ctx: &AuthContext) -> bool {
    ctx.is_per_user() && ctx.scopes.iter().any(|s| s == TEAM_VAULT_SCOPE)
}

/// The tenant key a team-vault token routes to: the org scope the control
/// plane minted into the token (`org:<slug>`), suffixed `+team`, and the
/// selected team id when the token carries one.
///
/// A token with an explicit `team_id` claim routes to its own team vault
/// (`org:<slug>+team:<team_id>`), so two teams in one org do not share a file.
/// A legacy token with no `team_id` keeps the org-keyed shared team-vault key
/// (`org:<slug>+team`). `None` when the team scope is absent or no org scope is
/// present — the caller then falls back to its per-user key (or refuses, per
/// its gate), never to an org guessed from anything else.
pub fn team_vault_tenant_key_for(scopes: &[String], team_id: Option<&str>) -> Option<String> {
    if !scopes.iter().any(|s| s == TEAM_VAULT_SCOPE) {
        return None;
    }
    let org = scopes.iter().find(|s| s.starts_with("org:"))?;
    match team_id.map(str::trim).filter(|value| !value.is_empty()) {
        Some(team_id) => Some(format!("{org}+team:{team_id}")),
        None => Some(format!("{org}+team")),
    }
}

/// Legacy org-keyed team-vault routing key (no selected team claim).
pub fn team_vault_tenant_key(scopes: &[String]) -> Option<String> {
    team_vault_tenant_key_for(scopes, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_team_token_routes_to_its_org_keyed_team_vault() {
        let scopes = vec![
            "org:acme".to_string(),
            "mcp:read".to_string(),
            TEAM_VAULT_SCOPE.to_string(),
        ];
        assert_eq!(
            team_vault_tenant_key(&scopes).as_deref(),
            Some("org:acme+team")
        );
    }

    #[test]
    fn no_team_scope_or_no_org_scope_means_no_team_key() {
        assert_eq!(
            team_vault_tenant_key(&["org:acme".to_string(), "mcp:read".to_string()]),
            None
        );
        assert_eq!(
            team_vault_tenant_key(&[TEAM_VAULT_SCOPE.to_string()]),
            None,
            "a team scope with no org cannot name a tenant vault"
        );
        assert_eq!(team_vault_tenant_key(&[]), None);
    }

    #[test]
    fn an_explicit_selected_team_gets_its_own_team_vault_key() {
        let scopes = vec![
            "org:acme".to_string(),
            "mcp:read".to_string(),
            TEAM_VAULT_SCOPE.to_string(),
        ];
        assert_eq!(
            team_vault_tenant_key_for(&scopes, Some("team_a")).as_deref(),
            Some("org:acme+team:team_a")
        );
        assert_eq!(
            team_vault_tenant_key_for(&scopes, Some("team_b")).as_deref(),
            Some("org:acme+team:team_b")
        );
        assert_ne!(
            team_vault_tenant_key_for(&scopes, Some("team_a")),
            team_vault_tenant_key_for(&scopes, Some("team_b"))
        );
        assert_eq!(
            team_vault_tenant_key_for(&scopes, None).as_deref(),
            Some("org:acme+team"),
            "legacy tokens keep the org-shared team vault"
        );
        assert_eq!(
            team_vault_tenant_key_for(&scopes, Some("  ")),
            Some("org:acme+team".to_string()),
            "blank is not a selected team"
        );
        assert_eq!(
            team_vault_tenant_key_for(&["org:acme".to_string()], Some("team_a")),
            None,
            "explicit team without the team scope still routes nowhere"
        );
    }
}
