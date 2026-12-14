//! Wave-6 F11 — self-healing graph: remove fabricated placeholder edges.
//!
//! A healer must never make a graph *more* certain than the evidence allows.
//! This module is the single, pure, std-only source of truth for the one safe
//! operation the F11 healer performs on an edge set: it **removes** edges that
//! carry no evidence behind them and keeps every real edge exactly as it was
//! handed in.
//!
//! # The edge triple
//!
//! An edge is `(source, target, tier)`. `source` and `target` are symbol names;
//! `tier` is the provenance stamp of the extractor that actually ran (for
//! example `exact`, `tree-sitter`, `lexical`, `likely`). The third field is
//! evidence, not a suggestion. An edge stamped `placeholder` was fabricated by
//! a neighbour builder — a `calls` edge to the next declaration in a file with
//! no call site in the source bytes. An edge stamped `llm-suggestion` was
//! proposed by a model. Neither is an edge.
//!
//! # The two things healing must never do
//!
//! * **Never tier-upgrade.** [`heal`] never rewrites the `tier` string. A lower
//!   tier stays lower; a stamp is never raised because healing ran. An upgrade
//!   needs the stronger extractor to actually run and be labelled as such.
//! * **Never invent an LLM edge.** [`heal`] only ever returns a subset of its
//!   input. It cannot create a triple that was not handed to it, and it drops
//!   model-suggested rows instead of promoting them to real edges.
//!
//! Because healing is a filter, both properties hold by construction. [`run`]
//! measures them again in its receipt rather than merely asserting them in
//! prose, and fails closed if a healed edge was not in the input.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own; the crate wires it in with `pub mod self_healing_graph;` in
//! `src/_all_new_modules.rs`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-self-healing-graph/1";

/// Edge labels that carry real evidence and may be kept unchanged.
pub const REAL_TIERS: &[&str] = &[
    "exact",
    "resolved",
    "tree-sitter",
    "lsp",
    "scip",
    "lexical",
    "likely",
    "candidate",
];

/// Label of a fabricated placeholder edge. Removed by [`heal`].
pub const PLACEHOLDER: &str = "placeholder";

/// Label of a model-proposed row. Removed by [`heal`], never authored as an edge.
pub const LLM_SUGGESTION: &str = "llm-suggestion";

/// One edge: `(source, target, tier)`.
pub type Edge = (String, String, String);

/// Whether `tier` is a real evidence tier that healing may keep.
///
/// Matching ignores surrounding whitespace and case so a stray `Placeholder`
/// is still recognised as a placeholder; the original spelling is never
/// rewritten in the output, so this is classification, not tier-editing.
pub fn is_real_tier(tier: &str) -> bool {
    let tier = tier.trim();
    REAL_TIERS
        .iter()
        .any(|real| tier.eq_ignore_ascii_case(real))
}

/// Whether `tier` marks a fabricated placeholder edge.
pub fn is_placeholder(tier: &str) -> bool {
    tier.trim().eq_ignore_ascii_case(PLACEHOLDER)
}

/// Whether `tier` marks a model-suggested row, which is never an edge.
pub fn is_llm_suggestion(tier: &str) -> bool {
    let tier = tier.trim();
    tier.eq_ignore_ascii_case(LLM_SUGGESTION) || tier.eq_ignore_ascii_case("llm")
}

/// Whether an edge with this tier survives healing.
///
/// A row survives only when it names a real evidence tier and is neither a
/// fabricated placeholder nor a model suggestion.
pub fn is_kept(tier: &str) -> bool {
    is_real_tier(tier) && !is_placeholder(tier) && !is_llm_suggestion(tier)
}

