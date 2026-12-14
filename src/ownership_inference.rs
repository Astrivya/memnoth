//! Wave-6 F18 — ownership inference from explicit attestations only.
//!
//! This is a pure core. It answers one narrow question: for each supplied path,
//! is there an explicit owner attestation, and if so which owner? An attestation
//! is data carried in the path string using the reserved [`ATTEST_MARKER`]:
//! `path|owner=name`. A path without that marker has no ownership claim and the
//! module abstains on it.
//!
//! The module never guesses. It does not look at directory names, file
//! extensions, conventional CODEOWNERS-style layouts, last-touch, or any other
//! heuristic; a bare `src/payments/refund.rs` is unattested even when a person
//! obviously "owns" that area. Abstention is a first-class result: the public
//! [`attested_owner`] returns `Option<String>`, and [`infer`] simply omits every
//! path whose lookup is `None`.
//!
//! The module is `std`-only — it defines its own [`Value`] and [`Result`] — so it
//! can be compiled and tested with plain `rustc` and needs no manifest change to
//! be pulled into another crate or a test by `#[path]`.

use std::collections::BTreeMap;

/// Schema tag carried in every receipt emitted by [`run`].
pub const SCHEMA: &str = "mn-ownership-inference/1";

/// Reserved marker separating a path from an explicit owner attestation.
///
/// A path of the form `path|owner=name` attests `name` as that path's owner.
/// The marker is reserved by this module and is never emitted as part of a
/// returned path.
pub const ATTEST_MARKER: &str = "|owner=";

/// Error type for the CLI-shaped entry point: a message naming the bad input.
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
/// Numbers are non-negative integers (receipt counts); negative, fractional and
/// exponent forms are refused rather than silently truncated. Trailing bytes are
/// refused too, so a lossy parse cannot be mistaken for a valid attestation.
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

/// Split one raw path into its canonical path and explicitly attested owner.
fn parse_attestation(raw: &str) -> Option<(String, String)> {
    let (path, owner) = raw.rsplit_once(ATTEST_MARKER)?;
    let path = path.trim();
    let owner = owner.trim();
    (!path.is_empty() && !owner.is_empty()).then(|| (path.to_owned(), owner.to_owned()))
}

/// The owner explicitly attested for `path`, or `None` when it is unattested.
///
/// Abstention is first-class: bare paths, empty attestations and malformed
/// strings all return `None`. Nothing about the path's shape is ever used to
/// supply an owner.
pub fn attested_owner(path: &str) -> Option<String> {
    parse_attestation(path).map(|(_, owner)| owner)
}

/// Attested `(path, owner)` pairs in input order.
///
/// Every path without an explicit attestation is abstained on and omitted; a
/// path is never assigned an owner by inference. Callers that need to see the
/// abstentions use [`run`]'s receipt or [`attested_owner`] directly.
pub fn infer(paths: &[String]) -> Vec<(String, String)> {
    paths
        .iter()
        .filter_map(|raw| parse_attestation(raw))
        .collect()
}

/// Build an ownership-inference receipt from JSON args.
///
/// Args must be an object with a `paths` array of strings. The receipt states
/// the attested owners, the abstained paths, both counts, and an explicit
/// `guessed: false` flag. Missing or malformed args are refused rather than
/// yielding a partial receipt, and an unattested path is never given an owner.
pub fn run(args: &Value) -> Result<Value> {
    let paths_value = args
        .get("paths")
        .ok_or_else(|| "args must carry a paths array".to_owned())?;
    let raw = paths_value
        .as_array()
        .ok_or_else(|| "paths must be an array".to_owned())?;

    let mut paths = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let path = item
            .as_str()
            .ok_or_else(|| format!("path {index} must be a string"))?;
        paths.push(path.to_owned());
    }

    let owners = infer(&paths);
    let owners_json: Vec<Value> = owners
        .iter()
        .map(|(path, owner)| {
            Value::Obj(BTreeMap::from([
                ("path".to_owned(), Value::Str(path.clone())),
                ("owner".to_owned(), Value::Str(owner.clone())),
            ]))
        })
        .collect();
    let abstained_paths: Vec<Value> = paths
        .iter()
        .filter(|path| attested_owner(path).is_none())
        .map(|path| Value::Str(path.clone()))
        .collect();

    Ok(Value::Obj(BTreeMap::from([
        ("kind".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("paths".to_owned(), Value::Num(paths.len() as u64)),
        ("attested".to_owned(), Value::Num(owners.len() as u64)),
        (
            "abstained".to_owned(),
            Value::Num(abstained_paths.len() as u64),
        ),
        ("owners".to_owned(), Value::Arr(owners_json)),
        ("abstained_paths".to_owned(), Value::Arr(abstained_paths)),
        ("guessed".to_owned(), Value::Bool(false)),
    ])))
}
