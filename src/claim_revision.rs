//! Wave-6 F156 — claim-revision alignment core.
//!
//! One bounded slice of the living design artefact item: a document claim
//! about a shipped lane is only current when a lane receipt at the same
//! revision backs it. This module checks that alignment. A claim carries the
//! lane it describes, the artefact revision it was written at, and whether it
//! claims the lane ships; a receipt carries the same three facts observed at
//! verification time. The receipt names every claim that is unbacked, stale,
//! or contradicts the observed shipped state.
//!
//! Only the claim-to-receipt direction is checked here; a receipt with no
//! claim is reported as a count, not silently promoted into a claim. With no
//! claims there is no artefact state to align, so the receipt is honest
//! unverifiability rather than an empty pass.
//!
//! Pure: no files, no network, no clock. The caller supplies claims and
//! receipts as [`Value`]; the module reads no document itself. It is std-only
//! and defines its own JSON-shaped [`Value`] and [`Result`] so it can be
//! compiled and tested on its own with `rustc --test`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-claim-revision/1";

/// One claim written into the design artefact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// Lane the claim describes.
    pub lane: String,
    /// Artefact revision the claim was written at.
    pub revision: u64,
    /// Whether the claim says the lane ships.
    pub shipped: bool,
}

impl Claim {
    /// A claim about `lane` at `revision` with a shipped flag.
    pub fn new(lane: impl Into<String>, revision: u64, shipped: bool) -> Self {
        Self {
            lane: lane.into(),
            revision,
            shipped,
        }
    }
}

/// One verification receipt for a lane at a revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneReceipt {
    /// Lane the receipt was observed for.
    pub lane: String,
    /// Revision the observation was made at.
    pub revision: u64,
    /// Whether the lane was observed to ship.
    pub shipped: bool,
}

impl LaneReceipt {
    /// A receipt for `lane` at `revision` with an observed shipped flag.
    pub fn new(lane: impl Into<String>, revision: u64, shipped: bool) -> Self {
        Self {
            lane: lane.into(),
            revision,
            shipped,
        }
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order and a receipt renders identically however it was built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

impl Value {
    /// Read a field from an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(map) => map.get(key),
            _ => None,
        }
    }

    /// Borrow as a string, when that is the variant.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow as a boolean, when that is the variant.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    /// Borrow as an unsigned integer, when that is the variant.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(number) => Some(*number),
            _ => None,
        }
    }

    /// Borrow as an array, when that is the variant.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Compact canonical JSON: object keys sorted, no insignificant whitespace.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_canonical(self, &mut out);
        out
    }
}

/// Why CLI-shaped arguments could not be read as a claim alignment check.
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

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, Error>;

