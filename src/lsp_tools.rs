//! Wave-6 HA-52 — LSP tools callable core.
//!
//! Three methods, dispatched by name through [`run`] or [`call`]:
//!
//! * `diagnostics` — the error rows only. From symbol rows, the rows whose
//!   kind is `error`; from plain string rows, the rows that name an error.
//! * `references` — the rows matching a term. The term is a separate field
//!   (`term`, or `name`) on the [`run`] argument, never encoded into the
//!   method name.
//! * `definition` — the detail of the first row whose name matches the
//!   term exactly, or an honest none (`definition: null`, no rows) when
//!   nothing matches. A missing definition is never dressed up as a hit.
//!
//! Any other method is refused, by name: [`run`] returns an `Err` naming
//! the method, and [`call`] — whose return type has no `Err` — encodes the
//! same refusal in its receipt (`ok: false`, `error` naming the method).
//!
//! The module is std-only — it defines its own [`Value`] and [`Result`] —
//! so it compiles and tests with plain `rustc`, with no manifest change.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-lsp-tools/1";

/// The method that returns error rows only.
pub const DIAGNOSTICS: &str = "diagnostics";

/// The method that returns the rows matching a term.
pub const REFERENCES: &str = "references";

/// The method that returns the first exact-name definition.
pub const DEFINITION: &str = "definition";

/// Minimal JSON-shaped value, kept dependency-free so the module compiles
/// on its own with plain `rustc`. Object keys keep declaration order so a
/// receipt renders identically on every run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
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
    #[allow(dead_code)]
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

/// The error rows of `rows`: every row that names an error (matched
/// case-insensitively), in input order. Warnings, notes and clean rows are
/// dropped, so the result is the error shape [`run`] reports for the
/// `diagnostics` method.
#[must_use]
pub fn diagnostics(rows: &[String]) -> Vec<String> {
    rows.iter()
        .filter(|row| row.to_lowercase().contains("error"))
        .cloned()
        .collect()
}

/// The rows of `rows` that mention `term`, in input order. An empty term
/// matches nothing — it is not a wildcard that returns every row.
#[must_use]
pub fn references(rows: &[String], term: &str) -> Vec<String> {
    if term.is_empty() {
        return Vec::new();
    }
    rows.iter()
        .filter(|row| row.contains(term))
        .cloned()
        .collect()
}

/// The detail of the first row whose name is exactly `name`, or `None`
/// when no row carries that name. Rows are `(name, detail)` pairs; the
/// detail is returned verbatim, never reconstructed.
#[must_use]
pub fn definition(rows: &[(String, String)], name: &str) -> Option<String> {
    rows.iter()
        .find(|(row_name, _)| row_name == name)
        .map(|(_, detail)| detail.clone())
}

/// One symbol row: a name, a kind, and a detail (a location for a
/// definition, a message-bearing label for a diagnostic).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Symbol {
    name: String,
    kind: String,
    detail: String,
}

impl Symbol {
    /// The one-line rendering of this symbol in a result row.
    fn row(&self) -> String {
        if self.detail.is_empty() {
            self.name.clone()
        } else {
            format!("{}: {}", self.name, self.detail)
        }
    }

    /// The definition answer for this symbol: its detail, or its name
    /// when it carries no detail.
    fn definition(&self) -> String {
        if self.detail.is_empty() {
            self.name.clone()
        } else {
            self.detail.clone()
        }
    }
}

/// Whether `kind` names an error row, case-insensitively.
fn is_error_kind(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("error")
}

/// The JSON-shaped receipt every successful dispatch returns: the schema,
/// the method echoed back, the result rows, the definition (a string for
/// the `definition` method, `null` when there is none or the method has
/// none to give), and the row count.
fn receipt(method: &str, rows: Vec<String>, found: Option<String>) -> Value {
    let count = rows.len() as u64;
    Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("ok", Value::Bool(true)),
        ("method", Value::Str(method.to_string())),
        (
            "rows",
            Value::Arr(rows.into_iter().map(Value::Str).collect()),
        ),
        (
            "definition",
            match found {
                Some(text) => Value::Str(text),
                None => Value::Null,
            },
        ),
        ("count", Value::Num(count)),
    ])
}

/// The refusal receipt [`call`] returns for an unknown method: the same
/// named refusal [`run`] returns as an `Err`, encoded because [`call`]
/// has no `Err` channel.
fn refusal(method: &str, error: String) -> Value {
    Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("ok", Value::Bool(false)),
        ("method", Value::Str(method.to_string())),
        ("error", Value::Str(error)),
        ("rows", Value::Arr(Vec::new())),
        ("definition", Value::Null),
        ("count", Value::Num(0)),
    ])
}

