//! Wave-6 F171 — bounded host-fixture gate: a named admissibility check over
//! caller-supplied fixtures, NOT the full multi-host pilot proof.
//!
//! The recorded gate asks that untrusted-hint, poisoned-surface, ungoverned-call
//! and version-skew fixtures fail closed on at least three hosts. This module
//! checks only the shape and sufficiency of the evidence bundle offered for
//! that claim. It runs no host, opens no socket, and reads no repository or
//! index: every fixture arrives as JSON with a host identifier, a dated
//! evidence string, and a recorded result.
//!
//! A `live`/`pass` verdict is claimable only when at least three distinct host
//! identifiers each carry non-empty dated evidence and a recorded result. A
//! repeated host identifier, an undated fixture, or a bundle with fewer than
//! three distinct hosts is a named refusal, never a soft pass. An empty input
//! is reported honestly as empty. Host identifiers, dates and results are
//! caller-supplied data: the results are carried into the receipt verbatim and
//! are not independently validated, and no host behaviour is claimed verified.
//!
//! The module is std-only and I/O-free. The crate can wire it in with
//! `pub mod host_fixture_gate;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-host-fixture-gate/1";

/// Minimum number of distinct host fixtures required before `live`/`pass`.
pub const MIN_DISTINCT_HOSTS: u64 = 3;

/// The only way reporting can fail: the input was not well-formed.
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

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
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

    /// Borrow the items of an array value.
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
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

/// One caller-supplied host fixture: an identifier, a dated evidence string,
/// and a recorded result. None of the three is produced by this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixture {
    /// Functional identifier of the host that supplied the fixture.
    pub host: String,
    /// Caller-supplied date attached to the evidence; empty means undated.
    pub evidence_date: String,
    /// Caller-supplied recorded result; carried verbatim into the receipt.
    pub result: String,
}

/// Decide whether the supplied fixtures admit a `live`/`pass` claim.
///
/// The status is one of `empty`, `duplicate_host`, `undated_evidence`,
/// `insufficient_hosts` or `live`. Both `live` and `pass` are true only for the
/// `live` status; every other status is a named refusal or an honest empty
/// report. The recorded results are never interpreted or validated here.
pub fn check(fixtures: &[Fixture]) -> Value {
    let mut hosts: Vec<String> = Vec::new();
    for fixture in fixtures {
        if !hosts.contains(&fixture.host) {
            hosts.push(fixture.host.clone());
        }
    }

    let mut duplicate_hosts: Vec<String> = Vec::new();
    for host in &hosts {
        if fixtures.iter().filter(|f| f.host == *host).count() > 1 {
            duplicate_hosts.push(host.clone());
        }
    }

    let mut undated_hosts: Vec<String> = Vec::new();
    for fixture in fixtures {
        if fixture.evidence_date.is_empty() && !undated_hosts.contains(&fixture.host) {
            undated_hosts.push(fixture.host.clone());
        }
    }

    let fixture_count = fixtures.len() as u64;
    let host_count = hosts.len() as u64;

    let (status, reason) = if fixtures.is_empty() {
        (
            "empty",
            "no host fixtures supplied; a gate verdict cannot be claimed".to_owned(),
        )
    } else if !duplicate_hosts.is_empty() {
        let first = duplicate_hosts.first().map_or("", String::as_str);
        (
            "duplicate_host",
            format!("host {first} supplies more than one fixture; distinct hosts are required"),
        )
    } else if !undated_hosts.is_empty() {
        let first = undated_hosts.first().map_or("", String::as_str);
        (
            "undated_evidence",
            format!("host {first} has no dated evidence"),
        )
    } else if host_count < MIN_DISTINCT_HOSTS {
        (
            "insufficient_hosts",
            format!(
                "only {host_count} distinct host(s); at least {MIN_DISTINCT_HOSTS} are required"
            ),
        )
    } else {
        (
            "live",
            format!("{host_count} distinct hosts supplied dated evidence and a recorded result"),
        )
    };

    let live = status == "live";
    let counts_reconcile = hosts
        .iter()
        .map(|host| fixtures.iter().filter(|f| f.host == *host).count())
        .sum::<usize>()
        == fixtures.len();
    let no_duplicate_hosts = duplicate_hosts.is_empty();
    let all_evidence_dated = undated_hosts.is_empty();

    let supplied_evidence: Vec<Value> = fixtures
        .iter()
        .map(|fixture| {
            Value::Obj(vec![
                ("host".to_owned(), Value::Str(fixture.host.clone())),
                (
                    "evidence_date".to_owned(),
                    Value::Str(fixture.evidence_date.clone()),
                ),
                ("result".to_owned(), Value::Str(fixture.result.clone())),
            ])
        })
        .collect();

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("live".to_owned(), Value::Bool(live)),
        ("pass".to_owned(), Value::Bool(live)),
        ("fixture_count".to_owned(), Value::Num(fixture_count)),
        ("host_count".to_owned(), Value::Num(host_count)),
        (
            "min_distinct_hosts".to_owned(),
            Value::Num(MIN_DISTINCT_HOSTS),
        ),
        (
            "hosts".to_owned(),
            Value::Arr(hosts.into_iter().map(Value::Str).collect::<Vec<Value>>()),
        ),
        (
            "duplicate_hosts".to_owned(),
            Value::Arr(
                duplicate_hosts
                    .into_iter()
                    .map(Value::Str)
                    .collect::<Vec<Value>>(),
            ),
        ),
        (
            "undated_hosts".to_owned(),
            Value::Arr(
                undated_hosts
                    .into_iter()
                    .map(Value::Str)
                    .collect::<Vec<Value>>(),
            ),
        ),
        (
            "supplied_evidence".to_owned(),
            Value::Arr(supplied_evidence),
        ),
        ("reason".to_owned(), Value::Str(reason)),
        (
            "scope".to_owned(),
            Value::Str("caller-supplied fixture admissibility; no host was run".to_owned()),
        ),
        ("behavior_verified".to_owned(), Value::Bool(false)),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                ("counts_reconcile".to_owned(), Value::Bool(counts_reconcile)),
                (
                    "at_least_three_distinct_hosts".to_owned(),
                    Value::Bool(host_count >= MIN_DISTINCT_HOSTS),
                ),
                (
                    "no_duplicate_hosts".to_owned(),
                    Value::Bool(no_duplicate_hosts),
                ),
                (
                    "all_evidence_dated".to_owned(),
                    Value::Bool(all_evidence_dated),
                ),
            ]),
        ),
    ])
}

