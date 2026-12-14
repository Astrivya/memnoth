//! Wave-6 F122 - integrations wave core: a connector importer framework.
//!
//! A connector is caller-supplied data: a name and a `supported` flag naming
//! whether this build can actually read that source. No connector name is
//! hard-coded here - names come from the input only.
//!
//! [`dry_run`] writes nothing. It classifies every offered item and returns
//! a receipt whose counts partition `offered`:
//!
//! * `imported` - items that would import (the dry-run count, exposed also
//!   as `would_import` so a receipt can never be misread as a real import),
//! * `quarantined` - secret-shaped items held back by pattern name only;
//!   their values are never copied into the receipt,
//! * `skipped` - blank items (named by index) and exact duplicates (named
//!   by value).
//!
//! `loss` is `quarantined + skipped`, and `loss_ledger` carries exactly one
//! entry per lost item, so every item that does not import is accounted for
//! by name, index, or reason - never silently dropped.
//!
//! An unsupported connector is stated, not worked around: the verdict is
//! `NOT_SUPPORTED`, `imported` is 0, every offered item is loss with reason
//! `not-supported`, and no item value is copied into the receipt. An
//! unsupported connector therefore cannot fabricate an import.
//!
//! The module is deliberately std-only so it can be compiled and tested on
//! its own with `rustc --test`; the crate wires it in with
//! `pub mod integrations;` in `lib.rs`.

use std::collections::HashSet;

/// Schema tag written into every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-integrations/1";

/// Verdict for a connector this build cannot read.
pub const VERDICT_NOT_SUPPORTED: &str = "NOT_SUPPORTED";

/// Verdict for a supported connector after a dry run.
pub const VERDICT_DRY_RUN: &str = "DRY_RUN";

/// One import source, as supplied by the caller.
///
/// `name` is echoed into receipts verbatim; nothing in this module chooses
/// a name. `supported` is the caller's statement that this build can read
/// the source. When it is false the dry run states `NOT_SUPPORTED` instead
/// of assuming a shape and importing from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connector {
    /// Caller-supplied source name.
    pub name: String,
    /// Whether this build can read the source.
    pub supported: bool,
}

