//! Wave-6 MC-04 — direct-JSON user-scope emission for one stdio server.
//!
//! [`emit`] builds the compact JSON object string for a single named
//! server: the server name is the outer key, the inner object carries an
//! explicit `"type": "stdio"`, `command` taken from `argv[0]`, `args` from
//! the rest of `argv`, and an `env` object. The JSON is built by hand from
//! the standard library only, with proper string escaping, so the emitted
//! bytes are deterministic for a given input.
//!
//! Environment entries are references only. Each `env_refs` entry may be a
//! bare variable name (`KEY`), a bare reference (`{env:VAR}`), or a key and
//! a reference (`KEY={env:VAR}`; the `$VAR`, `${VAR}` and `${env:VAR}`
//! spellings are accepted too). Every entry is emitted in the canonical
//! `{env:VAR}` form. A literal value — secret-looking or not — is refused
//! by key name, and the literal itself never reaches the output or the
//! error. [`run`] is the JSON-shaped receipt entry point over [`emit`].
//!
//! The module is dependency-free (std only) so it compiles and can be
//! exercised on its own with plain `rustc`.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-omp-config/1";

/// The explicit transport type written into every emitted server object.
pub const STDIO_TYPE: &str = "stdio";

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

/// Quote and escape a string as a JSON string literal.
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
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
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

/// The variable named by a reference exactly covering `v`:
/// `{env:VAR}`, `${env:VAR}`, `${VAR}` or `$VAR`, with a valid variable
/// name and nothing before or after it. A literal is not a reference.
fn ref_var(v: &str) -> Option<String> {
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
        return None;
    };
    inner.filter(|name| is_valid_name(name)).map(str::to_string)
}

/// Parse one env entry into the `(key, canonical reference)` pair emitted
/// for it. Accepted: `KEY`, `{env:VAR}`, or `KEY=<reference>` in any of the
/// spellings [`ref_var`] recognises. A `KEY=<literal>` entry is refused by
/// key name; the literal value is never included in the error.
fn parse_env_entry(entry: &str) -> Result<(String, String)> {
    let entry = entry.trim();
    if entry.is_empty() {
        return Err("omp_config.emit: env entry must not be empty".to_string());
    }
    if let Some((key, value)) = entry.split_once('=') {
        let key = key.trim();
        if !is_valid_name(key) {
            return Err(format!(
                "omp_config.emit: invalid env key `{key}`; key must be a valid variable name"
            ));
        }
        return match ref_var(value) {
            Some(var) => Ok((key.to_string(), format!("{{env:{var}}}"))),
            None => Err(format!(
                "omp_config.emit: env value for key `{key}` must be an {{env:VAR}} reference, not a literal"
            )),
        };
    }
    if let Some(var) = ref_var(entry) {
        return Ok((var.clone(), format!("{{env:{var}}}")));
    }
    if is_valid_name(entry) {
        return Ok((entry.to_string(), format!("{{env:{entry}}}")));
    }
    Err("omp_config.emit: env entry must be a variable name or an {env:VAR} reference".to_string())
}

/// Parse every env entry, preserving order. A repeated key is refused by
/// name: two values for one key cannot both reach the emitted object.
fn parse_env_refs(env_refs: &[String]) -> Result<Vec<(String, String)>> {
    let mut pairs: Vec<(String, String)> = Vec::with_capacity(env_refs.len());
    for entry in env_refs {
        let (key, value) = parse_env_entry(entry)?;
        if pairs.iter().any(|(seen, _)| seen == &key) {
            return Err(format!("omp_config.emit: duplicate env key `{key}`"));
        }
        pairs.push((key, value));
    }
    Ok(pairs)
}

