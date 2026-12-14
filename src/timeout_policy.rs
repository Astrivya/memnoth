//! Wave-6 MC-02 — timeout / disabled-tools emission core (`mn-timeout-policy/1`).
//!
//! * **Timeouts.** A registration carries a startup timeout and a per-call
//!   timeout in milliseconds. The defaults are 30 s startup and 300 s per
//!   call ([`DEFAULT_STARTUP_MS`] / [`DEFAULT_CALL_MS`]); [`run`] refuses a
//!   zero timeout by name instead of emitting a policy that can never
//!   start or never answer.
//! * **Read-only disables mutating tools.** When `read_only` is set, the
//!   emitted `approval` is `read-only` and `disabled_tools` is exactly the
//!   caller-named mutating list. When it is not set, `disabled_tools` is
//!   empty and approval is `writes`.
//! * **Approval is caller input, never invented.** [`policy`] only encodes
//!   the caller's `read_only` decision; callers invoke it for a writable
//!   policy only after approving writes. [`run`] is the gate: it requires
//!   an explicit `approval: "writes"` before emitting a writable policy
//!   and refuses a missing or contradicting approval instead of guessing.
//! * **Bearer refs only.** An optional `bearer_token_env_var` may name the
//!   environment variable holding a bearer token, as a bare valid name or
//!   an env ref (`{env:VAR}`, `$VAR`). A literal token value is refused by
//!   field name and never echoed into a receipt or an error.
//!
//! The module is dependency-free (std only) so it compiles and can be
//! exercised on its own with plain `rustc`.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-timeout-policy/1";

/// Default startup timeout: 30 s, in milliseconds.
pub const DEFAULT_STARTUP_MS: u64 = 30_000;

/// Default per-call timeout: 300 s, in milliseconds.
pub const DEFAULT_CALL_MS: u64 = 300_000;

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

    /// Borrow the integer of a [`Value::Num`].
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

/// Whether `v` is exactly an env ref: `{env:VAR}` or `$VAR` (the braced
/// spellings `${env:VAR}` and `${VAR}` count too), with a valid variable
/// name and nothing before or after it.
fn is_ref(v: &str) -> bool {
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

/// Emit the timeout / disabled-tools policy for one registration.
///
/// Emits exactly, in order: `startup_timeout_ms`, `call_timeout_ms`,
/// `approval` (`read-only` when `read_only` is set, otherwise `writes`),
/// and `disabled_tools` (the caller-named `mutating` list when
/// `read_only` is set, otherwise empty). This is a pure emitter of the
/// caller's decision: it grants nothing, and a writable emission is the
/// caller's statement that writes are approved. Validation — zero
/// timeouts refused, writable approval required — lives in [`run`].
pub fn policy(startup_ms: u64, call_ms: u64, read_only: bool, mutating: &[String]) -> Value {
    let disabled_tools: Vec<Value> = if read_only {
        mutating
            .iter()
            .map(|name| Value::Str(name.clone()))
            .collect()
    } else {
        Vec::new()
    };
    Value::obj([
        ("startup_timeout_ms", Value::Num(startup_ms)),
        ("call_timeout_ms", Value::Num(call_ms)),
        (
            "approval",
            Value::Str(if read_only { "read-only" } else { "writes" }.to_string()),
        ),
        ("disabled_tools", Value::Arr(disabled_tools)),
    ])
}

/// Read one timeout field in milliseconds. Missing or null means the
/// default; any other shape is an error, never a guess.
fn timeout_ms(args: &Value, field: &str, default: u64) -> Result<u64> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Num(n)) => Ok(*n),
        Some(_) => Err(format!(
            "timeout_policy.run: '{field}' must be a non-negative integer (milliseconds)"
        )),
    }
}

/// Read the `read_only` flag. Missing or null means read-only: the safe
/// default narrows a policy, it never widens one.
fn read_only_flag(args: &Value) -> Result<bool> {
    match args.get("read_only") {
        None | Some(Value::Null) => Ok(true),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err("timeout_policy.run: 'read_only' must be a boolean".to_string()),
    }
}

