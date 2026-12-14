//! Wave-6 F27 deprecation radar — a local, read-only radar over a tool inventory.
//!
//! Each inventory row is `(tool name, days until its scheduled sunset)`. A tool
//! is *nearing deprecation* when that countdown is inside [`NEAR_WINDOW_DAYS`].
//! [`scan`] names the rows inside the window, [`dry_run_migrate`] renders the
//! exact edit that would block a sunset tool, and [`run`] wraps both in a
//! receipt.
//!
//! The module is deliberately pure and dependency-free: no filesystem, no
//! network, no external crates. A dry run changes nothing — it returns a diff,
//! never applies one — so this file compiles and can be exercised on its own.
//!
//! No publisher facts are embedded here. A sunset date belongs to the caller's
//! inventory; the radar only does date arithmetic and renders a reversible
//! edit. The proposed edit *blocks* the old reference instead of inventing a
//! replacement, because a replacement name is a claim the local inventory
//! cannot verify.

/// Countdown (in days) inside which a scheduled sunset counts as near.
pub const NEAR_WINDOW_DAYS: u64 = 90;

/// Stable schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-deprecation-radar/1";

/// Minimal JSON-shaped value, kept dependency-free so the module compiles on
/// its own with plain `rustc`. Object keys keep their declaration order so a
/// receipt renders identically on every run.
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
    /// Build an object from key/value pairs, preserving their order.
    pub fn obj<K: Into<String>>(pairs: impl IntoIterator<Item = (K, Value)>) -> Self {
        Self::Obj(
            pairs
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )
    }

    /// Look up a field by key. Non-objects have no fields.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Borrow the number of a [`Value::Num`].
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Borrow the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Borrow the items of a [`Value::Arr`].
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Render a compact, deterministic JSON string for logs and receipts.
    pub fn to_json(&self) -> String {
        match self {
            Self::Null => "null".to_string(),
            Self::Bool(b) => b.to_string(),
            Self::Num(n) => n.to_string(),
            Self::Str(s) => quote(s),
            Self::Arr(items) => {
                let body: Vec<String> = items.iter().map(Self::to_json).collect();
                format!("[{}]", body.join(","))
            }
            Self::Obj(pairs) => {
                let body: Vec<String> = pairs
                    .iter()
                    .map(|(key, value)| format!("{}:{}", quote(key), value.to_json()))
                    .collect();
                format!("{{{}}}", body.join(","))
            }
        }
    }
}

/// Quote and escape a string for [`Value::to_json`].
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Errors are plain strings: the module has no dependency on any error crate.
pub type Result<T> = std::result::Result<T, String>;

/// Name the tools whose sunset countdown is inside `threshold_days`.
///
/// Input order is preserved and a tool already at its sunset (`0` days) is
/// included: a deadline that has arrived is not a reason to stop reporting it.
pub fn scan_within(tools: &[(String, u64)], threshold_days: u64) -> Vec<String> {
    tools
        .iter()
        .filter(|(_, days)| *days <= threshold_days)
        .map(|(name, _)| name.clone())
        .collect()
}

/// Name the tools nearing deprecation inside the default [`NEAR_WINDOW_DAYS`]
/// window, in inventory order.
pub fn scan(tools: &[(String, u64)]) -> Vec<String> {
    scan_within(tools, NEAR_WINDOW_DAYS)
}

