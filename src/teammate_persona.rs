//! Wave-6 F87 — synthetic teammate personas (bounded, I/O-free core).
//!
//! Contract derived from F87 in `research/roadmap/wave6-build-backlog.md`:
//! the feature emits *persona cards*, and its proof gate is "zero
//! impersonation incidents (halt rule)". A card is therefore admitted only
//! when it is explicitly and unmistakably synthetic — a `synthetic` flag that
//! is exactly true, plus a non-empty label and role. [`run`] halts the whole
//! input the moment a card could be mistaken for a real person: a missing or
//! false `synthetic` flag, or an empty label/role, is a named refusal rather
//! than a card that ships. That is the halt rule in its smallest testable
//! form; no admitted card can impersonate because every admitted card is
//! stamped `kind: "synthetic"`.
//!
//! An empty card list is an honest empty receipt: zero cards, no error.
//!
//! std-only so it can be compiled and tested on its own with a plain
//! `rustc --test`; the crate wires it in with `pub mod teammate_persona;` in
//! `lib.rs`.

use std::fmt::Write as _;

/// Schema tag written into every persona-card receipt this module emits.
pub const SCHEMA: &str = "mn-teammate-persona/1";

/// One candidate persona card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// Short name for the persona.
    pub label: String,
    /// What role the persona stands in for.
    pub role: String,
    /// Must be exactly true for the card to be admitted.
    pub synthetic: bool,
}

impl Card {
    /// Read a [`Card`] from a JSON-shaped value. The `synthetic` field must be
    /// a boolean; a missing field reads as false, which the halt rule then
    /// refuses. A missing label or role is an error, not a guess.
    pub fn from_value(value: &Value) -> Result<Self> {
        let label = value
            .get("label")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("card.label must be a string"))?
            .to_owned();
        let role = value
            .get("role")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("card.role must be a string"))?
            .to_owned();
        let synthetic = value
            .get("synthetic")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(Self {
            label,
            role,
            synthetic,
        })
    }

    /// The named reason this card would halt, or `None` when it is admitted.
    pub fn halt_reason(&self) -> Option<&'static str> {
        if !self.synthetic {
            return Some("impersonation halt: card is not marked synthetic");
        }
        if self.label.trim().is_empty() {
            return Some("impersonation halt: card has an empty label");
        }
        if self.role.trim().is_empty() {
            return Some("impersonation halt: card has an empty role");
        }
        None
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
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
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }

    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// Render one admitted card. The `synthetic` stamp is part of the card text
/// so a reader never has to consult another field to know it is not a person.
fn render_card(card: &Card) -> String {
    format!("{} (synthetic) — {}", card.label, card.role)
}

/// Build a receipt from cards that have already been admitted.
pub fn cards(cards: &[Card]) -> Value {
    let rendered = cards
        .iter()
        .map(|card| {
            Value::Obj(vec![
                field("label", Value::Str(card.label.clone())),
                field("role", Value::Str(card.role.clone())),
                field("synthetic", Value::Bool(card.synthetic)),
                field("kind", Value::Str("synthetic".to_owned())),
                field("card", Value::Str(render_card(card))),
            ])
        })
        .collect::<Vec<_>>();
    Value::Obj(vec![
        field("schema", Value::Str(SCHEMA.to_owned())),
        field("card_count", Value::Num(cards.len() as u64)),
        field("synthetic_count", Value::Num(cards.len() as u64)),
        field("cards", Value::Arr(rendered)),
    ])
}

/// Error returned when the halt rule fires or a card is malformed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// CLI-shaped entry point: admit the persona cards in `args`.
///
/// Accepted shapes are `{"cards": [...]}` or a bare array of cards. An empty
/// list is an honest empty receipt. The first card that is not explicitly
/// synthetic (or has an empty label/role) halts the whole run — zero
/// impersonation incidents means no such card is ever emitted.
pub fn run(args: &Value) -> Result<Value> {
    let values: &[Value] = match args {
        Value::Arr(items) => items.as_slice(),
        Value::Obj(_) => match args.get("cards") {
            Some(Value::Arr(items)) => items.as_slice(),
            Some(_) => return Err(Error::new("'cards' must be an array of cards")),
            None => return Err(Error::new("persona cards need a 'cards' array")),
        },
        _ => return Err(Error::new("persona cards need a 'cards' array")),
    };

    let admitted = values
        .iter()
        .map(Card::from_value)
        .collect::<Result<Vec<_>>>()?;
    for card in &admitted {
        if let Some(reason) = card.halt_reason() {
            return Err(Error::new(reason));
        }
    }
    Ok(cards(&admitted))
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Str(s) => write_json_string(s, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, val)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