/// Parse the fixtures carried by a run input.
///
/// Accepts an object with a `fixtures` array or a bare array. Each entry is an
/// object with `host`, `evidence_date` and `result` fields, or a three-element
/// `[host, evidence_date, result]` array. A missing or empty date is kept as an
/// empty string so the checker can report it as a named undated refusal; a
/// missing or empty host or result is a malformed input error.
fn parse_fixtures(input: &Value) -> Result<Vec<Fixture>> {
    let entries = match input {
        Value::Arr(items) => items,
        Value::Obj(fields) => match fields.iter().find(|(key, _)| key == "fixtures") {
            Some((_, Value::Arr(items))) => items,
            _ => return Err(Error::new("input object must carry a \"fixtures\" array")),
        },
        _ => {
            return Err(Error::new(
                "input must be an object with a \"fixtures\" array or an \
                 array of fixtures",
            ));
        }
    };

    let mut fixtures = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let fixture = match entry {
            Value::Obj(_) => {
                let host = entry.get("host").and_then(Value::as_str);
                let evidence_date = entry
                    .get("evidence_date")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let result = entry.get("result").and_then(Value::as_str);
                match (host, result) {
                    (Some(host), Some(result)) if !host.is_empty() && !result.is_empty() => {
                        Fixture {
                            host: host.to_owned(),
                            evidence_date: evidence_date.to_owned(),
                            result: result.to_owned(),
                        }
                    }
                    _ => {
                        return Err(Error::new(format!(
                            "fixtures[{index}] must carry a non-empty host \
                             identifier and result"
                        )));
                    }
                }
            }
            Value::Arr(parts) if parts.len() == 3 => match (&parts[0], &parts[1], &parts[2]) {
                (Value::Str(host), date, Value::Str(result))
                    if !host.is_empty() && !result.is_empty() =>
                {
                    Fixture {
                        host: host.clone(),
                        evidence_date: date.as_str().unwrap_or("").to_owned(),
                        result: result.clone(),
                    }
                }
                _ => {
                    return Err(Error::new(format!(
                        "fixtures[{index}] must be a [host, evidence_date, \
                         result] triple of strings"
                    )));
                }
            },
            _ => {
                return Err(Error::new(format!(
                    "fixtures[{index}] must be an object or a \
                     [host, evidence_date, result] triple"
                )));
            }
        };
        fixtures.push(fixture);
    }
    Ok(fixtures)
}

/// Check the fixtures carried by `input` and return the gate receipt.
///
/// A malformed input is an error rather than a receipt that could be read as a
/// pass. See [`check`] for the receipt shape.
pub fn run(input: &Value) -> Result<Value> {
    let fixtures = parse_fixtures(input)?;
    Ok(check(&fixtures))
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
