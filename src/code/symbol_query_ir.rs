//! Wave-6 F105 — symbol-query IR: one query shape for every legacy verb.
//!
//! The `kg` verbs (`def`, `refs`, `callers`, `callees`, `impact`,
//! `tests-for`, `explore`) each grew a spelling of their own. This module is
//! the parity layer between them: a [`Query`] is just a `kind` and a `term`,
//! [`apply`] renders its canonical form, and [`run_query`] answers it
//! against a parity-fixture index of `(kind, term, precision_label)` rows.
//! Legacy spellings canonicalize onto one kind (`def` and `definitions`
//! are the same query), so a fixture captured from a legacy verb and a
//! fixture written against the IR compare equal.
//!
//! # Precision labels are uniform, or they are drift
//!
//! Every query through this IR declares the lexical precision floor — the
//! tier the current verbs honestly claim, because their edges are name
//! matches. That declaration is [`Query::declared_precision`]. A fixture
//! row whose label differs from it is *drift*: it is reported in the
//! receipt's `drift` array with its label kept verbatim, it is never
//! counted as a hit, and it is never silently relabelled to the declared
//! precision. The receipt's `uniform` flag is true only when no matched
//! row drifted.
//!
//! # Unknown kinds are honest
//!
//! A kind outside the supported set is refused by name. [`run_query`]
//! reports it as an `unknown_kind` receipt with no results rather than
//! guessing a mapping, and the JSON-shaped [`run`] entry point returns an
//! error naming the kind and the supported set.
//!
//! std-only so it can be compiled and tested on its own; the crate wires
//! it in with `pub mod symbol_query_ir;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-symbol-query-ir/1";

/// The precision every query through this IR declares: the lexical floor
/// the legacy verbs honestly claim, because their edges are name matches.
pub const DECLARED_PRECISION: &str = "lexical";

/// Canonical kinds, in the order receipts list them as supported.
pub const SUPPORTED_KINDS: [&str; 7] = [
    "definitions",
    "references",
    "callers",
    "callees",
    "impact",
    "tests_for",
    "explore",
];

/// Constituent kinds the composite `explore` kind expands to, in the order
/// the legacy bundle answers them.
const EXPLORE_KINDS: [&str; 4] = ["definitions", "references", "callers", "callees"];

/// One symbol query: the question asked (`kind`) and what it is about
/// (`term`). Legacy verb spellings are accepted for `kind` and
/// canonicalized by [`canonical_kind`]; `term` is matched exactly, after
/// trimming surrounding whitespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// The question: a legacy verb spelling (`def`, `refs`, ...) or a
    /// canonical kind (`definitions`, `references`, ...).
    pub kind: String,
    /// The symbol the question is about, matched case-sensitively.
    pub term: String,
}

impl Query {
    /// Build a query from a kind and a term, stored verbatim. Every
    /// function in this module normalizes on read, so a hand-built query
    /// and a constructed one behave the same.
    pub fn new(kind: impl Into<String>, term: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            term: term.into(),
        }
    }

    /// The precision this query declares. One IR, one floor: `lexical`.
    pub fn declared_precision(&self) -> &'static str {
        DECLARED_PRECISION
    }

    /// The canonical form of this query. See [`apply`].
    pub fn canonical(&self) -> String {
        apply(self)
    }
}

/// Map a kind spelling onto its canonical kind, accepting the legacy verb
/// spellings alongside the canonical ones. Surrounding whitespace and
/// letter case are ignored. Returns `None` for an unknown kind; callers
/// refuse it by name instead of guessing.
pub fn canonical_kind(kind: &str) -> Option<&'static str> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "definitions" | "definition" | "def" => Some("definitions"),
        "references" | "reference" | "refs" | "ref" => Some("references"),
        "callers" | "caller" => Some("callers"),
        "callees" | "callee" => Some("callees"),
        "impact" => Some("impact"),
        "tests_for" | "tests-for" | "tests" => Some("tests_for"),
        "explore" => Some("explore"),
        _ => None,
    }
}