/// Render the migration diff for one sunset tool without writing anything.
///
/// The diff blocks the old reference and records it under `blocked_tool`. It
/// deliberately carries no replacement: naming a successor is a publisher
/// claim, and this module only knows the tool name it was given. The receipt
/// says `dry_run: true` and `wrote: false` so no caller can mistake a preview
/// for an applied migration.
pub fn dry_run_migrate(t: &str) -> Value {
    Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("tool", Value::Str(t.to_string())),
        ("dry_run", Value::Bool(true)),
        ("wrote", Value::Bool(false)),
        ("replacement", Value::Null),
        (
            "diff",
            Value::Arr(vec![
                Value::obj([
                    ("op", Value::Str("remove".to_string())),
                    ("field", Value::Str("tool".to_string())),
                    ("from", Value::Str(t.to_string())),
                    ("to", Value::Null),
                ]),
                Value::obj([
                    ("op", Value::Str("add".to_string())),
                    ("field", Value::Str("blocked_tool".to_string())),
                    ("from", Value::Null),
                    ("to", Value::Str(t.to_string())),
                ]),
            ]),
        ),
        (
            "note",
            Value::Str(
                "preview only: the sunset tool is blocked, no replacement is claimed and no file is written"
                    .to_string(),
            ),
        ),
    ])
}

/// Read one inventory row, either `[name, days]` or `{"name": …, "days": …}`.
fn parse_entry(entry: &Value) -> Result<(String, u64)> {
    match entry {
        Value::Arr(pair) if pair.len() == 2 => {
            let name = pair[0]
                .as_str()
                .ok_or_else(|| "name must be a string".to_string())?;
            let days = pair[1]
                .as_u64()
                .ok_or_else(|| "days must be an unsigned integer".to_string())?;
            Ok((name.to_string(), days))
        }
        Value::Obj(_) => {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| "name must be a string".to_string())?;
            let days = entry
                .get("days")
                .and_then(Value::as_u64)
                .ok_or_else(|| "days must be an unsigned integer".to_string())?;
            Ok((name.to_string(), days))
        }
        _ => Err("entry must be [name, days] or {name, days}".to_string()),
    }
}

/// CLI-shaped entry point: scan an inventory and return an auditable receipt.
///
/// Accepted fields:
/// * `tools` (required): an array of `[name, days]` pairs or `{name, days}`
///   objects.
/// * `threshold_days` (optional): overrides [`NEAR_WINDOW_DAYS`].
/// * `migrate` (optional): a tool name whose dry-run diff is attached.
/// * `target` (optional): a path echoed into the receipt for auditing. It is
///   never opened — the whole call is read-only.
///
/// Missing or wrongly typed fields are errors, not defaults: an inventory that
/// cannot be read must not render as a clean scan.
pub fn run(args: &Value) -> Result<Value> {
    let raw = args
        .get("tools")
        .and_then(Value::as_arr)
        .ok_or_else(|| "deprecation_radar.run: 'tools' must be an array".to_string())?;
    let mut tools = Vec::with_capacity(raw.len());
    for (index, entry) in raw.iter().enumerate() {
        let (name, days) = parse_entry(entry)
            .map_err(|error| format!("deprecation_radar.run: tools[{index}]: {error}"))?;
        tools.push((name, days));
    }

    let threshold_days = match args.get("threshold_days") {
        None | Some(Value::Null) => NEAR_WINDOW_DAYS,
        Some(value) => value.as_u64().ok_or_else(|| {
            "deprecation_radar.run: 'threshold_days' must be an unsigned integer".to_string()
        })?,
    };

    let findings: Vec<Value> = scan_within(&tools, threshold_days)
        .into_iter()
        .map(Value::Str)
        .collect();

    let migration = match args.get("migrate") {
        None | Some(Value::Null) => Value::Null,
        Some(value) => {
            let tool = value
                .as_str()
                .ok_or_else(|| "deprecation_radar.run: 'migrate' must be a string".to_string())?;
            dry_run_migrate(tool)
        }
    };

    let target = match args.get("target") {
        None | Some(Value::Null) => Value::Null,
        Some(value) => Value::Str(
            value
                .as_str()
                .ok_or_else(|| "deprecation_radar.run: 'target' must be a string".to_string())?
                .to_string(),
        ),
    };

    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("scanned", Value::Num(tools.len() as u64)),
        ("threshold_days", Value::Num(threshold_days)),
        ("findings", Value::Arr(findings)),
        ("dry_run", Value::Bool(true)),
        ("wrote", Value::Bool(false)),
        ("target", target),
        ("migration", migration),
    ]))
}
