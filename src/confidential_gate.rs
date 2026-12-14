//! Wave-6 F64 — confidential-compute sync measured-cost gate checker.
//!
//! This module is the ship/kill *gate checker only*. It is not confidential
//! compute and it is not confidential sync: it performs no encrypted
//! transport, no enclave work, no attestation and no synchronisation. The
//! build itself is deferred to a research spike; this checker exists so that,
//! when measurements exist, the ship/kill decision is a pure function of them
//! rather than an assumption.
//!
//! [`verdict`] ships only when both conditions hold: at least
//! [`MIN_SAMPLES`] measured samples, and a mean cost at or below the baseline.
//! Zero samples is an honest hold, never a ship and never a kill. Every
//! non-ship answer names its reason, so a hold or a kill is auditable.
//!
//! This module is self-contained (`anyhow`/`serde_json` only) so it can be
//! included by path from `tests/confidential_gate.rs` before any CLI wiring
//! lands. The parent owns the `pub mod confidential_gate;` line in `src/lib.rs`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-confidential-gate/1";

/// Minimum number of measured samples before a ship is allowed.
pub const MIN_SAMPLES: u64 = 30;

/// One measured-cost observation for the gate.
///
/// `cost_micros` is the *total* measured cost over `n` samples and
/// `baseline_micros` is the per-sample baseline the mean is compared
/// against, so the mean cost is `cost_micros / n`, computed by [`verdict`]
/// from these inputs — never supplied pre-computed by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measurement {
    /// Total measured cost, in micros, summed over `n` samples.
    pub cost_micros: u64,
    /// Per-sample baseline cost, in micros, the mean must not exceed.
    pub baseline_micros: u64,
    /// Number of measured samples behind `cost_micros`.
    pub n: u64,
}

/// Ship/kill/hold verdict for one measurement, as an auditable receipt.
///
/// Ships only when `n >= MIN_SAMPLES` *and* the mean cost is at or below
/// `baseline_micros`. The comparison is exact cross-multiplication
/// (`cost_micros <= baseline_micros * n`, in `u128`), so a non-divisible
/// total cannot sneak under the baseline through floor division; the
/// reported `mean_cost_micros` is the floor quotient and
/// `mean_remainder_micros` carries the rest.
///
/// Zero samples holds with reason `no_samples` and a null mean: nothing
/// measured proves nothing, in either direction.
pub fn verdict(m: &Measurement) -> Value {
    let sufficient_samples = m.n >= MIN_SAMPLES;
    let within_baseline: Option<bool> = if m.n == 0 {
        None
    } else {
        Some((m.cost_micros as u128) <= (m.baseline_micros as u128) * (m.n as u128))
    };
    let (mean_cost_micros, mean_remainder_micros) = match (
        m.cost_micros.checked_div(m.n),
        m.cost_micros.checked_rem(m.n),
    ) {
        (Some(mean), Some(remainder)) => (json!(mean), json!(remainder)),
        _ => (Value::Null, Value::Null),
    };

    let (verdict, reason) = if m.n == 0 {
        ("hold", "no_samples")
    } else if !sufficient_samples {
        ("hold", "insufficient_samples")
    } else if within_baseline == Some(true) {
        ("ship", "measured_mean_within_baseline")
    } else {
        ("kill", "measured_cost_above_baseline")
    };

    json!({
        "schema": SCHEMA,
        "scope": "measured_cost_gate_only",
        "confidential_sync": false,
        "verdict": verdict,
        "ship": verdict == "ship",
        "reason": reason,
        "cost_micros": m.cost_micros,
        "baseline_micros": m.baseline_micros,
        "n": m.n,
        "min_samples": MIN_SAMPLES,
        "sufficient_samples": sufficient_samples,
        "mean_cost_micros": mean_cost_micros,
        "mean_remainder_micros": mean_remainder_micros,
        "within_baseline": within_baseline,
    })
}

/// Read one required non-negative integer field.
fn field_u64(args: &Value, name: &str) -> Result<u64> {
    args.get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing or non-integer '{name}'"))
}

/// CLI-shaped entry point: read `cost_micros`, `baseline_micros` and `n`
/// from a JSON object and return the gate receipt.
///
/// Missing or non-integer fields are an error rather than a silent default,
/// so malformed input can never be mistaken for a measurement. A present
/// `n` of zero is not malformed: it returns the honest `no_samples` hold.
pub fn run(args: &Value) -> Result<Value> {
    let measurement = Measurement {
        cost_micros: field_u64(args, "cost_micros")?,
        baseline_micros: field_u64(args, "baseline_micros")?,
        n: field_u64(args, "n")?,
    };
    Ok(verdict(&measurement))
}
