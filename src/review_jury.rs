//! Wave-6 F37 — code-review jury: a counted verdict with the dissent kept.
//!
//! A juror is `(name, approve, rationale)`: who voted, which way, and why.
//! [`vote`] counts the two sides and returns one receipt carrying the tally,
//! the verdict, and every dissenting vote with the juror's own rationale. A tie
//! is a hung jury: the receipt reports no majority instead of picking a side
//! to make the result look decisive.
//!
//! [`beats_baseline`] is deliberately strict: a score beats a baseline only
//! when it is greater. A tie is not a win and a regression is never reported
//! as an improvement, so a caller cannot congratulate itself on unchanged or
//! worse numbers.
//!
//! [`run`] is the CLI-shaped entry point. It reads an object with a `jurors`
//! array (row objects or `[name, approve, rationale]` triples) and an optional
//! `score`/`baseline` pair, then returns the receipt. Both numbers must be
//! present together: a lone one is an error, not a guessed comparison.
//!
//! The module is std-only — it defines its own [`Value`] and JSON parser — so
//! it compiles under plain `rustc --test tests/review_jury.rs` with no external
//! crates. The crate wires it in with `pub mod review_jury;` in `lib.rs`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Schema tag carried on every receipt this module emits.
pub const SCHEMA: &str = "mn-review-jury/1";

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

/// Count a jury and return its receipt.
///
/// The verdict follows the count strictly: a side wins only with more votes.
/// Dissent is every vote against the majority, each with its own rationale. On
/// a tie there is no verdict to agree with, so every vote is kept as dissent —
/// a hung jury is recorded in full rather than collapsed into a false "winner".
pub fn vote(jurors: &[(String, bool, String)]) -> Value {
    let mut approve = 0u64;
    let mut reject = 0u64;
    for (_, assent, _) in jurors {
        if *assent {
            approve += 1;
        } else {
            reject += 1;
        }
    }

    let (verdict, has_majority, note) = if jurors.is_empty() {
        ("tie", false, "no jurors: no verdict was reached")
    } else if approve > reject {
        ("approve", true, "majority approved")
    } else if reject > approve {
        ("reject", true, "majority rejected")
    } else {
        ("tie", false, "tie: no majority, no verdict was reached")
    };

    let mut dissent = Vec::new();
    for (name, assent, rationale) in jurors {
        let against = match verdict {
            "approve" => !*assent,
            "reject" => *assent,
            _ => true,
        };
        if against {
            let side = if *assent { "approve" } else { "reject" };
            dissent.push(object(&[
                ("juror", Value::Str(name.clone())),
                ("vote", Value::Str(side.to_string())),
                ("rationale", Value::Str(rationale.clone())),
            ]));
        }
    }

    let unanimous = !jurors.is_empty() && (approve == 0 || reject == 0);
    object(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("jurors", Value::Num(jurors.len() as u64)),
        ("approve", Value::Num(approve)),
        ("reject", Value::Num(reject)),
        ("verdict", Value::Str(verdict.to_string())),
        ("has_majority", Value::Bool(has_majority)),
        ("unanimous", Value::Bool(unanimous)),
        ("dissent_count", Value::Num(dissent.len() as u64)),
        ("dissent", Value::Arr(dissent)),
        ("note", Value::Str(note.to_string())),
    ])
}

/// Whether `score` is a strict improvement over `baseline`.
///
/// Equality and regressions both return `false`: an unchanged number is not a
/// win, and a worse number must not be dressed up as progress.
pub fn beats_baseline(score: u64, baseline: u64) -> bool {
    score > baseline
}

fn parse_jurors(args: &Value) -> Result<Vec<(String, bool, String)>> {
    let Some(rows) = args.get("jurors").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            if let Some(parts) = row.as_array() {
                if parts.len() != 3 {
                    return Err(format!(
                        "jurors[{index}] must be [name, approve, rationale]"
                    ));
                }
                let name = parts[0]
                    .as_str()
                    .ok_or_else(|| format!("jurors[{index}] name must be a string"))?;
                let approve = parts[1]
                    .as_bool()
                    .ok_or_else(|| format!("jurors[{index}] approve must be a boolean"))?;
                let rationale = parts[2]
                    .as_str()
                    .ok_or_else(|| format!("jurors[{index}] rationale must be a string"))?;
                Ok((name.to_string(), approve, rationale.to_string()))
            } else {
                let name = row
                    .get("juror")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("jurors[{index}] needs a 'juror' string"))?;
                let approve = row
                    .get("approve")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| format!("jurors[{index}] needs an 'approve' boolean"))?;
                let rationale = row
                    .get("rationale")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("jurors[{index}] needs a 'rationale' string"))?;
                Ok((name.to_string(), approve, rationale.to_string()))
            }
        })
        .collect()
}

/// CLI-shaped entry point: read `jurors`, optional `score`/`baseline`, return
/// the vote receipt with the baseline verdict appended.
///
/// The caller persists nothing: `run` parses a local copy and reports exactly
/// what it counted and compared.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("review-jury.run needs a JSON object".to_string());
    }
    let jurors = parse_jurors(args)?;
    let pair = match (args.get("score"), args.get("baseline")) {
        (None, None) => None,
        (Some(score), Some(baseline)) => Some((
            score
                .as_u64()
                .ok_or_else(|| "'score' must be an unsigned integer".to_string())?,
            baseline
                .as_u64()
                .ok_or_else(|| "'baseline' must be an unsigned integer".to_string())?,
        )),
        _ => {
            return Err("review-jury.run needs both 'score' and 'baseline' or neither".to_string());
        }
    };
    let (score_out, baseline_out, beats, evaluated) = match pair {
        Some((score, baseline)) => (
            Value::Num(score),
            Value::Num(baseline),
            beats_baseline(score, baseline),
            true,
        ),
        None => (Value::Null, Value::Null, false, false),
    };

    let mut receipt = vote(&jurors);
    if let Value::Obj(fields) = &mut receipt {
        fields.insert("score".to_string(), score_out);
        fields.insert("baseline".to_string(), baseline_out);
        fields.insert("beats_baseline".to_string(), Value::Bool(beats));
        fields.insert("baseline_evaluated".to_string(), Value::Bool(evaluated));
    }
    Ok(receipt)
}

/// Convenience wrapper for callers holding JSON text instead of a [`Value`].
pub fn run_json(text: &str) -> Result<Value> {
    let args = from_json(text).ok_or_else(|| "invalid review jury arguments".to_string())?;
    run(&args)
}

/// One-line rendering of a receipt for the text half of an outcome.
pub fn render_receipt(receipt: &Value) -> String {
    let field = |key: &str| {
        receipt
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("unknown")
    };
    let count = |key: &str| receipt.get(key).and_then(Value::as_u64).unwrap_or(0);
    format!(
        "{} {}: {} approve / {} reject, {} dissent ({}) — {}",
        SCHEMA,
        field("verdict"),
        count("approve"),
        count("reject"),
        count("dissent_count"),
        field("note"),
        field("schema"),
    )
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
