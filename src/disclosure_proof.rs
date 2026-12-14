//! Wave-6 F63 — Selective-disclosure proofs as a bounded, I/O-free core.
//!
//! The proof gate for this item is that no denied or secret identity appears
//! in a bundle. This module does exactly that much: a holder supplies claims,
//! each marked `reveal`, `withhold` or `denied`, and [`run`] emits a bundle in
//! which revealed claims carry their value and withheld claims carry only a
//! binding digest. A claim marked `denied` is a secret identity and refuses
//! the whole call — it never enters a bundle, so the gate holds by
//! construction.
//!
//! # What the digest proves, and what it does not
//!
//! The per-claim digest and the root are domain-separated checksums that bind
//! a bundle to the set of claims it was built from. [`run`] in `verify` mode
//! recomputes them, so a changed revealed value or a swapped withheld digest
//! is detected. A digest is not encryption and not a cryptographic proof: a
//! guessable hidden value can be tested against its digest, and the module
//! claims nothing about hiding low-entropy values from a guesser.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-disclosure-proof/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// Disposition of one claim in a bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disclosure {
    Reveal,
    Withhold,
    Denied,
}

impl Disclosure {
    /// Stable wire spelling of this disposition.
    pub fn as_str(self) -> &'static str {
        match self {
            Disclosure::Reveal => "reveal",
            Disclosure::Withhold => "withhold",
            Disclosure::Denied => "denied",
        }
    }

    /// Parse a caller-supplied disposition. `denied` parses here so it can
    /// produce a named refusal rather than being silently dropped.
    fn parse(raw: &str) -> Result<Self> {
        match raw {
            "reveal" => Ok(Disclosure::Reveal),
            "withhold" => Ok(Disclosure::Withhold),
            "denied" => Ok(Disclosure::Denied),
            other => Err(format!(
                "unknown disclosure '{other}': only reveal/withhold/denied are accepted"
            )),
        }
    }
}

/// One claim and the disposition the holder chose for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub name: String,
    pub value: String,
    pub disclosure: Disclosure,
}

/// Domain-separated checksum binding a claim's name and value.
///
/// FNV-1a over the schema, the name and the value, rendered as hex. Used only
/// to detect edits to a bundle; it is not a cryptographic commitment.
fn digest(name: &str, value: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut absorb = |byte: u8| {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    };
    for byte in SCHEMA.as_bytes() {
        absorb(*byte);
    }
    absorb(b'\n');
    for byte in name.as_bytes() {
        absorb(*byte);
    }
    absorb(0);
    for byte in value.as_bytes() {
        absorb(*byte);
    }
    format!("{hash:016x}")
}

/// Checksum over every `(name, digest)` pair, sorted so claim order does not
/// change the root.
fn root(commitments: &[(String, String)]) -> String {
    let mut sorted = commitments.to_vec();
    sorted.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut absorb = |byte: u8| {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    };
    for byte in SCHEMA.as_bytes() {
        absorb(*byte);
    }
    for byte in b"\nroot\n" {
        absorb(*byte);
    }
    for (name, value) in &sorted {
        for byte in name.as_bytes() {
            absorb(*byte);
        }
        absorb(b'=');
        for byte in value.as_bytes() {
            absorb(*byte);
        }
        absorb(b'\n');
    }
    format!("{hash:016x}")
}

/// Parse one claim row. A `denied` row is parsed then refused by [`run`] with
/// a named error so no secret identity reaches a bundle.
fn parse_claim(row: &Value) -> Result<Claim> {
    let name = match get(row, "name") {
        Some(Value::Str(name)) if !name.trim().is_empty() => name.clone(),
        _ => return Err("each claim needs a non-empty 'name' string".to_owned()),
    };
    let value = match get(row, "value") {
        Some(Value::Str(value)) => value.clone(),
        _ => return Err(format!("claim '{name}' needs a 'value' string")),
    };
    let disclosure = match get(row, "disclosure") {
        None | Some(Value::Null) => Disclosure::Reveal,
        Some(Value::Str(raw)) => Disclosure::parse(raw)?,
        Some(_) => {
            return Err(format!(
                "claim '{name}' field 'disclosure' must be a string"
            ));
        }
    };
    Ok(Claim {
        name,
        value,
        disclosure,
    })
}

/// Read the claim rows from a bare array or an object's `claims` field.
fn claim_rows(args: &Value) -> Result<Vec<Value>> {
    match args {
        Value::Arr(rows) => Ok(rows.clone()),
        Value::Obj(_) => match get(args, "claims") {
            Some(Value::Arr(rows)) => Ok(rows.clone()),
            _ => Err("disclosure-proof.run needs a 'claims' array".to_owned()),
        },
        _ => Err("disclosure-proof.run needs an object or an array".to_owned()),
    }
}

