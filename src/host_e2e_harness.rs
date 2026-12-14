//! Wave-6 MC-54 — per-host e2e harness core: fixture host configs checked against
//! per-host assertion sets.
//!
//! A [`Fixture`] is one host config as data: the host name and the three
//! measured outcomes an end-to-end check cares about — whether the host is
//! registered, whether its tools answer, and whether the vault answers.
//! This module only scores fixtures a caller supplies. It never spawns a
//! process, never touches the filesystem or the network, and reads no
//! configuration of its own, so every receipt carries `hermetic: true`:
//! a green row here means "the supplied facts pass", not "a live host was
//! probed". A caller with live measurements fills the same booleans in and
//! gets the same receipt shape.
//!
//! [`run_fixtures`] is the whole rule: a host passes only when all three
//! booleans are true, and every false aspect is named in that host's
//! `failing` list and in the receipt's `failing_hosts`. [`run`] is the JSON
//! entry point: it parses fixtures out of a [`Value`], where a missing or
//! non-boolean aspect counts as false — fail closed, and named — while a
//! missing or blank host is refused, because a row without a host names
//! nothing. An empty fixture list is an honest empty receipt: zero totals
//! and empty lists, never a fabricated pass.
//!
//! The module is `std`-only — it defines its own [`Value`] and [`Result`] —
//! so it can be compiled and tested with plain `rustc` and pulled into a
//! test by `#[path]` with no manifest change.

use std::collections::BTreeMap;

/// Schema tag carried in every receipt emitted by [`run`] and [`run_fixtures`].
pub const SCHEMA: &str = "mn-host-e2e-harness/1";

/// The three aspects scored per host, in receipt order. A host passes only
/// when every aspect is true.
pub const ASPECTS: [&str; 3] = ["registered", "tools_ok", "vault_ok"];

/// Error type for the JSON entry point: a message naming the bad input.
pub type Result<T> = std::result::Result<T, String>;

/// A small, self-contained JSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

impl Value {
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.get(key),
            _ => None,
        }
    }

    /// Borrow the string payload when this is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow the boolean payload when this is a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    /// Borrow the array payload when this is an array.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(values) => Some(values),
            _ => None,
        }
    }

    /// Compact JSON rendering with object keys in sorted order.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Str(text) => write_string(text, out),
        Value::Arr(values) => {
            out.push('[');
            for (index, item) in values.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, item)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Parse JSON text into a [`Value`], refusing anything malformed.
///
/// Numbers are non-negative integers (receipt counts); negative, fractional
/// and exponent forms are refused rather than silently truncated. Trailing
/// bytes are refused too, so a lossy parse cannot be mistaken for a harness
/// result.
pub fn from_json(text: &str) -> Option<Value> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        pos: 0,
    };
    let value = parser.value()?;
    parser.ws();
    (parser.pos == parser.bytes.len()).then_some(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|b| b.is_ascii_whitespace())
        {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Option<Value> {
        self.ws();
        match *self.bytes.get(self.pos)? {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => self.string().map(Value::Str),
            b't' => self.literal(b"true", Value::Bool(true)),
            b'f' => self.literal(b"false", Value::Bool(false)),
            b'n' => self.literal(b"null", Value::Null),
            b'0'..=b'9' => self.number(),
            _ => None,
        }
    }

    fn literal(&mut self, text: &[u8], value: Value) -> Option<Value> {
        if self.bytes.get(self.pos..self.pos + text.len()) == Some(text) {
            self.pos += text.len();
            Some(value)
        } else {
            None
        }
    }

    fn number(&mut self) -> Option<Value> {
        let start = self.pos;
        while self.bytes.get(self.pos).is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        if text.len() > 1 && text.starts_with('0') {
            return None;
        }
        text.parse::<u64>().ok().map(Value::Num)
    }

    fn object(&mut self) -> Option<Value> {
        self.pos += 1;
        let mut fields = BTreeMap::new();
        self.ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Some(Value::Obj(fields));
        }
        loop {
            self.ws();
            if self.bytes.get(self.pos) != Some(&b'"') {
                return None;
            }
            let key = self.string()?;
            self.ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return None;
            }
            self.pos += 1;
            let value = self.value()?;
            fields.insert(key, value);
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Some(Value::Obj(fields));
                }
                _ => return None,
            }
        }
    }

    fn array(&mut self) -> Option<Value> {
        self.pos += 1;
        let mut values = Vec::new();
        self.ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Some(Value::Arr(values));
        }
        loop {
            values.push(self.value()?);
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Some(Value::Arr(values));
                }
                _ => return None,
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let byte = *self.bytes.get(self.pos)?;
            self.pos += 1;
            match byte {
                b'"' => return Some(out),
                b'\\' => {
                    let escaped = *self.bytes.get(self.pos)?;
                    self.pos += 1;
                    match escaped {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.hex4()?;
                            out.push(char::from_u32(code)?);
                        }
                        _ => return None,
                    }
                }
                b if b < 0x20 => return None,
                b if b < 0x80 => out.push(b as char),
                _ => {
                    let start = self.pos - 1;
                    let tail = std::str::from_utf8(&self.bytes[start..]).ok()?;
                    let character = tail.chars().next()?;
                    out.push(character);
                    self.pos = start + character.len_utf8();
                }
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let slice = self.bytes.get(self.pos..self.pos + 4)?;
        let text = std::str::from_utf8(slice).ok()?;
        self.pos += 4;
        u32::from_str_radix(text, 16).ok()
    }
}

