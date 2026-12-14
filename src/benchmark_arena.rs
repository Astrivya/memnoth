//! Wave-6 F72 — public benchmark arena: a bundle schema and admission gate for
//! external entrants.
//!
//! An entrant submits a bundle of [`Entry`] rows. Each row binds a runner name
//! to a raw report string and to a SHA-256 digest of that exact string. The
//! arena admits a row only when the digest is declared, well formed, and
//! actually verifies against the report bytes, and when the report states an
//! honest denominator (a positive integer task count) that no reported
//! sample exceeds.
//!
//! This module runs no benchmark, calls no model, and touches no network. It
//! is a bookkeeping gate: [`admit`] returns a receipt that reconciles
//! `offered == admitted + refused` and names the reason for every refusal, so
//! a rejected row is never silently dropped and an unverifiable report is
//! never published as an arena result.
//!
//! The module is deliberately self-contained — it imports only external
//! crates and no `crate::` items — so the integration tests can include it by
//! source path and it can be compiled on its own.

use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Schema tag for the arena receipt this build writes.
pub const SCHEMA: &str = "mn-benchmark-arena/1";

/// The report field that supplies the honest denominator.
pub const DENOMINATOR_KEY: &str = "denominator";

/// One external entrant's submission.
///
/// `report` is the raw report text; `sha256` must be the hex digest of exactly
/// those bytes. Nothing in the report is trusted until that equality holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Identity of the runner that produced the report.
    pub runner: String,
    /// Raw report content (a JSON object carrying a `denominator`).
    pub report: String,
    /// Declared SHA-256 of `report`, hex encoded.
    pub sha256: String,
}

/// Inputs to `mn bench arena`. Kept as a plain struct so this module has no
/// dependency on the CLI's argument type; a thin clap wrapper supplies it at
/// the dispatch site.
#[derive(Debug, Clone, Default)]
pub struct ArenaArgs {
    /// JSON bundles to read: an array of entries, or an object with an
    /// `entries` array.
    pub bundle: Vec<PathBuf>,
    /// Entries supplied inline instead of (or in addition to) a file.
    pub entries: Vec<Entry>,
}

/// SHA-256 of `bytes`, lowercase hex encoded.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Whether `hash` is a complete 64-character hex digest.
fn well_formed_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Keep a caller-supplied string from breaking the one-line receipt transcript.
fn transcript_cell(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .collect()
}

/// Read the honest denominator from a report and check reported counts do not
/// exceed it. A missing, non-positive or non-integer denominator is refused;
/// a count larger than the denominator is refused as dishonest.
fn report_denominator(report: &str) -> std::result::Result<u64, String> {
    let value: Value = serde_json::from_str(report)
        .map_err(|error| format!("report is not valid JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "report must be a JSON object".to_string())?;
    let denominator = object
        .get(DENOMINATOR_KEY)
        .and_then(Value::as_u64)
        .filter(|count| *count > 0)
        .ok_or_else(|| {
            "denominator required: report must declare a positive integer `denominator`".to_string()
        })?;
    for key in ["sample_count", "passed", "correct", "solved"] {
        if let Some(count) = object.get(key).and_then(Value::as_u64)
            && count > denominator
        {
            return Err(format!(
                "dishonest denominator: `{key}` {count} exceeds `{DENOMINATOR_KEY}` {denominator}"
            ));
        }
    }
    Ok(denominator)
}

/// Verify one entry. Returns its honest denominator only when both the hash
/// and the denominator checks pass, otherwise the exact refusal reason.
fn check_entry(entry: &Entry) -> std::result::Result<u64, String> {
    let declared = entry.sha256.trim();
    if declared.is_empty() {
        return Err("sha256 required: entry declares no hash".to_string());
    }
    if !well_formed_hash(declared) {
        return Err(format!(
            "sha256 required: declared hash is not 64 hex characters: {declared:?}"
        ));
    }
    let computed = sha256_hex(entry.report.as_bytes());
    if !computed.eq_ignore_ascii_case(declared) {
        return Err(format!(
            "sha256 mismatch: declared {declared}, computed {computed}"
        ));
    }
    report_denominator(&entry.report)
}

/// Admit only verifiable, honest entries and return the admission receipt.
///
/// The receipt reconciles `offered == admitted + refused`, carries one row per
/// outcome, and binds the whole transcript to a `receipt_hash` so two runs over
/// the same bundle produce the same document.
pub fn admit(entries: &[Entry]) -> Value {
    let mut admitted = Vec::new();
    let mut refused = Vec::new();
    let mut transcript = String::new();

    for entry in entries {
        let runner = transcript_cell(&entry.runner);
        let digest = entry.sha256.trim().to_ascii_lowercase();
        match check_entry(entry) {
            Ok(denominator) => {
                admitted.push(json!({
                    "runner": entry.runner,
                    "sha256": digest,
                    "denominator": denominator,
                }));
                transcript.push_str(&format!("admit\t{runner}\t{digest}\t{denominator}\n"));
            }
            Err(reason) => {
                refused.push(json!({
                    "runner": entry.runner,
                    "sha256": digest,
                    "reason": reason,
                }));
                transcript.push_str(&format!(
                    "refuse\t{runner}\t{digest}\t{}\n",
                    transcript_cell(&reason)
                ));
            }
        }
    }

    let offered = entries.len();
    let admitted_count = admitted.len();
    let refused_count = refused.len();
    json!({
        "schema": SCHEMA,
        "note": "Admission gate only; no benchmark, model or network is involved.",
        "offered": offered,
        "admitted": admitted_count,
        "refused": refused_count,
        "reconciles": admitted_count + refused_count == offered,
        "admitted_entries": admitted,
        "refused_entries": refused,
        "receipt_hash": sha256_hex(transcript.as_bytes()),
    })
}

/// Read entries from one parsed JSON bundle.
fn entries_from_bundle(value: &Value) -> Result<Vec<Entry>> {
    let rows: &[Value] = match value {
        Value::Array(rows) => rows,
        Value::Object(object) => match object.get("entries") {
            Some(Value::Array(rows)) => rows,
            _ => bail!(
                "arena bundle must be an array of entries or an object with an `entries` array"
            ),
        },
        _ => bail!("arena bundle must be an array of entries or an object with an `entries` array"),
    };
    rows.iter().map(entry_from_value).collect()
}

/// Parse one bundle row into an [`Entry`], refusing missing or non-string
/// fields rather than substituting an empty value.
fn entry_from_value(value: &Value) -> Result<Entry> {
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("arena entry must be a JSON object"))?;
    let field = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| anyhow!("arena entry is missing `{key}`"))
    };
    Ok(Entry {
        runner: field("runner")?,
        report: field("report")?,
        sha256: field("sha256")?,
    })
}

/// `mn bench arena` — load the submitted bundles and return the admission
/// receipt. No benchmark is executed here.
pub fn run(args: &ArenaArgs) -> Result<Value> {
    let mut entries = args.entries.clone();
    let mut bundles = Vec::with_capacity(args.bundle.len());
    for path in &args.bundle {
        bundles.push(path.display().to_string());
        let raw = std::fs::read_to_string(path)?;
        let value: Value = serde_json::from_str(&raw)?;
        entries.extend(entries_from_bundle(&value)?);
    }

    let mut receipt = admit(&entries);
    if let Some(object) = receipt.as_object_mut() {
        object.insert("bundles".to_string(), json!(bundles));
        object.insert("source".to_string(), json!("arena-bundle"));
    }
    Ok(receipt)
}
