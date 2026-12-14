//! Wave-6 P0-14 — restore stage + swap core: stage to temp, verify, then swap.
//!
//! The live vault must never be truncated in place before its replacement is
//! proven good. This module is that proof-ordering core, std-only and
//! filesystem-free: a `BTreeMap<String, Vec<u8>>` stands in for files, a key
//! stands in for a path, and the entry `<live>.stage` stands in for the temp
//! sibling a real restore stages into.
//!
//! [`restore`] runs in a fixed order:
//!
//! 1. Refuse if `live` is not in the store. A missing target is an operator
//!    error, not a restore: nothing is staged, nothing is created, and the
//!    receipt says so (`refused_missing_live`).
//! 2. Write the staged bytes to `<live>.stage`. The live entry is not touched.
//! 3. Verify: checksum the bytes read back from the stage entry and compare
//!    with `expected_checksum` (FNV-1a-64, 16 lowercase hex digits; the
//!    expected value is trimmed and lowercased before comparison, and an
//!    empty expected value simply never matches — fail closed).
//! 4. Only on a match, swap: move the stage entry onto `live` and remove the
//!    stage key. The live bytes are replaced in one assignment, after
//!    verification — never truncated first.
//!
//! On a checksum mismatch the stage entry is removed and the live bytes are
//! exactly what they were (rollback here is simply "the verified-false bytes
//! are discarded; live was never written"). Every outcome returns a receipt
//! [`Value`] naming what happened.
//!
//! The checksum is FNV-1a-64: it proves the staged bytes are the bytes the
//! caller described. It is not a signature and not a substitute for the
//! backup manifest's digest check.
//!
//! # Wiring status
//!
//! The hidden `staged-restore` verb wires this core to one JSON argument
//! (`store`/`live`/`staged`/`checksum`) at dispatch; it checks ordering
//! only and writes no files. The real filesystem path in `vault.rs::restore`
//! now mirrors this exact stage -> verify -> swap ordering against real
//! files: a unique sibling is written + fsynced, re-read and checksummed,
//! and only then renamed over the live path with the parent fsynced. That
//! path reuses [`Checksum`] so the FNV-1a-64 is the same algorithm here
//! and there.
//!
//! This is a local integrity ordering, not a signature and not an audit
//! checkpoint. An audit-log tail truncation stays undetectable; see the
//! recorded limitation in `crates/memnoth-engine/src/audit.rs:809-816`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Receipt schema emitted by [`restore`].
pub const SCHEMA: &str = "mn-staged-restore/1";

/// Outcome when the staged bytes verified and replaced the live entry.
pub const OUTCOME_RESTORED: &str = "restored";
/// Outcome when the staged bytes failed verification; live is unchanged.
pub const OUTCOME_REFUSED_CHECKSUM_MISMATCH: &str = "refused_checksum_mismatch";
/// Outcome when there is no live entry to restore over; nothing was written.
pub const OUTCOME_REFUSED_MISSING_LIVE: &str = "refused_missing_live";

/// FNV-1a-64 offset basis.
const FNV_OFFSET_BASIS_64: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a-64 prime.
const FNV_PRIME_64: u64 = 0x0000_0100_0000_01b3;

/// Incremental FNV-1a-64, for a caller that verifies a stream rather than a
/// slice. `vault::restore` uses this to checksum a staged file as it is
/// written and again as it is read back; it is the same algorithm as
/// [`checksum`].
#[derive(Clone, Copy)]
pub struct Checksum {
    hash: u64,
}

impl Checksum {
    /// Start from the FNV offset basis.
    pub fn new() -> Self {
        Self {
            hash: FNV_OFFSET_BASIS_64,
        }
    }

    /// Absorb `bytes` into the running hash.
    pub fn update(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.hash ^= u64::from(*byte);
            self.hash = self.hash.wrapping_mul(FNV_PRIME_64);
        }
    }

    /// Render the running hash as 16 lowercase hex digits.
    pub fn finish(self) -> String {
        format!("{:016x}", self.hash)
    }
}

impl Default for Checksum {
    fn default() -> Self {
        Self::new()
    }
}

/// FNV-1a-64 checksum of `bytes`, as 16 lowercase hex digits.
///
/// This is the format [`restore`] expects in its `expected_checksum`, and the
/// algorithm the file-backed restore path reuses through [`Checksum`].
pub fn checksum(bytes: &[u8]) -> String {
    let mut hasher = Checksum::new();
    hasher.update(bytes);
    hasher.finish()
}

fn normalize_expected(expected_checksum: &str) -> String {
    expected_checksum.trim().to_ascii_lowercase()
}

