//! Wave-6 F152 — blast-radius kernel v2 as a bounded, evidence-gated core.
//!
//! This is a reverse-reachability model over caller-supplied typed edges. It
//! reads no repository, index, or database; every edge arrives as JSON with an
//! id, a source, a target, a kind, and an evidence string. An edge is usable
//! only when it is typed (`calls`, `imports`, or `references` count as exact;
//! `mentions` counts as a name-only hop) **and** carries non-empty evidence.
//! An untyped or unevidenced edge is refused by id and is never traversed.
//!
//! Every reported path names the witnesses (edge ids) that produced it, and
//! its class is the weakest hop on the path. No edge is invented: every
//! witness resolves to an input edge. An answer with no usable path says so
//! rather than fabricating a dependency. This is the decision seam a witness
//! and precision fixture can drive offline; it does not claim a language
//! server was consulted.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Schema tag on every answer this module emits.
pub const SCHEMA: &str = "mn-blast-radius-v2/1";

/// Edge kinds that count as a fully resolved hop.
pub const RESOLVED_KINDS: [&str; 3] = ["calls", "imports", "references"];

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

/// A small JSON-shaped value so an answer can be rendered without a crate.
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
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        if let Value::Obj(fields) = self {
            fields.iter().find(|(name, _)| name == key).map(|(_, v)| v)
        } else {
            None
        }
    }

    /// Borrow the string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        if let Value::Str(text) = self {
            Some(text)
        } else {
            None
        }
    }

    /// Borrow the items of an array value.
    pub fn as_arr(&self) -> Option<&[Value]> {
        if let Value::Arr(items) = self {
            Some(items)
        } else {
            None
        }
    }

    /// Render this value as compact, canonical JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

struct Edge {
    id: String,
    source: String,
    target: String,
    kind: String,
    evidence: String,
}

fn required(value: &Value, key: &str, what: &str) -> Result<String> {
    let text = value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(format!("{what} must carry a non-empty \"{key}\"")))?;
    if text.is_empty() {
        return Err(Error::new(format!(
            "{what} must carry a non-empty \"{key}\""
        )));
    }
    Ok(text.to_owned())
}

fn weaker(a: &str, b: &str) -> &'static str {
    if a == "likely" || b == "likely" {
        "likely"
    } else {
        "exact"
    }
}

/// Answer a reverse-reachability question with witnesses or a named refusal.
///
/// `target` is the changed node; each edge is read in input order. A path is
/// reported only through evidenced, typed edges, and carries the exact edge
/// ids that witnessed each hop.
pub fn run(input: &Value) -> Result<Value> {
    let target = required(input, "target", "input")?;
    let depth = match input.get("depth") {
        Some(Value::Num(n)) => *n as usize,
        _ => 1,
    };
    let raw = input
        .get("edges")
        .and_then(Value::as_arr)
        .ok_or_else(|| Error::new("input must carry an \"edges\" array"))?;

    let mut edges = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let what = format!("edges[{index}]");
        edges.push(Edge {
            id: required(item, "id", &what)?,
            source: required(item, "source", &what)?,
            target: required(item, "target", &what)?,
            kind: item
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            evidence: item
                .get("evidence")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        });
    }

    let mut refused: Vec<Value> = Vec::new();
    let mut usable: Vec<(&Edge, &'static str)> = Vec::new();
    for edge in &edges {
        if edge.evidence.is_empty() {
            refused.push(Value::Obj(vec![
                ("id".to_owned(), Value::Str(edge.id.clone())),
                ("reason".to_owned(), Value::Str("no_evidence".to_owned())),
            ]));
        } else if edge.kind == "mentions" {
            usable.push((edge, "likely"));
        } else if RESOLVED_KINDS.contains(&edge.kind.as_str()) {
            usable.push((edge, "exact"));
        } else {
            refused.push(Value::Obj(vec![
                ("id".to_owned(), Value::Str(edge.id.clone())),
                ("reason".to_owned(), Value::Str("unknown_kind".to_owned())),
            ]));
        }
    }

    // node -> (class so far, witness edge ids). The target starts exact with
    // an empty witness; a node is admitted once, on its shortest path.
    let mut reached: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    reached.insert(target.clone(), ("exact".to_owned(), Vec::new()));
    let mut frontier: Vec<String> = vec![target.clone()];

    for _ in 0..depth {
        let mut next: Vec<String> = Vec::new();
        for node in &frontier {
            let (node_class, node_witness) = reached.get(node).cloned().unwrap_or_default();
            for (edge, hop_class) in &usable {
                if edge.target != *node || reached.contains_key(&edge.source) {
                    continue;
                }
                let mut witness = node_witness.clone();
                witness.push(edge.id.clone());
                reached.insert(
                    edge.source.clone(),
                    (weaker(&node_class, hop_class).to_owned(), witness),
                );
                next.push(edge.source.clone());
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    reached.remove(&target);

    let mut paths = Vec::new();
    let mut precision = "exact";
    for (node, (class, witness)) in &reached {
        if class == "likely" {
            precision = "likely";
        }
        let depth_of_path = witness.len() as u64;
        paths.push(Value::Obj(vec![
            ("node".to_owned(), Value::Str(node.clone())),
            ("class".to_owned(), Value::Str(class.clone())),
            ("depth".to_owned(), Value::Num(depth_of_path)),
            (
                "witness".to_owned(),
                Value::Arr(witness.iter().cloned().map(Value::Str).collect()),
            ),
        ]));
    }
    if reached.is_empty() {
        precision = "none";
    }

    let all_ids: BTreeSet<&str> = edges.iter().map(|e| e.id.as_str()).collect();
    let any_fabricated =
        paths
            .iter()
            .any(|path| match path.get("witness").and_then(Value::as_arr) {
                Some(w) => w
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|id| !all_ids.contains(id)),
                None => true,
            });
    let status = if edges.is_empty() {
        "empty"
    } else {
        "resolved"
    };
    let refused_count = refused.len();

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("target".to_owned(), Value::Str(target)),
        ("precision".to_owned(), Value::Str(precision.to_owned())),
        ("paths".to_owned(), Value::Arr(paths)),
        ("refused".to_owned(), Value::Arr(refused)),
        (
            "counts".to_owned(),
            Value::Obj(vec![
                ("total".to_owned(), Value::Num(edges.len() as u64)),
                ("usable".to_owned(), Value::Num(usable.len() as u64)),
                ("reached".to_owned(), Value::Num(reached.len() as u64)),
            ]),
        ),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                (
                    "counts_reconcile".to_owned(),
                    Value::Bool(usable.len() + refused_count == edges.len()),
                ),
                (
                    "no_fabricated_edges".to_owned(),
                    Value::Bool(!any_fabricated),
                ),
            ]),
        ),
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
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