/// The canonical form of a query: `<canonical-kind>:<term>`.
///
/// Trimming and case-folding of the kind and trimming of the term are the
/// only normalizations, so every legacy spelling of one question renders
/// identically (`apply` on `def`, `DEF ` and `definitions` queries for
/// `run` all produce `definitions:run`). An unknown kind is preserved
/// (trimmed, lower-cased) rather than mapped onto a known one, so the
/// canonical form of an unknown query stays visibly unknown.
pub fn apply(q: &Query) -> String {
    let kind = match canonical_kind(&q.kind) {
        Some(canonical) => canonical.to_owned(),
        None => q.kind.trim().to_ascii_lowercase(),
    };
    format!("{}:{}", kind, q.term.trim())
}

/// Kinds a canonical query kind matches in the index. `explore` is the
/// one composite: it matches its four constituent kinds. Every other kind
/// matches only itself.
fn matched_kinds(canonical: &str) -> Vec<&'static str> {
    if canonical == "explore" {
        EXPLORE_KINDS.to_vec()
    } else {
        SUPPORTED_KINDS
            .into_iter()
            .filter(|kind| *kind == canonical)
            .collect()
    }
}

/// Normalize a precision label for comparison only: trimmed, lower-cased,
/// underscores folded to hyphens (`tree_sitter` is the `tree-sitter`
/// tier). The label stored in a receipt is always the row's own, verbatim.
fn normalize_label(label: &str) -> String {
    label.trim().to_ascii_lowercase().replace('_', "-")
}

