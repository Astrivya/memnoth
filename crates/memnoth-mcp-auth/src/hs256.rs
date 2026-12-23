//! HS256 user-JWT verifier. This is the path the Hono sidecar
//! (`@astrivya/memnoth-mcp-install`) hits when it mints a per-user
//! install token. The token shape is:
//!
//! ```json
//! {
//!   "iss": "astrivya-memnoth-install",
//!   "aud": "memnoth-mcp-hosted",
//!   "sub": "usr_2a3f...",
//!   "jti": "<uuid>",
//!   "exp": <unix-seconds, now + 90d>,
//!   "iat": <unix-seconds>,
//!   "scope": "mcp:read mcp:write"
//! }
//! ```
//!
//! The verifier:
//! 1. Strips `Bearer ` from the Authorization header (or returns
//!    `MalformedHeader`).
//! 2. Calls `jsonwebtoken::decode` with a pre-built `DecodingKey`
//!    (built ONCE at construction time, cached in the verifier).
//! 3. Maps each `jsonwebtoken::errors::ErrorKind` to the corresponding
//!    `AuthFailureReason` so the metric labels are stable.
//! 4. Returns an `AuthContext` with the user_id, token_id (jti),
//!    scopes, team_ids, and exp.

use std::sync::Arc;

use async_trait::async_trait;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
use serde::{Deserialize, Serialize};

use crate::error::{AuthError, AuthFailureReason};
use crate::verifier::bearer_token;
use crate::{AuthContext, AuthMode, Authenticator};

/// Clock skew tolerance. 60s is a balance between replay safety
/// (`exp - 60s` still valid) and VM clock drift (NTP usually keeps
/// within a few seconds). The HS256 path uses the same constant the
/// RS256 path will, so the two stay consistent.
pub const CLOCK_SKEW_LEEWAY_SECS: u64 = 60;

/// Default audience (aud) and issuer (iss) expected on user install
/// tokens. Override via `AuthConfig` env vars if you ever rotate.
pub const DEFAULT_AUDIENCE: &str = "memnoth-mcp-hosted";

/// Audience carried by user install tokens minted before the
/// `memnoth-mcp-hosted` flip. A verifier constructed with no explicit
/// audience still accepts this audience during the transition, so
/// tokens minted before the flip keep working until they expire
/// (the sidecar tokens above live up to 90 days). An explicitly
/// configured audience is exact and does not get this fallback.
/// Remove once every pre-flip token has expired.
pub const LEGACY_AUDIENCE: &str = "memnoth-mcp";
/// Default JWT issuer; the Hono sidecar mints with this `iss`.
pub const DEFAULT_ISSUER: &str = "astrivya-memnoth-install";

/// The subset of JWT claims we care about. Unknown extra claims are
/// ignored (forward-compatible with new fields from the sidecar).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Claims {
    /// Subject — the authenticated user id the sidecar minted the
    /// token for (opaque, provider-specific format).
    sub: String,
    /// JWT id — unique per token, used for revocation via
    /// `store.revoke(jti)`.
    jti: String,
    /// Expiry (unix seconds). `jsonwebtoken` validates this against
    /// `now + leeway`.
    exp: i64,
    /// Issued-at (unix seconds). Optional in some flows; we don't
    /// require it but parse it if present for `AuthContext`.
    #[serde(default)]
    iat: Option<i64>,
    /// Not-before (unix seconds). Optional.
    #[serde(default)]
    nbf: Option<i64>,
    /// Space-separated scope string. Per RFC 8693, scopes can be a
    /// string or an array; we accept both.
    #[serde(default)]
    scope: Option<String>,
    /// Some issuers send scopes as an array. We accept that too.
    #[serde(default)]
    scopes: Option<Vec<String>>,
    /// Team ids the token holder belongs to. Additive claim: tokens
    /// minted without it parse as empty, and it is omitted from
    /// serialization when empty so pre-existing token payloads are
    /// unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    team_ids: Vec<String>,
    /// Call-budget reservation the token draws against. Additive claim:
    /// tokens minted without it parse as `None`, and it is omitted from
    /// serialization when absent so pre-existing token payloads are
    /// unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reservation_id: Option<String>,
    /// Selected project claim on a contextual hosted MCP token. Additive and
    /// omitted when absent so old token payloads are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_id: Option<String>,
    /// Selected team claim on a contextual hosted MCP token. Additive and
    /// omitted when absent so old token payloads are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    team_id: Option<String>,
}

