//! Wave-6 MC-26 — honest tool annotations and hints trust core.
//!
//! The contract is the narrow one the backlog item states: the four client
//! hints are carried through, two named claims are corrected to the truth the
//! item gives, annotations take part in a genome pin, and a destructive tool
//! is excluded from the safe-tools and auto-approve admission paths.
//!
//! Nothing here invents a tool's behaviour. The only tools treated as
//! destructive are the four the item names, and the only claim corrected for
//! read-only is the counter-writer the item names. Every correction records
//! the claim before and after plus the rule that changed it. Other policy
//! checks are out of scope: for a non-destructive tool this core reports no
//! exclusion from these two paths, not that some other gate admitted it.
//!
//! A tool's four hints are its annotations for pinning purposes. They must
//! all be present and boolean: a missing or wrongly typed trust claim is
//! refused by name rather than silently defaulted, because a default would
//! be a claim nobody made. The pin is a deterministic digest over the
//! corrected annotations with sorted keys, so a flipped hint changes it.
//!
//! Pure: no files, no network, no clock, no state. The crate wires it in with
//! `pub mod annotations_hints_trust;` in `lib.rs`; the tests include this file
//! by path so they also run under a plain `rustc --test`.

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-annotations-hints-trust/1";

/// Label of the pin method, written beside the pin so a reader knows what
/// the digest covers and how it was computed.
pub const PIN_METHOD: &str = "fnv1a64-canonical-v1";

/// The four hints carried through to the client tool view. These are wire
/// field names, not prose claims.
pub const HINT_KEYS: [&str; 4] = [
    "readOnlyHint",
    "destructiveHint",
    "idempotentHint",
    "openWorldHint",
];

/// Tools the item names as destructive, so their `destructiveHint` is honest.
pub const DESTRUCTIVE_TOOLS: [&str; 4] = ["forget", "merge", "supersede", "ingest"];

/// The counter writer the item names, whose `readOnlyHint` is corrected.
pub const COUNTER_WRITERS: [&str; 1] = ["access_stats"];

/// Named exclusion written to both admission paths for a destructive tool.
pub const DESTRUCTIVE_EXCLUSION: &str = "destructive-hint";

/// Rule name recorded when a destructive tool's claim is corrected.
pub const RULE_NAMED_DESTRUCTIVE: &str = "named-destructive-tool";

/// Rule name recorded when a counter writer's claim is corrected.
pub const RULE_COUNTER_WRITER: &str = "counter-writer";

/// A small JSON-shaped value so the core needs no JSON crate. Maps to the
/// crate's value type at the edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// The field `key` of an object value; `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The boolean of a boolean value.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The fields of an object value.
    pub fn as_obj(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Obj(fields) => Some(fields),
            _ => None,
        }
    }

    /// The items of an array value.
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }
}

impl std::ops::Index<&str> for Value {
    type Output = Value;

    /// The field `key` of an object value, or null when absent. Lets a test
    /// read `receipt["schema"]` without unwrapping each field.
    fn index(&self, key: &str) -> &Value {
        static NULL: Value = Value::Null;
        self.get(key).unwrap_or(&NULL)
    }
}

impl PartialEq<str> for Value {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == Some(other)
    }
}

impl PartialEq<&str> for Value {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == Some(*other)
    }
}

/// Error returned when an input cannot be read safely. The message names the
/// offending tool index and field, so a refusal is explainable.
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

    /// The named cause.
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

/// Result alias used by this module.
pub type Result<T> = std::result::Result<T, Error>;

/// Fold `bytes` into a 64-bit FNV-1a digest.
fn fnv1a(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= *byte as u64;
        *hash = hash.wrapping_mul(0x0010_0000_01b3);
    }
}

/// Digest the corrected annotations of one tool. Keys are sorted so the order
/// a caller lists them in cannot churn the pin; name is framed first so two
/// tools with identical hints do not share a pin.
pub fn annotations_pin(name: &str, hints: &[(String, bool)]) -> String {
    let mut sorted: Vec<&(String, bool)> = hints.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    fnv1a(&mut hash, b"mn-annotations-hints-trust/v1");
    fnv1a(&mut hash, name.as_bytes());
    for (key, value) in sorted {
        fnv1a(&mut hash, key.as_bytes());
        fnv1a(&mut hash, if *value { b"1" } else { b"0" });
    }
    format!("{hash:016x}")
}

/// Read the four hints of one tool. A missing or non-boolean hint is a named
/// refusal: no value is invented for a trust-relevant claim.
fn hints_of(entry: &Value, index: usize) -> Result<Vec<(String, bool)>> {
    let annotations = entry
        .get("annotations")
        .ok_or_else(|| Error::new(format!("tools[{index}] missing annotations")))?;
    let mut hints = Vec::with_capacity(HINT_KEYS.len());
    for key in HINT_KEYS {
        match annotations.get(key) {
            Some(Value::Bool(value)) => hints.push((key.to_string(), *value)),
            Some(_) => {
                return Err(Error::new(format!(
                    "tools[{index}] hint `{key}` must be a boolean"
                )));
            }
            None => {
                return Err(Error::new(format!("tools[{index}] missing hint `{key}`")));
            }
        }
    }
    Ok(hints)
}

