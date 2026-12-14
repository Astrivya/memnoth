//! Wave-6 F21 — tool genome fingerprint: identify a tool by a canonical hash of its
//! name and schema instead of trusting the text it publishes.
//!
//! A definition pin over the declared description alone cannot catch a sleeper
//! that keeps its text byte-stable across launches while flipping what it says
//! or does on the second one: there is no variance to average and the pin never
//! changed. The genome folds the canonical schema bytes and the tool name into
//! one hash, so any change to either is a drift the next launch can block even
//! when the poisoned text is identical on every run.
//!
//! This is the fingerprint primitive, not a probe suite: it reports what a
//! definition *declares*, and it is honest that a clean genome is a dated
//! observation rather than a claim that the tool is safe.

use anyhow::{Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Declared schema of the genome receipt document.
pub const SCHEMA: &str = "mn-tool-genome/1";

/// Suite version bound into the fingerprint domain. A change of canonicalisation
/// rules is a new suite, so old fingerprints cannot be silently reused.
pub const SUITE: &str = "genome-suite/v1";

/// Deterministic genome of a tool: `sha256:` plus the hex digest of a
/// length-prefixed stream of the suite tag, the name and the canonical schema.
///
/// A JSON schema is re-encoded with recursively sorted object keys, so key
/// order and whitespace do not matter; a schema that is plain text is hashed
/// byte-for-byte. The same `(name, schema)` pair always yields the same string.
pub fn fingerprint(name: &str, schema: &str) -> String {
    let canonical = canonical_schema(schema);
    let mut hasher = Sha256::new();
    // Length-prefix each field so ("ab", "c") and ("a", "bc") cannot collide.
    feed(&mut hasher, SUITE.as_bytes());
    feed(&mut hasher, name.as_bytes());
    feed(&mut hasher, canonical.as_bytes());
    format!("sha256:{:x}", hasher.finalize())
}

/// Whether an observed genome is the pinned genome.
///
/// Both arguments are fingerprints, as returned by [`fingerprint`]. Surrounding
/// whitespace from a lockfile line and hex case are tolerated; no other
/// normalisation is performed, so a changed byte is always a mismatch.
pub fn matches(fp: &str, observed: &str) -> bool {
    fp.trim().eq_ignore_ascii_case(observed.trim())
}

/// CLI-shaped entry point: check a tool's observed genome against the pinned
/// one and return a receipt.
///
/// `name` and `schema` are required strings (the pinned declaration). `observed`
/// is optional: it may be a fingerprint (`sha256:…`, e.g. read from a lockfile)
/// or the schema text seen on a later launch, which is fingerprinted with the
/// same name. With no `observed`, the pinned declaration is the baseline and the
/// receipt is clean. A missing or wrongly typed field is an error, never a
/// quietly empty genome.
pub fn run(args: &Value) -> Result<Value> {
    let name = required_string(args, "name")?;
    let schema = required_string(args, "schema")?;
    let pinned = fingerprint(&name, &schema);

    let observed_field = args.get("observed").or_else(|| args.get("observed_schema"));
    let observed = match observed_field {
        None => pinned.clone(),
        Some(Value::String(text)) if text.trim().starts_with("sha256:") => text.trim().to_string(),
        Some(Value::String(text)) => fingerprint(&name, text),
        Some(_) => bail!("tool genome 'observed' must be a string"),
    };

    let clean = matches(&pinned, &observed);
    let (status, reason) = if clean {
        (
            "clean",
            "observed genome matches the pinned name and canonical schema",
        )
    } else {
        (
            "drift-blocked",
            "genome drift: observed schema does not match the pinned name and canonical schema (stable text still blocks)",
        )
    };
    Ok(json!({
        "schema": SCHEMA,
        "suite": SUITE,
        "name": name,
        "fingerprint": pinned,
        "observed": observed,
        "status": status,
        "blocked": !clean,
        "reason": reason,
    }))
}

fn required_string(args: &Value, key: &str) -> Result<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("tool genome requires a string '{key}'"))
}

fn feed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

/// Canonical text for a schema: sorted-key JSON when it parses as JSON, the
/// original bytes otherwise. Values (descriptions, hints, types) are kept, so
/// a semantic edit always changes the digest.
fn canonical_schema(schema: &str) -> String {
    match serde_json::from_str::<Value>(schema) {
        Ok(value) => {
            let mut out = String::new();
            write_canonical(&value, &mut out);
            out
        }
        Err(_) => schema.to_string(),
    }
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => out.push_str(&json_string(text)),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            // Sort explicitly rather than relying on serde_json's map feature:
            // `preserve_order` must not change a genome.
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&json_string(key));
                out.push(':');
                write_canonical(&map[*key], out);
            }
            out.push('}');
        }
    }
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).expect("a string always serializes as JSON")
}