/// Read `mutating` as a list of strings. Missing or null means empty;
/// anything else is an error, never a guess.
fn string_list(args: &Value, field: &str) -> Result<Vec<String>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let name = item.as_str().ok_or_else(|| {
                    format!("timeout_policy.run: '{field}[{index}]' must be a string")
                })?;
                out.push(name.to_string());
            }
            Ok(out)
        }
        Some(_) => Err(format!(
            "timeout_policy.run: '{field}' must be an array of strings"
        )),
    }
}

/// Read the optional bearer env-var name. Only a bare valid name or an
/// env ref is accepted; a literal token is refused by field name and is
/// never echoed. Absent or null means no bearer is emitted.
fn bearer_env_var(args: &Value) -> Result<Option<String>> {
    for field in ["bearer_token_env_var", "bearer_ref"] {
        match args.get(field) {
            None | Some(Value::Null) => {}
            Some(Value::Str(raw)) => {
                let value = raw.trim();
                if is_valid_name(value) || is_ref(value) {
                    return Ok(Some(value.to_string()));
                }
                return Err(format!(
                    "timeout_policy.run: '{field}' must be an environment variable name or env ref, never a literal token"
                ));
            }
            Some(_) => {
                return Err(format!(
                    "timeout_policy.run: '{field}' must be an environment variable name or env ref, never a literal token"
                ));
            }
        }
    }
    Ok(None)
}

/// CLI-shaped entry point: validate the caller's fields and return the
/// `mn-timeout-policy/1` receipt wrapping [`policy`].
///
/// Accepted fields: `startup_timeout_ms` and `call_timeout_ms`
/// (non-negative integers, defaulting to [`DEFAULT_STARTUP_MS`] and
/// [`DEFAULT_CALL_MS`]), `read_only` (boolean, default `true`),
/// `mutating` (array of strings), `approval` (`"read-only"` or
/// `"writes"`), and optionally `bearer_token_env_var` (a bare env var
/// name or env ref). A zero timeout, a writable policy without an
/// explicit `approval: "writes"`, an approval contradicting `read_only`,
/// or a literal bearer token is refused with an error naming the field;
/// nothing is invented and no literal reaches the error.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("timeout_policy.run: args must be an object".to_string());
    }

    let startup_ms = timeout_ms(args, "startup_timeout_ms", DEFAULT_STARTUP_MS)?;
    if startup_ms == 0 {
        return Err("timeout_policy.run: 'startup_timeout_ms' must be > 0".to_string());
    }
    let call_ms = timeout_ms(args, "call_timeout_ms", DEFAULT_CALL_MS)?;
    if call_ms == 0 {
        return Err("timeout_policy.run: 'call_timeout_ms' must be > 0".to_string());
    }

    let read_only = read_only_flag(args)?;
    let mutating = string_list(args, "mutating")?;

    let approval: Option<String> = match args.get("approval") {
        None | Some(Value::Null) => None,
        Some(Value::Str(s)) => Some(s.clone()),
        Some(_) => {
            return Err(
                "timeout_policy.run: 'approval' must be 'read-only' or 'writes'".to_string(),
            );
        }
    };
    match (read_only, approval.as_deref()) {
        (true, None) | (true, Some("read-only")) | (false, Some("writes")) => {}
        (true, Some(_)) => {
            return Err(
                "timeout_policy.run: 'approval' contradicts 'read_only=true'; expected 'read-only' or no approval"
                    .to_string(),
            );
        }
        (false, Some(_)) => {
            return Err(
                "timeout_policy.run: 'approval' must be 'writes' when 'read_only=false'"
                    .to_string(),
            );
        }
        (false, None) => {
            return Err(
                "timeout_policy.run: 'approval' is required when 'read_only=false'; refusing to invent 'writes' approval"
                    .to_string(),
            );
        }
    }

    let bearer = bearer_env_var(args)?;

    let emitted = policy(startup_ms, call_ms, read_only, &mutating);
    let mut receipt: Vec<(String, Value)> = vec![
        ("schema".to_string(), Value::Str(SCHEMA.to_string())),
        ("ok".to_string(), Value::Bool(true)),
    ];
    if let Value::Obj(pairs) = emitted {
        receipt.extend(pairs);
    }
    if let Some(bearer) = bearer {
        receipt.push(("bearer_token_env_var".to_string(), Value::Str(bearer)));
    }
    Ok(Value::obj(receipt))
}
