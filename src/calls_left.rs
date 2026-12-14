//! Wave-6 HA-30 — Calls-left for a ledger balance.
//!
//! The number a caller may show a user is derived, never stored and never
//! guessed: calls left is the ledger balance divided by the per-call charge
//! the caller supplies. This module takes that charge as an input and contains
//! no charge of its own, so a displayed count can be checked against the
//! ledger exactly with [`reconcile`].
//!
//! A zero per-call charge is reported honestly as zero calls left. Dividing
//! by it would imply an infinite allowance, which the ledger cannot support,
//! so the derived count is `0` until a real per-call charge is supplied.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-calls-left/1";

/// Calls left for `balance_micros` at `per_call_micros` per call.
///
/// Integer division only: a partial call is not a call. A zero per-call
/// charge yields `0`, never an infinite allowance.
pub fn calls_left(balance_micros: u64, per_call_micros: u64) -> u64 {
    if per_call_micros == 0 {
        return 0;
    }
    balance_micros / per_call_micros
}

/// True exactly when `displayed` equals the count derived from the ledger.
///
/// Any drift between what was shown to the user and what the ledger balance
/// supports is a mismatch; there is no tolerance.
pub fn reconcile(displayed: u64, balance_micros: u64, per_call_micros: u64) -> bool {
    displayed == calls_left(balance_micros, per_call_micros)
}

/// Read a required `u64` field from the arguments object.
fn u64_field(args: &Value, name: &str) -> Result<u64> {
    args.get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing '{name}' unsigned integer"))
}

/// CLI-shaped entry point: read `balance_micros` and `per_call_micros` from a
/// JSON object and return the calls-left receipt.
///
/// An optional `displayed` count is reconciled against the derived count and
/// reported as `reconciles` / `mismatch`. Missing or non-integer balances and
/// charges are errors, so a malformed request can never produce a count.
pub fn run(args: &Value) -> Result<Value> {
    let balance_micros = u64_field(args, "balance_micros")?;
    let per_call_micros = u64_field(args, "per_call_micros")?;
    let calls = calls_left(balance_micros, per_call_micros);
    let reason = if per_call_micros == 0 {
        "per-call charge is zero or unknown; reporting 0 calls left rather than an infinite allowance"
    } else {
        "calls left derived by integer division of the ledger balance by the per-call charge supplied by the caller"
    };
    let mut receipt = json!({
        "schema": SCHEMA,
        "balance_micros": balance_micros,
        "per_call_micros": per_call_micros,
        "calls_left": calls,
        "per_call_known": per_call_micros > 0,
        "reason": reason,
    });
    if let Some(raw_displayed) = args.get("displayed") {
        let displayed = raw_displayed
            .as_u64()
            .ok_or_else(|| anyhow!("'displayed' must be an unsigned integer"))?;
        let reconciles = reconcile(displayed, balance_micros, per_call_micros);
        receipt["displayed"] = json!(displayed);
        receipt["reconciles"] = json!(reconciles);
        receipt["mismatch"] = json!(!reconciles);
    }
    Ok(receipt)
}
