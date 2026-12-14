//! Wave-6 F97 — local wiki citation gate: a page enters the wiki only when
//! every citation resolves to a committed file.
//!
//! The gate spot-checks citations rather than trusting a flag. For each page,
//! each cited path is looked up in the caller-supplied `committed_files` set.
//! A page with no citations is held back, and a page with any citation that
//! does not resolve to a committed file is held back naming those citations.
//! Only a page whose citations all resolve is accepted.
//!
//! Every input page leaves exactly one receipt, in input order, so a reader
//! can audit the decision for any page. The receipt carries reconciling
//! counts and an invariant block; `counts_reconcile` is true only when
//! accepted + held equals the total and the receipt count matches it.
//!
//! The module is std-only and I/O-free: it reads no repository, it is handed
//! the committed-file set. The crate can wire it in with
//! `pub mod wiki_citation_gate;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-wiki-citation-gate/1";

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

/// One candidate wiki page and the citations it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Page {
    path: String,
    citations: Vec<String>,
}

fn string_array(value: &Value, what: &str) -> Result<Vec<String>> {
    let items = value
        .as_arr()
        .ok_or_else(|| Error::new(format!("{what} must be an array of strings")))?;
    let mut result = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        match item.as_str() {
            Some(text) if !text.is_empty() => result.push(text.to_owned()),
            _ => {
                return Err(Error::new(format!(
                    "{what}[{index}] must be a non-empty string"
                )));
            }
        }
    }
    Ok(result)
}

fn parse_pages(input: &Value) -> Result<Vec<Page>> {
    let raw = input
        .get("pages")
        .and_then(Value::as_arr)
        .ok_or_else(|| Error::new("input must carry a \"pages\" array"))?;
    let mut pages = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let what = format!("pages[{index}]");
        let path = match item.get("path").and_then(Value::as_str) {
            Some(path) if !path.is_empty() => path.to_owned(),
            _ => {
                return Err(Error::new(format!(
                    "{what} must carry a non-empty \"path\""
                )));
            }
        };
        let citations = string_array(
            item.get("citations")
                .ok_or_else(|| Error::new(format!("{what} must carry a \"citations\" array")))?,
            &format!("{what}.citations"),
        )?;
        if pages.iter().any(|seen: &Page| seen.path == path) {
            return Err(Error::new(format!("duplicate page path: {path}")));
        }
        pages.push(Page { path, citations });
    }
    Ok(pages)
}

/// Spot-check `pages` against the set of committed files and return the gate
/// receipt.
///
/// A page is accepted only when it has at least one citation and every cited
/// path is in `committed_files`. Held pages name their reason (`no_citations`
/// or `citation_not_committed`) and any citation that failed to resolve.
pub fn run(input: &Value) -> Result<Value> {
    let pages = parse_pages(input)?;
    let committed = string_array(
        input
            .get("committed_files")
            .ok_or_else(|| Error::new("input must carry a \"committed_files\" array"))?,
        "committed_files",
    )?;

    let mut accepted: Vec<Value> = Vec::new();
    let mut held: Vec<Value> = Vec::new();
    let mut receipts: Vec<Value> = Vec::with_capacity(pages.len());

    for page in &pages {
        let mut missing: Vec<String> = Vec::new();
        for citation in &page.citations {
            if !committed.contains(citation) && !missing.contains(citation) {
                missing.push(citation.clone());
            }
        }
        let (decision, reason) = if page.citations.is_empty() {
            ("held", "no_citations")
        } else if !missing.is_empty() {
            ("held", "citation_not_committed")
        } else {
            ("accepted", "all_citations_committed")
        };
        let page_value = Value::Obj(vec![
            ("path".to_owned(), Value::Str(page.path.clone())),
            (
                "citations".to_owned(),
                Value::Num(page.citations.len() as u64),
            ),
            (
                "missing_citations".to_owned(),
                Value::Arr(
                    missing
                        .iter()
                        .cloned()
                        .map(Value::Str)
                        .collect::<Vec<Value>>(),
                ),
            ),
        ]);
        if decision == "accepted" {
            accepted.push(page_value);
        } else {
            held.push(page_value);
        }
        receipts.push(Value::Obj(vec![
            ("path".to_owned(), Value::Str(page.path.clone())),
            ("decision".to_owned(), Value::Str(decision.to_owned())),
            ("reason".to_owned(), Value::Str(reason.to_owned())),
        ]));
    }

    let total = pages.len() as u64;
    let accepted_count = accepted.len() as u64;
    let held_count = held.len() as u64;
    let status = if pages.is_empty() {
        "empty"
    } else if held_count == 0 {
        "accepted"
    } else {
        "held"
    };
    let reason = match status {
        "empty" => "no pages supplied; no wiki decision can be claimed",
        "accepted" => "every page carries citations that resolve to committed files",
        _ => "at least one page was held back by the citation check",
    };
    let counts_reconcile = accepted_count + held_count == total && receipts.len() as u64 == total;
    let accepted_are_cited = pages
        .iter()
        .filter(|page| !page.citations.is_empty())
        .all(|page| {
            page.citations
                .iter()
                .all(|citation| committed.contains(citation))
        });

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("accepted".to_owned(), Value::Arr(accepted)),
        ("held".to_owned(), Value::Arr(held)),
        ("receipts".to_owned(), Value::Arr(receipts)),
        (
            "counts".to_owned(),
            Value::Obj(vec![
                ("total".to_owned(), Value::Num(total)),
                ("accepted".to_owned(), Value::Num(accepted_count)),
                ("held".to_owned(), Value::Num(held_count)),
            ]),
        ),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                (
                    "accepted_are_cited".to_owned(),
                    Value::Bool(accepted_are_cited),
                ),
                ("counts_reconcile".to_owned(), Value::Bool(counts_reconcile)),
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
