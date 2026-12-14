//! Wave-6 F168 — GTM programmes pack: cadence from shipped proof artefacts only.
//!
//! A programme is only claimed when it names the shipped proof artefact
//! that backs it. [`readiness`] takes the programmes a pack says it runs,
//! how often each must run (`cadence_days`), and when each last ran
//! (`last_run_ms`), and reports — for that exact set, at a given clock
//! reading — how many are artefact-backed, how many are gaps because the
//! artefact is missing, and how many are overdue. A missing or blank
//! artefact is listed by id as a gap and is never counted as backed or
//! claimed: no metre is borrowed from another programme, and no count in
//! the receipt names a result no artefact shipped for.
//!
//! `ready` is strict: it needs at least one programme, every programme
//! artefact-backed, and no programme past its cadence. Empty input is a
//! gap, not a pass. The due instant itself is not yet overdue; only a
//! clock reading strictly past it is.
//!
//! [`run`] is the CLI-shaped entry point. It reads an object with a
//! `programmes` array of `{id, artefact, cadence_days, last_run_ms}` rows
//! and an optional `now_ms` (default 0), then returns the same receipt as
//! [`readiness`]. A malformed row is an error rather than a skipped
//! programme: a programme that cannot be read must not vanish from the
//! count.
//!
//! The module is std-only — it defines its own [`Value`] and JSON parser —
//! so it compiles under plain `rustc --test tests/gtm_programmes.rs` with
//! no external crates. The crate wires it in with
//! `pub mod gtm_programmes;` in `lib.rs`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Schema tag carried on every receipt this module emits.
pub const SCHEMA: &str = "mn-gtm-programmes/1";

/// Milliseconds in one day, the unit programme cadences are expressed in.
pub const DAY_MS: u64 = 86_400_000;

/// Error type kept local so the module needs no dependency crate.
pub type Result<T> = std::result::Result<T, String>;

/// A self-contained, canonical JSON-shaped value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

impl Value {
    /// Named field of an object, or `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(fields) => fields.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    /// Compact JSON with object keys sorted, so a receipt has one wire form.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_value(self, &mut out);
        out
    }
}

fn object(fields: &[(&str, Value)]) -> Value {
    Value::Obj(
        fields
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

/// One GTM programme and the proof artefact that backs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Programme {
    /// Stable identity of the programme, echoed into every receipt row.
    pub id: String,
    /// The shipped proof artefact naming this programme's evidence.
    /// `None` — or a blank string — is a gap: the programme is never
    /// counted as artefact-backed or claimed.
    pub artefact: Option<String>,
    /// How often the programme must run, in days.
    pub cadence_days: u64,
    /// Last run time, in milliseconds since the Unix epoch. `0` reads as
    /// never run and is overdue against any later clock reading whose
    /// cadence window has passed.
    pub last_run_ms: u64,
}

impl Programme {
    pub fn new(
        id: impl Into<String>,
        artefact: Option<String>,
        cadence_days: u64,
        last_run_ms: u64,
    ) -> Self {
        Self {
            id: id.into(),
            artefact,
            cadence_days,
            last_run_ms,
        }
    }

    /// Whether the programme names a shipped proof artefact. A missing or
    /// whitespace-only artefact never qualifies.
    pub fn is_artefact_backed(&self) -> bool {
        self.artefact
            .as_deref()
            .is_some_and(|artefact| !artefact.trim().is_empty())
    }

    /// The clock reading at which the next run falls due.
    pub fn due_ms(&self) -> u64 {
        self.last_run_ms
            .saturating_add(self.cadence_days.saturating_mul(DAY_MS))
    }

    /// Whether the programme is overdue at `now_ms`. The due instant
    /// itself is not yet overdue; only a clock reading strictly past it is.
    pub fn is_overdue(&self, now_ms: u64) -> bool {
        now_ms > self.due_ms()
    }
}

/// Report GTM programme readiness for a slice of programmes at `now_ms`.
///
/// `total` is the denominator for both counts: `artefact_backed` — also
/// reported as `claimed`, since only an artefact-backed programme may be
/// claimed — is counted against `total`, and the rest are named in
/// `gap_programmes`. A programme past its cadence is named in
/// `overdue_programmes` whether or not it is backed, so a gap can never
/// hide an overdue run. Per-programme rows mirror the same decisions, so
/// the receipt can be checked rather than trusted.
pub fn readiness(ps: &[Programme], now_ms: u64) -> Value {
    let mut backed = 0u64;
    let mut overdue = 0u64;
    let mut gap_programmes = Vec::new();
    let mut overdue_programmes = Vec::new();
    let mut rows = Vec::new();

    for programme in ps {
        let is_backed = programme.is_artefact_backed();
        let is_overdue = programme.is_overdue(now_ms);
        if is_backed {
            backed += 1;
        } else {
            gap_programmes.push(Value::Str(programme.id.clone()));
        }
        if is_overdue {
            overdue += 1;
            overdue_programmes.push(Value::Str(programme.id.clone()));
        }
        let status = match (is_backed, is_overdue) {
            (false, true) => "gap_overdue",
            (false, false) => "gap",
            (true, true) => "overdue",
            (true, false) => "ok",
        };
        rows.push(object(&[
            ("id", Value::Str(programme.id.clone())),
            (
                "artefact",
                match &programme.artefact {
                    Some(artefact) => Value::Str(artefact.clone()),
                    None => Value::Null,
                },
            ),
            ("artefact_backed", Value::Bool(is_backed)),
            ("claimed", Value::Bool(is_backed)),
            ("cadence_days", Value::Num(programme.cadence_days)),
            ("last_run_ms", Value::Num(programme.last_run_ms)),
            ("due_ms", Value::Num(programme.due_ms())),
            ("overdue", Value::Bool(is_overdue)),
            ("status", Value::Str(status.to_string())),
        ]));
    }

    let total = ps.len() as u64;
    let current = total - overdue;
    let ready = total > 0 && backed == total && overdue == 0;

    object(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("now_ms", Value::Num(now_ms)),
        ("total", Value::Num(total)),
        ("artefact_backed", Value::Num(backed)),
        ("claimed", Value::Num(backed)),
        ("gaps", Value::Num(total - backed)),
        ("overdue", Value::Num(overdue)),
        ("current", Value::Num(current)),
        ("ready", Value::Bool(ready)),
        ("gap_programmes", Value::Arr(gap_programmes)),
        ("overdue_programmes", Value::Arr(overdue_programmes)),
        ("programmes", Value::Arr(rows)),
    ])
}