impl Claims {
    /// Convert the claim's `scope` / `scopes` fields into a normalized
    /// `Vec<String>`. Order is preserved (scope first, then scopes,
    /// deduped). Empty fields produce an empty vec.
    fn normalized_scopes(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Some(s) = &self.scope {
            for tok in s.split_whitespace() {
                if !out.iter().any(|existing| existing == tok) {
                    out.push(tok.to_string());
                }
            }
        }
        if let Some(arr) = &self.scopes {
            for tok in arr {
                if !out.iter().any(|existing| existing == tok) {
                    out.push(tok.clone());
                }
            }
        }
        out
    }

    /// The team ids carried by the token (empty when absent).
    fn teams(&self) -> &[String] {
        &self.team_ids
    }
}

/// HS256 user-JWT verifier. Construction is **not** cheap (it builds a
/// `DecodingKey` from the secret), so build ONE and share it across
/// all HTTP request tasks. `Clone` is cheap because the key is in an
/// `Arc` internally.
#[derive(Clone)]
pub struct Hs256UserJwtVerifier {
    /// Pre-built decoding key. `jsonwebtoken` keeps the HMAC state
    /// inside, so this is one allocation shared across all verify
    /// calls.
    key: Arc<DecodingKey>,
    /// The `Validation` configuration: algorithm allow-list, audience,
    /// issuer, leeway. Cloned per call (cheap: small struct).
    validation: Validation,
    /// Cached copy of the expected audience for `AuthContext` reporting.
    audience: String,
}

impl Hs256UserJwtVerifier {
    /// Construct a new HS256 verifier.
    ///
    /// - `secret`: the raw shared secret bytes. Must be non-empty.
    /// - `audience`: expected `aud` claim. Defaults to
    ///   `memnoth-mcp-hosted`; on that default path the legacy
    ///   `memnoth-mcp` audience is also accepted during the transition
    ///   (see `LEGACY_AUDIENCE`). An explicit audience is authoritative
    ///   and accepted exactly as given.
    /// - `issuer`: expected `iss` claim. Defaults to `astrivya-memnoth-install`.
    pub fn new(
        secret: impl AsRef<[u8]>,
        audience: Option<String>,
        issuer: Option<String>,
    ) -> Option<Self> {
        let secret = secret.as_ref();
        if secret.is_empty() {
            return None;
        }
        let audience_is_default = audience.is_none();
        let audience = audience.unwrap_or_else(|| DEFAULT_AUDIENCE.to_string());
        let issuer = issuer.unwrap_or_else(|| DEFAULT_ISSUER.to_string());

        let key = DecodingKey::from_secret(secret);
        let mut validation = Validation::new(Algorithm::HS256);
        if audience_is_default {
            // Transition: the default verifier accepts the hosted
            // audience and the legacy one, so pre-flip tokens keep
            // working until they expire.
            validation.set_audience(&[&audience, LEGACY_AUDIENCE]);
        } else {
            validation.set_audience(&[&audience]);
        }
        validation.set_issuer(&[&issuer]);
        validation.leeway = CLOCK_SKEW_LEEWAY_SECS;
        // We do our own required-claims enforcement in the Claims struct
        // (sub, jti, exp are non-Option, so `serde` rejects them
        //  missing). Disable jsonwebtoken's `required_spec_claims` so
        //  it doesn't also require `nbf` / `iat` and fail before our
        //  mapping runs. We DO want nbf validated when present, so
        //  explicitly enable that.
        validation.required_spec_claims.remove("nbf");
        validation.required_spec_claims.remove("iat");
        validation.validate_nbf = true;

        Some(Self {
            key: Arc::new(key),
            validation,
            audience,
        })
    }

