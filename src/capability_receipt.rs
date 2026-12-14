//! Wave-6 MC-50 — Hosted capability receipt.
//!
//! A receipt proves two things about one hosted call: the token that carried
//! it presented at least one scope, and the amount charged for the call is
//! exactly the per-call amount in the meter definition the caller supplied.
//! Both halves must hold for `capability_ok` to be true; a failure names the
//! field that mismatched instead of reporting a bare false.
//!
//! The token secret is never an input to [`receipt`] and is never copied into
//! a receipt: `run` reads only scopes and meter numbers from its input, so a
//! secret supplied there cannot leak into the output. Prices are inputs, not
//! constants of this module.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-capability-receipt/1";

/// The meter definition a charge is checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeterDef {
    /// Exact charge expected for one call, in micros.
    pub per_call_micros: u64,
    /// Name of the metering unit the charge is counted in.
    pub unit: String,
}

/// Build a capability receipt for one hosted call.
///
/// `capability_ok` is true only when `charged_micros` equals
/// `meter.per_call_micros` and `token_scopes` is non-empty. Otherwise the
/// receipt names each mismatching field in `mismatch`/`mismatches`
/// (`charged_micros` and/or `token_scopes`). Only the scopes are recorded;
/// there is no parameter, and no output field, for a token secret.
pub fn receipt(token_scopes: &[String], meter: &MeterDef, charged_micros: u64) -> Value {
    let meter_match = charged_micros == meter.per_call_micros;
    let scopes_present = !token_scopes.is_empty();
    let capability_ok = meter_match && scopes_present;

    let mut mismatches = Vec::new();
    if !meter_match {
        mismatches.push("charged_micros");
    }
    if !scopes_present {
        mismatches.push("token_scopes");
    }
    let mismatch = if mismatches.is_empty() {
        Value::Null
    } else {
        json!(mismatches.join(","))
    };
    let reason = if capability_ok {
        "scopes present and charged amount matches the meter definition"
    } else if mismatches.len() == 1 {
        match mismatches[0] {
            "charged_micros" => "charged amount does not match the meter definition",
            _ => "token presents no scopes",
        }
    } else {
        "charged amount does not match the meter definition and token presents no scopes"
    };

    json!({
        "schema": SCHEMA,
        "capability_ok": capability_ok,
        "token_scopes": token_scopes,
        "scopes_present": scopes_present,
        "meter_match": meter_match,
        "charged_micros": charged_micros,
        "per_call_micros": meter.per_call_micros,
        "unit": meter.unit,
        "mismatch": mismatch,
        "mismatches": mismatches,
        "reason": reason,
    })
}

fn u64_field(args: &Value, name: &str) -> Result<u64> {
    args.get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing '{name}' unsigned integer"))
}

/// CLI-shaped entry point: read scopes and meter values from a JSON object
/// and return the receipt from [`receipt`].
///
/// Accepted shapes are flat (`token_scopes`, `per_call_micros`,
/// `charged_micros`, optional `unit`) or with the meter nested under `meter`.
/// An empty `token_scopes` array is a refused receipt, not an error; a
/// missing field is an error. Any token-secret field in the input is ignored
/// and never echoed.
pub fn run(args: &Value) -> Result<Value> {
    let scopes_value = args
        .get("token_scopes")
        .or_else(|| args.get("scopes"))
        .ok_or_else(|| anyhow!("missing 'token_scopes' array"))?;
    let mut token_scopes = Vec::new();
    for scope in scopes_value
        .as_array()
        .ok_or_else(|| anyhow!("'token_scopes' must be an array of strings"))?
    {
        token_scopes.push(
            scope
                .as_str()
                .ok_or_else(|| anyhow!("'token_scopes' must be an array of strings"))?
                .to_string(),
        );
    }

    let nested = args.get("meter");
    let per_call_micros = match nested {
        Some(meter) => u64_field(meter, "per_call_micros")?,
        None => u64_field(args, "per_call_micros")?,
    };
    let unit = nested
        .and_then(|meter| meter.get("unit"))
        .or_else(|| args.get("unit"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let charged_micros = u64_field(args, "charged_micros")?;

    let meter = MeterDef {
        per_call_micros,
        unit,
    };
    Ok(receipt(&token_scopes, &meter, charged_micros))
}