/// Build an object value from key/value pairs.
fn obj(entries: &[(&str, Value)]) -> Value {
    Value::Obj(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

/// One named alignment failure.
fn refusal(lane: &str, kind: &str, reason: String) -> Value {
    obj(&[
        ("lane", Value::Str(lane.to_string())),
        ("kind", Value::Str(kind.to_string())),
        ("reason", Value::Str(reason)),
    ])
}

/// Check that every claim is backed by a lane receipt at the same revision.
///
/// A claim with no receipt is `unbacked_claim`; a receipt at a different
/// revision is `stale_claim`; a receipt whose shipped flag differs is
/// `shipped_mismatch`; a repeated claim lane is `duplicate_claim`, and an
/// empty lane is `empty_lane`. The receipt
/// lists all failures by name and counts backed claims separately. Receipts
/// with no claim are counted as `unclaimed_receipt_count` only.
pub fn check(claims: &[Claim], receipts: &[LaneReceipt]) -> Value {
    let claim_count = claims.len() as u64;
    let receipt_count = receipts.len() as u64;
    if claims.is_empty() {
        return obj(&[
            ("schema", Value::Str(SCHEMA.to_string())),
            ("claim_count", Value::Num(0)),
            ("receipt_count", Value::Num(receipt_count)),
            ("backed_count", Value::Num(0)),
            ("refused_count", Value::Num(0)),
            ("unclaimed_receipt_count", Value::Num(receipt_count)),
            ("refusals", Value::Arr(Vec::new())),
            ("passed", Value::Bool(false)),
            ("verified", Value::Bool(false)),
            ("status", Value::Str("unverified".to_string())),
            (
                "reason",
                Value::Str("no claims: unverified; empty evidence never passes".to_string()),
            ),
        ]);
    }

    let receipt_by_lane: BTreeMap<&str, &LaneReceipt> = receipts
        .iter()
        .map(|receipt| (receipt.lane.as_str(), receipt))
        .collect();
    let claimed: BTreeSet<&str> = claims.iter().map(|claim| claim.lane.as_str()).collect();
    let unclaimed_receipt_count = receipts
        .iter()
        .filter(|receipt| !claimed.contains(receipt.lane.as_str()))
        .count() as u64;

    let mut failures = Vec::new();
    let mut seen = BTreeSet::new();
    let mut backed_count = 0u64;
    for claim in claims {
        if claim.lane.trim().is_empty() {
            let reason = "a claim lane is empty: the artefact is not addressable".to_string();
            failures.push(refusal("", "empty_lane", reason));
            continue;
        }
        if !seen.insert(claim.lane.as_str()) {
            let reason = format!("duplicate claim for lane '{}'", claim.lane);
            failures.push(refusal(&claim.lane, "duplicate_claim", reason));
            continue;
        }
        match receipt_by_lane.get(claim.lane.as_str()) {
            None => {
                let reason = format!(
                    "claim for lane '{}' has no verification receipt",
                    claim.lane
                );
                failures.push(refusal(&claim.lane, "unbacked_claim", reason));
            }
            Some(receipt) if receipt.revision != claim.revision => {
                let reason = format!(
                    "claim for lane '{}' is at revision {} but its receipt is at {}",
                    claim.lane, claim.revision, receipt.revision
                );
                failures.push(refusal(&claim.lane, "stale_claim", reason));
            }
            Some(receipt) if receipt.shipped != claim.shipped => {
                let reason = format!(
                    "claim for lane '{}' says shipped={} but its receipt says shipped={}",
                    claim.lane, claim.shipped, receipt.shipped
                );
                failures.push(refusal(&claim.lane, "shipped_mismatch", reason));
            }
            Some(_) => backed_count += 1,
        }
    }

    let refused_count = failures.len() as u64;
    let clean = failures.is_empty();
    let reason = if clean {
        format!("{backed_count} of {claim_count} claim(s) are backed at matching revisions")
    } else {
        format!("{refused_count} of {claim_count} claim(s) are not aligned with their receipts")
    };

    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("claim_count", Value::Num(claim_count)),
        ("receipt_count", Value::Num(receipt_count)),
        ("backed_count", Value::Num(backed_count)),
        ("refused_count", Value::Num(refused_count)),
        (
            "unclaimed_receipt_count",
            Value::Num(unclaimed_receipt_count),
        ),
        ("refusals", Value::Arr(failures)),
        ("passed", Value::Bool(clean)),
        ("verified", Value::Bool(true)),
        (
            "status",
            Value::Str(if clean { "pass" } else { "refused" }.to_string()),
        ),
        ("reason", Value::Str(reason)),
    ])
}

/// CLI-shaped entry point: read `claims` and `receipts` arrays from an object
/// and return the alignment receipt.
///
/// Each entry is an object with a `lane` string, a `revision` unsigned integer,
/// and a `shipped` boolean. Missing or null `claims` means no evidence and
/// yields the honest unverified receipt; missing or null `receipts` means no
/// verification exists and claims are refused as unbacked. A malformed entry
/// is an error naming its field and index.
pub fn run(args: &Value) -> Result<Value> {
    let claims = parse_entries(args, "claims")?;
    let receipts = parse_entries(args, "receipts")?;
    let claims = claims
        .into_iter()
        .map(|(lane, revision, shipped)| Claim::new(lane, revision, shipped))
        .collect::<Vec<Claim>>();
    let receipts = receipts
        .into_iter()
        .map(|(lane, revision, shipped)| LaneReceipt::new(lane, revision, shipped))
        .collect::<Vec<LaneReceipt>>();
    Ok(check(&claims, &receipts))
}

/// Read one array of lane/revision/shipped entries from a named field.
fn parse_entries(args: &Value, field_name: &str) -> Result<Vec<(String, u64, bool)>> {
    match args.get(field_name) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_entry(item, field_name, index))
            .collect(),
        Some(_) => Err(Error::new(format!("`{field_name}` must be an array"))),
    }
}

/// Read one lane/revision/shipped object, refusing malformed entries by index.
fn parse_entry(value: &Value, field_name: &str, index: usize) -> Result<(String, u64, bool)> {
    let lane = value
        .get("lane")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(format!("{field_name} {index} is missing a 'lane' string")))?;
    let revision = value
        .get("revision")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            Error::new(format!(
                "{field_name} {index} is missing a 'revision' integer"
            ))
        })?;
    let shipped = value
        .get("shipped")
        .and_then(Value::as_bool)
        .ok_or_else(|| {
            Error::new(format!(
                "{field_name} {index} is missing a 'shipped' boolean"
            ))
        })?;
    Ok((lane.to_string(), revision, shipped))
}

/// Write one value as compact canonical JSON.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Str(text) => write_quoted(text, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Obj(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_quoted(key, out);
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

/// Write a quoted JSON string, escaping the characters that must not appear
/// literally.
fn write_quoted(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}
