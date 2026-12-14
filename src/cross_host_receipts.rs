//! Wave-6 MC-51 — cross-host namespace receipts: per-host receipts proving one vault.
//!
//! Each host that resolves a shared namespace can present a receipt: the host
//! name, the vault key it resolved, and the binding hash it pinned. This module
//! reconciles a set of such receipts with one rule that is identical wherever
//! it runs: the receipts prove a cross-host vault only when at least two
//! distinct hosts are present and every receipt carries the same vault key and
//! the same binding hash. Order does not matter; the resolver is a pure fold
//! over the receipts handed in.
//!
//! # Honest failures
//!
//! A single host can never claim cross-host equality, however many receipts it
//! presents: the receipt says so plainly with
//! `reason: "single_host_cannot_claim_cross_host"` and
//! `claim: "cannot-claim-cross-host"`. When receipts disagree, `equal` is
//! false and `differing_hosts` names the hosts whose `(vault_key,
//! binding_hash)` pair differs from the most common pair in the set, so the
//! disagreement is attributable rather than a bare mismatch. An empty set and
//! a receipt with a blank field are likewise `equal: false` with their own
//! reason; nothing is guessed.
//!
//! # Host names come from the input only
//!
//! The `hosts` list is built solely from the host strings in the receipts
//! passed to [`reconcile`] or [`run`]. This module never reads the machine
//! hostname, never invents a default host name and adds no name of its own:
//! empty input yields an empty host list.
//!
//! # Pure core
//!
//! No filesystem access, no network and no state. [`reconcile`] takes the
//! receipts as `(host, vault_key, binding_hash)` tuples. [`run`] accepts the
//! same receipts as a [`Value`]: either an object with a `"receipts"` array or
//! a bare array, where each entry is an object with `host`, `vault_key` and
//! `binding_hash` fields (or a three-element array of those strings in that
//! order). Malformed input to [`run`] is an error, never a partial verdict.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own (`rustc --test tests/cross_host_receipts.rs`); the crate wires it in
//! with `pub mod cross_host_receipts;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag on every receipt this module returns.
pub const SCHEMA: &str = "mn-cross-host-receipts/1";

/// One per-host receipt: `(host, vault_key, binding_hash)`.
pub type Receipt = (String, String, String);

/// A small JSON-shaped value so a reconciliation receipt can be rendered
/// without a dependency on a JSON crate. Maps to `serde_json::Value` at the
/// crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }

    /// Look up a field by name on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The string contents, if this value is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

/// The only way [`run`] can fail: its input is not receipt-shaped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// An error with a human-readable cause.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The cause.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result alias used by this module.
pub type Result<T> = std::result::Result<T, Error>;

/// Reconcile per-host receipts into one equality verdict.
///
/// `equal` is true only when at least two distinct hosts are present and every
/// receipt carries the identical `vault_key` and `binding_hash`. A single host
/// is always `equal: false` with reason
/// `single_host_cannot_claim_cross_host`. When receipts disagree,
/// `differing_hosts` names, in input order, the distinct hosts whose pair
/// differs from the most common pair. Host names in the receipt come only
/// from `receipts`.
pub fn reconcile(receipts: &[(String, String, String)]) -> Value {
    let hosts = distinct_hosts(receipts);
    let host_count = hosts.len() as u64;
    let malformed = receipts.iter().any(|(host, vault_key, binding_hash)| {
        host.trim().is_empty() || vault_key.trim().is_empty() || binding_hash.trim().is_empty()
    });
    let all_identical = !receipts.is_empty()
        && receipts
            .iter()
            .all(|receipt| receipt.1 == receipts[0].1 && receipt.2 == receipts[0].2);
    let differing_hosts = if all_identical {
        Vec::new()
    } else {
        differing_from_majority(receipts)
    };

    let (reason, claim) = if receipts.is_empty() {
        ("no_receipts", "no-receipts")
    } else if malformed {
        ("malformed_receipt", "malformed-receipt")
    } else if !all_identical {
        ("differing_receipts", "differing-receipts")
    } else if host_count < 2 {
        (
            "single_host_cannot_claim_cross_host",
            "cannot-claim-cross-host",
        )
    } else {
        ("equal", "cross-host-equal")
    };
    let equal = reason == "equal";

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("equal".to_owned(), Value::Bool(equal)),
        ("can_claim_cross_host".to_owned(), Value::Bool(equal)),
        ("cross_host".to_owned(), Value::Bool(host_count >= 2)),
        ("host_count".to_owned(), Value::Num(host_count)),
        (
            "hosts".to_owned(),
            Value::Arr(hosts.iter().map(|h| Value::Str(h.clone())).collect()),
        ),
        (
            "receipt_count".to_owned(),
            Value::Num(receipts.len() as u64),
        ),
        ("vault_key".to_owned(), common_field(receipts, true)),
        ("binding_hash".to_owned(), common_field(receipts, false)),
        (
            "differing_hosts".to_owned(),
            Value::Arr(
                differing_hosts
                    .iter()
                    .map(|h| Value::Str(h.clone()))
                    .collect(),
            ),
        ),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
        ("claim".to_owned(), Value::Str(claim.to_owned())),
        (
            "receipts".to_owned(),
            Value::Arr(receipts.iter().map(render_receipt).collect()),
        ),
    ])
}

