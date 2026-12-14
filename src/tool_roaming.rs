//! Wave-6 F28 — cross-host tool roaming: one honest ledger across every host.
//!
//! A Memnoth session can be reached from more than one host (a terminal, an
//! editor, an IDE). Each host reports how many of the tools it was offered it
//! actually handled: `offered` splits into `served`, `blocked` and `skipped`.
//! A tool that was offered but never accounted for is the failure this module
//! exists to catch — roaming must not silently lose a tool between hosts.
//!
//! # One invariant, every host
//!
//! [`reconcile`] checks, per host, that `offered == served + blocked + skipped`.
//! The check is exact: a host whose four counts do not add up is recorded as a
//! mismatch, and the whole ledger is `reconciled: false`. Counts that are not
//! plain non-negative integers, or a host that reports anything other than the
//! four counts, are mismatches too — never guesses and never a panic.
//!
//! # Fails closed
//!
//! [`run`] is the gate over a reconciled receipt. It returns `Ok` only when the
//! ledger reconciles and every host carries its own receipt; otherwise it
//! returns an error naming the hosts that broke the invariant. A caller can
//! therefore refuse to proceed on a dishonest ledger rather than treat a
//! missing tool as "nothing to do".
//!
//! # Receipts
//!
//! Every host gets a receipt even when it is malformed, so an audit can see
//! which host reported what. This module decides trust in the arithmetic only;
//! it never invents a count or a host name.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own (`rustc --test tests/tool_roaming.rs`); the crate wires it in with
//! `pub mod tool_roaming;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag on every reconciled ledger receipt.
pub const SCHEMA: &str = "mn-tool-roaming/1";
/// Schema tag on each per-host receipt embedded in the ledger.
pub const HOST_RECEIPT_SCHEMA: &str = "mn-tool-roaming-host/1";

/// Number of counts a host reports: offered, served, blocked, skipped.
const COUNTS_PER_HOST: usize = 4;
/// Position of each count in a host's reported vector.
const OFFERED: usize = 0;
const SERVED: usize = 1;
const BLOCKED: usize = 2;
const SKIPPED: usize = 3;

/// A small JSON-shaped value so a receipt can be rendered without a dependency
/// on a JSON crate. Maps to `serde_json::Value` at the crate edge.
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
    /// Look up a field by name on an object; `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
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

/// The one way a receipt gate can fail: a malformed or dishonest ledger.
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

/// The four counts one host reported, with a flag for whether they are usable.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HostCounts {
    host: String,
    offered: Option<u64>,
    served: Option<u64>,
    blocked: Option<u64>,
    skipped: Option<u64>,
    well_formed: bool,
}

impl HostCounts {
    /// The exact accounting invariant every host must satisfy.
    ///
    /// Uses checked arithmetic so an overflowing report is a mismatch, not a
    /// wrapped-around count that could read as balanced.
    fn balanced(&self) -> bool {
        self.well_formed
            && self
                .served
                .and_then(|s| s.checked_add(self.blocked?))
                .and_then(|s| s.checked_add(self.skipped?))
                == self.offered
    }

    /// Render this host's own receipt. A host with bad counts still gets one.
    fn receipt(&self) -> Value {
        let balanced = self.balanced();
        let number = |value: Option<u64>| value.map_or(Value::Null, Value::Num);
        let status = if balanced { "balanced" } else { "mismatch" };
        Value::Obj(vec![
            (
                "schema".to_owned(),
                Value::Str(HOST_RECEIPT_SCHEMA.to_owned()),
            ),
            ("host".to_owned(), Value::Str(self.host.clone())),
            ("offered".to_owned(), number(self.offered)),
            ("served".to_owned(), number(self.served)),
            ("blocked".to_owned(), number(self.blocked)),
            ("skipped".to_owned(), number(self.skipped)),
            ("balanced".to_owned(), Value::Bool(balanced)),
            (
                "receipt".to_owned(),
                Value::Str(format!("{HOST_RECEIPT_SCHEMA}:{}:{status}", self.host)),
            ),
        ])
    }
}

/// Parse one host's reported counts without ever panicking.
fn parse_host(entry: &(String, Vec<String>)) -> HostCounts {
    let (host, counts) = entry;
    let parse = |index: usize| -> Option<u64> {
        counts.get(index).and_then(|text| text.trim().parse().ok())
    };
    HostCounts {
        host: host.clone(),
        offered: parse(OFFERED),
        served: parse(SERVED),
        blocked: parse(BLOCKED),
        skipped: parse(SKIPPED),
        well_formed: counts.len() == COUNTS_PER_HOST,
    }
}

/// Reconcile the per-host tool ledgers into one receipt.
///
/// Each host is `(name, [offered, served, blocked, skipped])` with the counts
/// encoded as decimal strings. For every host the four counts must satisfy
/// `offered == served + blocked + skipped`. The result is a ledger object with
/// `reconciled`, `host_count`, a `hosts` array carrying one receipt per host,
/// and a `mismatches` array naming every host that broke the invariant.
///
/// This function is total: a wrong-length vector or a non-numeric count marks
/// that host as a mismatch instead of failing the whole call.
pub fn reconcile(per_host: &[(String, Vec<String>)]) -> Value {
    let mut hosts = Vec::with_capacity(per_host.len());
    let mut mismatches = Vec::new();

    for entry in per_host {
        let counts = parse_host(entry);
        let balanced = counts.balanced();
        if !balanced {
            mismatches.push(Value::Str(counts.host.clone()));
        }
        hosts.push(counts.receipt());
    }

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("reconciled".to_owned(), Value::Bool(mismatches.is_empty())),
        ("host_count".to_owned(), Value::Num(per_host.len() as u64)),
        ("hosts".to_owned(), Value::Arr(hosts)),
        ("mismatches".to_owned(), Value::Arr(mismatches)),
    ])
}

/// Gate a reconciled ledger: `Ok` only when it is honest and complete.
///
/// The input is the receipt produced by [`reconcile`]. This checks its schema,
/// that every host carries its own receipt, and the `reconciled` flag. On a
/// mismatch it returns an error naming the offending hosts so the caller can
/// refuse to roam rather than proceed with a tool unaccounted for.
pub fn run(input: &Value) -> Result<Value> {
    let schema = match input.get("schema") {
        Some(Value::Str(value)) => value.as_str(),
        _ => return Err(Error::new("tool roaming receipt has no string schema")),
    };
    if schema != SCHEMA {
        return Err(Error::new(format!(
            "unexpected tool roaming schema {schema:?}, expected {SCHEMA:?}"
        )));
    }

    let hosts = match input.get("hosts") {
        Some(Value::Arr(items)) => items,
        _ => return Err(Error::new("tool roaming receipt has no hosts array")),
    };
    for host in hosts {
        if !matches!(host.get("receipt"), Some(Value::Str(_))) {
            return Err(Error::new("a host in the ledger has no receipt"));
        }
    }

    if !matches!(input.get("reconciled"), Some(Value::Bool(true))) {
        let names: Vec<String> = match input.get("mismatches") {
            Some(Value::Arr(items)) => items
                .iter()
                .filter_map(|item| match item {
                    Value::Str(name) => Some(name.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let detail = if names.is_empty() {
            "unknown hosts".to_owned()
        } else {
            names.join(", ")
        };
        return Err(Error::new(format!(
            "tool roaming ledger does not reconcile: {detail}"
        )));
    }

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("reconciled".to_owned(), Value::Bool(true)),
        ("host_count".to_owned(), Value::Num(hosts.len() as u64)),
        ("hosts".to_owned(), Value::Arr(hosts.clone())),
    ]))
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