/// Heal `edges` by dropping fabricated placeholders and model suggestions.
///
/// The result is a subsequence of `edges`: every row returned is the exact
/// triple that was handed in, in the same order. No tier is rewritten (no
/// upgrade) and no triple is created (no invented or LLM-authored edge).
pub fn heal(edges: &[(String, String, String)]) -> Vec<(String, String, String)> {
    edges
        .iter()
        .filter(|(_, _, tier)| is_kept(tier))
        .cloned()
        .collect()
}

/// Error returned when the input cannot be healed safely.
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

/// A small JSON-shaped value so a heal receipt can be rendered without a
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
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }

    /// Look up a key in an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The wrapped string, when this is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The wrapped number, when this is a number.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// The wrapped items, when this is an array.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }
}

/// CLI-shaped entry point: read `edges`, heal them, and return a receipt.
///
/// `args` is an object with an `edges` array; each element is a three-string
/// array `[source, target, tier]`. A missing key, a non-array, a row that is
/// not exactly three strings, or a heal that produced a triple it was not
/// given are all errors — malformed input never becomes a clean-looking empty
/// receipt, and healing can never quietly upgrade a tier or author an edge.
pub fn run(args: &Value) -> Result<Value> {
    let raw = args
        .get("edges")
        .ok_or_else(|| Error::new("missing 'edges' array"))?;
    let edges = parse_edges(raw)?;
    let healed = heal(&edges);

    // Measure the two guarantees. Both counts and the flag must stay at their
    // no-change values or the whole receipt is refused.
    let offered: BTreeSet<&Edge> = edges.iter().collect();
    let mut invented = 0u64;
    let mut llm_edges_authored = 0u64;
    let mut tier_upgraded = false;
    for edge in &healed {
        if !offered.contains(edge) {
            invented += 1;
            // A triple absent from the input can only arise by changing one of
            // its fields; a changed tier is exactly the upgrade we forbid.
            tier_upgraded = true;
        }
        if is_llm_suggestion(&edge.2) {
            llm_edges_authored += 1;
        }
    }
    if invented > 0 || llm_edges_authored > 0 || tier_upgraded {
        return Err(Error::new("heal produced an edge it was not given"));
    }

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("offered".to_owned(), Value::Num(edges.len() as u64)),
        ("kept".to_owned(), Value::Num(healed.len() as u64)),
        (
            "removed".to_owned(),
            Value::Num((edges.len() - healed.len()) as u64),
        ),
        (
            "edges".to_owned(),
            Value::Arr(healed.iter().map(edge_to_value).collect()),
        ),
        ("tier_upgraded".to_owned(), Value::Bool(tier_upgraded)),
        (
            "llm_edges_authored".to_owned(),
            Value::Num(llm_edges_authored),
        ),
        ("invented".to_owned(), Value::Num(invented)),
    ]))
}

/// Read an `edges` array into triples, refusing anything but three strings.
fn parse_edges(value: &Value) -> Result<Vec<Edge>> {
    let items = value
        .as_array()
        .ok_or_else(|| Error::new("'edges' must be an array of [source, target, tier] rows"))?;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let cells = item.as_array().ok_or_else(|| {
            Error::new(format!(
                "edge {index} must be a [source, target, tier] array"
            ))
        })?;
        if cells.len() != 3 {
            return Err(Error::new(format!(
                "edge {index} has {} fields; expected source, target and tier",
                cells.len()
            )));
        }
        let mut parts = cells.iter().map(|cell| {
            cell.as_str()
                .map(str::to_owned)
                .ok_or_else(|| Error::new(format!("edge {index} has a non-string field")))
        });
        let source = parts.next().expect("three fields were checked")?;
        let target = parts.next().expect("three fields were checked")?;
        let tier = parts.next().expect("three fields were checked")?;
        out.push((source, target, tier));
    }
    Ok(out)
}

/// Render a triple the same way it was read.
fn edge_to_value(edge: &Edge) -> Value {
    Value::Arr(vec![
        Value::Str(edge.0.clone()),
        Value::Str(edge.1.clone()),
        Value::Str(edge.2.clone()),
    ])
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
