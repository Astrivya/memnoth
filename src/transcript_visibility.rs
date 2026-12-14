//! Wave-6 F154 — transcript visibility narrowing core.
//!
//! One bounded slice of the console/web-correctness item: narrow a requested
//! set of transcripts to the ones a named viewer may see. Each transcript
//! carries its own explicit `allowed_viewers` list; a viewer sees a transcript
//! only when it is named there, so absence is a denial and never a default.
//! The rule is deliberately minimal — no role hierarchy is inferred here.
//!
//! Every decision is recorded in an `audit_read` block, including a denial and
//! a refusal, so a narrowed-away read leaves a row instead of a hole in the
//! trail. An empty viewer is refused by name: there is no identity to narrow
//! against. A repeated transcript id is refused by name because the set is no
//! longer addressable. With no transcripts requested the receipt is honest
//! unverifiability, not an empty pass.
//!
//! Pure: no files, no network, no clock, no authentication. The caller supplies
//! an already-authenticated viewer string and the transcript grants as
//! [`Value`]; this module authenticates nobody. It is std-only and defines its
//! own JSON-shaped [`Value`] and [`Result`] so it can be compiled and tested on
//! its own with `rustc --test`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-transcript-visibility/1";

/// Action recorded in the `audit_read` block of every receipt.
pub const AUDIT_ACTION: &str = "transcript.read";

/// A transcript and the viewers explicitly allowed to see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    /// Stable transcript identity.
    pub id: String,
    /// Viewers explicitly granted visibility of this transcript.
    pub allowed_viewers: Vec<String>,
}

impl Transcript {
    /// A transcript with the given id and granted viewers.
    pub fn new(id: impl Into<String>, allowed_viewers: Vec<String>) -> Self {
        Self {
            id: id.into(),
            allowed_viewers,
        }
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order and a receipt renders identically however it was built.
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
    /// Read a field from an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(map) => map.get(key),
            _ => None,
        }
    }

    /// Borrow as a string, when that is the variant.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow as an array, when that is the variant.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Compact canonical JSON: object keys sorted, no insignificant whitespace.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_canonical(self, &mut out);
        out
    }
}

/// Why CLI-shaped arguments could not be read as a visibility narrowing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// An error with a human-readable cause.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The cause.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, Error>;

