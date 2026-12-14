//! Wave-6 F155 — per-call figure grounding core.
//!
//! One bounded slice of the cloud-operations item: the gate asks for a
//! cost-per-call figure measured from real counters, not estimates. This
//! module checks grounding only. Each reported figure carries its source, its
//! call denominator, and a total in abstract metered units; a figure is
//! accepted only when it is sourced from a counter and has a non-zero
//! denominator, and its per-call value is derived by dividing the supplied
//! totals. The module hard-codes no amounts and makes no claim about any
//! schedule — it validates the provenance and arithmetic of figures the
//! caller supplies.
//!
//! An estimate-sourced figure is refused by name rather than averaged in; a
//! zero denominator has no per-call value and is refused by name; a repeated
//! id is refused because the set is no longer addressable. With no figures
//! there is nothing to ground, so the receipt is honest unverifiability, not
//! an empty pass.
//!
//! Pure: no files, no network, no clock. The module is std-only and defines
//! its own JSON-shaped [`Value`] and [`Result`] so it can be compiled and
//! tested on its own with `rustc --test`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-cost-grounding/1";

/// Source label that marks a figure as grounded in a real counter.
pub const COUNTER_SOURCE: &str = "counter";

/// A reported figure with the provenance and denominator needed to ground it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Figure {
    /// Stable identity of the figure.
    pub id: String,
    /// Provenance label; only a real counter is accepted.
    pub source: String,
    /// Number of calls the total was measured over.
    pub calls: u64,
    /// Total metered units observed over those calls.
    pub total_units: u64,
}

impl Figure {
    /// A figure reported from `source` over `calls` calls with a unit total.
    pub fn new(
        id: impl Into<String>,
        source: impl Into<String>,
        calls: u64,
        total_units: u64,
    ) -> Self {
        Self {
            id: id.into(),
            source: source.into(),
            calls,
            total_units,
        }
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order and a receipt renders identically however it was built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

impl Value {
    /// Read a field from an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(map) => map.get(key),
            _ => None,
        }
    }

    /// Borrow as a string, when that is the variant.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow as an unsigned integer, when that is the variant.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(number) => Some(*number),
            _ => None,
        }
    }

    /// Borrow as an array, when that is the variant.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Compact canonical JSON: object keys sorted, no insignificant whitespace.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_canonical(self, &mut out);
        out
    }
}

/// Why CLI-shaped arguments could not be read as a grounding check.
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

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, Error>;

/// Build an object value from key/value pairs.
fn obj(entries: &[(&str, Value)]) -> Value {
    Value::Obj(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

/// Receipt for a single figure that could not be grounded, naming its cause.
fn refusal_receipt(reason: String, figure: Option<&Figure>) -> Value {
    let grounded = match figure {
        Some(figure) => obj(&[
            ("id", Value::Str(figure.id.clone())),
            ("source", Value::Str(figure.source.clone())),
            ("calls", Value::Num(figure.calls)),
        ]),
        None => Value::Null,
    };
    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("figure_count", Value::Num(0)),
        ("grounded", Value::Arr(Vec::new())),
        ("refused", grounded),
        ("passed", Value::Bool(false)),
        ("verified", Value::Bool(false)),
        ("status", Value::Str("refused".to_string())),
        ("reason", Value::Str(reason)),
    ])
}

/// Ground reported figures in real counters and derive their per-call values.
///
/// Every figure must name a counter source, carry a non-zero call denominator,
/// and have a unique id. `units_per_call` is whole-unit division of the
/// supplied total by the supplied calls. The receipt lists only grounded
/// figures; any refusal empties the list so a partial pass is never implied.
pub fn check(figures: &[Figure]) -> Value {
    if figures.is_empty() {
        return obj(&[
            ("schema", Value::Str(SCHEMA.to_string())),
            ("figure_count", Value::Num(0)),
            ("grounded", Value::Arr(Vec::new())),
            ("refused", Value::Null),
            ("passed", Value::Bool(false)),
            ("verified", Value::Bool(false)),
            ("status", Value::Str("unverified".to_string())),
            (
                "reason",
                Value::Str("no figures: unverified; empty evidence never passes".to_string()),
            ),
        ]);
    }

    let mut seen = BTreeSet::new();
    for figure in figures {
        if figure.id.trim().is_empty() {
            return refusal_receipt(
                "a figure id is empty: the set is not addressable".to_string(),
                Some(figure),
            );
        }
        if !seen.insert(figure.id.as_str()) {
            let reason = format!("duplicate figure id '{}'", figure.id);
            return refusal_receipt(reason, Some(figure));
        }
        if figure.source.trim() != COUNTER_SOURCE {
            let reason = format!(
                "figure '{}' is sourced from '{}', not a real counter",
                figure.id, figure.source
            );
            return refusal_receipt(reason, Some(figure));
        }
        if figure.calls == 0 {
            let reason = format!("figure '{}' has no call denominator", figure.id);
            return refusal_receipt(reason, Some(figure));
        }
    }

    let grounded: Vec<Value> = figures
        .iter()
        .map(|figure| {
            obj(&[
                ("id", Value::Str(figure.id.clone())),
                ("source", Value::Str(figure.source.clone())),
                ("calls", Value::Num(figure.calls)),
                ("total_units", Value::Num(figure.total_units)),
                (
                    "units_per_call",
                    Value::Num(figure.total_units / figure.calls),
                ),
            ])
        })
        .collect();
    let count = figures.len() as u64;
    let reason = format!("{count} figure(s) grounded in real counters with non-zero denominators");

    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("figure_count", Value::Num(count)),
        ("grounded", Value::Arr(grounded)),
        ("refused", Value::Null),
        ("passed", Value::Bool(true)),
        ("verified", Value::Bool(true)),
        ("status", Value::Str("pass".to_string())),
        ("reason", Value::Str(reason)),
    ])
}

/// CLI-shaped entry point: read `figures` from an object and return the
/// grounding receipt.
///
/// `figures` is an array of objects carrying an `id` string, a `source` string,
/// a `calls` unsigned integer, and a `total_units` unsigned integer. A missing
/// or null array means no evidence and yields the honest unverified receipt.
/// A malformed entry is an error naming its index.
pub fn run(args: &Value) -> Result<Value> {
    let figures = match args.get("figures") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_figure(item, index))
            .collect::<Result<Vec<Figure>>>()?,
        Some(_) => return Err(Error::new("`figures` must be an array")),
    };
    Ok(check(&figures))
}

/// Read one figure object, refusing malformed entries by index.
fn parse_figure(value: &Value, index: usize) -> Result<Figure> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(format!("figure {index} is missing an 'id' string")))?;
    let source = value
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(format!("figure {index} is missing a 'source' string")))?;
    let calls = value
        .get("calls")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::new(format!("figure {index} is missing a 'calls' integer")))?;
    let total_units = value
        .get("total_units")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::new(format!("figure {index} is missing a 'total_units' integer")))?;
    Ok(Figure::new(id, source, calls, total_units))
}

/// Write one value as compact canonical JSON.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Str(text) => write_quoted(text, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Obj(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_quoted(key, out);
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

/// Write a quoted JSON string, escaping the characters that must not appear
/// literally.
fn write_quoted(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}