/// Stage `staged` beside `live`, verify it, and swap it in only on a match.
///
/// `store` simulates the filesystem: keys are paths, values are file bytes.
/// The live entry is never modified before verification passes; see the
/// module docs for the exact ordering and the receipt fields. The receipt
/// always carries the same keys: `schema`, `outcome`, `live`, `stage`,
/// `had_live`, `live_present`, `stage_written`, `stage_removed`, `verified`,
/// `swapped`, `staged_bytes`, `checksum_algorithm`, `computed_checksum`,
/// and `expected_checksum` (normalized).
pub fn restore(
    store: &mut BTreeMap<String, Vec<u8>>,
    live: &str,
    staged: &[u8],
    expected_checksum: &str,
) -> Value {
    let stage = format!("{live}.stage");
    let expected = normalize_expected(expected_checksum);
    let computed = checksum(staged);
    let had_live = store.contains_key(live);

    // Missing live: fail closed before writing anything. The receipt is
    // honest about the absence instead of claiming a replacement happened.
    if !had_live {
        let stage_present = store.contains_key(&stage);
        return receipt(Receipt {
            outcome: OUTCOME_REFUSED_MISSING_LIVE,
            live,
            stage: &stage,
            had_live: false,
            live_present: false,
            stage_written: false,
            stage_removed: !stage_present,
            verified: false,
            swapped: false,
            staged_bytes: staged.len(),
            computed_checksum: &computed,
            expected_checksum: &expected,
        });
    }

    // Stage: write the candidate bytes beside the live entry. Live is
    // untouched at this point, so any failure below leaves it intact.
    store.insert(stage.clone(), staged.to_vec());

    // Verify the bytes as staged (read back from the stage entry), not the
    // caller's slice — the stage entry is what would be swapped in.
    let staged_checksum = store
        .get(&stage)
        .map(|bytes| checksum(bytes))
        .unwrap_or_default();
    if staged_checksum != expected {
        // Rollback: discard the stage entry; live was never written.
        store.remove(&stage);
        return receipt(Receipt {
            outcome: OUTCOME_REFUSED_CHECKSUM_MISMATCH,
            live,
            stage: &stage,
            had_live: true,
            live_present: store.contains_key(live),
            stage_written: true,
            stage_removed: !store.contains_key(&stage),
            verified: false,
            swapped: false,
            staged_bytes: staged.len(),
            computed_checksum: &staged_checksum,
            expected_checksum: &expected,
        });
    }

    // Swap: move the verified stage entry onto live in one assignment and
    // remove the stage key. Live is replaced only now, never truncated first.
    let verified_bytes = store.remove(&stage).unwrap_or_default();
    store.insert(live.to_owned(), verified_bytes);
    receipt(Receipt {
        outcome: OUTCOME_RESTORED,
        live,
        stage: &stage,
        had_live: true,
        live_present: store.contains_key(live),
        stage_written: true,
        stage_removed: !store.contains_key(&stage),
        verified: true,
        swapped: true,
        staged_bytes: staged.len(),
        computed_checksum: &staged_checksum,
        expected_checksum: &expected,
    })
}

struct Receipt<'a> {
    outcome: &'a str,
    live: &'a str,
    stage: &'a str,
    had_live: bool,
    live_present: bool,
    stage_written: bool,
    stage_removed: bool,
    verified: bool,
    swapped: bool,
    staged_bytes: usize,
    computed_checksum: &'a str,
    expected_checksum: &'a str,
}

fn receipt(receipt: Receipt<'_>) -> Value {
    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("outcome".to_owned(), Value::Str(receipt.outcome.to_owned())),
        ("live".to_owned(), Value::Str(receipt.live.to_owned())),
        ("stage".to_owned(), Value::Str(receipt.stage.to_owned())),
        ("had_live".to_owned(), Value::Bool(receipt.had_live)),
        ("live_present".to_owned(), Value::Bool(receipt.live_present)),
        (
            "stage_written".to_owned(),
            Value::Bool(receipt.stage_written),
        ),
        (
            "stage_removed".to_owned(),
            Value::Bool(receipt.stage_removed),
        ),
        ("verified".to_owned(), Value::Bool(receipt.verified)),
        ("swapped".to_owned(), Value::Bool(receipt.swapped)),
        (
            "staged_bytes".to_owned(),
            Value::Num(receipt.staged_bytes as u64),
        ),
        (
            "checksum_algorithm".to_owned(),
            Value::Str("fnv1a64".to_owned()),
        ),
        (
            "computed_checksum".to_owned(),
            Value::Str(receipt.computed_checksum.to_owned()),
        ),
        (
            "expected_checksum".to_owned(),
            Value::Str(receipt.expected_checksum.to_owned()),
        ),
    ])
}

/// A small JSON-shaped value so a receipt can be rendered without a
/// dependency on a JSON crate. Maps to `serde_json::Value` at the crate edge.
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
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow the boolean of a boolean value.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    /// Borrow the number of a numeric value.
    pub fn as_num(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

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