/// Distinct non-blank host names, in first-appearance order, from the input.
fn distinct_hosts(receipts: &[(String, String, String)]) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for (host, _, _) in receipts {
        if !host.trim().is_empty() && !hosts.contains(host) {
            hosts.push(host.clone());
        }
    }
    hosts
}

/// Hosts whose `(vault_key, binding_hash)` differs from the most common pair,
/// in first-appearance order. Ties go to the pair that appears first, so the
/// outcome is deterministic for any input order after that first receipt.
fn differing_from_majority(receipts: &[(String, String, String)]) -> Vec<String> {
    let mut counts: Vec<((String, String), usize)> = Vec::new();
    for (_, vault_key, binding_hash) in receipts {
        match counts
            .iter_mut()
            .find(|(pair, _)| pair.0 == *vault_key && pair.1 == *binding_hash)
        {
            Some((_, count)) => *count += 1,
            None => counts.push(((vault_key.clone(), binding_hash.clone()), 1)),
        }
    }
    let mut majority: Option<&((String, String), usize)> = None;
    for candidate in &counts {
        if majority.is_none_or(|current| candidate.1 > current.1) {
            majority = Some(candidate);
        }
    }
    let Some((majority_pair, _)) = majority else {
        return Vec::new();
    };

    let mut differing: Vec<String> = Vec::new();
    for (host, vault_key, binding_hash) in receipts {
        let differs = vault_key != &majority_pair.0 || binding_hash != &majority_pair.1;
        if differs && !host.trim().is_empty() && !differing.contains(host) {
            differing.push(host.clone());
        }
    }
    differing
}

/// The one value every receipt carries for a field, or null when they differ,
/// there are no receipts, or that common value is blank.
fn common_field(receipts: &[(String, String, String)], vault_key: bool) -> Value {
    let Some(first) = receipts.first() else {
        return Value::Null;
    };
    let first_value = if vault_key { &first.1 } else { &first.2 };
    if first_value.trim().is_empty() {
        return Value::Null;
    }
    let all_same = receipts
        .iter()
        .all(|receipt| if vault_key { &receipt.1 } else { &receipt.2 } == first_value);
    if all_same {
        Value::Str(first_value.clone())
    } else {
        Value::Null
    }
}

/// One receipt tuple as a JSON object, fields verbatim from the input.
fn render_receipt(receipt: &(String, String, String)) -> Value {
    Value::Obj(vec![
        ("host".to_owned(), Value::Str(receipt.0.clone())),
        ("vault_key".to_owned(), Value::Str(receipt.1.clone())),
        ("binding_hash".to_owned(), Value::Str(receipt.2.clone())),
    ])
}

/// Reconcile the receipts carried by `input` and return the verdict receipt.
///
/// `input` is either an object with a `"receipts"` array or a bare array of
/// receipts. Each entry is an object with `host`, `vault_key` and
/// `binding_hash` string fields, or a three-element array of those strings in
/// that order. Anything else is an error naming the offending entry: a
/// malformed receipt set gets no verdict at all.
pub fn run(input: &Value) -> Result<Value> {
    let entries = match input {
        Value::Obj(_) => match input.get("receipts") {
            Some(Value::Arr(entries)) => entries,
            _ => {
                return Err(Error::new(
                    "input object needs a \"receipts\" array of per-host receipts",
                ));
            }
        },
        Value::Arr(entries) => entries,
        _ => {
            return Err(Error::new(
                "input must be an object with a \"receipts\" array or an array of receipts",
            ));
        }
    };

    let mut receipts: Vec<Receipt> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        receipts.push(parse_receipt(entry, index)?);
    }
    Ok(reconcile(&receipts))
}

/// Parse one receipt entry, either the object form or the tuple array form.
fn parse_receipt(entry: &Value, index: usize) -> Result<Receipt> {
    match entry {
        Value::Obj(_) => {
            let host = string_field(entry, &["host"], index)?;
            let vault_key = string_field(entry, &["vault_key", "vault"], index)?;
            let binding_hash = string_field(entry, &["binding_hash", "hash"], index)?;
            Ok((host, vault_key, binding_hash))
        }
        Value::Arr(parts) if parts.len() == 3 => Ok((
            parts[0]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| Error::new(format!("receipt {index}: host must be a string")))?,
            parts[1].as_str().map(str::to_owned).ok_or_else(|| {
                Error::new(format!("receipt {index}: vault_key must be a string"))
            })?,
            parts[2].as_str().map(str::to_owned).ok_or_else(|| {
                Error::new(format!("receipt {index}: binding_hash must be a string"))
            })?,
        )),
        _ => Err(Error::new(format!(
            "receipt {index}: expected an object with host, vault_key and binding_hash, \
             or a three-element array of those strings"
        ))),
    }
}

/// The first present string field among `names`, or an error for this entry.
fn string_field(entry: &Value, names: &[&str], index: usize) -> Result<String> {
    for name in names {
        match entry.get(name) {
            Some(value) => {
                return value.as_str().map(str::to_owned).ok_or_else(|| {
                    Error::new(format!("receipt {index}: {name} must be a string"))
                });
            }
            None => continue,
        }
    }
    Err(Error::new(format!(
        "receipt {index}: missing {} field",
        names.join(" or ")
    )))
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Str(s) => write_json_string(s, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, val)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
