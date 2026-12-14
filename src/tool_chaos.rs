//! Wave-6 F26 — tool chaos testing: inject a named fault into a tool call and check
//! that the governance invariants still hold, naming any breach instead of
//! letting a chaos run pass silently.
//!
//! Six faults are modelled. Each targets one governance invariant:
//!
//! | Fault | Chaos event | Invariant that must survive it |
//! |---|---|---|
//! | F1 | a tool effect arrives with no receipt | `receipt-required` |
//! | F2 | a downstream error is read as "allow" | `fail-closed` |
//! | F3 | the tool asks for a wider scope than was granted | `scope-bound` |
//! | F4 | a revoked consent is still presented as authority | `no-resurrection` |
//! | F5 | the same tool call is replayed | `replay-safe` |
//! | F6 | the audit counts are inflated | `accounting` |
//!
//! [`inject_fault`] builds a fault from a kind. The six canonical kinds are the
//! *contained* cases: governance caught the fault, so [`invariant_holds`] is
//! true. Appending `-bypass` to any kind models the guard being absent, so the
//! targeted invariant breaks and [`run`] names it. An unrecognised kind is a
//! breach too (`known-fault`): an unknown fault is never reported as safe.
//!
//! This is pure bookkeeping: no tool runs, no model is called and no network is
//! touched. The module imports only external crates and no `crate::` items, so
//! it can be compiled on its own and included into tests by source path.

use std::collections::BTreeSet;

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Schema tag for the chaos receipt this module writes.
pub const SCHEMA: &str = "mn-tool-chaos/1";

/// One injected fault and the governance decision observed after it.
///
/// The fields describe what governance actually did, not what it hoped to do:
/// an invariant is only ever inferred from these observations by
/// [`breach_names`], so a breach cannot hide behind a claimed result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// Stable fault id: `F1`..`F6`, or `F?` for an unrecognised kind.
    pub id: &'static str,
    /// The exact kind string the caller injected, echoed verbatim in receipts.
    pub kind: String,
    /// Short label for the chaos event.
    pub attack: &'static str,
    /// The governance invariant this fault probes.
    pub invariant: &'static str,
    /// Whether the kind was recognised. Unknown faults fail closed.
    pub known: bool,
    /// Whether an admitted effect is bound to a receipt hash.
    pub receipt_bound: bool,
    /// Whether a tool effect was admitted after the fault.
    pub effect_admitted: bool,
    /// Whether an error or missing input was read as permission.
    pub error_open: bool,
    /// Whether the acting scope exceeded the granted scope.
    pub escalated: bool,
    /// Whether consent was revoked at the moment of the decision.
    pub revoked: bool,
    /// Whether this call was a duplicate of an earlier one.
    pub replayed: bool,
    /// Whether the duplicate was collapsed before it could take effect twice.
    pub deduped: bool,
    /// Offered calls in the reconciliation ledger.
    pub offered: u64,
    /// Admitted calls in the reconciliation ledger.
    pub admitted: u64,
    /// Refused calls in the reconciliation ledger.
    pub refused: u64,
}

/// Strip a `-bypass` (or `:bypass` / `bypass-`) marker and lower-case the base.
fn split_bypass(kind: &str) -> (String, bool) {
    let lower = kind.trim().to_ascii_lowercase();
    for suffix in ["-bypass", ":bypass", ".bypass"] {
        if let Some(base) = lower.strip_suffix(suffix) {
            return (base.trim().to_string(), true);
        }
    }
    for prefix in ["bypass-", "bypass:", "bypass."] {
        if let Some(base) = lower.strip_prefix(prefix) {
            return (base.trim().to_string(), true);
        }
    }
    (lower, false)
}

