//! Wave-6 P0-01 — stop-claims core: grade caller-supplied claims against
//! caller-supplied gate evidence, one lane at a time.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it does not scan the tree, read a gate receipt,
//! authenticate a principal, or decide that a gate passed. The caller states,
//! per lane, whether an executed gate receipt exists; this module only refuses
//! a claim whose lane is not gated and names the lane and the claim it refused.
//!
//! The item's narrow rule is truthful copy per lane: no per-team or governed
//! claim until it is gated. The paid-plan analogue is carried by the same
//! `gated` flag — a caller marks the lane ungated and the paid claim is refused
//! rather than presented as active. A `gated: true` flag only records what the
//! caller supplied; it is not a receipt this module verified.
//!
//! This module owns no files, clock, network or process. It is a pure function
//! of the JSON value passed to [`run`].

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-p0-01-claim-gate/1";

/// Reason recorded for every ungated claim.
pub const UNGATED: &str = "ungated_claim";

/// Note carried by an honest empty receipt.
pub const EMPTY_NOTE: &str =
    "No claims supplied: nothing was graded, so no per-lane claim is allowed.";

struct Claim<'a> {
    lane: &'a str,
    claim: &'a str,
    gated: bool,
}

/// Parse the caller's per-lane claims. A missing `claims` key means no claims;
/// a malformed one is a named error, never an empty-looking receipt.
fn claims_from(args: &Value) -> Result<Vec<Claim<'_>>> {
    let Some(raw) = args.get("claims") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Some(rows) = raw.as_array() else {
        bail!("claim gate 'claims' must be an array");
    };
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            let lane = row
                .get("lane")
                .and_then(Value::as_str)
                .filter(|lane| !lane.trim().is_empty())
                .ok_or_else(|| anyhow!("claim gate claims[{index}] needs a non-empty lane"))?;
            let claim = row
                .get("claim")
                .and_then(Value::as_str)
                .filter(|claim| !claim.trim().is_empty())
                .ok_or_else(|| anyhow!("claim gate claims[{index}] needs a non-empty claim"))?;
            let gated = row
                .get("gated")
                .and_then(Value::as_bool)
                .ok_or_else(|| anyhow!("claim gate claims[{index}] needs a boolean 'gated'"))?;
            Ok(Claim { lane, claim, gated })
        })
        .collect()
}

/// Grade caller-supplied claims and return an auditable receipt.
///
/// `args` is an object with an optional `claims` array of
/// `{lane, claim, gated}` rows. `gated` is caller-supplied evidence that an
/// executed gate receipt exists for that lane; this function does not open,
/// verify or invent such a receipt. With no claims it reports `empty` and
/// never a green; otherwise it reports `pass` only when every lane is marked
/// gated, and `refusal` with one named row per ungated claim.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("claim gate args must be a JSON object");
    }
    let claims = claims_from(args)?;
    if claims.is_empty() {
        return Ok(json!({
            "schema": SCHEMA,
            "status": "empty",
            "empty": true,
            "green": false,
            "claim_count": 0,
            "gated_count": 0,
            "claims": [],
            "refused": [],
            "note": EMPTY_NOTE,
        }));
    }

    let mut rows = Vec::with_capacity(claims.len());
    let mut refused = Vec::new();
    let mut gated_count = 0usize;
    for claim in &claims {
        if claim.gated {
            gated_count += 1;
        }
        rows.push(json!({
            "lane": claim.lane,
            "claim": claim.claim,
            "gated": claim.gated,
        }));
        if !claim.gated {
            refused.push(json!({
                "lane": claim.lane,
                "claim": claim.claim,
                "reason": UNGATED,
            }));
        }
    }

    let green = refused.is_empty();
    Ok(json!({
        "schema": SCHEMA,
        "status": if green { "pass" } else { "refusal" },
        "empty": false,
        "green": green,
        "claim_count": claims.len(),
        "gated_count": gated_count,
        "claims": rows,
        "refused": refused,
        "note": if green {
            "Every supplied lane is marked gated by the caller; no gate receipt was verified here."
        } else {
            "Each ungated claim is named with its lane and claim; none may be presented as active."
        },
    }))
}
