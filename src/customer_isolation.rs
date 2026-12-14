//! Wave-6 F48 — customer context bundles.
//!
//! The item's proof gate is "zero cross-customer leakage in tests". This
//! module is the bounded, I/O-free core of that gate: given an already formed
//! bundle for one customer and a roster of known customers, it decides whether
//! the bundle is isolated — that is, whether every record belongs to the
//! bundle's customer and no other customer's name appears anywhere in it.
//!
//! The check is deliberately conservative. Every roster entry other than the
//! bundle's own customer is searched for in the serialized bundle, including
//! record content, so a foreign name copied into an otherwise owned record is
//! a leak. Any leak, a blank customer name, or a malformed bundle is refused
//! rather than reported as clean. The core does not build, store or ship any
//! bundle, so it makes no product claim about isolation beyond the fixture it
//! is given.
//!
//! [`run`] reads `{"bundle": {"customer": str, "records": [
//! {"owner": str, "content": str}, ...]}, "roster": [str, ...]}` and returns a
//! named receipt only when the bundle is isolated.
//!
//! Pure over its arguments: no files, network, clock or model. The module is
//! self-contained (only `anyhow` and `serde_json`) so a test can include it by
//! path before any `lib.rs` wiring is applied.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-customer-isolation/1";

/// Parse one record as an `(owner, content)` pair of strings.
fn parse_record(value: &Value) -> Result<(String, String)> {
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("record must be an object"))?;
    let field = |key: &str| -> Result<String> {
        let text = object
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("record '{key}' must be a string"))?;
        Ok(text.to_string())
    };
    Ok((field("owner")?, field("content")?))
}

/// Audit a formed bundle against the roster and return the isolation receipt.
///
/// Accepted shape: `{"bundle": {"customer": str, "records": [{"owner": str,
/// "content": str}, ...]}, "roster": [str, ...]}`.
///
/// The receipt reports the customer, the number of other customers checked,
/// the record count and an `empty` flag. It is returned only when the bundle
/// is isolated. With no records and a roster naming only the bundle's own
/// customer, the receipt is explicitly empty — no other customer was checked
/// and none is claimed to have been.
///
/// # Errors
///
/// Returns an error and emits no receipt when `bundle` or `roster` is missing
/// or malformed, the customer name is blank, a record is malformed, or a leak
/// is found (`cross_customer_leak`): a record owned by someone else, or any
/// other customer's name appearing in the serialized bundle.
pub fn run(args: &Value) -> Result<Value> {
    let bundle = args
        .get("bundle")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("missing 'bundle' object"))?;
    let roster = args
        .get("roster")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'roster' array"))?;

    let customer = bundle
        .get("customer")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("bundle must have a string 'customer'"))?;
    if customer.trim().is_empty() {
        bail!("bundle customer must not be blank");
    }

    let raw_records = bundle
        .get("records")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("bundle must have a 'records' array"))?;
    let mut records = Vec::with_capacity(raw_records.len());
    for (index, value) in raw_records.iter().enumerate() {
        let record = parse_record(value).map_err(|err| anyhow!("records[{index}]: {err}"))?;
        if record.0.trim().is_empty() {
            bail!("records[{index}] has a blank owner");
        }
        records.push(record);
    }

    let mut others = Vec::new();
    for (index, value) in roster.iter().enumerate() {
        let name = value
            .as_str()
            .ok_or_else(|| anyhow!("roster[{index}] must be a string"))?;
        if name.trim().is_empty() {
            bail!("roster[{index}] must not be blank");
        }
        if name != customer && !others.contains(&name) {
            others.push(name);
        }
    }

    let mut leaked: Vec<String> = records
        .iter()
        .filter(|(owner, _)| owner != customer)
        .map(|(owner, _)| owner.clone())
        .collect();

    let Ok(serialized) = serde_json::to_string(bundle) else {
        bail!("bundle could not be serialized for the leak check");
    };
    for name in &others {
        if serialized.contains(name) && !leaked.contains(&name.to_string()) {
            leaked.push((*name).to_string());
        }
    }

    if !leaked.is_empty() {
        bail!(
            "cross_customer_leak: bundle for '{customer}' mentions: {}",
            leaked.join(", ")
        );
    }

    Ok(json!({
        "schema": SCHEMA,
        "customer": customer,
        "clean": true,
        "others_checked": others.len(),
        "record_count": records.len(),
        "empty": records.is_empty(),
    }))
}
