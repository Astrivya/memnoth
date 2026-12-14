//! Wave-6 MC-47 — policy allowlist translator core.
//!
//! One narrow job: turn a list of [`ToolPermit`]s into a generic allowlist
//! export. Two rules shape every export:
//!
//! * **Only non-destructive tools are exported as safe.** A tool whose
//!   `destructive` flag is set is never emitted as an allowlist line, no
//!   matter what its hint says: the flag wins over the hint. Destructive
//!   tools are not dropped silently either — each one is named under
//!   `excluded`, so a reader can see exactly what was kept out of the
//!   safe set and why.
//! * **Hints are pinned, not reinterpreted.** Each exported line carries
//!   the tool's hint verbatim (trimmed, folded to one line) as
//!   `allow <name> hint=<hint>`, so the exported text states the hint it
//!   was built from and nothing stronger.
//!
//! An empty input exports honestly: an empty allowlist, zero counts and
//! `empty: true`, never a fabricated line.
//!
//! This module does no I/O: it renders values only, and the caller
//! decides where the lines go. It is deliberately pure and
//! dependency-free — no files, no network, no `crate::` paths — so it
//! compiles standalone with plain `rustc`. The parent owns the
//! `pub mod allowlist_export;` line in `src/lib.rs`.

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-allowlist-export/1";

/// Minimal JSON-shaped value, kept dependency-free so the module compiles on
/// its own with plain `rustc`. Object keys keep their declaration order so a
/// receipt renders identically on every run.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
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
            Self::Bool(b) => b.to_string(),
            Self::Num(n) => n.to_string(),
            Self::Str(s) => quote(s),
            Self::Arr(items) => {
                let body: Vec<String> = items.iter().map(Value::to_json).collect();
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

/// One tool permit: its `name`, whether it is `destructive`, and the
/// `hint` pinned to its allowlist line when (and only when) it is safe
/// to export.
///
/// `destructive` is the classification; `hint` is a stated claim carried
/// verbatim. A destructive tool is excluded whatever its hint says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPermit {
    pub name: String,
    pub destructive: bool,
    pub hint: String,
}

/// Fold a value to a single line for embedding in an allowlist line or a
/// name list: trimmed, with any line break replaced by a space. A blank
/// value reads as `none` when it is a hint, so a line never ends with an
/// empty claim.
fn one_line(value: &str) -> String {
    let folded: String = value
        .trim()
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let folded = folded.trim();
    if folded.is_empty() {
        "none".to_string()
    } else {
        folded.to_string()
    }
}

/// The list length as a [`Value::Num`], saturating rather than wrapping.
fn count(len: usize) -> Value {
    Value::Num(u64::try_from(len).unwrap_or(u64::MAX))
}

/// Export an allowlist from tool permits.
///
/// Non-destructive tools become lines, in input order, each exactly
/// `allow <name> hint=<hint>` with the hint pinned as given (see
/// [`one_line`]). Destructive tools never become lines: their names are
/// collected, in input order, under `excluded` instead.
///
/// The receipt carries `schema`, the `allowlist` lines, the same lines
/// joined as `allowlist_text` (newline-terminated when non-empty, empty
/// string when there is nothing safe to export), `allowed_count`, the
/// `excluded` names, `excluded_count`, `tool_count`, an `empty` flag
/// that is true only when no tools were supplied at all, and a `note`
/// stating what happened — including the honest all-excluded case where
/// the allowlist is empty because every tool was destructive.
pub fn export(tools: &[ToolPermit]) -> Value {
    let mut lines: Vec<Value> = Vec::new();
    let mut excluded: Vec<Value> = Vec::new();
    for tool in tools {
        if tool.destructive {
            excluded.push(Value::Str(one_line(&tool.name)));
        } else {
            lines.push(Value::Str(format!(
                "allow {} hint={}",
                one_line(&tool.name),
                one_line(&tool.hint)
            )));
        }
    }

    let allowlist_text = if lines.is_empty() {
        String::new()
    } else {
        let mut text: String = lines
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        text.push('\n');
        text
    };
    let note = if tools.is_empty() {
        "no tools supplied: nothing exported as safe"
    } else if lines.is_empty() {
        "all tools destructive: nothing exported as safe"
    } else {
        "safe tools exported; destructive tools excluded by name"
    };

    Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("allowlist", Value::Arr(lines.clone())),
        ("allowlist_text", Value::Str(allowlist_text)),
        ("allowed_count", count(lines.len())),
        ("excluded", Value::Arr(excluded.clone())),
        ("excluded_count", count(excluded.len())),
        ("tool_count", count(tools.len())),
        ("empty", Value::Bool(tools.is_empty())),
        ("note", Value::Str(note.to_string())),
    ])
}

/// Read an optional boolean field of one tool object: absent means
/// `false`, and a present non-boolean is an error rather than a guess —
/// a mistyped `destructive` must never read as safe.
fn bool_field(tool: &Value, index: usize, key: &str) -> Result<bool> {
    match tool.get(key) {
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!(
            "allowlist_export.run: tools[{index}].'{key}' must be a boolean"
        )),
        None => Ok(false),
    }
}

/// Parse one tool object into a [`ToolPermit`]. `name` must be a string
/// and non-blank; `destructive` is an optional boolean (absent reads as
/// `false`); `hint` is an optional string (absent reads as empty, which
/// [`export`] pins as `none`).
fn permit_from(index: usize, tool: &Value) -> Result<ToolPermit> {
    let name = tool
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("allowlist_export.run: tools[{index}].'name' must be a string"))?
        .trim()
        .to_string();
    if name.is_empty() {
        return Err(format!(
            "allowlist_export.run: tools[{index}].'name' must not be blank"
        ));
    }
    let hint = match tool.get("hint") {
        Some(Value::Str(s)) => s.clone(),
        Some(_) => {
            return Err(format!(
                "allowlist_export.run: tools[{index}].'hint' must be a string"
            ));
        }
        None => String::new(),
    };
    Ok(ToolPermit {
        name,
        destructive: bool_field(tool, index, "destructive")?,
        hint,
    })
}

/// CLI-shaped entry point: read tool permits from a JSON object, export
/// them with [`export`], and return the export receipt.
///
/// Accepted shape: an object with a `tools` array of
/// `{name, destructive, hint}` objects, or a bare array of the same
/// tool objects. An object without `tools` reads as an empty tool list
/// and exports honestly as empty. Wrongly typed fields are errors
/// naming the tool index and field, never defaults — in particular a
/// non-boolean `destructive` is refused rather than read as safe.
pub fn run(args: &Value) -> Result<Value> {
    let items: &[Value] = match args {
        Value::Arr(items) => items,
        Value::Obj(_) => match args.get("tools") {
            Some(Value::Arr(items)) => items,
            Some(_) => {
                return Err("allowlist_export.run: 'tools' must be an array".to_string());
            }
            None => &[],
        },
        _ => return Err("allowlist_export.run: argument must be an object or array".to_string()),
    };

    let mut tools = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        if !matches!(item, Value::Obj(_)) {
            return Err(format!(
                "allowlist_export.run: tools[{index}] must be an object"
            ));
        }
        tools.push(permit_from(index, item)?);
    }
    Ok(export(&tools))
}
