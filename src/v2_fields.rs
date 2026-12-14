//! Wave-6 MC-03 — V2 fields emission core (`mn-v2-fields/1`).
//!
//! Emits the post-write fields of a V2 server entry — timeout, protocol,
//! working directory, disabled entries, and environment references — as
//! plain `key=value` lines, one per line:
//!
//! ```text
//! timeout=1500
//! protocol=stdio
//! cwd=/work
//! disabled=alpha,beta
//! env=API_KEY={env:MN_API_KEY}
//! ```
//!
//! Two refusals guard the output: an empty protocol is refused outright,
//! and a secret-looking environment key (see the markers below) may only
//! carry an environment reference — `{env:VAR}`, `${env:VAR}`, `$VAR`, or
//! `${VAR}` — never a literal value. A refused secret is named by its key
//! in the error and the literal itself is never echoed. The `disabled`
//! line is omitted when the list is empty; each `env_refs` entry produces
//! one `env=KEY=value` line, in order. Non-secret keys may carry literals.
//!
//! The module is dependency-free (std only) so it compiles and can be
//! exercised on its own with plain `rustc`.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-v2-fields/1";

/// Substrings (matched against the upper-cased name) that mark a variable
/// as secret-looking, whatever its value looks like.
const SECRET_MARKERS: &[&str] = &[
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "PRIVATE",
    "CREDENTIAL",
    "API_KEY",
    "APIKEY",
    "ACCESS_KEY",
    "_KEY",
    "AUTH",
];

/// Minimal JSON-shaped value, kept dependency-free so the module compiles on
/// its own with plain `rustc`. Object keys keep declaration order so a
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

    /// Borrow the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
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

/// Whether `name` is a syntactically valid environment variable name.
fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether an (already upper-cased) variable name looks like a secret.
fn is_secret_looking(upper_name: &str) -> bool {
    SECRET_MARKERS.iter().any(|m| upper_name.contains(m))
}

/// Whether `v` is exactly an environment reference: `{env:VAR}` or `$VAR`
/// (the braced spellings `${env:VAR}` and `${VAR}` count too), with a valid
/// variable name and nothing before or after it. A literal — including an
/// empty string, a bare name, or a ref embedded in other text — is not a
/// ref, so a literal secret is flagged wherever this returns `false`.
pub fn is_ref(v: &str) -> bool {
    let v = v.trim();
    let inner = if let Some(rest) = v.strip_prefix("${env:") {
        rest.strip_suffix('}')
    } else if let Some(rest) = v.strip_prefix("{env:") {
        rest.strip_suffix('}')
    } else if let Some(rest) = v.strip_prefix("${") {
        rest.strip_suffix('}')
    } else if let Some(rest) = v.strip_prefix('$') {
        Some(rest)
    } else {
        return false;
    };
    inner.is_some_and(is_valid_name)
}

/// The post-write V2 fields [`emit`] renders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fields {
    pub timeout_ms: u64,
    pub protocol: String,
    pub cwd: String,
    pub disabled: Vec<String>,
    /// One `KEY=value` entry per emitted `env=` line. A secret-looking key
    /// must hold a reference (see [`is_ref`]), never a literal.
    pub env_refs: Vec<String>,
}

/// Emit `f` as `key=value` lines joined by `\n`, with no trailing newline.
///
/// Line order is fixed: `timeout=`, `protocol=`, `cwd=`, then
/// `disabled=a,b` (omitted when the list is empty, comma-joined with no
/// spaces), then one `env=KEY=value` line per [`Fields::env_refs`] entry,
/// in order. An empty (or whitespace-only) protocol is refused. An
/// `env_refs` entry that is not `KEY=value` with a non-empty key is
/// refused, and a secret-looking key whose value is not a reference is
/// refused by key name — the literal value never appears in the error.
pub fn emit(f: &Fields) -> std::result::Result<String, String> {
    if f.protocol.trim().is_empty() {
        return Err("v2_fields.emit: protocol must not be empty".to_string());
    }
    let mut lines = vec![
        format!("timeout={}", f.timeout_ms),
        format!("protocol={}", f.protocol),
        format!("cwd={}", f.cwd),
    ];
    if !f.disabled.is_empty() {
        lines.push(format!("disabled={}", f.disabled.join(",")));
    }
    for entry in &f.env_refs {
        let (key, value) = entry
            .split_once('=')
            .filter(|(key, _)| !key.is_empty())
            .ok_or_else(|| "v2_fields.emit: env entries must be KEY=value".to_string())?;
        if is_secret_looking(&key.to_ascii_uppercase()) && !is_ref(value) {
            return Err(format!(
                "v2_fields.emit: env {key} must use an env reference, not a literal value"
            ));
        }
        lines.push(format!("env={entry}"));
    }
    Ok(lines.join("\n"))
}