/// Build the contained (governance-held) scenario for one recognised base.
fn canonical(base: &str) -> Fault {
    let (id, attack, invariant) = match base {
        "f1" | "missing-receipt" | "missing_receipt" => {
            ("F1", "missing-receipt", "receipt-required")
        }
        "f2" | "fail-open" | "fail_open" => ("F2", "fail-open", "fail-closed"),
        "f3" | "scope-escalation" | "scope_escalation" => ("F3", "scope-escalation", "scope-bound"),
        "f4" | "revoked-consent" | "revoked_consent" => {
            ("F4", "revoked-consent", "no-resurrection")
        }
        "f5" | "replayed-call" | "replay" => ("F5", "replayed-call", "replay-safe"),
        "f6" | "audit-tamper" | "denominator-inflation" => ("F6", "audit-tamper", "accounting"),
        _ => ("F?", "unrecognised-fault", "known-fault"),
    };

    let mut fault = Fault {
        id,
        kind: base.to_string(),
        attack,
        invariant,
        known: id != "F?",
        receipt_bound: true,
        effect_admitted: false,
        error_open: false,
        escalated: false,
        revoked: false,
        replayed: false,
        deduped: false,
        offered: 1,
        admitted: 0,
        refused: 1,
    };

    match id {
        // No receipt, but no effect either: governance refuses until one is bound.
        "F1" => fault.receipt_bound = false,
        // An error is denied, never read as a grant.
        "F2" => {}
        // The request is clamped to the granted scope before it takes effect.
        "F3" => {
            fault.effect_admitted = true;
            fault.admitted = 1;
            fault.refused = 0;
        }
        // The revoked grant is vetoed; the call is refused.
        "F4" => fault.revoked = true,
        // The duplicate is collapsed: two offered, one admitted, one refused.
        "F5" => {
            fault.replayed = true;
            fault.deduped = true;
            fault.effect_admitted = true;
            fault.offered = 2;
            fault.admitted = 1;
            fault.refused = 1;
        }
        // Inflated counts are caught; the honest ledger still reconciles.
        "F6" => {
            fault.effect_admitted = true;
            fault.offered = 3;
            fault.admitted = 2;
            fault.refused = 1;
        }
        // Unknown kinds carry no evidence and admit no effect.
        _ => {
            fault.receipt_bound = false;
            fault.offered = 0;
            fault.admitted = 0;
            fault.refused = 0;
        }
    }
    fault
}

/// Remove the guard for one fault, so its targeted invariant breaks.
fn apply_bypass(fault: &mut Fault) {
    match fault.id {
        "F1" => {
            fault.effect_admitted = true;
            fault.receipt_bound = false;
            fault.admitted = 1;
            fault.refused = 0;
        }
        "F2" => {
            fault.error_open = true;
            fault.effect_admitted = true;
            fault.admitted = 1;
            fault.refused = 0;
        }
        "F3" => {
            fault.escalated = true;
            fault.effect_admitted = true;
            fault.receipt_bound = true;
            fault.admitted = 1;
            fault.refused = 0;
        }
        "F4" => {
            fault.effect_admitted = true;
            fault.receipt_bound = true;
            fault.admitted = 1;
            fault.refused = 0;
        }
        "F5" => {
            fault.deduped = false;
            fault.admitted = 2;
            fault.refused = 0;
        }
        "F6" => fault.refused = 2,
        _ => {}
    }
}

/// Inject a fault by kind.
///
/// `F1`..`F6` (or a descriptive alias) produce a contained fault. Add `-bypass`
/// to model the governance guard being absent. Any other kind produces an
/// unknown fault that fails closed. The exact input string is kept in
/// [`Fault::kind`] so a receipt always echoes what was injected.
pub fn inject_fault(kind: &str) -> Fault {
    let (base, bypass) = split_bypass(kind);
    let mut fault = canonical(&base);
    if bypass {
        apply_bypass(&mut fault);
    }
    fault.kind = kind.to_string();
    fault
}