/// CLI-shaped entry point: read `programmes` and optional `now_ms`, return
/// the [`readiness`] receipt.
///
/// Absent or null `programmes` is an empty set — reported as a gap with
/// `total` 0, not an error. Absent or null `artefact` reads as missing, so
/// the row fails closed as a gap instead of enjoying a default it never
/// earned; absent cadence/run fields read as 0. A row of the wrong shape,
/// or a field of the wrong type, is an error.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("gtm-programmes.run needs a JSON object".to_string());
    }
    let now_ms = parse_u64(args, "now_ms")?.unwrap_or(0);
    let programmes = match args.get("programmes") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(rows)) => rows
            .iter()
            .map(parse_programme)
            .collect::<Result<Vec<_>>>()?,
        Some(_) => return Err("`programmes` must be an array".to_string()),
    };
    Ok(readiness(&programmes, now_ms))
}

/// Convenience wrapper for callers holding JSON text instead of a [`Value`].
pub fn run_json(text: &str) -> Result<Value> {
    let args = from_json(text).ok_or_else(|| "invalid GTM programmes arguments".to_string())?;
    run(&args)
}

/// Decode one `{id, artefact, cadence_days, last_run_ms}` row.
fn parse_programme(row: &Value) -> Result<Programme> {
    let id = row
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "programme.id must be a string".to_string())?
        .to_string();
    let artefact = match row.get("artefact") {
        None | Some(Value::Null) => None,
        Some(Value::Str(text)) => Some(text.clone()),
        Some(_) => return Err("programme.artefact must be a string or null".to_string()),
    };
    Ok(Programme {
        id,
        artefact,
        cadence_days: parse_u64(row, "cadence_days")?.unwrap_or(0),
        last_run_ms: parse_u64(row, "last_run_ms")?.unwrap_or(0),
    })
}

fn parse_u64(obj: &Value, key: &str) -> Result<Option<u64>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("`{key}` must be an unsigned integer")),
    }
}

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => {
            let _ = write!(out, "{number}");
        }
        Value::Str(text) => write_string(text, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, val)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_value(val, out);
            }
            out.push('}');
        }
    }
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Parse JSON text into a [`Value`], or `None` on anything malformed.
pub fn from_json(text: &str) -> Option<Value> {
    let mut parser = Parser {
        chars: text.chars(),
    };
    let value = parser.value()?;
    parser.skip_ws();
    parser.peek().is_none().then_some(value)
}

struct Parser<'a> {
    chars: std::str::Chars<'a>,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<char> {
        self.chars.clone().next()
    }

    fn bump(&mut self) -> Option<char> {
        self.chars.next()
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    fn literal(&mut self, word: &str) -> bool {
        for expected in word.chars() {
            if self.peek() != Some(expected) {
                return false;
            }
            self.bump();
        }
        true
    }

    fn value(&mut self) -> Option<Value> {
        self.skip_ws();
        match self.peek()? {
            'n' if self.literal("null") => Some(Value::Null),
            't' if self.literal("true") => Some(Value::Bool(true)),
            'f' if self.literal("false") => Some(Value::Bool(false)),
            '"' => self.string().map(Value::Str),
            '[' => self.array(),
            '{' => self.object(),
            '0'..='9' => self.number(),
            _ => None,
        }
    }

    fn string(&mut self) -> Option<String> {
        if self.bump()? != '"' {
            return None;
        }
        let mut out = String::new();
        loop {
            match self.bump()? {
                '"' => return Some(out),
                '\\' => match self.bump()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'b' => out.push('\u{08}'),
                    'f' => out.push('\u{0c}'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        let mut code = 0u32;
                        for _ in 0..4 {
                            code = code * 16 + self.bump()?.to_digit(16)?;
                        }
                        out.push(char::from_u32(code)?);
                    }
                    _ => return None,
                },
                c if c < '\u{20}' => return None,
                c => out.push(c),
            }
        }
    }

    fn number(&mut self) -> Option<Value> {
        let mut digits = String::new();
        while matches!(self.peek(), Some('0'..='9')) {
            digits.push(self.bump()?);
        }
        Some(Value::Num(digits.parse().ok()?))
    }

    fn array(&mut self) -> Option<Value> {
        self.bump(); // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.bump();
            return Some(Value::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_ws();
            match self.bump()? {
                ',' => {}
                ']' => return Some(Value::Arr(items)),
                _ => return None,
            }
        }
    }

    fn object(&mut self) -> Option<Value> {
        self.bump(); // '{'
        let mut fields = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.bump();
            return Some(Value::Obj(fields));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.skip_ws();
            if self.bump()? != ':' {
                return None;
            }
            let value = self.value()?;
            fields.insert(key, value);
            self.skip_ws();
            match self.bump()? {
                ',' => {}
                '}' => return Some(Value::Obj(fields)),
                _ => return None,
            }
        }
    }
}
