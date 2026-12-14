//! Wave-6 MC-22 — transports-deep routing-header decode core.
//!
//! The decode core only: it reads the `Mcp-Method` and `Mcp-Name` routing
//! headers an intermediary routes on, requires both, and checks the method
//! against the caller's expected method. It parses no HTTP, opens no socket
//! and reads no body — the caller hands it the header pairs and the method
//! it expects, and [`decode`] either returns the decoded `(method, name)`
//! pair or refuses by name.
//!
//! Two rules shape the refusal:
//!
//! * **Missing is refused by name.** A request that arrives without
//!   `Mcp-Method` or without `Mcp-Name` is refused with an error naming
//!   the missing header, never a defaulted empty value.
//! * **Mismatch is refused.** A decoded method that differs from the
//!   expected method is refused with an error naming both values, so a
//!   header cannot point an intermediary somewhere other than the body.
//!
//! Deliberately pure and dependency-free: no files, no network, no `crate::`
//! paths, so the module compiles standalone with plain `rustc`.

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-routing-headers/1";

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

/// Header carrying the request method an intermediary routes on.
pub const METHOD_HEADER: &str = "Mcp-Method";

/// Header carrying the target name an intermediary routes on.
pub const NAME_HEADER: &str = "Mcp-Name";

/// Find a header value by case-insensitive key, trimmed of surrounding
/// whitespace. An absent header — or one whose value is empty once trimmed —
/// is `None`; the first matching pair wins.
fn header_value<'a>(headers: &'a [(String, String)], wanted: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(wanted))
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
}

/// Require and decode the `Mcp-Method` / `Mcp-Name` routing headers.
///
/// Header keys are matched case-insensitively, so `mcp-method`,
/// `MCP-METHOD` and `Mcp-Method` are the same header. On success the
/// trimmed `(method, name)` pair is returned. A missing (or empty) header
/// is refused with an error naming that header, and a method that differs
/// from `expected_method` is refused with an error naming the mismatch and
/// both values.
pub fn decode(
    headers: &[(String, String)],
    expected_method: &str,
) -> std::result::Result<(String, String), String> {
    let method = header_value(headers, METHOD_HEADER).ok_or_else(|| {
        format!(
            "missing {METHOD_HEADER} header: the request method must be mirrored in {METHOD_HEADER}"
        )
    })?;
    let name = header_value(headers, NAME_HEADER).ok_or_else(|| {
        format!(
            "missing {NAME_HEADER} header: the request target must be mirrored in {NAME_HEADER}"
        )
    })?;
    if method != expected_method {
        return Err(format!(
            "{METHOD_HEADER} mismatch: header method '{method}' does not match expected method '{expected_method}'"
        ));
    }
    Ok((method.to_string(), name.to_string()))
}

/// CLI-shaped entry point: read the header pairs and the expected method
/// from a JSON object, decode them with [`decode`], and return a receipt.
///
/// Accepted shapes:
///
/// * `{"headers": [{"name": …, "value": …}, …], "expected_method": …}`
/// * `{"headers": [[…, …], …], "expected_method": …}`
/// * `{"headers": {"Mcp-Method": …, "Mcp-Name": …}, "expected_method": …}`
/// * `{"Mcp-Method": …, "Mcp-Name": …, "expected_method": …}` — the
///   headers given flat beside the expected method.
///
/// `expected_method` is also read from `expectedMethod` or `method` when
/// `expected_method` is absent. A missing or mismatched routing header is
/// an `Err` naming the header (or the mismatch); a successful decode is an
/// `Ok` receipt carrying the decoded `method` and `name`.
pub fn run(args: &Value) -> Result<Value> {
    let expected_method = args
        .get("expected_method")
        .or_else(|| args.get("expectedMethod"))
        .or_else(|| args.get("method"))
        .and_then(Value::as_str)
        .filter(|method| !method.trim().is_empty())
        .ok_or_else(|| {
            "routing_headers.run: 'expected_method' is required and must be a non-empty string"
                .to_string()
        })?
        .trim()
        .to_string();
    let headers = headers_from_args(args)?;
    let (method, name) = decode(&headers, &expected_method)
        .map_err(|error| format!("routing_headers.run: {error}"))?;
    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("ok", Value::Bool(true)),
        ("method", Value::Str(method)),
        ("expected_method", Value::Str(expected_method)),
        ("name", Value::Str(name)),
    ]))
}

/// Read the header pairs from a [`run`] argument object.
fn headers_from_args(args: &Value) -> Result<Vec<(String, String)>> {
    match args.get("headers") {
        Some(Value::Obj(pairs)) => pairs
            .iter()
            .map(|(key, value)| {
                value
                    .as_str()
                    .map(|value| (key.clone(), value.to_string()))
                    .ok_or_else(|| {
                        format!("routing_headers.run: headers['{key}'] must be a string")
                    })
            })
            .collect(),
        Some(Value::Arr(entries)) => entries
            .iter()
            .enumerate()
            .map(|(index, entry)| header_from_entry(entry, index))
            .collect(),
        Some(_) => Err(
            "routing_headers.run: 'headers' must be an array of header pairs or an object"
                .to_string(),
        ),
        None => {
            // Flat form: the routing headers themselves sit beside
            // `expected_method`, matched case-insensitively like any other
            // header key. A missing pair is left for `decode` to refuse by
            // name rather than pre-empted here.
            let mut headers = Vec::new();
            if let Value::Obj(pairs) = args {
                for (key, value) in pairs {
                    let is_routing = [METHOD_HEADER, NAME_HEADER]
                        .iter()
                        .any(|wanted| key.eq_ignore_ascii_case(wanted));
                    if is_routing {
                        headers.push((key.clone(), value.as_str().unwrap_or_default().to_string()));
                    }
                }
            }
            Ok(headers)
        }
    }
}

/// Decode one header entry: `{"name": …, "value": …}` or `[name, value]`.
fn header_from_entry(entry: &Value, index: usize) -> Result<(String, String)> {
    if let Some(name) = entry.get("name").and_then(Value::as_str) {
        let value = entry.get("value").and_then(Value::as_str).ok_or_else(|| {
            format!("routing_headers.run: headers[{index}].value must be a string")
        })?;
        return Ok((name.to_string(), value.to_string()));
    }
    if let Some(pair) = entry.as_arr() {
        let name = pair.first().and_then(Value::as_str).ok_or_else(|| {
            format!("routing_headers.run: headers[{index}] must be a [name, value] pair")
        })?;
        let value = pair.get(1).and_then(Value::as_str).ok_or_else(|| {
            format!("routing_headers.run: headers[{index}] must be a [name, value] pair")
        })?;
        return Ok((name.to_string(), value.to_string()));
    }
    Err(format!(
        "routing_headers.run: headers[{index}] must be a {{name, value}} object or a [name, value] pair"
    ))
}
