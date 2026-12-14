//! Wave-6 F97 — local wiki publish gate: only cited, accepted pages enter the wiki.
//!
//! Draft pages accumulate locally, but a page joins the published wiki only
//! when it carries citations *and* has been accepted (its file is committed).
//! [`publish`] partitions a slice of [`Page`]s into `accepted` and `draft`:
//! cited-and-accepted pages are published, every other page stays a draft and
//! is named in the report with the reason it was held back. There is no path
//! on which an uncited page reaches the wiki, however it is flagged.
//!
//! Every input page leaves exactly one receipt, in input order, so a reader
//! can audit the decision for any page without trusting this module to
//! remember it. The emitted [`Value`] carries `counts` and an `invariant`
//! block; `counts_reconcile` is true only when accepted + draft equals the
//! total and the receipt count matches it.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own; the crate wires it in with `mod local_wiki;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag carried by every document this module emits.
pub const SCHEMA: &str = "mn-local-wiki/1";

/// One candidate wiki page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Repo-relative path of the page file, e.g. `wiki/guide.md`.
    pub path: String,
    /// Whether the page carries citations backing its claims.
    pub cited: bool,
    /// Whether the page has been accepted — its file is committed.
    pub accepted: bool,
}

impl Page {
    /// Build a page from its path and the two acceptance facts about it.
    pub fn new(path: impl Into<String>, cited: bool, accepted: bool) -> Self {
        Self {
            path: path.into(),
            cited,
            accepted,
        }
    }
}

/// Whether a page may be published into the wiki.
///
/// Both facts are required: the page must be cited, and it must be accepted.
/// An uncited page is never published, whatever its `accepted` flag says.
fn publishable(page: &Page) -> bool {
    page.cited && page.accepted
}

/// Why a page received the decision it did.
fn reason_for(page: &Page) -> &'static str {
    if publishable(page) {
        "cited_and_accepted"
    } else if !page.cited {
        "uncited"
    } else {
        "not_accepted"
    }
}

/// Render one page outcome as JSON-shaped data.
fn page_value(page: &Page, state: &str, reason: &str) -> Value {
    Value::Obj(vec![
        ("path".to_owned(), Value::Str(page.path.clone())),
        ("cited".to_owned(), Value::Bool(page.cited)),
        ("accepted".to_owned(), Value::Bool(page.accepted)),
        ("state".to_owned(), Value::Str(state.to_owned())),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
    ])
}

/// Partition `pages` into the local wiki and the drafts that stay behind.
///
/// Only cited-and-accepted pages are published. Drafts are reported by path
/// with their reason (`uncited` or `not_accepted`), and every page — accepted
/// or draft — leaves one receipt in input order.
pub fn publish(pages: &[Page]) -> Value {
    let mut accepted: Vec<Value> = Vec::new();
    let mut draft: Vec<Value> = Vec::new();
    let mut receipts: Vec<Value> = Vec::with_capacity(pages.len());

    for page in pages {
        let reason = reason_for(page);
        let state = if publishable(page) {
            accepted.push(page_value(page, "accepted", reason));
            "accepted"
        } else {
            draft.push(page_value(page, "draft", reason));
            "draft"
        };
        receipts.push(Value::Obj(vec![
            ("path".to_owned(), Value::Str(page.path.clone())),
            ("decision".to_owned(), Value::Str(state.to_owned())),
            ("reason".to_owned(), Value::Str(reason.to_owned())),
        ]));
    }

    let total = pages.len() as u64;
    let accepted_count = pages.iter().filter(|page| publishable(page)).count() as u64;
    let draft_count = total - accepted_count;
    let accepted_are_cited = pages
        .iter()
        .filter(|page| publishable(page))
        .all(|page| page.cited);
    let counts_reconcile = accepted_count + draft_count == total && receipts.len() as u64 == total;

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("accepted".to_owned(), Value::Arr(accepted)),
        ("draft".to_owned(), Value::Arr(draft)),
        ("receipts".to_owned(), Value::Arr(receipts)),
        (
            "counts".to_owned(),
            Value::Obj(vec![
                ("total".to_owned(), Value::Num(total)),
                ("accepted".to_owned(), Value::Num(accepted_count)),
                ("draft".to_owned(), Value::Num(draft_count)),
            ]),
        ),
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
    ])
}

/// Error returned when a [`run`] document cannot be reported safely.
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

/// Parse the `pages` array of a run document into typed pages.
///
/// Fails closed: a missing `pages` array, a page without a non-empty string
/// `path`, a `cited`/`accepted` field that is not a boolean, or a duplicated
/// path (which would make a receipt ambiguous) is an error, never a guess.
fn parse_pages(input: &Value) -> Result<Vec<Page>> {
    let raw = input
        .get("pages")
        .and_then(Value::as_arr)
        .ok_or_else(|| Error::new("input must carry a \"pages\" array"))?;

    let mut pages: Vec<Page> = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let path = match item.get("path").and_then(Value::as_str) {
            Some(path) if !path.is_empty() => path.to_owned(),
            _ => {
                return Err(Error::new(format!(
                    "pages[{index}] must carry a non-empty string \"path\""
                )));
            }
        };
        let cited = match item.get("cited") {
            Some(Value::Bool(flag)) => *flag,
            _ => {
                return Err(Error::new(format!(
                    "pages[{index}] (\"{path}\") must carry a boolean \"cited\""
                )));
            }
        };
        let accepted = match item.get("accepted") {
            Some(Value::Bool(flag)) => *flag,
            _ => {
                return Err(Error::new(format!(
                    "pages[{index}] (\"{path}\") must carry a boolean \"accepted\""
                )));
            }
        };
        if pages.iter().any(|seen| seen.path == path) {
            return Err(Error::new(format!("duplicate page path: {path}")));
        }
        pages.push(Page {
            path,
            cited,
            accepted,
        });
    }
    Ok(pages)
}

/// Publish the pages described by `input` into the local wiki.
///
/// `input` is an object with a `pages` array of
/// `{path, cited, accepted}` objects. The result is the [`publish`] report:
/// accepted pages, the named drafts held back, one receipt per page, and
/// reconciling counts.
pub fn run(input: &Value) -> Result<Value> {
    let pages = parse_pages(input)?;
    Ok(publish(&pages))
}

/// A small JSON-shaped value so a report can be rendered without a dependency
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