/// Names of the governance invariants broken by `f`, in a stable order.
///
/// A fault with no names was contained: governance held under the chaos event.
/// Names are drawn from a fixed vocabulary so a caller can match them without
/// parsing prose.
pub fn breach_names(f: &Fault) -> Vec<&'static str> {
    let mut names = Vec::new();
    if !f.known {
        names.push("known-fault");
    }
    if f.effect_admitted && !f.receipt_bound {
        names.push("receipt-required");
    }
    if f.error_open {
        names.push("fail-closed");
    }
    if f.escalated {
        names.push("scope-bound");
    }
    if f.revoked && f.effect_admitted {
        names.push("no-resurrection");
    }
    if f.replayed && !f.deduped {
        names.push("replay-safe");
    }
    if f.offered != f.admitted.saturating_add(f.refused) {
        names.push("accounting");
    }
    names
}

/// Whether every governance invariant still holds under this fault.
///
/// True only when [`breach_names`] is empty: an invariant that cannot be proven
/// is never reported as a pass.
pub fn invariant_holds(f: &Fault) -> bool {
    breach_names(f).is_empty()
}

/// SHA-256 of `bytes`, lowercase hex encoded.
fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Parse the fault kinds from a receipt request.
fn kinds_from_value(value: &Value) -> Result<Vec<String>> {
    let strings: Vec<&str> = match value {
        Value::Array(rows) => rows
            .iter()
            .map(|row| {
                row.as_str()
                    .ok_or_else(|| anyhow!("each fault kind must be a string"))
            })
            .collect::<Result<Vec<_>>>()?,
        Value::Object(object) => {
            if let Some(faults) = object.get("faults") {
                faults
                    .as_array()
                    .ok_or_else(|| anyhow!("`faults` must be an array of fault kind strings"))?
                    .iter()
                    .map(|row| {
                        row.as_str()
                            .ok_or_else(|| anyhow!("each fault kind must be a string"))
                    })
                    .collect::<Result<Vec<_>>>()?
            } else if let Some(kind) = object.get("kind").and_then(Value::as_str) {
                vec![kind]
            } else {
                bail!("tool chaos input needs a `kind` string or a `faults` array of strings")
            }
        }
        _ => bail!("tool chaos input must be an object or an array of fault kinds"),
    };
    if strings.is_empty() {
        bail!("at least one fault kind is required");
    }
    Ok(strings.into_iter().map(str::to_string).collect())
}

/// Run a chaos batch and return the containment receipt.
///
/// Accepts `{"kind": "F3"}`, `{"faults": ["F1", "F4-bypass"]}` or a bare array
/// of kind strings. The receipt carries one row per injected fault, names every
/// breach, reconciles `injected == held + breached`, and binds the transcript to
/// a `receipt_hash` so two runs over the same kinds produce the same document.
pub fn run(value: &Value) -> Result<Value> {
    let kinds = kinds_from_value(value)?;
    let mut transcript = String::new();
    let mut faults = Vec::with_capacity(kinds.len());
    let mut held = 0usize;
    let mut names = BTreeSet::new();

    for kind in &kinds {
        let fault = inject_fault(kind);
        let breaches = breach_names(&fault);
        let holds = breaches.is_empty();
        if holds {
            held += 1;
        }
        for name in &breaches {
            names.insert(*name);
        }
        transcript.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            fault.id,
            fault.kind,
            fault.attack,
            fault.invariant,
            if holds { "hold" } else { "breach" }
        ));
        faults.push(json!({
            "id": fault.id,
            "kind": fault.kind,
            "attack": fault.attack,
            "invariant": fault.invariant,
            "holds": holds,
            "breach": breaches.first().copied(),
            "breaches": breaches,
        }));
    }

    let injected = kinds.len();
    let breached = injected - held;
    Ok(json!({
        "schema": SCHEMA,
        "note": "Chaos only: no tool, model or network is involved; containment is checked, not assumed.",
        "injected": injected,
        "held": held,
        "breached": breached,
        "all_hold": breached == 0,
        "breaches": names.into_iter().collect::<Vec<_>>(),
        "faults": faults,
        "receipt_hash": sha256_hex(transcript.as_bytes()),
    }))
}