/// Build an object value from key/value pairs.
fn obj(entries: &[(&str, Value)]) -> Value {
    Value::Obj(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

/// Whether a viewer is named in a transcript's explicit grant list.
///
/// Both sides are trimmed; there is no case folding and no hierarchy. An
/// empty viewer never matches, because an unnamed identity has no grant.
fn granted(viewer: &str, transcript: &Transcript) -> bool {
    !viewer.is_empty()
        && transcript
            .allowed_viewers
            .iter()
            .any(|allowed| allowed.trim() == viewer)
}

/// Build the `audit_read` block shared by every receipt this module emits.
fn audit_read(viewer: &str, decisions: Vec<Value>, decision: &str) -> Value {
    obj(&[
        ("recorded", Value::Bool(true)),
        ("action", Value::Str(AUDIT_ACTION.to_string())),
        ("actor", Value::Str(viewer.to_string())),
        ("decisions", Value::Arr(decisions)),
        ("decision", Value::Str(decision.to_string())),
    ])
}

/// Narrow `transcripts` to those `viewer` may see, recording every decision.
///
/// A viewer sees only a transcript that names it in `allowed_viewers`. The
/// receipt lists visible and denied ids, and `audit_read` carries one `allow`
/// or `deny` row per requested transcript. An empty viewer and a repeated id
/// are named refusals; no transcripts is an honest unverified receipt.
pub fn check(viewer: &str, transcripts: &[Transcript]) -> Value {
    let viewer = viewer.trim();
    if viewer.is_empty() {
        return obj(&[
            ("schema", Value::Str(SCHEMA.to_string())),
            ("viewer", Value::Str(String::new())),
            ("requested_count", Value::Num(0)),
            ("visible_count", Value::Num(0)),
            ("denied_count", Value::Num(0)),
            ("visible_ids", Value::Arr(Vec::new())),
            ("denied_ids", Value::Arr(Vec::new())),
            ("audit_read", audit_read("", Vec::new(), "refuse")),
            ("passed", Value::Bool(false)),
            ("verified", Value::Bool(false)),
            ("status", Value::Str("refused".to_string())),
            (
                "reason",
                Value::Str("viewer is empty: no identity to narrow against".to_string()),
            ),
        ]);
    }

    if transcripts.is_empty() {
        return obj(&[
            ("schema", Value::Str(SCHEMA.to_string())),
            ("viewer", Value::Str(viewer.to_string())),
            ("requested_count", Value::Num(0)),
            ("visible_count", Value::Num(0)),
            ("denied_count", Value::Num(0)),
            ("visible_ids", Value::Arr(Vec::new())),
            ("denied_ids", Value::Arr(Vec::new())),
            ("audit_read", audit_read(viewer, Vec::new(), "none")),
            ("passed", Value::Bool(false)),
            ("verified", Value::Bool(false)),
            ("status", Value::Str("unverified".to_string())),
            (
                "reason",
                Value::Str(
                    "no transcripts requested: unverified; empty evidence never passes".to_string(),
                ),
            ),
        ]);
    }

    let mut seen = BTreeSet::new();
    for transcript in transcripts {
        if transcript.id.trim().is_empty() {
            return obj(&[
                ("schema", Value::Str(SCHEMA.to_string())),
                ("viewer", Value::Str(viewer.to_string())),
                ("requested_count", Value::Num(0)),
                ("visible_count", Value::Num(0)),
                ("denied_count", Value::Num(0)),
                ("visible_ids", Value::Arr(Vec::new())),
                ("denied_ids", Value::Arr(Vec::new())),
                ("audit_read", audit_read(viewer, Vec::new(), "refuse")),
                ("passed", Value::Bool(false)),
                ("verified", Value::Bool(false)),
                ("status", Value::Str("refused".to_string())),
                (
                    "reason",
                    Value::Str("a transcript id is empty: the set is not addressable".to_string()),
                ),
            ]);
        }
        if !seen.insert(transcript.id.as_str()) {
            let reason = format!("duplicate transcript id '{}'", transcript.id);
            return obj(&[
                ("schema", Value::Str(SCHEMA.to_string())),
                ("viewer", Value::Str(viewer.to_string())),
                ("requested_count", Value::Num(0)),
                ("visible_count", Value::Num(0)),
                ("denied_count", Value::Num(0)),
                ("visible_ids", Value::Arr(Vec::new())),
                ("denied_ids", Value::Arr(Vec::new())),
                ("audit_read", audit_read(viewer, Vec::new(), "refuse")),
                ("passed", Value::Bool(false)),
                ("verified", Value::Bool(false)),
                ("status", Value::Str("refused".to_string())),
                ("reason", Value::Str(reason)),
            ]);
        }
    }

    let mut visible = Vec::new();
    let mut denied = Vec::new();
    let mut decisions = Vec::new();
    for transcript in transcripts {
        let allowed = granted(viewer, transcript);
        decisions.push(obj(&[
            ("id", Value::Str(transcript.id.clone())),
            (
                "decision",
                Value::Str(if allowed { "allow" } else { "deny" }.to_string()),
            ),
        ]));
        if allowed {
            visible.push(Value::Str(transcript.id.clone()));
        } else {
            denied.push(Value::Str(transcript.id.clone()));
        }
    }

    let visible_count = visible.len() as u64;
    let denied_count = denied.len() as u64;
    let requested_count = transcripts.len() as u64;
    let reason = format!(
        "viewer '{viewer}' sees {visible_count} of {requested_count} requested transcript(s); {denied_count} denied"
    );

    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("viewer", Value::Str(viewer.to_string())),
        ("requested_count", Value::Num(requested_count)),
        ("visible_count", Value::Num(visible_count)),
        ("denied_count", Value::Num(denied_count)),
        ("visible_ids", Value::Arr(visible)),
        ("denied_ids", Value::Arr(denied)),
        ("audit_read", audit_read(viewer, decisions, "allow")),
        ("passed", Value::Bool(true)),
        ("verified", Value::Bool(true)),
        ("status", Value::Str("pass".to_string())),
        ("reason", Value::Str(reason)),
    ])
}

/// CLI-shaped entry point: read `viewer` and `transcripts` from an object and
/// return the narrowing receipt.
///
/// `viewer` is required — without an authenticated identity nothing is
/// narrowed. `transcripts` is an array of objects carrying an `id` string and
/// an `allowed_viewers` array of strings. A missing or null array means no
/// evidence and yields the honest unverified receipt. A malformed entry is an
/// error naming its index.
pub fn run(args: &Value) -> Result<Value> {
    let viewer = args
        .get("viewer")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("missing 'viewer' string"))?;
    let transcripts = match args.get("transcripts") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_transcript(item, index))
            .collect::<Result<Vec<Transcript>>>()?,
        Some(_) => return Err(Error::new("`transcripts` must be an array")),
    };
    Ok(check(viewer, &transcripts))
}

/// Read one transcript object, refusing malformed entries by index.
fn parse_transcript(value: &Value, index: usize) -> Result<Transcript> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(format!("transcript {index} is missing an 'id' string")))?;
    let allowed = match value.get("allowed_viewers") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_string).ok_or_else(|| {
                    Error::new(format!(
                        "transcript {index} has a non-string 'allowed_viewers' entry"
                    ))
                })
            })
            .collect::<Result<Vec<String>>>()?,
        Some(_) => {
            return Err(Error::new(format!(
                "transcript {index} 'allowed_viewers' must be an array"
            )));
        }
    };
    Ok(Transcript::new(id, allowed))
}

/// Write one value as compact canonical JSON.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Str(text) => write_quoted(text, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Obj(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_quoted(key, out);
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

/// Write a quoted JSON string, escaping the characters that must not appear
/// literally.
fn write_quoted(text: &str, out: &mut String) {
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
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}