    /// The primary expected audience (handy for tests + diagnostics).
    /// On the default path this is `DEFAULT_AUDIENCE`; see
    /// `LEGACY_AUDIENCE` for the audience also accepted there during
    /// the transition.
    pub fn audience(&self) -> &str {
        &self.audience
    }

    /// Map a `jsonwebtoken::errors::Error` to the corresponding
    /// `AuthFailureReason`. Stable, exhaustively matched.
    fn map_jwt_error(err: &jsonwebtoken::errors::Error) -> AuthFailureReason {
        use jsonwebtoken::errors::ErrorKind;
        match err.kind() {
            ErrorKind::InvalidToken => AuthFailureReason::MalformedHeader,
            ErrorKind::InvalidSignature => AuthFailureReason::BadSignature,
            ErrorKind::ExpiredSignature => AuthFailureReason::Expired,
            ErrorKind::ImmatureSignature => AuthFailureReason::NotYetValid,
            ErrorKind::InvalidAudience => AuthFailureReason::WrongAudience,
            ErrorKind::InvalidIssuer => AuthFailureReason::WrongIssuer,
            ErrorKind::InvalidAlgorithm => AuthFailureReason::DisallowedAlgorithm,
            ErrorKind::Base64(_) | ErrorKind::Json(_) | ErrorKind::Utf8(_) => {
                AuthFailureReason::MalformedHeader
            }
            // MissingRequiredClaims shouldn't fire because we disabled
            // jsonwebtoken's check, but if it does we treat it as
            // malformed (the token is missing fields we care about).
            ErrorKind::MissingRequiredClaim(_) => AuthFailureReason::MalformedHeader,
            // Anything else is a true internal error.
            _ => AuthFailureReason::Internal,
        }
    }
}

#[async_trait]
impl Authenticator for Hs256UserJwtVerifier {
    async fn verify(&self, authorization_header: Option<&str>) -> Result<AuthContext, AuthError> {
        let Some(header) = authorization_header else {
            return Err(AuthError::new(
                AuthMode::Hs256UserJwt,
                AuthFailureReason::MissingHeader,
            ));
        };
        let Some(token) = bearer_token(header) else {
            return Err(AuthError::new(
                AuthMode::Hs256UserJwt,
                AuthFailureReason::MalformedHeader,
            ));
        };
        // `jsonwebtoken::decode` is sync and CPU-bound. It's fast
        // (<5μs for HS256), so we don't move it to a blocking thread.
        // If benchmarks show contention we can revisit with
        // `tokio::task::spawn_blocking`.
        let token_data = match decode::<Claims>(token, &self.key, &self.validation) {
            Ok(td) => td,
            Err(e) => {
                return Err(AuthError::new(
                    AuthMode::Hs256UserJwt,
                    Self::map_jwt_error(&e),
                ));
            }
        };
        let claims = token_data.claims;
        let expires_at = chrono::DateTime::<chrono::Utc>::from_timestamp(claims.exp, 0);
        // Compute scopes BEFORE moving `claims.sub` / `claims.jti` out
        // (Rust will not let us partially-move a field and then borrow
        // the same struct afterwards).
        let scopes = claims.normalized_scopes();
        let team_ids = claims.teams().to_vec();
        let project_id = claims
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let team_id = claims
            .team_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let user_id = claims.sub;
        let token_id = claims.jti;
        Ok(AuthContext {
            mode: AuthMode::Hs256UserJwt,
            user_id: Some(user_id),
            token_id: Some(token_id),
            scopes,
            team_ids,
            project_id,
            team_id,
            expires_at,
        })
    }

