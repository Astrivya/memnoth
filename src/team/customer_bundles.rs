//! Wave-6 F48 — customer context bundles with zero cross-customer leakage.
//!
//! A bundle is built for exactly one customer from a mixed list of records,
//! where each record is an `(owner, value)` pair naming the customer it
//! belongs to. [`bundle`] keeps only the records whose owner is that customer
//! — an exact match, with no trimming or case folding, so a near-miss owner
//! never slips in — and emits them in input order.
//!
//! [`leak_check`] is the fail-closed audit over a finished bundle. It returns
//! `true` only when the bundle is well formed (right schema, one non-blank
//! customer, a records array whose every entry belongs to that customer, and
//! a count that matches the array) and no listed other customer appears
//! anywhere in it. Anything malformed, mismatched, or mentioning another
//! customer is `false`: an ambiguous bundle is never treated as clean.
//!
//! [`run`] is the JSON entry point. It reads `{"customer": …, "records": […]}`
//! where each record is either a `[owner, value]` pair or a
//! `{"customer": …, "value": …}` object, builds the bundle, and refuses to
//! emit it — an error, never a partial bundle — when the leak check fails.
//! That includes a matching record whose value merely mentions another
//! customer named elsewhere in the input: filtering by owner is not enough
//! when the content itself carries a foreign name.
//!
//! Pure over its arguments: no files, network, clock or model. The module is
//! deliberately self-contained (only `anyhow` and `serde_json`) so it can be
//! included straight from a test with `#[path]`, before it is wired into
//! `lib.rs`.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-customer-bundles/1";

/// Build the context bundle for one `customer` from mixed-owner `records`.
///
/// Only records whose owner is exactly `customer` are included, in input
/// order. A blank customer name matches nothing, so the result is an empty
/// bundle rather than a guess at who it was meant for.
#[must_use]
pub fn bundle(customer: &str, records: &[(String, String)]) -> Value {
    let owned: Vec<Value> = if customer.trim().is_empty() {
        Vec::new()
    } else {
        records
            .iter()
            .filter(|(owner, _)| owner == customer)
            .map(|(owner, value)| json!({ "customer": owner, "value": value }))
            .collect()
    };
    let count = owned.len();
    json!({
        "schema": SCHEMA,
        "customer": customer,
        "records": owned,
        "count": count,
    })
}

/// Whether `bundle` is a well-formed single-customer bundle containing no
/// trace of any customer in `other_customers`.
///
/// Fail-closed: a non-object bundle, a wrong or missing schema, a blank
/// customer, a missing or non-array `records`, a count that disagrees with
/// the array, a record owned by anyone else, a blank entry in
/// `other_customers`, or `other_customers` naming the bundle's own customer
/// all return `false`. The final check is a substring scan of the whole
/// serialized bundle, so another customer's name appearing inside a record
/// value also fails — conservatively, even where a human would call it a
/// harmless mention.
#[must_use]
pub fn leak_check(bundle: &Value, other_customers: &[&str]) -> bool {
    let Some(obj) = bundle.as_object() else {
        return false;
    };
    if obj.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return false;
    }
    let Some(customer) = obj.get("customer").and_then(Value::as_str) else {
        return false;
    };
    if customer.trim().is_empty() {
        return false;
    }
    let Some(records) = obj.get("records").and_then(Value::as_array) else {
        return false;
    };
    if u64::try_from(records.len()).ok() != obj.get("count").and_then(Value::as_u64) {
        return false;
    }
    for record in records {
        let Some(record) = record.as_object() else {
            return false;
        };
        if record.get("customer").and_then(Value::as_str) != Some(customer) {
            return false;
        }
        if record.get("value").and_then(Value::as_str).is_none() {
            return false;
        }
    }
    for other in other_customers {
        if other.trim().is_empty() || *other == customer {
            return false;
        }
    }
    let Ok(serialized) = serde_json::to_string(bundle) else {
        return false;
    };
    !other_customers
        .iter()
        .any(|other| serialized.contains(other))
}

/// One `(owner, value)` record read from either accepted JSON shape: a
/// `[owner, value]` pair or a `{"customer": …, "value": …}` object.
fn parse_record(entry: &Value) -> Option<(String, String)> {
    if let Some(pair) = entry.as_array() {
        if pair.len() != 2 {
            return None;
        }
        let owner = pair.first()?.as_str()?;
        let value = pair.get(1)?.as_str()?;
        return Some((owner.to_string(), value.to_string()));
    }
    let object = entry.as_object()?;
    let owner = object.get("customer")?.as_str()?;
    let value = object.get("value")?.as_str()?;
    Some((owner.to_string(), value.to_string()))
}

/// CLI-shaped entry point: build one customer's bundle from JSON arguments
/// and return it as the receipt.
///
/// Accepted shape: `{"customer": …, "records": [[owner, value], …]}` with
/// records in pair or object form (see [`parse_record`]). The other customers
/// checked for are the distinct record owners in the input besides
/// `customer`.
///
/// # Errors
///
/// Returns an error — and emits no bundle — when `customer` is missing or
/// blank, when `records` is missing or any record is malformed or has a
/// blank owner, or when the built bundle fails [`leak_check`].
pub fn run(args: &Value) -> Result<Value> {
    let customer = args
        .get("customer")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'customer' string"))?;
    if customer.trim().is_empty() {
        bail!("customer must not be blank");
    }
    let raw_records = args
        .get("records")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'records' array"))?;
    let mut records: Vec<(String, String)> = Vec::with_capacity(raw_records.len());
    let mut others: Vec<String> = Vec::new();
    for (index, entry) in raw_records.iter().enumerate() {
        let (owner, value) = parse_record(entry)
            .ok_or_else(|| anyhow!("records[{index}] must be a [owner, value] pair"))?;
        if owner.trim().is_empty() {
            bail!("records[{index}] has a blank customer");
        }
        if owner != customer && !others.contains(&owner) {
            others.push(owner.clone());
        }
        records.push((owner, value));
    }
    let built = bundle(customer, &records);
    let other_refs: Vec<&str> = others.iter().map(String::as_str).collect();
    if !leak_check(&built, &other_refs) {
        bail!("customer bundle for '{customer}' failed leak check; refusing to emit it");
    }
    Ok(built)
}
