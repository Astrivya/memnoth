//! Wave-6 F55 — data trusts: a charter signed by at least two organisations, with
//! the pool funded.
//!
//! [`verdict`] is the whole gate. A trust is `live` only when at least
//! [`MIN_SIGNED_ORGS`] distinct organisations have signed **and** the pool is
//! funded. Anything else is `kill`, and every kill names its gap in the
//! receipt — `insufficient_signers`, `pool_unfunded`, or both — so a refused
//! trust is auditable rather than silent. Live and kill are disjoint, and
//! `reason` is non-null exactly when the verdict is kill.
//!
//! Signer identity is the organisation name, trimmed of surrounding
//! whitespace and compared exactly. A blank name never counts as a signer, no
//! matter what its flags say, and the same organisation signing twice is one
//! signer, not two. The pool is funded when at least one *signed* organisation
//! has `funded` set: money promised by an organisation that has not signed the
//! charter does not fund the pool.
//!
//! This module is pure: no files, no network, no clock, no model. A caller
//! reads charters from a JSON object with [`run`] and turns the [`Value`]
//! receipt into whatever its own surface needs.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-data-trusts/1";

/// Minimum number of distinct signed organisations for a trust to stay live.
pub const MIN_SIGNED_ORGS: usize = 2;

/// Gap named when fewer than [`MIN_SIGNED_ORGS`] distinct organisations signed.
pub const GAP_INSUFFICIENT_SIGNERS: &str = "insufficient_signers";

/// Gap named when no signed organisation funded the pool.
pub const GAP_POOL_UNFUNDED: &str = "pool_unfunded";

/// Gap named when both [`GAP_INSUFFICIENT_SIGNERS`] and [`GAP_POOL_UNFUNDED`]
/// apply; `gaps` still lists each one separately.
pub const GAP_INSUFFICIENT_SIGNERS_AND_POOL_UNFUNDED: &str =
    "insufficient_signers_and_pool_unfunded";

/// One organisation's charter row: whether it signed, and whether it funded
/// the pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Charter {
    /// The organisation. Compared trimmed and case-sensitively; a blank name
    /// never counts as a signer.
    pub org: String,
    /// Whether this organisation signed the charter.
    pub signed: bool,
    /// Whether this organisation funded the pool. Counts only on a signed
    /// row: an unsigned organisation funding the pool does not fund it.
    pub funded: bool,
}

/// Gate a set of charters into a `live`/`kill` receipt.
///
/// Pure and fail-closed. `live` requires at least [`MIN_SIGNED_ORGS`] distinct
/// signed organisations and at least one signed organisation with `funded`
/// set. Every other input is `kill`, with `reason` and `gaps` naming the
/// gap(s): too few distinct signers, an unfunded pool, or both. The charters
/// are echoed verbatim in input order, so a kill can always be traced back to
/// the rows that caused it.
pub fn verdict(charters: &[Charter]) -> Value {
    let mut signed_orgs: Vec<String> = Vec::new();
    let mut funded_orgs: Vec<String> = Vec::new();
    for charter in charters {
        if !charter.signed {
            continue;
        }
        let org = charter.org.trim();
        if org.is_empty() {
            continue;
        }
        if !signed_orgs.iter().any(|known| known == org) {
            signed_orgs.push(org.to_string());
        }
        if charter.funded && !funded_orgs.iter().any(|known| known == org) {
            funded_orgs.push(org.to_string());
        }
    }

    let pool_funded = !funded_orgs.is_empty();
    let mut gaps: Vec<&str> = Vec::new();
    if signed_orgs.len() < MIN_SIGNED_ORGS {
        gaps.push(GAP_INSUFFICIENT_SIGNERS);
    }
    if !pool_funded {
        gaps.push(GAP_POOL_UNFUNDED);
    }
    let live = gaps.is_empty();
    let reason = if live {
        None
    } else if gaps.len() > 1 {
        Some(GAP_INSUFFICIENT_SIGNERS_AND_POOL_UNFUNDED)
    } else {
        Some(gaps[0])
    };

    json!({
        "schema": SCHEMA,
        "verdict": if live { "live" } else { "kill" },
        "live": live,
        "distinct_signed_orgs": signed_orgs.len(),
        "min_signed_orgs": MIN_SIGNED_ORGS,
        "signed_orgs": signed_orgs,
        "pool_funded": pool_funded,
        "funded_orgs": funded_orgs,
        "reason": reason,
        "gaps": gaps,
        "charters": charters.iter().map(|charter| json!({
            "org": charter.org,
            "signed": charter.signed,
            "funded": charter.funded,
        })).collect::<Vec<_>>(),
    })
}

/// CLI-shaped entry point: read charters from a JSON object with a `charters`
/// array (or pass the array directly) and return the [`verdict`] receipt.
///
/// Missing or null `charters` is an empty charter set, which kills naming
/// both gaps. A malformed row — a missing or non-string `org`, or a non-bool
/// `signed`/`funded` — is an error rather than a silently skipped row: an
/// unsigned charter must never be mistaken for a signed one. Absent
/// `signed`/`funded` flags default to `false`, so an incomplete row fails
/// closed.
pub fn run(args: &Value) -> Result<Value> {
    let raw = if args.is_array() {
        args
    } else if args.is_object() {
        args.get("charters").unwrap_or(&Value::Null)
    } else {
        bail!("data-trust input must be a JSON object or array");
    };
    let charters = match raw {
        Value::Null => Vec::new(),
        Value::Array(items) => items
            .iter()
            .map(parse_charter)
            .collect::<Result<Vec<_>>>()?,
        _ => bail!("`charters` must be an array"),
    };
    Ok(verdict(&charters))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json).context("invalid data-trust arguments")?;
    run(&args)
}

/// Decode one charter from `{org, signed, funded}`. `signed` and `funded`
/// default to `false` when absent; `org` is required.
fn parse_charter(value: &Value) -> Result<Charter> {
    if !value.is_object() {
        bail!("each charter must be an object");
    }
    let org = value
        .get("org")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("charter.org must be a string"))?
        .to_string();
    Ok(Charter {
        org,
        signed: bool_field(value, "signed")?,
        funded: bool_field(value, "funded")?,
    })
}

/// A boolean field defaulting to `false` when absent or null; any other type
/// is an error naming the field, never a guess.
fn bool_field(obj: &Value, key: &str) -> Result<bool> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => bail!("`{key}` must be a boolean"),
    }
}