    fn modes(&self) -> &[AuthMode] {
        &[AuthMode::Hs256UserJwt]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Empty secret must not produce a verifier.
    #[test]
    fn new_rejects_empty_secret() {
        assert!(Hs256UserJwtVerifier::new(b"", None, None).is_none());
        assert!(Hs256UserJwtVerifier::new("", None, None).is_none());
    }

    /// Defaults: audience and issuer should be the documented ones.
    #[test]
    fn new_uses_documented_defaults() {
        let v = Hs256UserJwtVerifier::new(b"secret", None, None).unwrap();
        assert_eq!(v.audience(), "memnoth-mcp-hosted");
        assert_eq!(DEFAULT_AUDIENCE, "memnoth-mcp-hosted");
        assert_eq!(LEGACY_AUDIENCE, "memnoth-mcp");
    }

    /// Scope normalization handles both `scope` (space-separated) and
    /// `scopes` (array) fields, dedupes, preserves order.
    #[test]
    fn claims_normalizes_scopes() {
        let c = Claims {
            sub: "u".into(),
            jti: "j".into(),
            exp: 0,
            iat: None,
            nbf: None,
            scope: Some("mcp:read mcp:write".into()),
            scopes: Some(vec!["mcp:write".into(), "mcp:admin".into()]),
            team_ids: Vec::new(),
            reservation_id: None,
            project_id: None,
            team_id: None,
        };
        let s = c.normalized_scopes();
        assert_eq!(s, vec!["mcp:read", "mcp:write", "mcp:admin"]);
    }

    /// Empty Claims.normalized_scopes returns empty vec.
    #[test]
    fn claims_empty_scopes() {
        let c = Claims {
            sub: "u".into(),
            jti: "j".into(),
            exp: 0,
            iat: None,
            nbf: None,
            scope: None,
            scopes: None,
            team_ids: Vec::new(),
            reservation_id: None,
            project_id: None,
            team_id: None,
        };
        assert!(c.normalized_scopes().is_empty());
    }

    /// `team_ids` survives a serde round trip when present.
    #[test]
    fn team_ids_round_trip_when_present() {
        let c = Claims {
            sub: "u".into(),
            jti: "j".into(),
            exp: 0,
            iat: None,
            nbf: None,
            scope: None,
            scopes: None,
            team_ids: vec!["team-a".into(), "team-b".into()],
            reservation_id: None,
            project_id: None,
            team_id: None,
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(
            json.contains("\"team_ids\":[\"team-a\",\"team-b\"]"),
            "{json}"
        );
        let back: Claims = serde_json::from_str(&json).unwrap();
        assert_eq!(back.teams().to_vec(), vec!["team-a", "team-b"]);
    }

    /// `team_ids` is omitted from serialization when empty, so tokens
    /// minted without teams keep their pre-existing payload shape.
    #[test]
    fn team_ids_round_trip_omitted_when_empty() {
        let c = Claims {
            sub: "u".into(),
            jti: "j".into(),
            exp: 0,
            iat: None,
            nbf: None,
            scope: None,
            scopes: None,
            team_ids: Vec::new(),
            reservation_id: None,
            project_id: None,
            team_id: None,
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("team_ids"), "{json}");
        let back: Claims = serde_json::from_str(&json).unwrap();
        assert!(back.teams().is_empty());
    }

    /// An old token payload with no `team_ids` field still parses,
    /// with the claim defaulting to empty.
    #[test]
    fn old_token_json_without_team_ids_still_parses() {
        let json = r#"{
            "sub": "usr_old",
            "jti": "tok_old",
            "exp": 4102444800,
            "scope": "mcp:read"
        }"#;
        let c: Claims = serde_json::from_str(json).unwrap();
        assert_eq!(c.sub, "usr_old");
        assert_eq!(c.jti, "tok_old");
        assert!(c.teams().is_empty());
        assert!(c.project_id.is_none());
        assert!(c.team_id.is_none());
    }

    /// Selected project/team claims round-trip when present and are omitted
    /// from serialization when absent.
    #[test]
    fn project_and_team_id_round_trip_when_present_and_omit_when_absent() {
        let c = Claims {
            sub: "u".into(),
            jti: "j".into(),
            exp: 0,
            iat: None,
            nbf: None,
            scope: None,
            scopes: None,
            team_ids: Vec::new(),
            reservation_id: None,
            project_id: Some("proj-1".into()),
            team_id: Some("team-1".into()),
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"project_id\":\"proj-1\""), "{json}");
        assert!(json.contains("\"team_id\":\"team-1\""), "{json}");
        let back: Claims = serde_json::from_str(&json).unwrap();
        assert_eq!(back.project_id.as_deref(), Some("proj-1"));
        assert_eq!(back.team_id.as_deref(), Some("team-1"));

        let mut empty = c.clone();
        empty.project_id = None;
        empty.team_id = None;
        let json = serde_json::to_string(&empty).unwrap();
        assert!(!json.contains("project_id"), "{json}");
        assert!(!json.contains("team_id"), "{json}");
        let old: Claims = serde_json::from_str(json.as_str()).unwrap();
        assert!(old.project_id.is_none());
        assert!(old.team_id.is_none());
    }