/// Build a `verify` receipt for `bundle`, reported rather than thrown when
/// the bundle has been tampered with.
fn verify_receipt(bundle: &Value) -> Value {
    let rows = match get(bundle, "claims").and_then(as_arr) {
        Some(rows) => rows,
        None => {
            return Value::Obj(vec![
                field("schema", s(SCHEMA)),
                field("action", s("verify")),
                field("verified", Value::Bool(false)),
                field("reason", s("bundle has no 'claims' array")),
            ]);
        }
    };

    let mut commitments: Vec<(String, String)> = Vec::with_capacity(rows.len());
    let mut verified = true;
    let mut reason = "ok";

    for row in rows {
        let name = match get(row, "name").and_then(as_str) {
            Some(name) => name.to_owned(),
            None => {
                verified = false;
                reason = "a claim has no 'name' string";
                break;
            }
        };
        let recorded = match get(row, "digest").and_then(as_str) {
            Some(digest) => digest.to_owned(),
            None => {
                verified = false;
                reason = "a claim has no 'digest' string";
                break;
            }
        };
        match get(row, "state").and_then(as_str) {
            Some("revealed") => {
                let value = match get(row, "value").and_then(as_str) {
                    Some(value) => value,
                    None => {
                        verified = false;
                        reason = "a revealed claim has no 'value' string";
                        break;
                    }
                };
                if digest(&name, value) != recorded {
                    verified = false;
                    reason = "a revealed value does not match its digest";
                    break;
                }
            }
            Some("withheld") => {
                if get(row, "value").is_some() {
                    verified = false;
                    reason = "a withheld claim carries a value";
                    break;
                }
            }
            _ => {
                verified = false;
                reason = "a claim has an unknown state";
                break;
            }
        }
        commitments.push((name, recorded));
    }

    if verified && get(bundle, "total").and_then(as_num) != Some(rows.len() as u64) {
        verified = false;
        reason = "recorded total does not match the claim rows";
    }
    if verified {
        match get(bundle, "root").and_then(as_str) {
            Some(recorded) if root(&commitments) == recorded => {}
            _ => {
                verified = false;
                reason = "root does not match the listed digests";
            }
        }
    }

    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("action", s("verify")),
        field("verified", Value::Bool(verified)),
        field("claims", num(rows.len() as u64)),
        field("reason", s(reason)),
    ])
}

/// Build the `mn-disclosure-proof/1` receipt for one call.
///
/// `args` is either an array of claims or an object with:
///
/// - `claims`: array of `{name, value, disclosure}`, where `disclosure` is
///   `reveal` (the default), `withhold` or `denied`;
/// - `action` (optional): `present` (the default) or `verify`. In `verify`
///   mode a `bundle` is checked and the result is reported, not thrown.
///
/// A claim marked `denied` is refused by name and emits no bundle. An empty
/// claim set yields an honest empty bundle (`total: 0`, `empty: true`, a note,
/// and the root of the empty set).
pub fn run(args: &Value) -> Result<Value> {
    let action = match get(args, "action") {
        None | Some(Value::Null) => "present".to_owned(),
        Some(Value::Str(action)) => action.clone(),
        Some(_) => return Err("disclosure-proof.run 'action' must be a string".to_owned()),
    };
    match action.as_str() {
        "verify" => {
            let bundle = get(args, "bundle").unwrap_or(args);
            Ok(verify_receipt(bundle))
        }
        "present" => {
            let rows = claim_rows(args)?;
            let claims = rows.iter().map(parse_claim).collect::<Result<Vec<_>>>()?;

            if let Some(secret) = claims
                .iter()
                .find(|claim| claim.disclosure == Disclosure::Denied)
            {
                return Err(format!(
                    "claim '{}' is marked denied: a secret identity never enters a bundle",
                    secret.name
                ));
            }

            let mut listed = Vec::with_capacity(claims.len());
            let mut commitments = Vec::with_capacity(claims.len());
            let mut revealed = 0u64;
            let mut withheld = 0u64;
            for claim in &claims {
                let claim_digest = digest(&claim.name, &claim.value);
                commitments.push((claim.name.clone(), claim_digest.clone()));
                if claim.disclosure == Disclosure::Reveal {
                    revealed += 1;
                    listed.push(Value::Obj(vec![
                        field("name", s(&claim.name)),
                        field("state", s("revealed")),
                        field("value", s(&claim.value)),
                        field("digest", s(&claim_digest)),
                    ]));
                } else {
                    withheld += 1;
                    listed.push(Value::Obj(vec![
                        field("name", s(&claim.name)),
                        field("state", s("withheld")),
                        field("digest", s(&claim_digest)),
                    ]));
                }
            }

            let note = if claims.is_empty() {
                "empty bundle: no claims were supplied"
            } else {
                "digests bind a bundle to its claims; they are checksums, not encryption"
            };
            let mut receipt = vec![
                field("schema", s(SCHEMA)),
                field("action", s("present")),
                field("total", num(claims.len() as u64)),
                field("revealed", num(revealed)),
                field("withheld", num(withheld)),
                field("claims", Value::Arr(listed)),
                field("root", s(&root(&commitments))),
                field("note", s(note)),
            ];
            if claims.is_empty() {
                receipt.push(field("empty", Value::Bool(true)));
            }
            Ok(Value::Obj(receipt))
        }
        other => Err(format!("unknown disclosure-proof action '{other}'")),
    }
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String and unsigned-number shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn num(value: u64) -> Value {
    Value::Num(value)
}

/// Read an object field by name.
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn as_str(value: &Value) -> Option<&str> {
    match value {
        Value::Str(text) => Some(text),
        _ => None,
    }
}

fn as_num(value: &Value) -> Option<u64> {
    match value {
        Value::Num(number) => Some(*number),
        _ => None,
    }
}

fn as_arr(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Arr(items) => Some(items),
        _ => None,
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{number}");
        }
        Value::Str(text) => write_json_string(text, out),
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

fn write_json_string(text: &str, out: &mut String) {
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
            c if c < '\u{20}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
