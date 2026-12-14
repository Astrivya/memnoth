//! Wave-6 F147 — guest / contractor scoped sharing with real expiry.
//!
//! A guest (or contractor) is not a member: their access is a scoped grant with
//! a wall-clock deadline, and it stops being valid when that deadline passes.
//! This module is the pure decision core for that promise:
//!
//! * [`admit`] returns a [`Decision`] for one [`GuestGrant`] at a given time.
//! * Expiry is **real** and fail-closed. A grant record being present never
//!   admits an expired guest: the expiry instant itself is already expired,
//!   so `expires_at_ms <= now_ms` denies. This is checked before anything else.
//! * Scope is **enforced**. Only a recognised guest/contractor scope admits;
//!   an empty, padded or unrelated scope (e.g. `owner`, `admin`) is denied with
//!   an `out_of_scope` code. A real guest grant is scoped, and a wrongly scoped
//!   record is not a valid guest grant.
//!
//! Two honesty rules shape the output:
//!
//! * **A denial still names the grant.** An expired or out-of-scope guest is
//!   reported, not dropped in silence: the receipt keeps its `scope` and
//!   `expires_at_ms` alongside an explicit machine reason code and a human
//!   reason. A caller can always audit why a guest was refused.
//! * **An admission states why.** An admitted guest carries its own reason
//!   code, so "checked and still valid" is never confused with "never checked".
//!
//! The module is deliberately self-contained (only `anyhow` and `serde_json`)
//! so it can be included straight from a test with `#[path]`, before it is
//! wired into `lib.rs`. The exact one-line wiring diffs are reported separately.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-guest-sharing/1";

/// Stable reason code for an admitted guest: the grant is live and in scope.
pub const REASON_ADMITTED: &str = "admitted";
/// Stable reason code for a denied guest: the grant's deadline has passed.
pub const REASON_EXPIRED: &str = "expired";
/// Stable reason code for a denied guest: the grant is not a guest/contractor
/// scope.
pub const REASON_OUT_OF_SCOPE: &str = "out_of_scope";

/// The scopes a guest-sharing grant may carry. Only these admit; any other
/// string is out of scope for this sharing mode.
pub const ALLOWED_SCOPES: [&str; 2] = ["guest", "contractor"];

/// Whether `scope` is one of the recognised guest/contractor scopes. Matching
/// is exact: no trimming, no case folding and no prefix expansion, so a padded
/// or mis-cased scope cannot talk its way into an admission.
pub fn scope_allowed(scope: &str) -> bool {
    ALLOWED_SCOPES.contains(&scope)
}

/// One scoped, time-bounded guest or contractor grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestGrant {
    /// The sharing scope this grant covers (e.g. `guest` or `contractor`).
    /// Only a recognised guest/contractor scope admits; see [`scope_allowed`].
    pub scope: String,
    /// Wall-clock deadline in milliseconds since the Unix epoch. The grant is
    /// expired once `now_ms >= expires_at_ms` — the deadline instant itself
    /// grants nothing.
    pub expires_at_ms: u64,
}

impl GuestGrant {
    /// Read a [`GuestGrant`] from a JSON object with `scope` and
    /// `expires_at_ms` fields. Missing or wrongly typed fields are an error,
    /// not a default: a deadline that cannot be read must not be trusted.
    pub fn from_value(value: &Value) -> Result<Self> {
        let scope = value
            .get("scope")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("grant.scope must be a string"))?
            .to_string();
        let expires_at_ms = value
            .get("expires_at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("grant.expires_at_ms must be an unsigned integer"))?;
        Ok(Self {
            scope,
            expires_at_ms,
        })
    }
}

/// The outcome of admitting (or refusing) one guest grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// The grant is live and in scope; the guest is admitted.
    Admitted {
        /// The grant that admitted the guest.
        grant: GuestGrant,
        /// Human-readable reason; never empty.
        reason: String,
    },
    /// The grant is present but does not admit: it is expired, or its scope is
    /// not a guest/contractor scope.
    Denied {
        /// The grant that was refused — kept so the denial is auditable.
        grant: GuestGrant,
        /// Stable machine-readable reason code.
        reason_code: &'static str,
        /// Human-readable reason; never empty.
        reason: String,
    },
}