/// Answer `q` against a parity-fixture `index` of
/// `(kind, term, precision_label)` rows, preserving index order.
///
/// A row matches when its kind canonicalizes to a kind this query matches
/// (see [`matched_kinds`]) and its term equals the query term after
/// trimming. Matched rows labelled with the query's declared precision
/// ([`DECLARED_PRECISION`]) become `results`, each carrying its own label.
/// Matched rows labelled differently become `drift`, with the label kept
/// verbatim and the declared precision named beside it — drifted rows are
/// neither hits nor relabelled. Rows whose kind is unknown never match.
///
/// An unknown query kind yields an `unknown_kind` receipt: no results, the
/// supported kinds listed, `uniform: false`. An empty term yields an
/// `empty_term` receipt the same way.
pub fn run_query(q: &Query, index: &[(String, String, String)]) -> Value {
    let term = q.term.trim().to_owned();
    let declared = q.declared_precision();
    let canonical = canonical_kind(&q.kind);

    let (status, error) = match canonical {
        None => (
            "unknown_kind",
            Some(format!(
                "unknown kind '{}'",
                q.kind.trim().to_ascii_lowercase()
            )),
        ),
        Some(_) if term.is_empty() => ("empty_term", Some("empty term".to_owned())),
        Some(_) => ("ok", None),
    };

    let mut results = Vec::new();
    let mut drift = Vec::new();
    if status == "ok" {
        let wanted = matched_kinds(canonical.expect("status ok implies a known kind"));
        for (row_kind, row_term, row_label) in index {
            let Some(row_canonical) = canonical_kind(row_kind) else {
                continue;
            };
            if !wanted.contains(&row_canonical) || row_term.trim() != term {
                continue;
            }
            let label = row_label.trim().to_owned();
            if normalize_label(&label) == declared {
                results.push(Value::Obj(vec![
                    field("kind", Value::Str(row_canonical.to_owned())),
                    field("term", Value::Str(term.clone())),
                    field("precision", Value::Str(label)),
                ]));
            } else {
                drift.push(Value::Obj(vec![
                    field("kind", Value::Str(row_canonical.to_owned())),
                    field("term", Value::Str(term.clone())),
                    field("precision", Value::Str(label)),
                    field("declared_precision", Value::Str(declared.to_owned())),
                    field(
                        "reason",
                        Value::Str("precision_label_differs_from_declared".to_owned()),
                    ),
                ]));
            }
        }
    }

    let matched = (results.len() + drift.len()) as u64;
    let uniform = status == "ok" && drift.is_empty();
    let mut receipt = vec![
        field("schema", Value::Str(SCHEMA.to_owned())),
        field("status", Value::Str(status.to_owned())),
        field("canonical", Value::Str(apply(q))),
        field(
            "kind",
            Value::Str(
                canonical
                    .map(str::to_owned)
                    .unwrap_or_else(|| q.kind.trim().to_ascii_lowercase()),
            ),
        ),
        field("term", Value::Str(term)),
        field("precision", Value::Str(declared.to_owned())),
        field("declared_precision", Value::Str(declared.to_owned())),
        field("uniform", Value::Bool(uniform)),
        field("matched", Value::Num(matched)),
        field("result_count", Value::Num(results.len() as u64)),
        field("drift_count", Value::Num(drift.len() as u64)),
        field(
            "supported_kinds",
            Value::Arr(
                SUPPORTED_KINDS
                    .into_iter()
                    .map(|kind| Value::Str(kind.to_owned()))
                    .collect(),
            ),
        ),
        field("results", Value::Arr(results)),
        field("drift", Value::Arr(drift)),
    ];
    if let Some(error) = error {
        receipt.push(field("error", Value::Str(error)));
    }
    Value::Obj(receipt)
}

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
    /// Read an object field by name, if this value is an object holding it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Read the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Read the number of a [`Value::Num`].
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Borrow the items of a [`Value::Arr`].
    pub fn as_array(&self) -> Option<&[Value]> {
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

fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// Error returned when a query cannot be produced safely.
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

/// JSON-shaped entry point: read `kind` and `term` strings, plus an
/// optional `index` array of `[kind, term, precision]` triples (or
/// objects with those fields), and return the [`run_query`] receipt.
///
/// Fails closed: a missing or non-string `kind`/`term`, an empty term, a
/// malformed index row, or an unknown kind is an error naming the problem
/// (an unknown kind names the supported set). Unlike [`run_query`], which
/// reports an unknown kind inside its receipt for parity fixtures, this
/// entry point refuses it, so a caller can never mistake a refused query
/// for an empty answer.
pub fn run(args: &Value) -> Result<Value> {
    let kind = args
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("run needs a 'kind' string"))?;
    let term = args
        .get("term")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("run needs a 'term' string"))?;
    if term.trim().is_empty() {
        return Err(Error::new("run needs a non-empty 'term'"));
    }
    if canonical_kind(kind).is_none() {
        return Err(Error::new(format!(
            "unknown kind '{}' (supported: {})",
            kind.trim().to_ascii_lowercase(),
            SUPPORTED_KINDS.join(", ")
        )));
    }

    let mut index: Vec<(String, String, String)> = Vec::new();
    if let Some(raw_index) = args.get("index") {
        let rows = raw_index
            .as_array()
            .ok_or_else(|| Error::new("'index' must be an array of triples"))?;
        for (position, row) in rows.iter().enumerate() {
            index.push(parse_row(row).ok_or_else(|| {
                Error::new(format!(
                    "index row {position} must be a [kind, term, precision] triple of strings"
                ))
            })?);
        }
    }

    Ok(run_query(
        &Query {
            kind: kind.to_owned(),
            term: term.to_owned(),
        },
        &index,
    ))
}

fn parse_row(row: &Value) -> Option<(String, String, String)> {
    match row {
        Value::Arr(items) if items.len() == 3 => Some((
            items[0].as_str()?.to_owned(),
            items[1].as_str()?.to_owned(),
            items[2].as_str()?.to_owned(),
        )),
        Value::Obj(_) => Some((
            row.get("kind")?.as_str()?.to_owned(),
            row.get("term")?.as_str()?.to_owned(),
            row.get("precision")?.as_str()?.to_owned(),
        )),
        _ => None,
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