/// Emit the direct-JSON config object for one stdio server.
///
/// The result is a compact JSON object string keyed by `server` (with
/// surrounding whitespace trimmed), holding exactly one inner object with
/// `type` ([`STDIO_TYPE`]), `command` (`argv[0]`), `args` (the remaining
/// `argv` entries) and `env` (one [`parse_env_entry`] pair per `env_refs`
/// entry, empty when there are none). A blank server, an empty `argv`, a
/// blank command, a duplicate env key, or a literal env value is refused
/// with an error naming the offending server, key or field — never any
/// literal env value.
pub fn emit(
    server: &str,
    argv: &[String],
    env_refs: &[String],
) -> std::result::Result<String, String> {
    let server = server.trim();
    if server.is_empty() {
        return Err("omp_config.emit: server name must not be empty".to_string());
    }
    let Some((command, args)) = argv.split_first() else {
        return Err("omp_config.emit: argv must not be empty (command is required)".to_string());
    };
    if command.trim().is_empty() {
        return Err("omp_config.emit: command (argv[0]) must not be empty".to_string());
    }
    let env_pairs = parse_env_refs(env_refs)?;

    let mut out = String::from("{");
    out.push_str(&quote(server));
    out.push_str(":{");
    out.push_str(&format!("\"type\":{}", quote(STDIO_TYPE)));
    out.push_str(&format!(",\"command\":{}", quote(command)));
    out.push_str(",\"args\":[");
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&quote(arg));
    }
    out.push_str("],\"env\":{");
    for (index, (key, value)) in env_pairs.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&quote(key));
        out.push(':');
        out.push_str(&quote(value));
    }
    out.push_str("}}}");
    Ok(out)
}

/// Read a field that must be an array of strings. Absent is an error for
/// `required` fields and an empty list otherwise; null counts as absent.
fn string_array(args: &Value, field: &str, required: bool) -> Result<Vec<String>> {
    match args.get(field) {
        None | Some(Value::Null) => {
            if required {
                Err(format!(
                    "omp_config.run: `{field}` must be an array of strings"
                ))
            } else {
                Ok(Vec::new())
            }
        }
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Str(part) => out.push(part.clone()),
                    _ => {
                        return Err(format!(
                            "omp_config.run: `{field}` must be an array of strings"
                        ));
                    }
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!(
            "omp_config.run: `{field}` must be an array of strings"
        )),
    }
}

/// JSON-shaped receipt entry point over [`emit`].
///
/// Input is a JSON object with `server` (required string), `argv`
/// (required array of strings) and `env_refs` (optional array of strings,
/// empty when absent or null). The receipt carries `schema`, `ok`, the
/// trimmed `server`, the explicit `type`, `command`, `args`, the `env`
/// object and its `env_keys`, and `config` — the exact string [`emit`]
/// produces. Malformed input, and any refusal [`emit`] makes (including a
/// literal env value, named by key), is an error, not a receipt.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("omp_config.run: args must be an object".to_string());
    }
    let server = match args.get("server") {
        Some(Value::Str(server)) => server.clone(),
        _ => return Err("omp_config.run: `server` must be a string".to_string()),
    };
    let argv = string_array(args, "argv", true)?;
    let env_refs = string_array(args, "env_refs", false)?;
    let config = emit(&server, &argv, &env_refs)?;
    let env_pairs = parse_env_refs(&env_refs)?;

    let env_keys: Vec<Value> = env_pairs
        .iter()
        .map(|(key, _)| Value::Str(key.clone()))
        .collect();
    let env_obj = Value::Obj(
        env_pairs
            .into_iter()
            .map(|(key, value)| (key, Value::Str(value)))
            .collect(),
    );
    let command = argv.first().cloned().unwrap_or_default();
    let rest: Vec<Value> = argv[1..]
        .iter()
        .map(|arg| Value::Str(arg.clone()))
        .collect();

    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("ok", Value::Bool(true)),
        ("server", Value::Str(server.trim().to_string())),
        ("type", Value::Str(STDIO_TYPE.to_string())),
        ("command", Value::Str(command)),
        ("args", Value::Arr(rest)),
        ("env", env_obj),
        ("env_keys", Value::Arr(env_keys)),
        ("config", Value::Str(config)),
    ]))
}
