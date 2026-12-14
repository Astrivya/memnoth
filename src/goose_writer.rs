//! Wave-6 MC-09 — surgical YAML extensions writer.
//!
//! A single host configuration file carries an `extensions:` mapping, and
//! this module is the writer core for entries under it: [`render`] emits one
//! entry as a YAML block, [`merge`] inserts that block under an existing
//! `extensions:` heading without touching any other line, and [`run`] is the
//! receipt-shaped entry point over both.
//!
//! The rules that matter:
//!
//! * **One entry, one block.** The block is `extensions:` / the entry name /
//!   `type:` / `enabled: true`, followed by `cmd:`/`url:` and `args:` for
//!   `argv`, and an `envs:` mapping when references are present.
//! * **References only.** An `envs:` value is never a literal. A bare name
//!   renders as `${env:NAME}`; an explicit reference form (`$NAME`,
//!   `${NAME}`, `{env:NAME}`, `${env:NAME}`, `env:NAME`) is kept verbatim.
//!   A `NAME=literal` entry is refused by name in [`validate`] and [`run`],
//!   and the literal never reaches an error message or a receipt.
//! * **Merge is surgical.** [`merge`] copies every existing line byte for
//!   byte and inserts the entry lines directly under `extensions:`; when
//!   the heading is absent it appends the whole block at the end.
//!
//! The module is dependency-free (std only) so it compiles and can be
//! exercised on its own with plain `rustc`.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-goose-writer/1";

/// Transports an entry may declare.
const TRANSPORTS: &[&str] = &["stdio", "http", "streamable_http", "sse"];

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

/// One `extensions:` entry to render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The mapping key under `extensions:`.
    pub name: String,
    /// `stdio` for a spawned command, `http` (or `streamable_http`) for a
    /// remote endpoint; see [`TRANSPORTS`].
    pub transport: String,
    /// Command and arguments for a `stdio` entry; the endpoint URL first
    /// for an `http` entry.
    pub argv: Vec<String>,
    /// Environment variable references only: a bare name, or a reference
    /// form accepted by [`is_ref`]. A literal is refused by name.
    pub env_refs: Vec<String>,
}

/// Whether `name` is a syntactically valid environment variable name.
fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether `name` may be an entry key under `extensions:`.
fn is_valid_key(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The variable name inside a reference, if `v` is exactly one reference:
/// `$VAR`, `${VAR}`, `{env:VAR}`, `${env:VAR}` or `env:VAR`, with a valid
/// name and nothing before or after it.
fn ref_inner(v: &str) -> Option<&str> {
    let v = v.trim();
    if let Some(rest) = v.strip_prefix("${env:") {
        rest.strip_suffix('}')
    } else if let Some(rest) = v.strip_prefix("{env:") {
        rest.strip_suffix('}')
    } else if let Some(rest) = v.strip_prefix("${") {
        rest.strip_suffix('}')
    } else if let Some(rest) = v.strip_prefix("env:") {
        Some(rest)
    } else if let Some(rest) = v.strip_prefix('$') {
        Some(rest)
    } else {
        None
    }
}

/// Whether `v` is exactly an environment reference (see [`ref_inner`]).
/// A literal — including an empty string or a bare name — is not a ref.
pub fn is_ref(v: &str) -> bool {
    ref_inner(v).is_some_and(is_valid_name)
}

/// Read one raw env entry as a `(name, rendered reference)` pair.
///
/// Accepted forms: a bare valid name (rendered as `${env:NAME}`), an exact
/// reference (kept verbatim), or `NAME=<reference>`. Anything else is a
/// literal and is refused by name where a name is recoverable; a bare
/// literal is refused without echoing it, so a submitted value can never
/// leak through an error.
fn parse_env_ref(raw: &str) -> Result<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("env entry must not be empty".to_string());
    }
    if let Some((name, value)) = trimmed.split_once('=') {
        let name = name.trim();
        let value = value.trim();
        if !is_valid_name(name) {
            return Err(
                "env entry has an invalid name; literals are refused, pass a reference".to_string(),
            );
        }
        if value.is_empty() {
            return Err(format!(
                "env `{name}` must be a reference, not an empty literal"
            ));
        }
        if is_ref(value) {
            return Ok((name.to_string(), value.to_string()));
        }
        return Err(format!(
            "env `{name}` is a literal value; pass a reference such as `${{env:{name}}}` instead"
        ));
    }
    if let Some(inner) = ref_inner(trimmed) {
        if is_valid_name(inner) {
            return Ok((inner.to_string(), trimmed.to_string()));
        }
        return Err("env entry is not a valid reference; literals are refused".to_string());
    }
    if is_valid_name(trimmed) {
        return Ok((trimmed.to_string(), format!("${{env:{trimmed}}}")));
    }
    Err("env entry is not a reference; pass `${env:NAME}` naming the variable to read".to_string())
}

