//! Wave-6 F80 — buyer evidence room: claims resolve to artefacts, stale ones demote.
//!
//! A buyer needs to know which claims in an evidence room are backed by a real
//! artefact *right now*. This module answers that question from values only:
//! every claim carries the artefact it points at and the instant that backing
//! expires. [`resolve`] walks the claims in input order and emits a receipt in
//! which each claim is either `resolved` or `demoted`, with a stable reason code
//! and a human reason naming the claim.
//!
//! Two honesty rules shape it:
//!
//! * **A demotion is reported, not dropped.** A demoted claim keeps its `id`,
//!   its artefact slot and its deadline in the receipt, so a reader can always
//!   see what was demoted and why.
//! * **An absent artefact is not silently assumed.** A claim with no artefact
//!   is demoted as `unresolved`, not rendered as if it were backed.
//!
//! The module depends only on `anyhow` and `serde_json`, names no other module,
//! and does no I/O, clock reads or model work. It can be compiled on its own or
//! pulled into a test directly with `#[path]`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-evidence-room/1";

/// Status label for a claim backed by a live artefact.
pub const STATUS_RESOLVED: &str = "resolved";
/// Status label for a claim a buyer must not rely on.
pub const STATUS_DEMOTED: &str = "demoted";

/// Stable reason code for a claim backed by a live artefact.
pub const REASON_RESOLVED: &str = "resolved";
/// Stable reason code for a claim with no artefact.
pub const REASON_UNRESOLVED: &str = "unresolved";
/// Stable reason code for a claim whose artefact backing has expired.
pub const REASON_EXPIRED: &str = "expired";

/// One claim in the buyer evidence room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// Stable identity of the claim. Echoed into every receipt row.
    pub id: String,
    /// Artefact that backs the claim. `None` means the claim is unbacked.
    pub artefact: Option<String>,
    /// Instant (milliseconds since epoch) at which this backing expires.
    pub expires_at_ms: u64,
}

impl Claim {
    /// Read a [`Claim`] from a JSON object with `id`, `artefact` and
    /// `expires_at_ms` fields. Missing or wrongly typed fields are an error,
    /// not a default: a claim whose backing is unknown must not be trusted.
    pub fn from_value(value: &Value) -> Result<Self> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| anyhow!("claim.id must be a non-empty string"))?
            .to_owned();
        let artefact = match value.get("artefact") {
            None | Some(Value::Null) => None,
            Some(Value::String(artefact)) if !artefact.is_empty() => Some(artefact.clone()),
            _ => {
                return Err(anyhow!("claim.artefact must be a non-empty string or null"));
            }
        };
        let expires_at_ms = value
            .get("expires_at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("claim.expires_at_ms must be a non-negative integer"))?;
        Ok(Self {
            id,
            artefact,
            expires_at_ms,
        })
    }
}

/// The resolution of one claim, kept auditable even when demoted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// The claim this row is about.
    pub claim: Claim,
    /// [`STATUS_RESOLVED`] or [`STATUS_DEMOTED`].
    pub status: &'static str,
    /// Stable machine-readable reason code.
    pub reason_code: &'static str,
    /// Non-empty human reason.
    pub reason: String,
}

impl Resolution {
    /// True only when the claim was demoted.
    pub fn is_demoted(&self) -> bool {
        self.status == STATUS_DEMOTED
    }

    /// Serialize into an auditable receipt row. A demoted claim is still named
    /// and timed: it is reported, not dropped in silence.
    pub fn to_receipt(&self) -> Value {
        json!({
            "id": self.claim.id,
            "artefact": self.claim.artefact,
            "expires_at_ms": self.claim.expires_at_ms,
            "status": self.status,
            "demoted": self.is_demoted(),
            "reason_code": self.reason_code,
            "reason": self.reason,
        })
    }
}

/// Decide a claim's status, reason code and human reason at `now_ms`.
///
/// Expiry is checked first, so a claim past its deadline is always demoted as
/// `expired` even if it also lacks an artefact. A live claim with no artefact
/// is demoted as `unresolved`; only a live, backed claim is `resolved`.
fn classify(claim: &Claim, now_ms: u64) -> (&'static str, &'static str, String) {
    if now_ms >= claim.expires_at_ms {
        (
            STATUS_DEMOTED,
            REASON_EXPIRED,
            format!(
                "claim '{}' demoted: artefact backing expired at {} (now {})",
                claim.id, claim.expires_at_ms, now_ms
            ),
        )
    } else if let Some(artefact) = claim.artefact.as_deref() {
        (
            STATUS_RESOLVED,
            REASON_RESOLVED,
            format!("claim '{}' resolves to artefact '{}'", claim.id, artefact),
        )
    } else {
        (
            STATUS_DEMOTED,
            REASON_UNRESOLVED,
            format!("claim '{}' demoted: no artefact resolves it", claim.id),
        )
    }
}

/// Resolve every claim at `now_ms`, preserving input order.
///
/// The receipt carries the schema tag, the observed time, per-claim counts, a
/// `complete` flag (true only when no claim was demoted), and one row per claim
/// from [`Resolution::to_receipt`]. An empty claim list is complete by
/// construction.
pub fn resolve(claims: &[Claim], now_ms: u64) -> Value {
    let resolutions: Vec<Resolution> = claims
        .iter()
        .map(|claim| {
            let (status, reason_code, reason) = classify(claim, now_ms);
            Resolution {
                claim: claim.clone(),
                status,
                reason_code,
                reason,
            }
        })
        .collect();
    let demoted_count = resolutions.iter().filter(|row| row.is_demoted()).count();
    let resolved_count = resolutions.len() - demoted_count;
    let rows: Vec<Value> = resolutions.iter().map(Resolution::to_receipt).collect();

    json!({
        "schema": SCHEMA,
        "now_ms": now_ms,
        "claim_count": resolutions.len(),
        "resolved_count": resolved_count,
        "demoted_count": demoted_count,
        "complete": demoted_count == 0,
        "claims": rows,
    })
}

/// Build an evidence-room receipt from JSON args.
///
/// Args must be an object with a `now_ms` non-negative integer and a `claims`
/// array. Each claim is the object described by [`Claim::from_value`]. Malformed
/// args return an error instead of a partial receipt.
pub fn run(args: &Value) -> Result<Value> {
    let raw = args
        .get("claims")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("args must carry a claims array"))?;
    let now_ms = args
        .get("now_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("args.now_ms must be a non-negative integer"))?;

    let mut claims = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        claims.push(Claim::from_value(item).map_err(|err| anyhow!("claim {index}: {err}"))?);
    }
    Ok(resolve(&claims, now_ms))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid evidence-room arguments: {err}"))?;
    run(&args)
}