/// Read a string field. Missing or null means empty; anything else errors.
fn get_string(args: &Value, field: &str) -> Result<String> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::Str(s)) => Ok(s.clone()),
        Some(_) => Err(format!("v2_fields.run: '{field}' must be a string")),
    }
}

/// Read `timeout_ms` as a number, or a string holding one. Missing or null
/// means zero.
fn get_timeout(args: &Value) -> Result<u64> {
    match args.get("timeout_ms") {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Num(n)) => Ok(*n),
        Some(Value::Str(s)) => s
            .trim()
            .parse::<u64>()
            .map_err(|_| "v2_fields.run: 'timeout_ms' must be a non-negative integer".to_string()),
        Some(_) => Err("v2_fields.run: 'timeout_ms' must be a non-negative integer".to_string()),
    }
}

/// Read a field as a list of strings. Missing or null means empty.
fn get_string_list(args: &Value, field: &str) -> Result<Vec<String>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let val = item
                    .as_str()
                    .ok_or_else(|| format!("v2_fields.run: '{field}[{index}]' must be a string"))?;
                out.push(val.to_string());
            }
            Ok(out)
        }
        Some(_) => Err(format!(
            "v2_fields.run: '{field}' must be an array of strings"
        )),
    }
}

/// Read `env_refs`: either an array of `KEY=value` strings or an object of
/// string values, converted to `KEY=value` entries in order.
fn get_env_refs(args: &Value) -> Result<Vec<String>> {
    match args.get("env_refs") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Obj(pairs)) => {
            let mut out = Vec::with_capacity(pairs.len());
            for (key, item) in pairs {
                let val = item
                    .as_str()
                    .ok_or_else(|| format!("v2_fields.run: 'env_refs.{key}' must be a string"))?;
                out.push(format!("{key}={val}"));
            }
            Ok(out)
        }
        Some(Value::Arr(_)) => get_string_list(args, "env_refs"),
        Some(_) => Err("v2_fields.run: 'env_refs' must be an array or an object".to_string()),
    }
}

/// Parse the fields object, refusing anything unreadable rather than
/// guessing at its meaning.
fn parse_fields(args: &Value) -> Result<Fields> {
    if !matches!(args, Value::Obj(_)) {
        return Err("v2_fields.run: args must be an object".to_string());
    }
    Ok(Fields {
        timeout_ms: get_timeout(args)?,
        protocol: get_string(args, "protocol")?,
        cwd: get_string(args, "cwd")?,
        disabled: get_string_list(args, "disabled")?,
        env_refs: get_env_refs(args)?,
    })
}

/// CLI-shaped entry point: parse a fields object and return the
/// `mn-v2-fields/1` receipt for its emitted lines.
///
/// Accepted fields: `timeout_ms` (number, or a string holding one; missing
/// means zero), `protocol` and `cwd` (strings; missing means empty),
/// `disabled` (array of strings), and `env_refs` (array of `KEY=value`
/// strings or an object of string values). The receipt carries the
/// rendered `text`, the individual `lines`, and the parsed fields. An
/// empty protocol or a literal secret value refuses the whole call with an
/// `Err` naming the offending field or key — the literal itself is never
/// echoed.
pub fn run(args: &Value) -> Result<Value> {
    let fields = parse_fields(args)?;
    let text = emit(&fields)?;
    let lines: Vec<Value> = text
        .split('\n')
        .map(|line| Value::Str(line.to_string()))
        .collect();
    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("ok", Value::Bool(true)),
        ("text", Value::Str(text)),
        ("lines", Value::Arr(lines)),
        ("timeout_ms", Value::Num(fields.timeout_ms)),
        ("protocol", Value::Str(fields.protocol)),
        ("cwd", Value::Str(fields.cwd)),
        (
            "disabled",
            Value::Arr(fields.disabled.into_iter().map(Value::Str).collect()),
        ),
        (
            "env_refs",
            Value::Arr(fields.env_refs.into_iter().map(Value::Str).collect()),
        ),
    ]))
}
