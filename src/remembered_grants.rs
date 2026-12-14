//! Wave-6 HA-38 remembered grants: the pure core that decides whether a
//! remembered approval lets a caller skip a prompt.
//!
//! A grant is remembered for one exact pattern at one tier, until an
//! expiry, unless it is revoked. [`may_skip`] answers `true` only when
//! every condition holds: the pattern matches byte for byte, the tier
//! is grantable (`tier < 3`), the grant is not revoked, and the current
//! time is strictly before its expiry.
//!
//! # Deny wins
//!
//! Any deny signal among the exact-match grants wins over any allow
//! signal, regardless of order: a revoked grant, a grant at whose
//! expiry the decision time has arrived, or a grant carrying a tier of
//! `3` or more vetoes the skip even when a fresh grant sits beside it.
//! A request at tier `3` or more is itself a deny signal — `T3`-class
//! calls are never grantable, however fresh an exact grant is.
//!
//! Matching is exact on both axes: a grant for a different pattern
//! never matches, and a grant recorded at a different grantable tier
//! neither allows nor denies a request at this tier. An empty pattern
//! never matches anything.
//!
//! This module is pure: it reads no files, touches no network and
//! reads no clock — `now_ms` is supplied by the caller. The expiry
//! instant itself is already expired, so `now_ms == expires_at_ms`
//! never skips. [`run`] is the JSON-shaped entry point a caller wires
//! to a transport.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-remembered-grants/1";

/// Stable reason code for an allowed skip: an exact, fresh grant covers it.
pub const REASON_EXACT_FRESH_GRANT: &str = "exact_fresh_grant";
/// Stable reason code for a refusal: no exact, fresh grant covers the call.
pub const REASON_NO_EXACT_FRESH_GRANT: &str = "no_exact_fresh_grant";
/// Stable reason code for a refusal: tier `3` or more is never grantable.
pub const REASON_TIER_NEVER_GRANTABLE: &str = "tier_never_grantable";
/// Stable reason code for a refusal: a revoked exact-match grant vetoes it.
pub const REASON_REVOKED_DENY_WINS: &str = "revoked_deny_wins";
/// Stable reason code for a refusal: an exact-match grant at its expiry vetoes it.
pub const REASON_EXPIRED_DENY_WINS: &str = "expired_deny_wins";

/// One remembered approval: one exact pattern at one tier, expiring and
/// revocable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The exact pattern this grant covers. Matching is string equality;
    /// an empty pattern never matches anything.
    pub pattern: String,
    /// The tier this grant was recorded at. A grant at tier `3` or more
    /// carries a deny signal and can never allow a skip.
    pub tier: u8,
    /// When the grant expires, in milliseconds since the Unix epoch. The
    /// grant is live only while the decision time is strictly before
    /// this instant.
    pub expires_at_ms: u64,
    /// Whether this grant has been revoked. A revoked exact-match grant
    /// vetoes a skip even beside a fresh grant.
    pub revoked: bool,
}

/// The outcome of evaluating the grants for one concrete call.
struct Evaluation {
    may_skip: bool,
    reason_code: &'static str,
    reason: String,
}

