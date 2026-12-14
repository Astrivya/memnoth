//! Wave-6 HA-34 — provenance-live settled evidence capture core.
//!
//! When a turn settles, the ids that were used and the ids that were
//! dropped are known at that moment and only then. [`capture`] snapshots
//! those three classes — tool-call ids, vault ids and dropped ids —
//! verbatim into an evidence receipt, with counts derived from the lists
//! themselves. Nothing is re-derived later: a caller asking "what did
//! this settle on?" reads the settled receipt, it does not recompute the
//! settle. That is the honest basis a `/context` settled view reports.
//!
//! [`resolvable`] checks a captured receipt against the ids a caller can
//! still resolve: every captured id that is not in the known set is
//! flagged as uncitable, named by its class and its 0-based position in
//! that class list, so an evidence line can be located and checked
//! instead of being silently dropped or silently trusted.
//!
//! # Honesty fence
//!
//! An empty [`Settled`] captures as empty lists with zero counts. No id
//! is invented to fill a class, no list is de-duplicated, sorted or
//! reordered, and no count is stated for a list that is not in the
//! receipt. `resolvable` on an empty receipt has no uncitable rows; its
//! zero counts are what show that nothing was cited, not the boolean.
//!
//! This module is std-only so it compiles with a plain `rustc` and its
//! receipt tests run with `rustc --test`. `Value` is a small JSON-shaped
//! enum that maps to `serde_json::Value` at the crate edge. The crate
//! wires it in with `pub mod settled_evidence;` in `src/lib.rs`. This
//! module reads no files, clock or network and holds no state; the
//! caller supplies the settled ids and, for [`resolvable`], the known ids.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-settled-evidence/1";

/// Result type local to this module so [`run`] also compiles on its own
/// with plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// The ids captured at the moment a turn settled.
///
/// Order and duplicates are preserved exactly as supplied: they are the
/// record of what settled, so [`capture`] never sorts, de-duplicates or
/// looks ids up again.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settled {
    /// Tool-call ids used by the settled turn, in settle order.
    pub tool_ids: Vec<String>,
    /// Vault fact ids used by the settled turn, in settle order.
    pub vault_ids: Vec<String>,
    /// Ids dropped at settle, in the order they were dropped.
    pub dropped: Vec<String>,
}

/// The three id classes, in receipt order. Row positions in
/// [`resolvable`] are indexes into the named class list.
const CLASSES: [&str; 3] = ["tool_ids", "vault_ids", "dropped"];

/// Capture a [`Settled`] snapshot as an evidence receipt.
///
/// The receipt lists all three id classes verbatim (`tool_ids`,
/// `vault_ids`, `dropped`), carries `basis: "settled"` and
/// `recomputed: false`, and states `counts` per class plus `total`,
/// each derived from the length of the list it counts. An empty
/// `Settled` yields empty lists and zero counts — never a fabricated id.
pub fn capture(s: &Settled) -> Value {
    Value::Obj(vec![
        field("schema", Value::Str(SCHEMA.to_owned())),
        field("basis", Value::Str("settled".to_owned())),
        field("recomputed", b(false)),
        field("tool_ids", ids(&s.tool_ids)),
        field("vault_ids", ids(&s.vault_ids)),
        field("dropped", ids(&s.dropped)),
        field(
            "counts",
            counts(s.tool_ids.len(), s.vault_ids.len(), s.dropped.len()),
        ),
    ])
}

