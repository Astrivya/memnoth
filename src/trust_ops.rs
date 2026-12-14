//! Wave-6 F128 — Trust operations pack: SOC 2 readiness, penetration-test cadence, DPA
//! schedule, vulnerability disclosure, and incident runbooks.
//!
//! This module does not certify anything and it does not audit the evidence
//! behind a control. It measures only what it is given: for every supplied
//! [`Control`], whether an evidence pointer is present. A control with no
//! evidence, or with blank evidence, is reported as a gap — never silently
//! counted as covered, and never upgraded to a readiness claim.
//!
//! Two honesty rules shape every receipt:
//!
//! * **Missing evidence is a gap, stated by id.** The receipt names every
//!   uncovered control in `missing_ids` and `gaps`, with its
//!   `reviewed_at_ms`, so a reader can see exactly what is unproven.
//! * **Counts reconcile.** `covered + missing == total` always, and
//!   `total` is the denominator: it is the number of controls supplied, not
//!   a number chosen to make the ratio look good. An empty pack reports
//!   `0/0`, `ready: false`, and a `not_ready_gaps_remain` claim.
//!
//! The five expected areas live in [`EXPECTED_CONTROL_IDS`]. With no
//! `controls` supplied, [`run`] reports that pack with no evidence attached:
//! every area a gap. A document pack that matches shipped behaviour has to
//! start there — claimed nowhere until evidence is actually supplied.
//!
//! The module is deliberately pure: no files, no network, no model. A caller
//! supplies controls as JSON and receives the readiness receipt.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-trust-ops/1";

/// Stable reason code for a control whose evidence is absent or blank.
pub const REASON_MISSING_EVIDENCE: &str = "missing_evidence";

/// Stable reason code for a control with evidence but no id to attribute it to.
pub const REASON_MISSING_ID: &str = "missing_id";

/// The five trust-operations areas this pack tracks. Presence in this list
/// claims nothing: each area starts as a gap in [`expected_controls`].
pub const EXPECTED_CONTROL_IDS: [&str; 5] = [
    "soc2-readiness",
    "pen-test-cadence",
    "dpa-schedule",
    "vuln-disclosure",
    "incident-runbooks",
];

/// One trust control and the evidence pointer behind it.
///
/// `evidence` is a pointer a reviewer can open (a document id, a ticket, a
/// report path), not the evidence itself. `reviewed_at_ms` is when a person
/// last reviewed that pointer, in milliseconds since the epoch; `0` means no
/// review time was recorded and is echoed as-is rather than invented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Control {
    pub id: String,
    pub evidence: Option<String>,
    pub reviewed_at_ms: u64,
}

impl Control {
    /// A control with no evidence attached: a gap by definition, whatever
    /// any document about it may say.
    pub fn unevidenced(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            evidence: None,
            reviewed_at_ms: 0,
        }
    }

    /// True only when a non-blank evidence pointer is attached to a named
    /// control. `Some("")` and whitespace-only pointers are gaps, not
    /// evidence wearing a costume.
    pub fn is_covered(&self) -> bool {
        !self.id.trim().is_empty()
            && self
                .evidence
                .as_deref()
                .is_some_and(|evidence| !evidence.trim().is_empty())
    }

    /// Stable machine-readable reason when this control is a gap.
    pub fn gap_reason(&self) -> Option<&'static str> {
        if self.is_covered() {
            None
        } else if self.id.trim().is_empty() {
            Some(REASON_MISSING_ID)
        } else {
            Some(REASON_MISSING_EVIDENCE)
        }
    }

    /// `"covered"` or `"missing"`.
    pub fn status(&self) -> &'static str {
        if self.is_covered() {
            "covered"
        } else {
            "missing"
        }
    }

    /// Read a [`Control`] from a JSON object with `id`, `evidence` and
    /// `reviewed_at_ms` fields.
    ///
    /// Missing `evidence` is not an error: it parses to `None` and the
    /// control is reported as a gap. Missing `reviewed_at_ms` parses to `0`.
    /// A present but wrongly typed field is an error, because guessing at it
    /// would fabricate a review or an evidence pointer nobody supplied.
    pub fn from_value(value: &Value) -> Result<Self> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("control.id must be a string"))?
            .to_string();
        let evidence = match value.get("evidence") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => return Err(anyhow!("control.evidence must be a string or null")),
        };
        let reviewed_at_ms = match value.get("reviewed_at_ms") {
            None | Some(Value::Null) => 0,
            Some(other) => other
                .as_u64()
                .ok_or_else(|| anyhow!("control.reviewed_at_ms must be an unsigned integer"))?,
        };
        Ok(Self {
            id,
            evidence,
            reviewed_at_ms,
        })
    }

    /// Serialize this control into a receipt row. A gap keeps its id, its
    /// (absent) evidence and its last review time, with the reason named.
    pub fn to_receipt(&self) -> Value {
        json!({
            "id": self.id,
            "status": self.status(),
            "covered": self.is_covered(),
            "evidence": self.evidence,
            "reviewed_at_ms": self.reviewed_at_ms,
            "gap_reason": self.gap_reason(),
        })
    }
}

