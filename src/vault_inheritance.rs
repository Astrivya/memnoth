//! Wave-6 F10 vault inheritance: a recorded transfer takes effect only after its
//! grace period has passed and no veto stands against it.
//!
//! A [`Transfer`] names who a vault passes from and to, when it was recorded,
//! and whether the owner vetoed it. [`inherit`] is the gate a caller consults
//! before moving anything: it allows the transfer only when the grace period
//! has elapsed at the caller's clock reading and `vetoed` is false. Every
//! other case is an explicit refusal with a reason — never a silent no-op.
//!
//! The module is deliberately pure: no files, no network, no model. It takes a
//! [`Transfer`] and a timestamp, and returns a [`Decision`]. A CLI caller
//! reads those values from argv or stdin and turns the decision into a
//! receipt with [`run`].
//!
//! Two rules shape it:
//!
//! * **A veto outranks the clock.** A vetoed transfer is refused at every
//!   later reading, however far past the grace period. Waiting cannot wash a
//!   veto out.
//! * **Early is refused, not queued.** A transfer checked before its grace
//!   period ends is refused with the time remaining stated, so a caller can
//!   tell "not yet" apart from "never".

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-vault-inheritance/1";

/// How long a transfer must sit before it can take effect, in milliseconds
/// (30 days). A transfer recorded at `at_ms` is eligible at
/// `at_ms + GRACE_PERIOD_MS`, inclusive.
pub const GRACE_PERIOD_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

/// Stable reason code for an allowed transfer: grace passed, no veto.
pub const REASON_GRACE_PASSED: &str = "grace_passed";
/// Stable reason code for a refusal: the owner vetoed the transfer.
pub const REASON_VETOED: &str = "vetoed";
/// Stable reason code for a refusal: the grace period has not elapsed yet.
pub const REASON_GRACE_NOT_PASSED: &str = "grace_not_passed";
/// Stable reason code for a refusal: a blank `from` or `to`.
pub const REASON_INVALID_TRANSFER: &str = "invalid_transfer";

/// A recorded vault transfer and whether it was vetoed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    /// Who the vault passes from. Must be non-blank for [`inherit`] to allow.
    pub from: String,
    /// Who the vault passes to. Must be non-blank for [`inherit`] to allow.
    pub to: String,
    /// When the transfer was recorded, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    /// Whether the owner vetoed this transfer. A veto refuses the transfer
    /// at every clock reading.
    pub vetoed: bool,
}

impl Transfer {
    /// Read a [`Transfer`] from a JSON object with `from`, `to`, `at_ms` and
    /// `vetoed` fields. `vetoed` may be omitted and defaults to false; the
    /// other fields are required and wrongly typed fields are an error, not
    /// a guessed default.
    pub fn from_value(value: &Value) -> Result<Self> {
        let from = value
            .get("from")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("transfer.from must be a string"))?
            .to_string();
        let to = value
            .get("to")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("transfer.to must be a string"))?
            .to_string();
        let at_ms = value
            .get("at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("transfer.at_ms must be an unsigned integer"))?;
        let vetoed = match value.get("vetoed") {
            None | Some(Value::Null) => false,
            Some(b) => b
                .as_bool()
                .ok_or_else(|| anyhow!("transfer.vetoed must be a boolean"))?,
        };
        Ok(Self {
            from,
            to,
            at_ms,
            vetoed,
        })
    }

    /// The first clock reading at which this transfer can take effect,
    /// assuming no veto: `at_ms + GRACE_PERIOD_MS`, saturating.
    pub fn eligible_at_ms(&self) -> u64 {
        self.at_ms.saturating_add(GRACE_PERIOD_MS)
    }
}

/// The outcome of consulting [`inherit`] about a transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// The grace period has passed and no veto stands: the transfer may
    /// take effect.
    Allowed,
    /// The transfer may not take effect. The string is a human-readable
    /// reason naming why — a veto, the time remaining, or a blank party.
    Refused(String),
}

impl Decision {
    /// True only for [`Decision::Allowed`].
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allowed)
    }

    /// `"allowed"` or `"refused"`.
    pub fn status(&self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Refused(_) => "refused",
        }
    }

    /// The refusal reason, or `None` when allowed. Never an empty string
    /// when present: a refusal always says why.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Allowed => None,
            Self::Refused(reason) => Some(reason),
        }
    }
}

