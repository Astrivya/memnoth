//! Wave-6 HA-02 — help discoverability core: grouped, counted, keyword-searchable.
//!
//! The default help listing shows the public verbs only. That is right, but
//! only if a reader can tell how much is being withheld and can reach the
//! rest. [`header`] names both counts in one line — `12 shown, 59 hidden —
//! help --all lists all` — so a short listing never reads as the whole
//! surface, and [`search`] finds a verb by keyword instead of asking the
//! reader to memorise the verb table.
//!
//! # Hidden rows
//!
//! A hidden row never appears in a default listing or a default search, even
//! when its keywords match. It appears only when the caller asks: the
//! `--all` token in the query, `search_with(.., true)`, or `"all": true` in
//! a [`run`] call. The counts in [`header`] always cover every row offered,
//! asked or not, so the withheld amount is visible either way.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own (`rustc --test tests/help_discovery.rs`); the crate wires it in
//! with `pub mod help_discovery;` in `lib.rs`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Schema tag on every receipt this module returns.
pub const SCHEMA: &str = "mn-help-discovery/1";

/// Group given to a row that arrives with no `group` in a [`run`] call.
const DEFAULT_GROUP: &str = "general";

/// One help row: a verb, the group it is listed under, whether it is hidden
/// from the default listing, and the keywords a search may match it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpRow {
    /// The verb name, as offered in the listing.
    pub verb: String,
    /// The group this verb is listed under.
    pub group: String,
    /// Whether the verb stays out of the default listing and default search.
    pub hidden: bool,
    /// Extra words a keyword search may match this verb by.
    pub keywords: Vec<String>,
}

/// `(shown, hidden)` counts over every row offered, asked or not.
fn counts(rows: &[HelpRow]) -> (usize, usize) {
    let hidden = rows.iter().filter(|row| row.hidden).count();
    (rows.len() - hidden, hidden)
}

/// The one-line header naming what a default listing withholds:
/// `<shown> shown, <hidden> hidden — help --all lists all`.
pub fn header(rows: &[HelpRow]) -> String {
    let (shown, hidden) = counts(rows);
    format!("{shown} shown, {hidden} hidden — help --all lists all")
}

/// Whether a query asks for hidden rows too: a `--all` token, any case.
fn wants_all(query: &str) -> bool {
    query
        .split_whitespace()
        .any(|token| token.eq_ignore_ascii_case("--all"))
}

/// Case-insensitive keyword search over `rows`.
///
/// The query is split into whitespace tokens, lowercased. A row matches when
/// every token is a substring of its verb, its group, or one of its keywords
/// (compared lowercased). An empty query matches every row in scope, which
/// makes the result the listing itself. Hidden rows are out of scope unless
/// `include_hidden` is set or the query carries a `--all` token. Results
/// keep row order.
pub fn search_with(rows: &[HelpRow], q: &str, include_hidden: bool) -> Vec<String> {
    let include_hidden = include_hidden || wants_all(q);
    let tokens: Vec<String> = q
        .split_whitespace()
        .filter(|token| !token.eq_ignore_ascii_case("--all"))
        .map(str::to_lowercase)
        .collect();

    rows.iter()
        .filter(|row| include_hidden || !row.hidden)
        .filter(|row| {
            let verb = row.verb.to_lowercase();
            let group = row.group.to_lowercase();
            let keywords: Vec<String> = row.keywords.iter().map(|kw| kw.to_lowercase()).collect();
            tokens.iter().all(|token| {
                verb.contains(token.as_str())
                    || group.contains(token.as_str())
                    || keywords.iter().any(|kw| kw.contains(token.as_str()))
            })
        })
        .map(|row| row.verb.clone())
        .collect()
}

/// Default search: hidden rows are excluded unless the query itself asks
/// for them with a `--all` token.
pub fn search(rows: &[HelpRow], q: &str) -> Vec<String> {
    search_with(rows, q, false)
}

/// Verbs grouped under their group name, groups in sorted order (a
/// `BTreeMap`) and verbs in row order inside each group. Hidden rows are
/// included only when `include_hidden` is set.
pub fn grouped(rows: &[HelpRow], include_hidden: bool) -> BTreeMap<String, Vec<String>> {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        if row.hidden && !include_hidden {
            continue;
        }
        groups
            .entry(row.group.clone())
            .or_default()
            .push(row.verb.clone());
    }
    groups
}