/// The rendered `(name, reference)` pairs for an entry, in order.
fn rendered_envs(e: &Entry) -> Result<Vec<(String, String)>> {
    e.env_refs.iter().map(|raw| parse_env_ref(raw)).collect()
}

/// Whether an entry may be rendered: a valid key, a supported transport,
/// and references-only env entries.
///
/// # Errors
///
/// Names the offending env entry (never its literal value) when a literal
/// is supplied in place of a reference.
pub fn validate(e: &Entry) -> Result<()> {
    if !is_valid_key(&e.name) {
        return Err(format!(
            "entry name `{}` is not a valid extensions key",
            e.name
        ));
    }
    let transport = e.transport.trim().to_ascii_lowercase();
    if !TRANSPORTS.contains(&transport.as_str()) {
        return Err(format!(
            "unsupported transport `{}`; use stdio or http",
            e.transport.trim()
        ));
    }
    for raw in &e.env_refs {
        parse_env_ref(raw)?;
    }
    Ok(())
}

/// Whether a value may be emitted as a plain YAML scalar in block context.
fn is_plain_safe(s: &str) -> bool {
    if s.is_empty() || s != s.trim() {
        return false;
    }
    let first = s.chars().next().expect("non-empty checked above");
    if matches!(
        first,
        '-' | '?'
            | ':'
            | ','
            | '['
            | ']'
            | '{'
            | '}'
            | '#'
            | '&'
            | '*'
            | '!'
            | '|'
            | '>'
            | '\''
            | '"'
            | '%'
            | '@'
            | '`'
    ) {
        return false;
    }
    !s.chars().any(|c| (c as u32) < 0x20)
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.ends_with(':')
}

/// Emit `s` as a YAML scalar: plain when safe, single-quoted otherwise.
fn yaml_scalar(s: &str) -> String {
    if is_plain_safe(s) {
        s.to_string()
    } else {
        let cleaned: String = s
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect();
        format!("'{}'", cleaned.replace('\'', "''"))
    }
}

/// Render one entry as a YAML block under an `extensions:` heading.
///
/// ```text
/// extensions:
///   <name>:
///     type: <transport>
///     enabled: true
///     cmd: <argv[0]>          (stdio; `url:` for http transports)
///     args:                   (only when argv has more than one item)
///       - <arg>
///     envs:                   (only when env_refs is non-empty)
///       NAME: ${env:NAME}
/// ```
///
/// # Panics
///
/// Panics when [`validate`] rejects the entry; call [`validate`] first on
/// untrusted input, or go through [`run`], which returns the refusal as an
/// error instead.
pub fn render(e: &Entry) -> String {
    validate(e).expect("goose_writer.render: entry must validate before rendering");
    let mut out = String::new();
    out.push_str("extensions:\n");
    out.push_str(&format!("  {}:\n", yaml_scalar(&e.name)));
    out.push_str(&format!("    type: {}\n", yaml_scalar(e.transport.trim())));
    out.push_str("    enabled: true\n");
    let transport = e.transport.trim().to_ascii_lowercase();
    let is_http = matches!(transport.as_str(), "http" | "streamable_http" | "sse");
    if let Some(first) = e.argv.first() {
        let key = if is_http { "url" } else { "cmd" };
        out.push_str(&format!("    {key}: {}\n", yaml_scalar(first)));
        if e.argv.len() > 1 {
            out.push_str("    args:\n");
            for arg in &e.argv[1..] {
                out.push_str(&format!("      - {}\n", yaml_scalar(arg)));
            }
        }
    }
    let envs = rendered_envs(e).expect("validated above");
    if !envs.is_empty() {
        out.push_str("    envs:\n");
        for (name, reference) in &envs {
            out.push_str(&format!(
                "      {}: {}\n",
                yaml_scalar(name),
                yaml_scalar(reference)
            ));
        }
    }
    out
}