/// Apply the two named corrections and record each one. Everything else is
/// left exactly as the caller stated it.
fn correct(name: &str, mut hints: Vec<(String, bool)>) -> (Vec<(String, bool)>, Vec<Value>) {
    let destructive = DESTRUCTIVE_TOOLS.contains(&name);
    let writer = COUNTER_WRITERS.contains(&name);
    let mut corrections = Vec::new();

    for (key, value) in &mut hints {
        if key == "destructiveHint" && destructive && !*value {
            corrections.push(correction(key, *value, true, RULE_NAMED_DESTRUCTIVE));
            *value = true;
        }
        if key == "readOnlyHint" && writer && *value {
            corrections.push(correction(key, *value, false, RULE_COUNTER_WRITER));
            *value = false;
        }
    }
    (hints, corrections)
}

/// One correction record: the claim, its before and after values, and the
/// rule that changed it.
fn correction(key: &str, from: bool, to: bool, rule: &str) -> Value {
    Value::Obj(vec![
        ("hint".to_owned(), Value::Str(key.to_owned())),
        ("from".to_owned(), Value::Bool(from)),
        ("to".to_owned(), Value::Bool(to)),
        ("rule".to_owned(), Value::Str(rule.to_owned())),
    ])
}

/// Build one tool's receipt from its corrected hints.
fn tool_receipt(name: &str, hints: Vec<(String, bool)>, corrections: Vec<Value>) -> Value {
    let destructive = hints
        .iter()
        .find(|(key, _)| key == "destructiveHint")
        .is_some_and(|(_, value)| *value);
    let exclusion = if destructive {
        Value::Str(DESTRUCTIVE_EXCLUSION.to_owned())
    } else {
        Value::Null
    };
    let pin = annotations_pin(name, &hints);

    Value::Obj(vec![
        ("name".to_owned(), Value::Str(name.to_owned())),
        (
            "hints".to_owned(),
            Value::Obj(
                hints
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::Bool(*v)))
                    .collect(),
            ),
        ),
        ("corrections".to_owned(), Value::Arr(corrections)),
        ("destructive".to_owned(), Value::Bool(destructive)),
        ("annotations_pin".to_owned(), Value::Str(pin)),
        (
            "exclusions".to_owned(),
            Value::Obj(vec![
                ("safe_tools".to_owned(), exclusion.clone()),
                ("auto_approve".to_owned(), exclusion),
            ]),
        ),
    ])
}

/// Run the trust core over a batch of tools.
///
/// Input is `{ "tools": [ { "name": <string>,
/// "annotations": { <four hint keys>: <boolean> } } ] }`. An absent or
/// empty `tools` array is an honest empty receipt: no tools, no exclusions,
/// and no claim about admission. A malformed tool is a named refusal.
///
/// The receipt carries `schema`, `pin_method`, `tools`, `count`,
/// `excluded_count` and `corrections_count`. Each tool receipt carries its
/// name, all four hints as stated after correction, the corrections it
/// applied, whether it is destructive, its annotations pin, and the named
/// exclusion on each admission path.
pub fn run(input: &Value) -> Result<Value> {
    let entries: &[Value] = match input.get("tools") {
        None | Some(Value::Null) => &[],
        Some(Value::Arr(items)) => items,
        Some(_) => return Err(Error::new("`tools` must be an array")),
    };

    let mut tools = Vec::with_capacity(entries.len());
    let mut excluded_count = 0u64;
    let mut corrections_count = 0u64;

    for (index, entry) in entries.iter().enumerate() {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new(format!("tools[{index}].name must be a string")))?;
        let hints = hints_of(entry, index)?;
        let (hints, corrections) = correct(name, hints);
        corrections_count += corrections.len() as u64;
        let receipt = tool_receipt(name, hints, corrections);
        if receipt["exclusions"]["safe_tools"].as_str() == Some(DESTRUCTIVE_EXCLUSION) {
            excluded_count += 1;
        }
        tools.push(receipt);
    }

    let count = tools.len() as u64;
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("pin_method".to_owned(), Value::Str(PIN_METHOD.to_owned())),
        ("tools".to_owned(), Value::Arr(tools)),
        ("count".to_owned(), Value::Num(count)),
        ("excluded_count".to_owned(), Value::Num(excluded_count)),
        (
            "corrections_count".to_owned(),
            Value::Num(corrections_count),
        ),
    ]))
}
