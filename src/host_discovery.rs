//! Wave-6 MC-32 — host discovery: classify candidates into confidence tiers.
//!
//! A [`Candidate`] is one place a host might be, together with the evidence
//! already gathered for it: whether the path exists, whether its version
//! checks out, and whether the environment names it. This module does no
//! probing of its own — it never touches the filesystem, the environment or
//! a subprocess — it only classifies the evidence a caller supplies, so a
//! tier can always be traced back to the named signals behind it.
//!
//! [`tier`] is the whole rule, and it is monotone in the evidence: more
//! signals can only raise a candidate, never lower it.
//!
//! * `Confirmed` — exists, version checks out, and the environment names it.
//! * `Likely` — exists and its version checks out, but nothing names it.
//! * `Possible` — it exists, with no corroborating signal.
//! * `Unknown` — it does not exist; any other signal on its own is not
//!   enough, because version or naming evidence for a path that is not
//!   there describes nothing.
//!
//! [`discover`] groups candidates by tier and names, per candidate, exactly
//! the evidence signals that are present. [`run`] is the JSON entry point:
//! it parses candidates out of a [`Value`] and returns the same grouped
//! receipt. Missing or malformed evidence fields read as absent — fail
//! closed, never invented — and a missing or blank path is refused.
//!
//! The module is `std`-only — it defines its own [`Value`] and [`Result`] —
//! so it can be compiled and tested with plain `rustc` and needs no manifest
//! change to be pulled into another crate or a test by `#[path]`.

use std::collections::BTreeMap;

/// Schema tag carried in every receipt emitted by [`run`] and [`discover`].
pub const SCHEMA: &str = "mn-host-discovery/1";

/// The four tiers, strongest first. Every receipt carries all four, even
/// when empty, so a reader can tell "measured, none found" from "not asked".
pub const TIERS: [&str; 4] = ["Confirmed", "Likely", "Possible", "Unknown"];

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
/// bytes are refused too, so a lossy parse cannot be mistaken for a
/// discovery result.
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

/// One candidate host location and the evidence gathered for it.
///
/// Every flag is a measured signal, not a guess: `exists` says the path is
/// there, `version_ok` says what is there is an acceptable version, and
/// `env_named` says the environment names this path. A flag the caller did
/// not measure is `false` here, which is the fail-closed reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The candidate path, echoed verbatim in every receipt row.
    pub path: String,
    /// The path exists.
    pub exists: bool,
    /// What is at the path is an acceptable version.
    pub version_ok: bool,
    /// The environment names this path.
    pub env_named: bool,
}

/// The confidence tier `c`'s evidence earns it.
///
/// `Confirmed` iff it exists, its version checks out and the environment
/// names it; `Likely` iff it exists and its version checks out; `Possible`
/// iff it exists; otherwise `Unknown`. Version or naming evidence on a
/// path that does not exist never raises a candidate out of `Unknown`.
pub fn tier(c: &Candidate) -> &str {
    if c.exists && c.version_ok && c.env_named {
        "Confirmed"
    } else if c.exists && c.version_ok {
        "Likely"
    } else if c.exists {
        "Possible"
    } else {
        "Unknown"
    }
}

/// The evidence signals present for `c`, by field name, in field order.
fn evidence(c: &Candidate) -> Vec<Value> {
    let mut named = Vec::new();
    if c.exists {
        named.push(Value::Str("exists".to_owned()));
    }
    if c.version_ok {
        named.push(Value::Str("version_ok".to_owned()));
    }
    if c.env_named {
        named.push(Value::Str("env_named".to_owned()));
    }
    named
}

/// One receipt row for `c`: its path, its tier, every signal as measured,
/// and the names of the signals that are present.
fn entry(c: &Candidate) -> Value {
    Value::Obj(BTreeMap::from([
        ("path".to_owned(), Value::Str(c.path.clone())),
        ("tier".to_owned(), Value::Str(tier(c).to_owned())),
        ("exists".to_owned(), Value::Bool(c.exists)),
        ("version_ok".to_owned(), Value::Bool(c.version_ok)),
        ("env_named".to_owned(), Value::Bool(c.env_named)),
        ("evidence".to_owned(), Value::Arr(evidence(c))),
    ]))
}

/// Group candidates by tier, with a count per tier.
///
/// Every tier is present even when empty, and an empty input yields four
/// empty groups and four zero counts — measured nothing, not a fabricated
/// candidate and not a missing section. Input order is kept within a tier.
pub fn discover(cands: &[Candidate]) -> Value {
    let mut groups: BTreeMap<String, Vec<Value>> = TIERS
        .iter()
        .map(|name| ((*name).to_owned(), Vec::new()))
        .collect();
    for c in cands {
        groups
            .get_mut(tier(c))
            .expect("tier names one of the four groups")
            .push(entry(c));
    }

    let counts: BTreeMap<String, Value> = TIERS
        .iter()
        .map(|name| {
            (
                (*name).to_owned(),
                Value::Num(groups.get(*name).map_or(0, Vec::len) as u64),
            )
        })
        .collect();
    let tiers: BTreeMap<String, Value> = groups
        .into_iter()
        .map(|(name, rows)| (name, Value::Arr(rows)))
        .collect();

    Value::Obj(BTreeMap::from([
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("total".to_owned(), Value::Num(cands.len() as u64)),
        ("counts".to_owned(), Value::Obj(counts)),
        ("tiers".to_owned(), Value::Obj(tiers)),
    ]))
}

/// Parse one candidate object. A missing or non-boolean signal reads as
/// absent — no evidence is invented — while a missing or blank path is
/// refused, because a row without a path names nothing.
fn parse_candidate(value: &Value, index: usize) -> Result<Candidate> {
    let path = value
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("candidate {index} must carry a path string"))?;
    if path.trim().is_empty() {
        return Err(format!("candidate {index} path must not be blank"));
    }
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    Ok(Candidate {
        path: path.to_owned(),
        exists: flag("exists"),
        version_ok: flag("version_ok"),
        env_named: flag("env_named"),
    })
}

/// Build a discovery receipt from JSON args.
///
/// Args are either an object with a `candidates` array, or the `candidates`
/// array itself. Each candidate is an object with a non-blank `path` string
/// and the boolean signals `exists`, `version_ok` and `env_named`; a signal
/// that is absent or not a boolean counts as absent. The receipt is the
/// [`discover`] grouping: schema, total, a count per tier, and tiers holding
/// one row per candidate with its evidence named. An empty array is an
/// honest empty receipt, while missing or malformed args are refused rather
/// than yielding a partial one.
pub fn run(args: &Value) -> Result<Value> {
    let raw = match args {
        Value::Arr(values) => values.as_slice(),
        _ => args
            .get("candidates")
            .ok_or_else(|| "args must carry a candidates array".to_owned())?
            .as_array()
            .ok_or_else(|| "candidates must be an array".to_owned())?,
    };

    let mut cands = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        cands.push(parse_candidate(item, index)?);
    }
    Ok(discover(&cands))
}