/// One host config fixture and the outcomes measured for it.
///
/// `registered` says the host is registered, `tools_ok` says its tools
/// answer, and `vault_ok` says the vault answers. The host name is echoed
/// verbatim in every receipt row; it comes from the caller's data, never
/// from a list baked into this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixture {
    /// The host name, echoed verbatim in the receipt.
    pub host: String,
    /// The host is registered.
    pub registered: bool,
    /// The host's tools answer.
    pub tools_ok: bool,
    /// The vault answers for this host.
    pub vault_ok: bool,
}

/// The aspects that are not true for `fixture`, by field name, in field
/// order. Empty exactly when the host passes.
fn failing_aspects(fixture: &Fixture) -> Vec<Value> {
    let mut failing = Vec::new();
    if !fixture.registered {
        failing.push(Value::Str("registered".to_owned()));
    }
    if !fixture.tools_ok {
        failing.push(Value::Str("tools_ok".to_owned()));
    }
    if !fixture.vault_ok {
        failing.push(Value::Str("vault_ok".to_owned()));
    }
    failing
}

/// One receipt row for `fixture`: its host, whether it passes, every aspect
/// as measured, and the names of the aspects that fail.
fn entry(fixture: &Fixture) -> Value {
    let failing = failing_aspects(fixture);
    let pass = failing.is_empty();
    Value::Obj(BTreeMap::from([
        ("host".to_owned(), Value::Str(fixture.host.clone())),
        ("pass".to_owned(), Value::Bool(pass)),
        (
            "status".to_owned(),
            Value::Str(if pass { "pass" } else { "fail" }.to_owned()),
        ),
        ("registered".to_owned(), Value::Bool(fixture.registered)),
        ("tools_ok".to_owned(), Value::Bool(fixture.tools_ok)),
        ("vault_ok".to_owned(), Value::Bool(fixture.vault_ok)),
        ("failing".to_owned(), Value::Arr(failing)),
    ]))
}

/// Score `fixtures` into a harness receipt.
///
/// A host passes only when all three booleans are true. Input order is kept
/// in `hosts`; `failing_hosts` names, in input order, every host that did
/// not pass, and each such row names its false aspects in `failing`. The
/// receipt always carries `hermetic: true` — nothing here spawns, probes or
/// reads anything — plus `total`, `passed` and `failed` counts. An empty
/// slice yields zero counts and empty lists: measured nothing, not a pass.
pub fn run_fixtures(fixtures: &[Fixture]) -> Value {
    let mut hosts = Vec::with_capacity(fixtures.len());
    let mut failing_hosts = Vec::new();
    for fixture in fixtures {
        if !failing_aspects(fixture).is_empty() {
            failing_hosts.push(Value::Str(fixture.host.clone()));
        }
        hosts.push(entry(fixture));
    }
    let failed = failing_hosts.len() as u64;
    let total = fixtures.len() as u64;

    Value::Obj(BTreeMap::from([
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("hermetic".to_owned(), Value::Bool(true)),
        ("total".to_owned(), Value::Num(total)),
        ("passed".to_owned(), Value::Num(total - failed)),
        ("failed".to_owned(), Value::Num(failed)),
        ("hosts".to_owned(), Value::Arr(hosts)),
        ("failing_hosts".to_owned(), Value::Arr(failing_hosts)),
    ]))
}

/// Parse one fixture object. A missing or non-boolean aspect reads as false
/// — no outcome is invented — while a missing or blank host is refused,
/// because a row without a host names nothing.
fn parse_fixture(value: &Value, index: usize) -> Result<Fixture> {
    let host = value
        .get("host")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("fixture {index} must carry a host string"))?;
    if host.trim().is_empty() {
        return Err(format!("fixture {index} host must not be blank"));
    }
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    Ok(Fixture {
        host: host.to_owned(),
        registered: flag("registered"),
        tools_ok: flag("tools_ok"),
        vault_ok: flag("vault_ok"),
    })
}

/// Build a harness receipt from JSON args.
///
/// Args are either an object with a `fixtures` array, or the `fixtures`
/// array itself. Each fixture is an object with a non-blank `host` string
/// and the boolean aspects `registered`, `tools_ok` and `vault_ok`; an
/// aspect that is absent or not a boolean counts as false and is named in
/// the host's `failing` list. The receipt is the [`run_fixtures`] scoring:
/// schema, `hermetic: true`, totals, one row per host, and `failing_hosts`.
/// An empty array is an honest empty receipt, while missing or malformed
/// args are refused rather than yielding a partial one.
pub fn run(args: &Value) -> Result<Value> {
    let raw = match args {
        Value::Arr(values) => values.as_slice(),
        _ => args
            .get("fixtures")
            .ok_or_else(|| "args must carry a fixtures array".to_owned())?
            .as_array()
            .ok_or_else(|| "fixtures must be an array".to_owned())?,
    };

    let mut fixtures = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        fixtures.push(parse_fixture(item, index)?);
    }
    Ok(run_fixtures(&fixtures))
}