/// Flag every captured id that `known` cannot resolve.
///
/// Each row of the receipt becomes a `rows` entry —
/// `{class, position, id, citable}` — in class order (tool, vault,
/// dropped) with `position` the 0-based index within its class list.
/// Rows whose id is absent from `known` are also listed in `uncitable`
/// as `{class, position, id}`, and `resolvable` is true only when that
/// list is empty. Counts are recomputed from the lists present in
/// `receipt`; a missing or non-array class reads as an empty list. A
/// non-string entry is never citable and its `id` is its JSON rendering,
/// so its position is still reported honestly.
pub fn resolvable(receipt: &Value, known: &[String]) -> Value {
    let class_entries: Vec<(&str, Vec<Value>)> = CLASSES
        .iter()
        .map(|class| (*class, entries(receipt, class)))
        .collect();

    let mut rows = Vec::new();
    let mut uncitable = Vec::new();
    for (class, list) in &class_entries {
        for (position, entry) in list.iter().enumerate() {
            let id = render_entry(entry);
            let citable = matches!(entry, Value::Str(text) if known.iter().any(|k| k == text));
            rows.push(Value::Obj(vec![
                field("class", s(class)),
                field("position", n(position as u64)),
                field("id", s(&id)),
                field("citable", b(citable)),
            ]));
            if !citable {
                uncitable.push(Value::Obj(vec![
                    field("class", s(class)),
                    field("position", n(position as u64)),
                    field("id", s(&id)),
                ]));
            }
        }
    }

    let total: usize = class_entries.iter().map(|(_, list)| list.len()).sum();
    let (tool_count, vault_count, dropped_count) = (
        class_entries[0].1.len(),
        class_entries[1].1.len(),
        class_entries[2].1.len(),
    );
    let all_resolvable = uncitable.is_empty();
    let uncitable_count = uncitable.len() as u64;

    let mut fields = vec![
        field("schema", s(SCHEMA)),
        field("basis", s("settled")),
        field("recomputed", b(false)),
    ];
    for (class, list) in class_entries {
        fields.push(field(class, Value::Arr(list)));
    }
    fields.push(field(
        "counts",
        counts(tool_count, vault_count, dropped_count),
    ));
    fields.push(field("known_supplied", b(true)));
    fields.push(field("known_count", n(known.len() as u64)));
    fields.push(field("rows", Value::Arr(rows)));
    fields.push(field("uncitable", Value::Arr(uncitable)));
    fields.push(field("uncitable_count", n(uncitable_count)));
    fields.push(field("resolvable", b(all_resolvable)));
    fields.push(field("total", n(total as u64)));
    Value::Obj(fields)
}

/// Build a settled-evidence receipt for one call.
///
/// `args` is an object with optional string-array fields `tool_ids`,
/// `vault_ids` and `dropped` (each defaults to an empty list when
/// absent or null), and an optional string-array `known`. Without
/// `known`, the receipt is the plain [`capture`] receipt plus
/// `known_supplied: false` and `resolvable: null` — resolvability is
/// unknown and is never claimed. With `known`, the receipt is the
/// [`resolvable`] verdict for the captured lists. A field of the wrong
/// shape is an error and emits no receipt.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("settled-evidence.run needs an object".to_owned());
    }
    let settled = Settled {
        tool_ids: string_array(args, "tool_ids")?,
        vault_ids: string_array(args, "vault_ids")?,
        dropped: string_array(args, "dropped")?,
    };
    let known = match get(args, "known") {
        None | Some(Value::Null) => None,
        Some(Value::Arr(_)) => Some(string_array(args, "known")?),
        Some(_) => {
            return Err("settled-evidence.run 'known' must be an array of strings".to_owned());
        }
    };

    let receipt = capture(&settled);
    match known {
        None => {
            let Value::Obj(mut fields) = receipt else {
                return Err("capture did not render as an object".to_owned());
            };
            fields.push(field("known_supplied", b(false)));
            fields.push(field("resolvable", Value::Null));
            Ok(Value::Obj(fields))
        }
        Some(known) => Ok(resolvable(&receipt, &known)),
    }
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String, number and boolean shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

/// An id list as a JSON array of strings, verbatim and in order.
fn ids(list: &[String]) -> Value {
    Value::Arr(list.iter().map(|id| s(id)).collect())
}

/// Per-class counts plus their sum, derived from list lengths only.
fn counts(tool_ids: usize, vault_ids: usize, dropped: usize) -> Value {
    Value::Obj(vec![
        field("tool_ids", n(tool_ids as u64)),
        field("vault_ids", n(vault_ids as u64)),
        field("dropped", n(dropped as u64)),
        field("total", n((tool_ids + vault_ids + dropped) as u64)),
    ])
}

/// Read an object field by name.
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

/// The entries of one class list in `receipt`, or an empty list when the
/// field is absent or not an array.
fn entries(receipt: &Value, class: &str) -> Vec<Value> {
    match get(receipt, class) {
        Some(Value::Arr(items)) => items.clone(),
        _ => Vec::new(),
    }
}

/// The id text for one receipt entry: the string itself, or its JSON
/// rendering for a non-string entry.
fn render_entry(entry: &Value) -> String {
    match entry {
        Value::Str(text) => text.clone(),
        other => other.to_json_string(),
    }
}

/// Parse an optional string-array field. Absent and null both mean an
/// empty list; a non-array value or a non-string entry is an error.
fn string_array(args: &Value, key: &str) -> Result<Vec<String>> {
    match get(args, key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Str(text) => out.push(text.clone()),
                    _ => {
                        return Err(format!(
                            "settled-evidence.run '{key}' must be an array of strings"
                        ));
                    }
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!(
            "settled-evidence.run '{key}' must be an array of strings"
        )),
    }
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
        Value::Num(number) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{number}");
        }
        Value::Str(text) => write_json_string(text, out),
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

fn write_json_string(text: &str, out: &mut String) {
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
            c if c < '\u{20}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
