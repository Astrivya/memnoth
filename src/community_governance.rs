//! Wave-6 F158 — community and supply governance readiness.
//!
//! A governance claim is only as good as its denominators. [`readiness`]
//! takes the policies a project says it keeps — contributor governance, the
//! open-source policy and the dependency policy among them — and reports,
//! for that exact set, how many are published and how many audits are
//! overdue at a given clock reading. An unpublished policy is listed by id
//! as missing; an audit past its cadence is listed by id as overdue. Neither
//! is silently dropped to make the totals look clean.
//!
//! `ready` is strict: it needs at least one policy, every policy published,
//! and no overdue audit. Empty input is a gap, not a pass.
//!
//! [`run`] is the CLI-shaped entry point. It reads an object with a
//! `policies` array of `{id, published, cadence_days, last_audit_ms}` rows
//! and an optional `now_ms` (default 0), then returns the same receipt as
//! [`readiness`]. A malformed row is an error rather than a skipped policy:
//! a policy that cannot be read must not vanish from the count.
//!
//! The module is std-only — it defines its own [`Value`] and JSON parser —
//! so it compiles under plain `rustc --test tests/community_governance.rs`
//! with no external crates. The crate wires it in with
//! `pub mod community_governance;` in `lib.rs`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Schema tag carried on every receipt this module emits.
pub const SCHEMA: &str = "mn-community-governance/1";

/// Milliseconds in one day, the unit audit cadences are expressed in.
pub const DAY_MS: u64 = 86_400_000;

/// The governance policies this feature tracks. Callers supply rows for
/// these ids; [`readiness`] counts whatever slice it is given.
pub const EXPECTED_POLICIES: [&str; 3] =
    ["contributor-governance", "oss-policy", "dependency-policy"];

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

/// One governance policy and its audit cadence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// Stable identity of the policy, echoed into every receipt row.
    pub id: String,
    /// Whether the policy is published. Unpublished counts as missing.
    pub published: bool,
    /// How often the policy must be audited, in days.
    pub cadence_days: u64,
    /// Last audit time, in milliseconds since the Unix epoch. `0` reads as
    /// never audited and is overdue against any later clock reading whose
    /// cadence window has passed.
    pub last_audit_ms: u64,
}

impl Policy {
    pub fn new(
        id: impl Into<String>,
        published: bool,
        cadence_days: u64,
        last_audit_ms: u64,
    ) -> Self {
        Self {
            id: id.into(),
            published,
            cadence_days,
            last_audit_ms,
        }
    }

    /// The clock reading at which the next audit falls due.
    pub fn due_ms(&self) -> u64 {
        self.last_audit_ms
            .saturating_add(self.cadence_days.saturating_mul(DAY_MS))
    }

    /// Whether the audit is overdue at `now_ms`. The due instant itself is
    /// not yet overdue; only a clock reading strictly past it is.
    pub fn is_overdue(&self, now_ms: u64) -> bool {
        now_ms > self.due_ms()
    }
}

/// Report governance readiness for a slice of policies at `now_ms`.
///
/// `total` is the denominator for both counts: `published` of `total` are
/// published, `current` of `total` have an audit still inside cadence, and
/// the rest are named in `missing_policies` / `overdue_policies`. Per-policy
/// rows mirror the same decisions, so the receipt can be checked rather
/// than trusted.
pub fn readiness(policies: &[Policy], now_ms: u64) -> Value {
    let mut published = 0u64;
    let mut overdue = 0u64;
    let mut missing_policies = Vec::new();
    let mut overdue_policies = Vec::new();
    let mut rows = Vec::new();

    for policy in policies {
        let is_overdue = policy.is_overdue(now_ms);
        if policy.published {
            published += 1;
        } else {
            missing_policies.push(Value::Str(policy.id.clone()));
        }
        if is_overdue {
            overdue += 1;
            overdue_policies.push(Value::Str(policy.id.clone()));
        }
        let status = match (policy.published, is_overdue) {
            (false, true) => "missing_overdue",
            (false, false) => "missing",
            (true, true) => "overdue",
            (true, false) => "ok",
        };
        rows.push(object(&[
            ("id", Value::Str(policy.id.clone())),
            ("published", Value::Bool(policy.published)),
            ("cadence_days", Value::Num(policy.cadence_days)),
            ("last_audit_ms", Value::Num(policy.last_audit_ms)),
            ("due_ms", Value::Num(policy.due_ms())),
            ("overdue", Value::Bool(is_overdue)),
            ("status", Value::Str(status.to_string())),
        ]));
    }

    let total = policies.len() as u64;
    let current = total - overdue;
    let ready = total > 0 && published == total && overdue == 0;

    object(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("now_ms", Value::Num(now_ms)),
        ("total", Value::Num(total)),
        ("published", Value::Num(published)),
        ("missing", Value::Num(total - published)),
        ("overdue", Value::Num(overdue)),
        ("current", Value::Num(current)),
        ("ready", Value::Bool(ready)),
        ("missing_policies", Value::Arr(missing_policies)),
        ("overdue_policies", Value::Arr(overdue_policies)),
        ("policies", Value::Arr(rows)),
    ])
}

/// CLI-shaped entry point: read `policies` and optional `now_ms`, return
/// the [`readiness`] receipt.
///
/// Absent or null `policies` is an empty set — reported as a gap with
/// `total` 0, not an error. Absent `published` on a row reads as
/// unpublished, and absent cadence/audit fields read as 0, so a partial
/// row fails closed instead of enjoying a default it never earned. A row
/// of the wrong shape, or a field of the wrong type, is an error.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("community-governance.run needs a JSON object".to_string());
    }
    let now_ms = parse_u64(args, "now_ms")?.unwrap_or(0);
    let policies = match args.get("policies") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(rows)) => rows.iter().map(parse_policy).collect::<Result<Vec<_>>>()?,
        Some(_) => return Err("`policies` must be an array".to_string()),
    };
    Ok(readiness(&policies, now_ms))
}

/// Convenience wrapper for callers holding JSON text instead of a [`Value`].
pub fn run_json(text: &str) -> Result<Value> {
    let args =
        from_json(text).ok_or_else(|| "invalid community governance arguments".to_string())?;
    run(&args)
}

/// Decode one `{id, published, cadence_days, last_audit_ms}` row.
fn parse_policy(row: &Value) -> Result<Policy> {
    let id = row
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "policy.id must be a string".to_string())?
        .to_string();
    let published = match row.get("published") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err("policy.published must be a boolean".to_string()),
    };
    Ok(Policy {
        id,
        published,
        cadence_days: parse_u64(row, "cadence_days")?.unwrap_or(0),
        last_audit_ms: parse_u64(row, "last_audit_ms")?.unwrap_or(0),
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
