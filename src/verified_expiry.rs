//! Verified expiry: a recorded fact stops being trusted when its evidence changes.
//!
//! A fact in the vault is only as current as the evidence it was verified
//! against. This module records that evidence as a hash and re-checks it on
//! read. When the hash still matches, the fact is kept; when it differs, the
//! fact is expired with an explicit, auditable reason — never silently
//! dropped, never quietly kept.
//!
//! The module is deliberately pure: no files, no network, no model. It takes a
//! [`Fact`] and the current evidence hash, and returns a [`Decision`]. A CLI
//! caller reads those values from argv or stdin and turns the decision into a
//! receipt with [`run`] or [`run_json`].
//!
//! Two honesty rules shape it:
//!
//! * **Expiry is stated, not omitted.** An expired fact still appears in the
//!   receipt with its `id`, its recorded `expires_at`, a reason code, and a
//!   human reason naming both hashes. A caller can always audit why it died.
//! * **Unchanged evidence is not silently assumed.** A kept fact carries its
//!   own reason code, so a reader can tell "checked and still valid" from
//!   "never checked".

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-verified-expiry/1";

/// Stable reason code for a kept fact: the evidence hash matched.
pub const REASON_EVIDENCE_UNCHANGED: &str = "evidence_unchanged";
/// Stable reason code for an expired fact: the evidence hash changed.
pub const REASON_EVIDENCE_CHANGED: &str = "evidence_changed";

/// A fact previously verified against a piece of evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    /// Stable identity of the fact. Echoed into every receipt so an expiry is
    /// attributable rather than silent.
    pub id: String,
    /// Hash of the evidence the fact was verified against.
    pub evidence_hash: String,
    /// Recorded deadline (milliseconds since epoch) for this verification.
    pub expires_at: i64,
}

impl Fact {
    /// Read a [`Fact`] from a JSON object with `id`, `evidence_hash` and
    /// `expires_at` fields. Missing or wrongly typed fields are an error, not
    /// a default: a fact whose evidence is unknown must not be trusted.
    pub fn from_value(value: &Value) -> Result<Self> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("fact.id must be a string"))?
            .to_string();
        let evidence_hash = value
            .get("evidence_hash")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("fact.evidence_hash must be a string"))?
            .to_string();
        let expires_at = value
            .get("expires_at")
            .and_then(Value::as_i64)
            .ok_or_else(|| anyhow!("fact.expires_at must be an integer"))?;
        Ok(Self {
            id,
            evidence_hash,
            expires_at,
        })
    }
}

/// The outcome of re-checking a fact against current evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// The evidence hash matched: the fact remains verified.
    Kept { fact: Fact, reason: String },
    /// The evidence hash changed: the fact can no longer be trusted.
    Expired {
        fact: Fact,
        current_evidence_hash: String,
        reason: String,
    },
}

impl Decision {
    /// `"kept"` or `"expired"`.
    pub fn status(&self) -> &'static str {
        match self {
            Self::Kept { .. } => "kept",
            Self::Expired { .. } => "expired",
        }
    }

    /// True only when the evidence changed and the fact was expired.
    pub fn is_expired(&self) -> bool {
        matches!(self, Self::Expired { .. })
    }

    /// Stable machine-readable reason code, for callers that do not parse prose.
    pub fn reason_code(&self) -> &'static str {
        match self {
            Self::Kept { .. } => REASON_EVIDENCE_UNCHANGED,
            Self::Expired { .. } => REASON_EVIDENCE_CHANGED,
        }
    }

    /// Human-readable reason; never empty.
    pub fn reason(&self) -> &str {
        match self {
            Self::Kept { reason, .. } | Self::Expired { reason, .. } => reason,
        }
    }

    /// The fact this decision is about, present even when it is expired.
    pub fn fact(&self) -> &Fact {
        match self {
            Self::Kept { fact, .. } | Self::Expired { fact, .. } => fact,
        }
    }

    /// Serialize this decision into an auditable receipt. An expired fact is
    /// still named and timed — it is reported, not dropped in silence.
    pub fn to_receipt(&self) -> Value {
        let fact = self.fact();
        let current = match self {
            Self::Kept { .. } => fact.evidence_hash.as_str(),
            Self::Expired {
                current_evidence_hash,
                ..
            } => current_evidence_hash.as_str(),
        };
        json!({
            "schema": SCHEMA,
            "id": fact.id,
            "status": self.status(),
            "expired": self.is_expired(),
            "reason_code": self.reason_code(),
            "reason": self.reason(),
            "evidence_hash": fact.evidence_hash,
            "current_evidence_hash": current,
            "expires_at": fact.expires_at,
        })
    }
}

/// Re-check a fact against the evidence hash observed now.
///
/// A match keeps the fact with an explicit `evidence_unchanged` reason. A
/// difference expires it with an `evidence_changed` reason naming both the
/// recorded and the current hash, so the expiry can never be mistaken for a
/// clean removal.
pub fn recheck(fact: &Fact, current_evidence_hash: &str) -> Decision {
    if fact.evidence_hash == current_evidence_hash {
        Decision::Kept {
            fact: fact.clone(),
            reason: format!(
                "fact '{}' is still verified: evidence hash {} is unchanged",
                fact.id, fact.evidence_hash
            ),
        }
    } else {
        Decision::Expired {
            fact: fact.clone(),
            current_evidence_hash: current_evidence_hash.to_string(),
            reason: format!(
                "fact '{}' expired: evidence changed from {} to {}",
                fact.id, fact.evidence_hash, current_evidence_hash
            ),
        }
    }
}

/// CLI-shaped entry point: read a fact and the current evidence hash from a
/// JSON object, re-check it, and return the receipt.
///
/// Accepted shapes are a nested `{"fact": {...}, "current_evidence_hash": "…"}`
/// or the same fields flat at the top level. `current_evidence_hash` is always
/// required: omitting it is an error, not a reason to assume the evidence is
/// unchanged.
pub fn run(args: &Value) -> Result<Value> {
    let current = args
        .get("current_evidence_hash")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'current_evidence_hash' string"))?;
    let fact_value = args.get("fact").unwrap_or(args);
    let fact = Fact::from_value(fact_value)?;
    Ok(recheck(&fact, current).to_receipt())
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid verified-expiry arguments: {err}"))?;
    run(&args)
}