/// Dispatch one call by method name over symbol rows.
///
/// `symbols` are `(name, kind, detail)` rows. `diagnostics` returns the
/// error-kind rows; `references` and `definition` need a term, which this
/// signature does not carry, so through `call` they honestly return no
/// rows and no definition — use [`run`] with a `term` field for those.
/// An unknown method returns a refusal receipt naming the method.
#[must_use]
pub fn call(method: &str, symbols: &[(String, String, String)]) -> Value {
    let input = Value::obj([
        ("method", Value::Str(method.to_string())),
        (
            "symbols",
            Value::Arr(
                symbols
                    .iter()
                    .map(|(name, kind, detail)| {
                        Value::Arr(vec![
                            Value::Str(name.clone()),
                            Value::Str(kind.clone()),
                            Value::Str(detail.clone()),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]);
    match run(&input) {
        Ok(receipt) => receipt,
        Err(error) => refusal(method, error),
    }
}

/// CLI-shaped entry point: dispatch one call from a JSON object.
///
/// Fields: `method` (string, required — exactly `diagnostics`,
/// `references` or `definition`), `term` (string, optional; `name` is
/// accepted in its place) and the rows to search — `symbols` (an array of
/// `[name, kind, detail]` arrays, `[name, detail]` pairs, or objects with
/// `name` and optional `kind`/`detail`) and/or `rows` (an array of
/// strings). Absent row sets are empty.
///
/// An unknown method is refused by name. Missing or wrongly typed fields
/// are errors naming the field. A definition with no exact-name match is
/// an `Ok` receipt whose `definition` is `null` and whose `rows` are
/// empty: an honest none, not an error and not a fabricated hit.
pub fn run(args: &Value) -> Result<Value> {
    let method = match args.get("method") {
        Some(Value::Str(text)) => text.clone(),
        Some(_) => return Err("lsp_tools.run: 'method' must be a string".to_string()),
        None => return Err("lsp_tools.run: 'method' is required".to_string()),
    };
    let symbols = symbols_of(args)?;
    let rows = string_rows(args)?;
    match method.as_str() {
        DIAGNOSTICS => {
            let mut out: Vec<String> = symbols
                .iter()
                .filter(|symbol| is_error_kind(&symbol.kind))
                .map(Symbol::row)
                .collect();
            out.extend(diagnostics(&rows));
            Ok(receipt(&method, out, None))
        }
        REFERENCES => {
            let term = term_of(args)?;
            if term.is_empty() {
                return Ok(receipt(&method, Vec::new(), None));
            }
            let mut out: Vec<String> = symbols
                .iter()
                .filter(|symbol| symbol.name == term || symbol.detail.contains(&term))
                .map(Symbol::row)
                .collect();
            out.extend(references(&rows, &term));
            Ok(receipt(&method, out, None))
        }
        DEFINITION => {
            let term = term_of(args)?;
            let found = if term.is_empty() {
                None
            } else {
                definition_in(&symbols, &rows, &term)
            };
            let out = match &found {
                Some(text) => vec![text.clone()],
                None => Vec::new(),
            };
            Ok(receipt(&method, out, found))
        }
        other => Err(format!("unknown method '{other}'")),
    }
}

/// The first exact-name definition of `term`: from the symbols first
/// (their detail), then from plain rows shaped `term: detail`,
/// `term detail` or a bare `term`.
fn definition_in(symbols: &[Symbol], rows: &[String], term: &str) -> Option<String> {
    if let Some(symbol) = symbols.iter().find(|symbol| symbol.name == term) {
        return Some(symbol.definition());
    }
    for row in rows {
        if row == term {
            return Some(row.clone());
        }
        for separator in [":", " ", "="] {
            let prefix = format!("{term}{separator}");
            if let Some(rest) = row.strip_prefix(&prefix) {
                let rest = rest.trim();
                return Some(if rest.is_empty() {
                    row.clone()
                } else {
                    rest.to_string()
                });
            }
        }
    }
    None
}

/// The separate term argument: `term`, or `name` in its place. Absent
/// means empty, which matches nothing.
fn term_of(args: &Value) -> Result<String> {
    match args.get("term").or_else(|| args.get("name")) {
        Some(Value::Str(text)) => Ok(text.clone()),
        Some(_) => Err("lsp_tools.run: 'term' must be a string".to_string()),
        None => Ok(String::new()),
    }
}

/// The optional `rows` field: an array of strings, absent or null means
/// empty.
fn string_rows(args: &Value) -> Result<Vec<String>> {
    match args.get("rows") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let text = item
                    .as_str()
                    .ok_or_else(|| format!("lsp_tools.run: rows[{index}] must be a string"))?;
                out.push(text.to_string());
            }
            Ok(out)
        }
        Some(_) => Err("lsp_tools.run: 'rows' must be an array of strings".to_string()),
    }
}

/// The optional `symbols` field: an array of `[name, kind, detail]`
/// arrays, `[name, detail]` pairs, or objects, absent or null means
/// empty.
fn symbols_of(args: &Value) -> Result<Vec<Symbol>> {
    match args.get("symbols") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                out.push(symbol_of(item, index)?);
            }
            Ok(out)
        }
        Some(_) => Err("lsp_tools.run: 'symbols' must be an array".to_string()),
    }
}

/// One symbol row, in array or object shape. Errors name the index only.
fn symbol_of(item: &Value, index: usize) -> Result<Symbol> {
    let shape = || format!("lsp_tools.run: symbols[{index}] must be a symbol row");
    match item {
        Value::Arr(parts) if parts.len() == 2 || parts.len() == 3 => {
            let text = |part: &Value| part.as_str().map(str::to_string);
            let name = text(&parts[0]).ok_or_else(shape)?;
            let (kind, detail) = if parts.len() == 3 {
                (
                    text(&parts[1]).ok_or_else(shape)?,
                    text(&parts[2]).ok_or_else(shape)?,
                )
            } else {
                (String::new(), text(&parts[1]).ok_or_else(shape)?)
            };
            Ok(Symbol { name, kind, detail })
        }
        Value::Obj(_) => {
            let name = match item.get("name") {
                Some(Value::Str(text)) => text.clone(),
                _ => return Err(shape()),
            };
            let optional = |key: &str| match item.get(key) {
                None | Some(Value::Null) => Ok(String::new()),
                Some(Value::Str(text)) => Ok(text.clone()),
                Some(_) => Err(shape()),
            };
            let kind = optional("kind")?;
            let detail = match item.get("detail").or_else(|| item.get("location")) {
                None | Some(Value::Null) => String::new(),
                Some(Value::Str(text)) => text.clone(),
                Some(_) => return Err(shape()),
            };
            Ok(Symbol { name, kind, detail })
        }
        _ => Err(shape()),
    }
}