/// Decide whether a transfer may take effect at `now_ms`.
///
/// Allowed only when no veto stands against the transfer and the grace
/// period has passed: `now_ms >= at_ms + GRACE_PERIOD_MS`. A veto is checked
/// first, so a vetoed transfer is refused however late the reading. A
/// reading before the transfer was recorded is simply early — the remaining
/// time covers it — and is refused rather than trusted.
///
/// This is a pure gate: it moves nothing. Acting on an `Allowed` decision —
/// re-owned records, key handover, notifications — belongs to the caller.
pub fn inherit(t: &Transfer, now_ms: u64) -> Decision {
    if t.vetoed {
        return Decision::Refused(format!(
            "transfer from '{}' to '{}' is vetoed and cannot take effect",
            t.from, t.to
        ));
    }
    if t.from.trim().is_empty() || t.to.trim().is_empty() {
        return Decision::Refused(
            "transfer needs a non-blank 'from' and 'to' before it can take effect".to_string(),
        );
    }
    let eligible_at_ms = t.eligible_at_ms();
    if now_ms < eligible_at_ms {
        return Decision::Refused(format!(
            "grace period has not passed: transfer at {} ms becomes eligible at {} ms ({} ms remain)",
            t.at_ms,
            eligible_at_ms,
            eligible_at_ms - now_ms
        ));
    }
    Decision::Allowed
}

/// Stable machine-readable reason code for a decision about `t`. Mirrors the
/// order of checks in [`inherit`], so the code always agrees with the
/// outcome the gate produced.
fn reason_code(t: &Transfer, decision: &Decision) -> &'static str {
    match decision {
        Decision::Allowed => REASON_GRACE_PASSED,
        Decision::Refused(_) => {
            if t.vetoed {
                REASON_VETOED
            } else if t.from.trim().is_empty() || t.to.trim().is_empty() {
                REASON_INVALID_TRANSFER
            } else {
                REASON_GRACE_NOT_PASSED
            }
        }
    }
}

/// Serialize a decision into an auditable receipt. A refused transfer is
/// still named and timed — reported, not dropped in silence.
fn to_receipt(t: &Transfer, decision: &Decision, now_ms: u64) -> Value {
    let reason = match decision {
        Decision::Allowed => format!(
            "grace period passed: transfer from '{}' to '{}' at {} ms is eligible at {} ms and no veto is recorded",
            t.from,
            t.to,
            t.at_ms,
            t.eligible_at_ms()
        ),
        Decision::Refused(reason) => reason.clone(),
    };
    json!({
        "schema": SCHEMA,
        "status": decision.status(),
        "allowed": decision.is_allowed(),
        "reason_code": reason_code(t, decision),
        "reason": reason,
        "from": t.from,
        "to": t.to,
        "at_ms": t.at_ms,
        "vetoed": t.vetoed,
        "now_ms": now_ms,
        "grace_period_ms": GRACE_PERIOD_MS,
        "eligible_at_ms": t.eligible_at_ms(),
    })
}

/// CLI-shaped entry point: read a transfer and the current clock reading
/// from a JSON object, decide, and return the receipt.
///
/// Accepted shapes are a nested `{"transfer": {...}, "now_ms": …}` or the
/// transfer fields flat at the top level; `now_ms` (alias `now`) is always
/// required. A refusal is a receipt, not an error: `Err` is reserved for a
/// malformed call, such as a missing clock or a wrongly typed field.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("a vault-inheritance call needs a JSON object");
    }
    let now_ms = match args.get("now_ms").or_else(|| args.get("now")) {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| anyhow!("`now_ms` must be an unsigned integer"))?,
        None => bail!("missing 'now_ms' unsigned integer"),
    };
    let transfer_value = args.get("transfer").unwrap_or(args);
    let transfer = Transfer::from_value(transfer_value)?;
    let decision = inherit(&transfer, now_ms);
    Ok(to_receipt(&transfer, &decision, now_ms))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid vault-inheritance arguments: {err}"))?;
    run(&args)
}