/// Evaluate `grants` for a call to `pattern` at `tier` at `now_ms`.
///
/// The scan is order-independent for the outcome: every exact-match
/// grant is inspected, a deny signal from any of them vetoes the skip,
/// and only when no deny signal appears does a fresh grant at the
/// requested tier allow it. The first deny signal in list order names
/// the reason code, so a receipt is deterministic for a given list.
fn evaluate(grants: &[Grant], pattern: &str, tier: u8, now_ms: u64) -> Evaluation {
    if tier >= 3 {
        return Evaluation {
            may_skip: false,
            reason_code: REASON_TIER_NEVER_GRANTABLE,
            reason: format!("tier {tier} is never grantable; T3-class calls prompt every time"),
        };
    }
    if pattern.is_empty() {
        return Evaluation {
            may_skip: false,
            reason_code: REASON_NO_EXACT_FRESH_GRANT,
            reason: "an empty pattern never matches a remembered grant".to_string(),
        };
    }

    let mut allowed = false;
    let mut deny: Option<(&'static str, String)> = None;
    for grant in grants.iter().filter(|grant| grant.pattern == pattern) {
        if grant.revoked {
            deny.get_or_insert((
                REASON_REVOKED_DENY_WINS,
                format!("an exact grant for `{pattern}` is revoked; deny wins"),
            ));
        } else if grant.tier >= 3 {
            deny.get_or_insert((
                REASON_TIER_NEVER_GRANTABLE,
                format!(
                    "an exact grant for `{pattern}` carries tier {}; \
                     tier 3 or more is never grantable",
                    grant.tier
                ),
            ));
        } else if now_ms >= grant.expires_at_ms {
            deny.get_or_insert((
                REASON_EXPIRED_DENY_WINS,
                format!(
                    "an exact grant for `{pattern}` expired at {} ms; \
                     decision time {now_ms} ms is not before expiry, so deny wins",
                    grant.expires_at_ms
                ),
            ));
        } else if grant.tier == tier {
            allowed = true;
        }
        // A fresh exact-match grant at a different grantable tier neither
        // allows this request nor denies it.
    }

    match deny {
        Some((reason_code, reason)) => Evaluation {
            may_skip: false,
            reason_code,
            reason,
        },
        None if allowed => Evaluation {
            may_skip: true,
            reason_code: REASON_EXACT_FRESH_GRANT,
            reason: format!(
                "a fresh grant covers `{pattern}` exactly at tier {tier} \
                 until {} ms",
                grants
                    .iter()
                    .find(|grant| {
                        grant.pattern == pattern
                            && grant.tier == tier
                            && !grant.revoked
                            && now_ms < grant.expires_at_ms
                    })
                    .map(|grant| grant.expires_at_ms)
                    .unwrap_or(now_ms)
            ),
        },
        None => Evaluation {
            may_skip: false,
            reason_code: REASON_NO_EXACT_FRESH_GRANT,
            reason: format!(
                "no fresh grant covers `{pattern}` exactly at tier {tier}; the call must prompt"
            ),
        },
    }
}

/// Whether a remembered grant lets a caller skip the prompt for a call
/// to `pattern` at `tier` at `now_ms` (milliseconds since the Unix
/// epoch). Pure and fail-closed.
///
/// `true` only when the tier is grantable (`tier < 3`), some grant
/// names the exact pattern at the exact tier, and no exact-match grant
/// carries a deny signal — revoked, expired at `now_ms`, or recorded
/// at tier `3` or more. Any deny signal wins over any fresh grant.
/// The expiry instant itself is already expired.
pub fn may_skip(grants: &[Grant], pattern: &str, tier: u8, now_ms: u64) -> bool {
    evaluate(grants, pattern, tier, now_ms).may_skip
}

/// Read one grant from a JSON object with `pattern` (or `tool`), `tier`
/// and `expires_at_ms`, plus an optional `revoked` flag defaulting to
/// `false`. Missing or wrongly typed fields are an error, not a
/// default: a grant with an unknown expiry must not be treated as fresh.
fn parse_grant(entry: &Value) -> Result<Grant> {
    let pattern = entry
        .get("pattern")
        .or_else(|| entry.get("tool"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("grant.pattern must be a string"))?
        .to_string();
    let tier = entry
        .get("tier")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("grant.tier must be an unsigned integer"))?;
    let tier = u8::try_from(tier).map_err(|_| anyhow!("grant.tier must fit in a u8"))?;
    let expires_at_ms = entry
        .get("expires_at_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("grant.expires_at_ms must be an unsigned integer"))?;
    let revoked = match entry.get("revoked") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(revoked)) => *revoked,
        Some(_) => bail!("grant.revoked must be a boolean"),
    };
    Ok(Grant {
        pattern,
        tier,
        expires_at_ms,
        revoked,
    })
}

/// Read the caller's grants. An absent `grants` array means no grants,
/// unless the call itself carries a single grant's fields at the top
/// level. A malformed entry fails the call.
fn parse_grants(args: &Value) -> Result<Vec<Grant>> {
    match args.get("grants") {
        None | Some(Value::Null) => {
            if args.get("expires_at_ms").is_some() {
                Ok(vec![parse_grant(args)?])
            } else {
                Ok(Vec::new())
            }
        }
        Some(Value::Array(entries)) => entries.iter().map(parse_grant).collect(),
        Some(_) => bail!("`grants` must be an array"),
    }
}

/// JSON-shaped entry point: read the grants, the requested pattern and
/// tier, and the decision time from a JSON object, decide, and return
/// the receipt.
///
/// Accepted shape:
/// `{"pattern": "run_command", "tier": 2, "now_ms": 1500, "grants":
/// [{"pattern": "run_command", "tier": 2, "expires_at_ms": 2000,
/// "revoked": false}]}`.
/// The pattern may also be supplied as `"tool"`, each grant's pattern
/// likewise, and a single top-level grant may stand in for the
/// `grants` array. `pattern`, `tier` and `now_ms` (or its `now` alias)
/// are required: omitting them is an error, not a guess. The receipt
/// always carries `may_skip`, a `status` (`"skipped"` or `"prompt"`),
/// a stable `reason_code`, a human `reason`, and the evaluated call,
/// so a refusal can be audited without re-deriving anything.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("a remembered-grants call needs a JSON object");
    }
    let pattern = args
        .get("pattern")
        .or_else(|| args.get("tool"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'pattern' string"))?;
    let tier = args
        .get("tier")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'tier' unsigned integer"))?;
    let tier = u8::try_from(tier).map_err(|_| anyhow!("'tier' must fit in a u8"))?;
    let now_ms = args
        .get("now_ms")
        .or_else(|| args.get("now"))
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'now_ms' unsigned integer"))?;
    let grants = parse_grants(args)?;

    let evaluation = evaluate(&grants, pattern, tier, now_ms);
    let status = if evaluation.may_skip {
        "skipped"
    } else {
        "prompt"
    };
    Ok(json!({
        "schema": SCHEMA,
        "may_skip": evaluation.may_skip,
        "skippable": evaluation.may_skip,
        "allowed": evaluation.may_skip,
        "status": status,
        "reason_code": evaluation.reason_code,
        "reason": evaluation.reason,
        "pattern": pattern,
        "tier": tier,
        "now_ms": now_ms,
        "grant_count": grants.len(),
    }))
}