/// The expected pack with nothing proven yet: every area a gap.
///
/// This is the honest starting receipt for the trust-operations documents
/// (SOC 2 readiness, pen-test cadence, DPA schedule, vulnerability
/// disclosure, incident runbooks). It becomes covered only when a caller
/// supplies real evidence pointers through [`run`].
pub fn expected_controls() -> Vec<Control> {
    EXPECTED_CONTROL_IDS
        .iter()
        .map(|id| Control::unevidenced(*id))
        .collect()
}

/// Measure readiness over the supplied controls.
///
/// Covered means a named control with a non-blank evidence pointer;
/// everything else is missing. The receipt always reports the denominator
/// (`total`, the number of controls supplied) beside the numerators, and
/// `covered + missing == total`. `ready` is true only when at least one
/// control was supplied and none is missing — an empty pack is never ready.
pub fn readiness(controls: &[Control]) -> Value {
    let total = controls.len();
    let covered: Vec<&Control> = controls.iter().filter(|c| c.is_covered()).collect();
    let missing: Vec<&Control> = controls.iter().filter(|c| !c.is_covered()).collect();
    let covered_count = covered.len();
    let missing_count = missing.len();
    let ready = total > 0 && missing_count == 0;

    json!({
        "schema": SCHEMA,
        "ready": ready,
        "claim": if ready { "ready" } else { "not_ready_gaps_remain" },
        "total": total,
        "covered": covered_count,
        "missing": missing_count,
        "denominator": total,
        "covered_of_total": format!("{covered_count}/{total}"),
        "coverage_ratio": if total == 0 {
            0.0
        } else {
            covered_count as f64 / total as f64
        },
        "covered_ids": covered.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        "missing_ids": missing.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        "gaps": missing
            .iter()
            .map(|c| json!({
                "id": c.id,
                "reason": c.gap_reason().unwrap_or(REASON_MISSING_EVIDENCE),
                "evidence": c.evidence,
                "reviewed_at_ms": c.reviewed_at_ms,
            }))
            .collect::<Vec<_>>(),
        "controls": controls.iter().map(Control::to_receipt).collect::<Vec<_>>(),
    })
}

/// CLI-shaped entry point: read controls from a JSON value and return the
/// readiness receipt.
///
/// Accepted shapes are `{"controls": [{...}, ...]}` or a bare array of the
/// same objects. A control without `evidence` is a gap in the receipt, not
/// a parse error. With no `controls` at all, the expected pack from
/// [`expected_controls`] is measured instead — all five areas gaps — so an
/// empty invocation can never read as a readiness claim.
pub fn run(args: &Value) -> Result<Value> {
    let controls = parse_controls(args)?;
    Ok(readiness(&controls))
}

fn parse_controls(args: &Value) -> Result<Vec<Control>> {
    let list = match args {
        Value::Array(_) => Some(args),
        Value::Object(_) => match args.get("controls") {
            None => None,
            Some(list @ Value::Array(_)) => Some(list),
            Some(_) => return Err(anyhow!("'controls' must be an array")),
        },
        _ => {
            return Err(anyhow!(
                "trust-ops arguments must be an object or an array of controls"
            ));
        }
    };
    match list {
        None => Ok(expected_controls()),
        Some(Value::Array(items)) => items.iter().map(Control::from_value).collect(),
        Some(_) => Err(anyhow!(
            "invalid_state_invariant: controls list was not an array"
        )),
    }
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid trust-ops arguments: {err}"))?;
    run(&args)
}