/// Whether a line is the top-level `extensions:` heading.
fn is_extensions_line(line: &str) -> bool {
    line.trim_end_matches(['\r', '\n', ' ', '\t']) == "extensions:"
}

/// The block with its `extensions:` heading guaranteed and no trailing
/// blank line beyond the final newline.
fn with_extensions_heading(block: &str) -> String {
    let body = block
        .strip_prefix("extensions:\n")
        .or_else(|| block.strip_prefix("extensions:\r\n"))
        .unwrap_or(block);
    let mut out = String::from("extensions:\n");
    out.push_str(body);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Insert `block` (the output of [`render`]) into `existing`, surgically.
///
/// When `existing` has a top-level `extensions:` line, the entry lines are
/// inserted directly under it. When it does not, the whole block is
/// appended at the end. Every existing line is preserved verbatim, in
/// order; the only other change is a newline added where the file (or the
/// heading line) did not end with one.
pub fn merge(existing: &str, block: &str) -> String {
    let block = with_extensions_heading(block);
    let entry_lines = block
        .strip_prefix("extensions:\n")
        .expect("heading guaranteed above");
    let lines: Vec<&str> = existing.split_inclusive('\n').collect();
    match lines.iter().position(|line| is_extensions_line(line)) {
        Some(pos) => {
            let mut out = String::with_capacity(existing.len() + entry_lines.len());
            for (index, line) in lines.iter().enumerate() {
                out.push_str(line);
                if index == pos {
                    if !line.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(entry_lines);
                }
            }
            out
        }
        None => {
            let mut out = existing.to_string();
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&block);
            out
        }
    }
}

/// Read a required string field.
fn required_str(args: &Value, field: &str) -> Result<String> {
    match args.get(field) {
        Some(Value::Str(s)) => Ok(s.clone()),
        Some(_) => Err(format!("goose_writer.run: `{field}` must be a string")),
        None => Err(format!("goose_writer.run: a call needs a `{field}` string")),
    }
}

/// Read an optional array-of-strings field; missing or null means empty.
fn str_array(args: &Value, field: &str) -> Result<Vec<String>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => {
                        return Err(format!(
                            "goose_writer.run: `{field}[{index}]` must be a string"
                        ));
                    }
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!(
            "goose_writer.run: `{field}` must be an array of strings"
        )),
    }
}

/// CLI-shaped entry point: render one entry and merge it into `existing`
/// and return the receipt.
///
/// Accepted fields: `name` and `transport` (strings, required), `argv` and
/// `env_refs` (arrays of strings, default empty), and `existing` (the
/// current file text, default empty). The receipt carries the rendered
/// `block`, the `merged` file text, and the rendered `name=reference`
/// env pairs. A literal env value is an error naming the variable; the
/// literal itself never appears in the error or the receipt.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("goose_writer.run: args must be an object".to_string());
    }
    let existing = match args.get("existing") {
        None | Some(Value::Null) => String::new(),
        Some(Value::Str(s)) => s.clone(),
        Some(_) => return Err("goose_writer.run: `existing` must be a string".to_string()),
    };
    let entry = Entry {
        name: required_str(args, "name")?,
        transport: required_str(args, "transport")?,
        argv: str_array(args, "argv")?,
        env_refs: str_array(args, "env_refs")?,
    };
    validate(&entry).map_err(|error| format!("goose_writer.run: {error}"))?;
    let block = render(&entry);
    let merged = merge(&existing, &block);
    let env_refs: Vec<Value> = rendered_envs(&entry)?
        .into_iter()
        .map(|(name, reference)| Value::Str(format!("{name}={reference}")))
        .collect();
    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("ok", Value::Bool(true)),
        ("name", Value::Str(entry.name.clone())),
        ("transport", Value::Str(entry.transport.clone())),
        ("env_refs", Value::Arr(env_refs)),
        ("block", Value::Str(block)),
        ("merged", Value::Str(merged)),
    ]))
}