impl Connector {
    /// A connector from a name and its support flag.
    pub fn new(name: impl Into<String>, supported: bool) -> Self {
        Self {
            name: name.into(),
            supported,
        }
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a
/// dependency on a JSON crate. Maps to `serde_json::Value` at the crate
/// edge: signed because counts here are measured, never inferred.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON signed integer.
    Num(i64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// The field `key` of an object value, or `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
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

fn string_value(text: impl Into<String>) -> Value {
    Value::Str(text.into())
}

fn count_value(count: usize) -> Value {
    Value::Num(count as i64)
}

fn object_value(fields: Vec<(String, Value)>) -> Value {
    Value::Obj(fields)
}

fn receipt_entry(index: usize, disposition: &str, reason: &str) -> Value {
    object_value(vec![
        ("index".to_owned(), count_value(index)),
        ("disposition".to_owned(), string_value(disposition)),
        ("reason".to_owned(), string_value(reason)),
    ])
}

/// Dry-run one connector over `items` (offered content strings) and return
/// its receipt. Nothing is written and nothing is imported for real:
/// `imported` counts the items that would import.
///
/// For a supported connector every item lands in exactly one bucket, so
/// `offered == imported + quarantined + skipped` and `reconciles` is true.
/// For an unsupported connector the verdict is `NOT_SUPPORTED`,
/// `imported` is 0, and every offered item is loss - no import is ever
/// fabricated for a source this build cannot read.
pub fn dry_run(c: &Connector, items: &[String]) -> Value {
    if !c.supported {
        return unsupported_receipt(c, items.len());
    }

    let mut imported_items: Vec<Value> = Vec::new();
    let mut skipped_items: Vec<Value> = Vec::new();
    let mut quarantined_items: Vec<Value> = Vec::new();
    let mut loss_ledger: Vec<Value> = Vec::new();
    let mut duplicate_names: Vec<(usize, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut quarantined = 0usize;
    let mut skipped_empty = 0usize;
    let mut skipped_duplicate = 0usize;

    for (index, item) in items.iter().enumerate() {
        if item.trim().is_empty() {
            skipped_empty += 1;
            skipped_items.push(string_value(format!("items[{index}]")));
            loss_ledger.push(receipt_entry(index, "skipped", "empty"));
            continue;
        }
        let patterns = secret_patterns(item);
        if !patterns.is_empty() {
            quarantined += 1;
            quarantined_items.push(object_value(vec![
                ("index".to_owned(), count_value(index)),
                (
                    "patterns".to_owned(),
                    Value::Arr(
                        patterns
                            .iter()
                            .map(|pattern| string_value(pattern.clone()))
                            .collect(),
                    ),
                ),
            ]));
            let mut entry = match receipt_entry(index, "quarantined", "secret-shaped") {
                Value::Obj(fields) => fields,
                _ => unreachable!("receipt_entry builds an object"),
            };
            entry.push((
                "patterns".to_owned(),
                Value::Arr(
                    patterns
                        .iter()
                        .map(|pattern| string_value(pattern.clone()))
                        .collect(),
                ),
            ));
            loss_ledger.push(Value::Obj(entry));
            continue;
        }
        if !seen.insert(item.clone()) {
            skipped_duplicate += 1;
            skipped_items.push(string_value(item.clone()));
            duplicate_names.push((index, item.clone()));
            let mut entry = match receipt_entry(index, "skipped", "duplicate") {
                Value::Obj(fields) => fields,
                _ => unreachable!("receipt_entry builds an object"),
            };
            entry.push(("item".to_owned(), string_value(item.clone())));
            loss_ledger.push(Value::Obj(entry));
            continue;
        }
        imported_items.push(string_value(item.clone()));
    }

    let offered = items.len();
    let imported = imported_items.len();
    let skipped = skipped_empty + skipped_duplicate;
    let loss = quarantined + skipped;

    let mut loss_lines: Vec<String> = Vec::new();
    if quarantined > 0 {
        loss_lines.push(format!(
            "quarantined: {quarantined} item(s) held back as secret-shaped; values withheld"
        ));
    }
    if skipped_empty > 0 {
        loss_lines.push(format!(
            "skipped-empty: {skipped_empty} item(s) had no content and were skipped"
        ));
    }
    for (index, name) in &duplicate_names {
        loss_lines.push(format!(
            "skipped-duplicate: '{name}' at items[{index}] was already offered"
        ));
    }
    if loss == 0 {
        loss_lines.push("loss: none - every offered item would import in this dry run".to_owned());
    }

    object_value(vec![
        ("schema".to_owned(), string_value(SCHEMA)),
        ("mode".to_owned(), string_value("dry-run")),
        ("connector".to_owned(), string_value(c.name.clone())),
        ("connector_name".to_owned(), string_value(c.name.clone())),
        ("supported".to_owned(), Value::Bool(true)),
        ("verdict".to_owned(), string_value(VERDICT_DRY_RUN)),
        ("offered".to_owned(), count_value(offered)),
        ("imported".to_owned(), count_value(imported)),
        ("would_import".to_owned(), count_value(imported)),
        ("quarantined".to_owned(), count_value(quarantined)),
        ("skipped".to_owned(), count_value(skipped)),
        ("loss".to_owned(), count_value(loss)),
        (
            "reconciles".to_owned(),
            Value::Bool(offered == imported + quarantined + skipped),
        ),
        ("imported_items".to_owned(), Value::Arr(imported_items)),
        ("skipped_items".to_owned(), Value::Arr(skipped_items)),
        (
            "quarantined_items".to_owned(),
            Value::Arr(quarantined_items),
        ),
        ("loss_ledger".to_owned(), Value::Arr(loss_ledger)),
        (
            "loss_lines".to_owned(),
            Value::Arr(
                loss_lines
                    .into_iter()
                    .map(Value::Str)
                    .collect::<Vec<Value>>(),
            ),
        ),
    ])
}

/// The receipt for a connector this build cannot read: stated plainly,
/// with every offered item accounted as loss and no value copied.
fn unsupported_receipt(c: &Connector, offered: usize) -> Value {
    let skipped_items: Vec<Value> = (0..offered)
        .map(|index| string_value(format!("items[{index}]")))
        .collect();
    let loss_ledger: Vec<Value> = (0..offered)
        .map(|index| receipt_entry(index, "skipped", "not-supported"))
        .collect();
    object_value(vec![
        ("schema".to_owned(), string_value(SCHEMA)),
        ("mode".to_owned(), string_value("dry-run")),
        ("connector".to_owned(), string_value(c.name.clone())),
        ("connector_name".to_owned(), string_value(c.name.clone())),
        ("supported".to_owned(), Value::Bool(false)),
        ("verdict".to_owned(), string_value(VERDICT_NOT_SUPPORTED)),
        ("offered".to_owned(), count_value(offered)),
        ("imported".to_owned(), count_value(0)),
        ("would_import".to_owned(), count_value(0)),
        ("quarantined".to_owned(), count_value(0)),
        ("skipped".to_owned(), count_value(offered)),
        ("loss".to_owned(), count_value(offered)),
        ("reconciles".to_owned(), Value::Bool(true)),
        ("imported_items".to_owned(), Value::Arr(Vec::new())),
        ("skipped_items".to_owned(), Value::Arr(skipped_items)),
        ("quarantined_items".to_owned(), Value::Arr(Vec::new())),
        ("loss_ledger".to_owned(), Value::Arr(loss_ledger)),
        (
            "loss_lines".to_owned(),
            Value::Arr(vec![Value::Str(format!(
                "not-supported: connector '{}' is not supported; {offered} item(s) not imported and none fabricated",
                c.name
            ))]),
        ),
    ])
}

/// CLI-shaped entry point: dry-run the connector described by `args` and
/// return its receipt.
///
/// One connector: `{"connector": {"name": ..., "supported": ...},
/// "items": [...]}`, or the same fields flat at the top level. Several
/// connectors: `{"connectors": [{"name": ..., "supported": ...,
/// "items": [...]}, ...]}`, which returns one receipt per connector under
/// `receipts` plus summed counts. A missing `supported` flag is read as
/// false - fail-closed, so the answer is `NOT_SUPPORTED`, never an assumed
/// import. Malformed input is an error naming the missing field.
pub fn run(args: &Value) -> Result<Value, String> {
    if let Some(Value::Arr(entries)) = args.get("connectors") {
        if entries.is_empty() {
            return Err("integrations run needs at least one connector".to_owned());
        }
        let mut parsed: Vec<(Connector, Vec<String>)> = Vec::with_capacity(entries.len());
        for entry in entries {
            parsed.push(parse_one(entry)?);
        }
        let supported_count = parsed.iter().filter(|(c, _)| c.supported).count();
        let receipts: Vec<Value> = parsed
            .iter()
            .map(|(connector, items)| dry_run(connector, items))
            .collect();
        let offered = sum_field(&receipts, "offered");
        let imported = sum_field(&receipts, "imported");
        let quarantined = sum_field(&receipts, "quarantined");
        let skipped = sum_field(&receipts, "skipped");
        let loss = sum_field(&receipts, "loss");
        let reconciles = offered == imported + quarantined + skipped
            && receipts
                .iter()
                .all(|receipt| matches!(receipt.get("reconciles"), Some(Value::Bool(true))));
        return Ok(object_value(vec![
            ("schema".to_owned(), string_value(SCHEMA)),
            ("mode".to_owned(), string_value("dry-run")),
            ("connectors".to_owned(), count_value(receipts.len())),
            ("supported_count".to_owned(), count_value(supported_count)),
            (
                "not_supported_count".to_owned(),
                count_value(receipts.len() - supported_count),
            ),
            ("receipts".to_owned(), Value::Arr(receipts)),
            ("offered".to_owned(), Value::Num(offered)),
            ("imported".to_owned(), Value::Num(imported)),
            ("would_import".to_owned(), Value::Num(imported)),
            ("quarantined".to_owned(), Value::Num(quarantined)),
            ("skipped".to_owned(), Value::Num(skipped)),
            ("loss".to_owned(), Value::Num(loss)),
            ("reconciles".to_owned(), Value::Bool(reconciles)),
        ]));
    }
    let (connector, items) = parse_one(args)?;
    Ok(dry_run(&connector, &items))
}

/// Read one connector and its items from a `{"connector": {...}, "items"}`
/// or flat `{"name", "supported", "items"}` object.
fn parse_one(source: &Value) -> Result<(Connector, Vec<String>), String> {
    let connector_value = source.get("connector").unwrap_or(source);
    let name = match connector_value {
        Value::Str(name) => name.clone(),
        Value::Obj(_) => match connector_value.get("name") {
            Some(Value::Str(name)) => name.clone(),
            Some(_) => {
                return Err("integrations run: connector 'name' must be a string".to_owned());
            }
            None => {
                return Err("integrations run needs a connector 'name'".to_owned());
            }
        },
        _ => {
            return Err(
                "integrations run needs a connector object with 'name' and 'supported'".to_owned(),
            );
        }
    };
    if name.trim().is_empty() {
        return Err("integrations run: connector 'name' must not be blank".to_owned());
    }
    let supported = match connector_value
        .get("supported")
        .or_else(|| source.get("supported"))
    {
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err("integrations run: connector 'supported' must be a boolean".to_owned());
        }
        None => false,
    };
    let items_value = source
        .get("items")
        .or_else(|| connector_value.get("items"))
        .ok_or_else(|| "integrations run needs an 'items' array".to_owned())?;
    let rows = match items_value {
        Value::Arr(rows) => rows,
        _ => return Err("integrations run: 'items' must be an array".to_owned()),
    };
    let mut items: Vec<String> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        match row {
            Value::Str(text) => items.push(text.clone()),
            _ => {
                return Err(format!("integrations run: items[{index}] must be a string"));
            }
        }
    }
    Ok((Connector::new(name, supported), items))
}

fn sum_field(receipts: &[Value], key: &str) -> i64 {
    receipts
        .iter()
        .map(|receipt| match receipt.get(key) {
            Some(Value::Num(n)) => *n,
            _ => 0,
        })
        .sum()
}

/// Names of the secret shapes found in `item` - never the matched values.
/// Heuristic and fail-closed: a shaped credential quarantines its item.
/// Generic shapes only; no source or product name is matched here.
fn secret_patterns(item: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let lowered = item.to_ascii_lowercase();
    let bytes = lowered.as_bytes();
    if lowered.contains("-----begin") && lowered.contains("private key") {
        push_unique(&mut found, "private-key-block");
    }
    for (pos, _) in lowered.match_indices("bearer ") {
        let start = pos + "bearer ".len();
        let tail = bytes[start..]
            .iter()
            .take_while(|byte| {
                byte.is_ascii_alphanumeric()
                    || matches!(**byte, b'-' | b'.' | b'_' | b'~' | b'+' | b'/')
            })
            .count();
        if tail >= 12 {
            push_unique(&mut found, "bearer-token-shape");
        }
    }
    for (pos, _) in lowered.match_indices("sk-") {
        if is_boundary(bytes, pos) && secret_run(bytes, pos + 3) >= 16 {
            push_unique(&mut found, "sk-token-shape");
        }
    }
    for key in [
        "password",
        "passwd",
        "passphrase",
        "api_key",
        "apikey",
        "api-key",
        "secret_key",
        "secretkey",
        "client_secret",
        "access_token",
        "accesstoken",
        "auth_token",
        "authtoken",
        "private_key",
        "credential",
        "credentials",
        "secret",
        "token",
    ] {
        for (pos, _) in lowered.match_indices(key) {
            let rest = lowered[pos + key.len()..].trim_start();
            if let Some(value) = rest.strip_prefix('=').or_else(|| rest.strip_prefix(':')) {
                let token_len = value
                    .chars()
                    .take_while(|ch| !ch.is_whitespace() && *ch != '"' && *ch != '\'')
                    .count();
                if token_len >= 8 {
                    let label = if key.starts_with("pass") {
                        "password-assignment"
                    } else {
                        "credential-assignment"
                    };
                    push_unique(&mut found, label);
                }
            }
        }
    }
    found
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|existing| existing == value) {
        list.push(value.to_owned());
    }
}

fn is_boundary(bytes: &[u8], pos: usize) -> bool {
    pos == 0 || {
        let before = bytes[pos - 1];
        !(before.is_ascii_alphanumeric() || before == b'_' || before == b'-')
    }
}

fn secret_run(bytes: &[u8], start: usize) -> usize {
    bytes[start..]
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_' || **byte == b'-')
        .count()
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(n) => {
            out.push_str(&n.to_string());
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
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