impl Decision {
    /// `"admitted"` or `"denied"`.
    pub fn status(&self) -> &'static str {
        match self {
            Self::Admitted { .. } => "admitted",
            Self::Denied { .. } => "denied",
        }
    }

    /// True only when the guest was admitted.
    pub fn admits(&self) -> bool {
        matches!(self, Self::Admitted { .. })
    }

    /// True only when the guest was refused.
    pub fn denies(&self) -> bool {
        matches!(self, Self::Denied { .. })
    }

    /// Stable machine-readable reason code.
    pub fn reason_code(&self) -> &'static str {
        match self {
            Self::Admitted { .. } => REASON_ADMITTED,
            Self::Denied { reason_code, .. } => reason_code,
        }
    }

    /// Human-readable reason; never empty.
    pub fn reason(&self) -> &str {
        match self {
            Self::Admitted { reason, .. } | Self::Denied { reason, .. } => reason,
        }
    }

    /// The grant this decision is about, present even when it is denied.
    pub fn grant(&self) -> &GuestGrant {
        match self {
            Self::Admitted { grant, .. } | Self::Denied { grant, .. } => grant,
        }
    }

    /// Serialize this decision into an auditable receipt. A denial still names
    /// the grant, keeps its deadline, and carries a non-empty reason: it is
    /// reported, never dropped in silence.
    pub fn to_receipt(&self) -> Value {
        let grant = self.grant();
        json!({
            "schema": SCHEMA,
            "status": self.status(),
            "admitted": self.admits(),
            "reason_code": self.reason_code(),
            "reason": self.reason(),
            "scope": grant.scope,
            "expires_at_ms": grant.expires_at_ms,
        })
    }
}

/// Decide whether one guest grant admits its holder at `now_ms`
/// (milliseconds since the Unix epoch).
///
/// Pure and fail-closed: no clock, no I/O, no state. Checks run in this order:
///
/// 1. **Expiry first.** If `grant.expires_at_ms <= now_ms` the guest is denied
///    with [`REASON_EXPIRED`]. The presence of a grant record never admits an
///    expired guest, and the deadline instant itself is already expired.
/// 2. **Scope second.** If the grant's scope is not one of [`ALLOWED_SCOPES`],
///    the guest is denied with [`REASON_OUT_OF_SCOPE`], even with a live
///    deadline.
/// 3. Otherwise the grant is live and in scope, and the guest is admitted with
///    [`REASON_ADMITTED`].
pub fn admit(grant: &GuestGrant, now_ms: u64) -> Decision {
    if grant.expires_at_ms <= now_ms {
        return Decision::Denied {
            reason_code: REASON_EXPIRED,
            reason: format!(
                "guest scope '{}' expired at {} (now {})",
                grant.scope, grant.expires_at_ms, now_ms
            ),
            grant: grant.clone(),
        };
    }
    if !scope_allowed(&grant.scope) {
        return Decision::Denied {
            reason_code: REASON_OUT_OF_SCOPE,
            reason: format!(
                "guest scope '{}' is not a guest/contractor scope",
                grant.scope
            ),
            grant: grant.clone(),
        };
    }
    Decision::Admitted {
        reason: format!(
            "guest scope '{}' is live until {} (now {})",
            grant.scope, grant.expires_at_ms, now_ms
        ),
        grant: grant.clone(),
    }
}

/// CLI-shaped entry point: read a grant and the current time from a JSON
/// object, decide admission, and return the receipt.
///
/// Accepted shapes are a nested `{"grant": {...}, "now_ms": …}` or the same
/// fields flat at the top level. `now_ms` is always required: omitting it is an
/// error, not a reason to assume the grant is still live.
pub fn run(args: &Value) -> Result<Value> {
    let now_ms = args
        .get("now_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'now_ms' unsigned integer"))?;
    let grant_value = args.get("grant").unwrap_or(args);
    let grant = GuestGrant::from_value(grant_value)?;
    Ok(admit(&grant, now_ms).to_receipt())
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid guest-sharing arguments: {err}"))?;
    run(&args)
}
