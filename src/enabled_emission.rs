//! Wave-6 MC-10 — enabled/timeout emission core.
//!
//! One narrow job: turn an [`Emit`] into the text lines a caller writes
//! when registering a kind. Two rules shape every line:
//!
//! * **Enabled and timeout are honoured as given.** `enabled: false` is
//!   emitted as `false` — never dropped, never coerced to `true` — and
//!   `timeout: <ms>` is always emitted, for whatever value the caller
//!   supplied, including `0`.
//! * **Snippet-only kinds never look like direct registration.** A kind
//!   that cannot be registered directly (`direct: false`) produces the
//!   same lines with every line prefixed `snippet-only:`, so the text
//!   is labelled as a snippet to insert by hand and cannot be mistaken
//!   for a direct registration.
//!
//! An empty `kind` is refused by name. This module does no I/O: it
//! renders text and receipts only, and the caller decides where the
//! lines go.
//!
//! Deliberately pure and dependency-free: no files, no network, no
//! `crate::` paths, so the module compiles standalone with plain
//! `rustc`. The parent owns the `pub mod enabled_emission;` line in
//! `src/lib.rs`.

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-enabled-emission/1";

/// Minimal JSON-shaped value, kept dependency-free so the module compiles on
/// its own with plain `rustc`. Object keys keep their declaration order so a
/// receipt renders identically on every run.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Num(u64),
    Str(String),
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

    /// Render a compact, deterministic JSON string for logs and receipts.
    pub fn to_json(&self) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Num(n) => n.to_string(),
            Self::Str(s) => quote(s),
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

/// One emission request: a `kind`, whether it is `enabled`, its
/// `timeout_ms`, and whether the kind can be registered `direct`ly.
///
/// `direct: false` marks a snippet-only kind: only a labelled snippet
/// can be produced for it, never direct registration text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emit {
    pub kind: String,
    pub enabled: bool,
    pub timeout_ms: u64,
    pub direct: bool,
}

/// Render the lines for one emission request.
///
/// A direct kind emits plain lines, `enabled: <bool>` then
/// `timeout: <ms>`, each newline-terminated. A snippet-only kind
/// (`direct: false`) emits the same lines with every line prefixed
/// `snippet-only:`. `enabled` and `timeout_ms` are emitted exactly as
/// given. An empty (or whitespace-only) `kind` is refused, naming the
/// `kind` and its value.
pub fn emit(e: &Emit) -> Result<String> {
    if e.kind.trim().is_empty() {
        return Err(format!(
            "enabled_emission.emit: empty kind refused (kind={:?})",
            e.kind
        ));
    }
    let prefix = if e.direct { "" } else { "snippet-only: " };
    Ok(format!(
        "{prefix}enabled: {}\n{prefix}timeout: {}\n",
        e.enabled, e.timeout_ms
    ))
}

/// Read an optional boolean field: absent means `false`, and a present
/// non-boolean is an error rather than a silent default.
fn bool_field(args: &Value, key: &str) -> Result<bool> {
    match args.get(key) {
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("enabled_emission.run: '{key}' must be a boolean")),
        None => Ok(false),
    }
}

/// CLI-shaped entry point: read an [`Emit`] from a JSON object, emit its
/// lines with [`emit`], and return a receipt carrying the emitted text.
///
/// Accepted fields: `kind` (string, required, non-blank), `enabled`
/// (boolean, optional — absent reads as `false`), `timeout_ms`
/// (unsigned integer, optional — absent reads as `0`) and `direct`
/// (boolean, optional — absent reads as `false`, so an omitted value
/// is snippet-only and never pretends to be a direct registration).
/// Wrongly typed fields are errors, not defaults. The receipt carries
/// `schema`, `kind`, `enabled`, `timeout_ms`, `direct`, `snippet_only`
/// and the exact emitted text under `emitted`.
pub fn run(args: &Value) -> Result<Value> {
    let kind = args
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| "enabled_emission.run: 'kind' must be a string".to_string())?
        .trim()
        .to_string();
    let enabled = bool_field(args, "enabled")?;
    let direct = bool_field(args, "direct")?;
    let timeout_ms = match args.get("timeout_ms") {
        Some(Value::Num(n)) => *n,
        Some(_) => {
            return Err(
                "enabled_emission.run: 'timeout_ms' must be an unsigned integer".to_string(),
            );
        }
        None => 0,
    };

    let request = Emit {
        kind: kind.clone(),
        enabled,
        timeout_ms,
        direct,
    };
    let emitted = emit(&request)?;

    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("kind", Value::Str(kind)),
        ("enabled", Value::Bool(enabled)),
        ("timeout_ms", Value::Num(timeout_ms)),
        ("direct", Value::Bool(direct)),
        ("snippet_only", Value::Bool(!direct)),
        ("emitted", Value::Str(emitted)),
    ]))
}
