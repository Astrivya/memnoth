//! Wave-6 MC-33 — host env contract (`mn-env-contract/1`).
//!
//! Two rules govern how a host's environment may be changed:
//!
//! * **Merge, never replace.** [`merge`] applies updates *into* the existing
//!   pairs: a key an update does not name keeps its value and its position,
//!   a key it names is replaced in place, and a new key is appended. Replacing
//!   the whole environment would silently drop variables the host already
//!   had — `PATH` first among them.
//! * **Secret refs only.** A secret-looking key (see the markers below) may
//!   only ever be set to a reference — `{env:VAR}` or `$VAR` — never to a
//!   literal. [`is_ref`] decides that, and [`run`] refuses a literal secret
//!   by name: the offending update is not applied, the existing value is
//!   preserved, and the literal itself never reaches the receipt.
//!
//! Non-secret keys may carry literals (`TRACE=debug` is a setting, not a
//! secret); the ref rule bites only where the name looks secret. An empty
//! value is not a ref, so it does not clear a secret through the back door.
//!
//! The module is dependency-free (std only) so it compiles and can be
//! exercised on its own with plain `rustc`.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-env-contract/1";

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

/// Whether `v` is exactly a secret reference: `{env:VAR}` or `$VAR` (the
/// braced spellings `${env:VAR}` and `${VAR}` count too), with a valid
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

/// Merge `updates` into `existing` — never replace it.
///
/// Keys an update does not name keep their value and their position. A key
/// it does name is replaced in place, at its existing position. A new key
/// is appended, in update order. This is the whole ordering rule; secret
/// handling lives in [`run`], which chooses which updates may be merged.
pub fn merge(existing: &[(String, String)], updates: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = existing.to_vec();
    for (key, value) in updates {
        match out.iter_mut().find(|(existing_key, _)| existing_key == key) {
            Some(slot) => slot.1 = value.clone(),
            None => out.push((key.clone(), value.clone())),
        }
    }
    out
}

/// Read one side (`existing` or `updates`) as ordered pairs. Accepted
/// shapes: an object of string values, an array of `[key, value]` string
/// pairs, or an array of `"KEY=value"` strings. Missing or null means
/// empty; anything else is an error, never a guess.
fn parse_pairs(field: &str, value: Option<&Value>) -> Result<Vec<(String, String)>> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Obj(pairs)) => {
            let mut out = Vec::with_capacity(pairs.len());
            for (key, item) in pairs {
                let val = item
                    .as_str()
                    .ok_or_else(|| format!("env_contract.run: {field}.{key} must be a string"))?;
                out.push((key.clone(), val.to_string()));
            }
            Ok(out)
        }
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let pair = match item {
                    Value::Arr(pair) if pair.len() == 2 => {
                        let key = pair[0].as_str().ok_or_else(|| {
                            format!("env_contract.run: {field}[{index}][0] must be a string")
                        })?;
                        let val = pair[1].as_str().ok_or_else(|| {
                            format!("env_contract.run: {field}[{index}][1] must be a string")
                        })?;
                        (key.to_string(), val.to_string())
                    }
                    Value::Str(entry) => {
                        let (key, val) = entry.split_once('=').ok_or_else(|| {
                            format!(
                                "env_contract.run: {field}[{index}] must be \"KEY=value\" or [key, value]"
                            )
                        })?;
                        (key.to_string(), val.to_string())
                    }
                    _ => {
                        return Err(format!(
                            "env_contract.run: {field}[{index}] must be \"KEY=value\" or [key, value]"
                        ));
                    }
                };
                out.push(pair);
            }
            Ok(out)
        }
        Some(_) => Err(format!(
            "env_contract.run: '{field}' must be an object or an array of pairs"
        )),
    }
}

/// The value a receipt may show for one merged pair: the value itself,
/// except that a secret-looking key holding a literal renders as
/// `[redacted]` — the receipt names the key, never the secret.
fn rendered(key: &str, value: &str) -> String {
    if is_secret_looking(&key.to_ascii_uppercase()) && !is_ref(value) {
        "[redacted]".to_string()
    } else {
        value.to_string()
    }
}

/// CLI-shaped entry point: merge `updates` into `existing` and return the
/// `mn-env-contract/1` receipt.
///
/// Accepted fields: `existing` and `updates`, each an object of string
/// values or an array of pairs (see [`parse_pairs`]); missing or null
/// means empty. An update with an invalid name, or a secret-looking name
/// whose value is not a ref, is refused by name in `violations` and is not
/// merged — the existing value, if any, is preserved. A refused update is
/// still an `Ok` receipt with `ok: false`; only unreadable input errors.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("env_contract.run: args must be an object".to_string());
    }
    let existing = parse_pairs("existing", args.get("existing"))?;
    let updates = parse_pairs("updates", args.get("updates"))?;

    let mut violations: Vec<Value> = Vec::new();
    let mut refused_keys: Vec<Value> = Vec::new();
    let mut accepted: Vec<(String, String)> = Vec::new();
    for (key, value) in &updates {
        let kind = if !is_valid_name(key) {
            Some("invalid_name")
        } else if is_secret_looking(&key.to_ascii_uppercase()) && !is_ref(value) {
            Some("literal_secret")
        } else {
            None
        };
        match kind {
            Some(kind) => {
                refused_keys.push(Value::Str(key.clone()));
                violations.push(Value::obj([
                    ("kind", Value::Str(kind.to_string())),
                    ("name", Value::Str(key.clone())),
                ]));
            }
            None => accepted.push((key.clone(), value.clone())),
        }
    }

    let merged = merge(&existing, &accepted);

    let mut updated_keys: Vec<Value> = Vec::new();
    for (key, _) in &accepted {
        if !updated_keys
            .iter()
            .any(|k| k.as_str() == Some(key.as_str()))
        {
            updated_keys.push(Value::Str(key.clone()));
        }
    }
    let preserved_keys: Vec<Value> = existing
        .iter()
        .map(|(key, _)| key.clone())
        .filter(|key| !accepted.iter().any(|(update, _)| update == key))
        .map(Value::Str)
        .collect();
    let merged_keys: Vec<Value> = merged
        .iter()
        .map(|(key, _)| Value::Str(key.clone()))
        .collect();
    let merged_values: Vec<Value> = merged
        .iter()
        .map(|(key, value)| {
            Value::Arr(vec![
                Value::Str(key.clone()),
                Value::Str(rendered(key, value)),
            ])
        })
        .collect();

    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("ok", Value::Bool(violations.is_empty())),
        ("merged", Value::Arr(merged_values)),
        ("merged_keys", Value::Arr(merged_keys)),
        ("preserved_keys", Value::Arr(preserved_keys)),
        ("updated_keys", Value::Arr(updated_keys)),
        ("refused_keys", Value::Arr(refused_keys)),
        ("violations", Value::Arr(violations)),
    ]))
}