    /// `reservation_id` survives a serde round trip when present.
    #[test]
    fn reservation_id_round_trip_when_present() {
        let c = Claims {
            sub: "u".into(),
            jti: "j".into(),
            exp: 0,
            iat: None,
            nbf: None,
            scope: None,
            scopes: None,
            team_ids: Vec::new(),
            reservation_id: Some("3f6d8c2e-0000-4000-8000-000000000001".into()),
            project_id: None,
            team_id: None,
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(
            json.contains("\"reservation_id\":\"3f6d8c2e-0000-4000-8000-000000000001\""),
            "{json}"
        );
        let back: Claims = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.reservation_id.as_deref(),
            Some("3f6d8c2e-0000-4000-8000-000000000001")
        );
    }

    /// `reservation_id` is omitted from serialization when absent, so
    /// tokens minted without a reservation keep their pre-existing
    /// payload shape, and an old payload without the field parses as
    /// `None`.
    #[test]
    fn reservation_id_round_trip_omitted_when_absent() {
        let c = Claims {
            sub: "u".into(),
            jti: "j".into(),
            exp: 0,
            iat: None,
            nbf: None,
            scope: None,
            scopes: None,
            team_ids: Vec::new(),
            reservation_id: None,
            project_id: None,
            team_id: None,
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("reservation_id"), "{json}");
        let back: Claims = serde_json::from_str(&json).unwrap();
        assert_eq!(back.reservation_id, None);

        let old = r#"{
            "sub": "usr_old",
            "jti": "tok_old",
            "exp": 4102444800,
            "scope": "mcp:read"
        }"#;
        let old: Claims = serde_json::from_str(old).unwrap();
        assert_eq!(old.reservation_id, None);
    }

    /// The 60s leeway is a u64 constant — surface it for runtime
    /// diagnostics. (Internal `Validation` field is not pub.)
    #[test]
    fn leeway_is_one_minute() {
        assert_eq!(CLOCK_SKEW_LEEWAY_SECS, 60);
    }

    #[tokio::test]
    async fn expired_user_jwt_is_rejected_after_clock_skew_leeway() {
        use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};

        let claims = serde_json::json!({
            "iss": DEFAULT_ISSUER,
            "aud": DEFAULT_AUDIENCE,
            "sub": "user-expired",
            "jti": "token-expired",
            "exp": 0,
        });
        let token = encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(b"test-user-jwt-secret"),
        )
        .unwrap();
        let verifier = Hs256UserJwtVerifier::new(b"test-user-jwt-secret", None, None).unwrap();

        let error = verifier
            .verify(Some(&format!("Bearer {token}")))
            .await
            .unwrap_err();
        assert_eq!(error.reason, AuthFailureReason::Expired);
    }
}