/// An error with a human-readable cause.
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
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }

    fn as_str_ref(&self) -> Option<&str> {
        match self {
            Value::Str(value) => Some(value),
            _ => None,
        }
    }
}

/// Look up a named field in an object value.
pub fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

/// An optional boolean field (`"all"` or its alias `"include_hidden"`).
fn bool_field(args: &Value, key: &str) -> Result<Option<bool>> {
    match field(args, key) {
        None => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(Error::new(format!("args.{key} must be a boolean"))),
    }
}

/// Parse the `"rows"` array. `verb` is required and must be a string;
/// `group` defaults to [`DEFAULT_GROUP`], `hidden` to false and `keywords`
/// to empty. Anything present but mistyped is an error, never a guess.
fn parse_rows(args: &Value) -> Result<Vec<HelpRow>> {
    let raw = match field(args, "rows") {
        Some(Value::Arr(items)) => items,
        _ => return Err(Error::new("args.rows must be an array")),
    };

    let mut rows = Vec::with_capacity(raw.len());
    for (i, item) in raw.iter().enumerate() {
        let verb = field(item, "verb")
            .and_then(Value::as_str_ref)
            .ok_or_else(|| Error::new(format!("args.rows[{i}].verb must be a string")))?
            .to_owned();
        let group = match field(item, "group") {
            None => DEFAULT_GROUP.to_owned(),
            Some(Value::Str(group)) => group.clone(),
            Some(_) => return Err(Error::new(format!("args.rows[{i}].group must be a string"))),
        };
        let hidden = match field(item, "hidden") {
            None => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(Error::new(format!(
                    "args.rows[{i}].hidden must be a boolean"
                )));
            }
        };
        let keywords = match field(item, "keywords") {
            None => Vec::new(),
            Some(Value::Arr(items)) => {
                let mut words = Vec::with_capacity(items.len());
                for word in items {
                    match word.as_str_ref() {
                        Some(word) => words.push(word.to_owned()),
                        None => {
                            return Err(Error::new(format!(
                                "args.rows[{i}].keywords must be strings"
                            )));
                        }
                    }
                }
                words
            }
            Some(_) => {
                return Err(Error::new(format!(
                    "args.rows[{i}].keywords must be an array"
                )));
            }
        };
        rows.push(HelpRow {
            verb,
            group,
            hidden,
            keywords,
        });
    }
    Ok(rows)
}

fn named_strings(names: &[String]) -> Value {
    Value::Arr(names.iter().map(|name| Value::Str(name.clone())).collect())
}

/// Build a help-discovery receipt from JSON args.
///
/// Args are an object with a required `"rows"` array (see [`parse_rows`]),
/// an optional `"q"` search string (alias `"query"`; `"q"` wins when both
/// are present) and an optional `"all"` flag (alias `"include_hidden"`).
///
/// The receipt always carries `schema`, `header`, `shown`, `hidden` and
/// `total` with `shown + hidden == total`, plus `groups` (group name to
/// verbs, hidden rows only when asked) and `results` (the search outcome,
/// or the default listing when no query is given). `include_hidden` records
/// whether hidden rows were in scope for this call.
pub fn run(args: &Value) -> Result<Value> {
    let rows = parse_rows(args)?;

    let query = match field(args, "q").or_else(|| field(args, "query")) {
        None => "",
        Some(Value::Str(query)) => query.as_str(),
        Some(_) => return Err(Error::new("args.q must be a string")),
    };
    let asked_all = bool_field(args, "all")?.or(bool_field(args, "include_hidden")?);
    let include_hidden = asked_all.unwrap_or(false) || wants_all(query);

    let results = search_with(&rows, query, include_hidden);
    let groups = grouped(&rows, include_hidden);
    let (shown, hidden) = counts(&rows);

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("header".to_owned(), Value::Str(header(&rows))),
        ("shown".to_owned(), Value::Num(shown as u64)),
        ("hidden".to_owned(), Value::Num(hidden as u64)),
        ("total".to_owned(), Value::Num(rows.len() as u64)),
        ("include_hidden".to_owned(), Value::Bool(include_hidden)),
        (
            "groups".to_owned(),
            Value::Obj(
                groups
                    .iter()
                    .map(|(group, verbs)| (group.clone(), named_strings(verbs)))
                    .collect(),
            ),
        ),
        ("results".to_owned(), named_strings(&results)),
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
