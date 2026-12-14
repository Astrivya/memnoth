//! Wave-6 F89 — memory compiler (bounded, I/O-free core).
//!
//! Contract derived from F89 in `research/roadmap/wave6-build-backlog.md`:
//! the feature shows a *compile/retarget diff view*, and its proof gate is
//! "pilots retarget/verify, else collapse to diet". A slot carries a name and
//! a weight against a capacity budget; compiling includes slots in order
//! while they fit and records what was omitted. Retargeting to a smaller
//! budget produces a diff of names added and removed against a previous plan.
//!
//! Verification is explicit: when `verify` is true and a required slot did
//! not fit, the compiler does not pretend the plan is sound — it collapses to
//! a diet plan holding only the required slots and stamps
//! `collapsed_to_diet: true` with a reason. When verification passes, the
//! compiled plan is kept. Malformed input is refused; it is never silently
//! reinterpreted.
//!
//! An empty slot list is an honest empty plan: zero slots, no error.
//!
//! std-only so it can be compiled and tested on its own with a plain
//! `rustc --test`; the crate wires it in with `pub mod memory_compile;` in
//! `lib.rs`.

use std::fmt::Write as _;

/// Schema tag written into every compile receipt this module emits.
pub const SCHEMA: &str = "mn-memory-compile/1";

/// One memory slot competing for the budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub name: String,
    /// This slot's share of the budget. Not a monetary amount.
    pub weight: u64,
    /// A required slot that does not fit triggers the diet fallback.
    pub required: bool,
}

impl Slot {
    pub fn from_value(value: &Value) -> Result<Self> {
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("slot.name must be a string"))?
            .to_owned();
        if name.trim().is_empty() {
            return Err(Error::new("slot.name must not be empty"));
        }
        let weight = value
            .get("weight")
            .and_then(Value::as_u64)
            .ok_or_else(|| Error::new(format!("slot {name:?} has invalid weight")))?;
        let required = match value.get("required") {
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(Error::new(format!(
                    "slot {name:?}.required must be a boolean"
                )));
            }
            None => false,
        };
        Ok(Self {
            name,
            weight,
            required,
        })
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a JSON crate.
/// Maps to `serde_json::Value` at the crate edge.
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

fn names(values: &[String]) -> Value {
    Value::Arr(values.iter().map(|n| Value::Str(n.clone())).collect())
}

/// Compile a plan from `slots` against `budget`, optionally comparing against
/// `previous` names and verifying that required slots survived retargeting.
pub fn compile(slots: &[Slot], budget: u64, previous: Option<&[String]>, verify: bool) -> Value {
    let mut total = 0u64;
    let mut included: Vec<String> = Vec::new();
    let mut omitted: Vec<String> = Vec::new();

    for slot in slots {
        if total.saturating_add(slot.weight) <= budget {
            total = total.saturating_add(slot.weight);
            included.push(slot.name.clone());
        } else {
            omitted.push(slot.name.clone());
        }
    }

    let missing_required = slots
        .iter()
        .filter(|slot| slot.required && omitted.contains(&slot.name))
        .map(|slot| slot.name.clone())
        .collect::<Vec<_>>();

    let collapsed = verify && !missing_required.is_empty();
    let (plan, diet_reason) = if collapsed {
        let required_names = slots
            .iter()
            .filter(|slot| slot.required)
            .map(|slot| slot.name.clone())
            .collect::<Vec<_>>();
        (
            required_names,
            format!(
                "verify failed: {} required slot(s) did not fit",
                missing_required.len()
            ),
        )
    } else {
        (included.clone(), String::new())
    };

    let previous = previous.unwrap_or(&[]);
    let added = plan
        .iter()
        .filter(|name| !previous.contains(name))
        .cloned()
        .collect::<Vec<_>>();
    let removed = previous
        .iter()
        .filter(|name| !plan.contains(name))
        .cloned()
        .collect::<Vec<_>>();

    Value::Obj(vec![
        field("schema", Value::Str(SCHEMA.to_owned())),
        field("budget", Value::Num(budget)),
        field("slot_count", Value::Num(slots.len() as u64)),
        field("included_count", Value::Num(included.len() as u64)),
        field("omitted_count", Value::Num(omitted.len() as u64)),
        field("missing_required", names(&missing_required)),
        field("collapsed_to_diet", Value::Bool(collapsed)),
        field("diet_reason", Value::Str(diet_reason)),
        field("plan", names(&plan)),
        field(
            "diff",
            Value::Obj(vec![
                field("added", names(&added)),
                field("removed", names(&removed)),
            ]),
        ),
        field("previous_count", Value::Num(previous.len() as u64)),
    ])
}

/// Error returned when a compile input is malformed.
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

/// CLI-shaped entry point: compile the plan described by `args`.
///
/// Accepts an object with a `slots` array and a `budget` number, plus
/// optional `previous` (array of names for the retarget diff) and `verify`
/// (boolean). An empty slot list is an honest empty plan. Any malformed slot
/// or budget is refused rather than guessed at.
pub fn run(args: &Value) -> Result<Value> {
    let slots_value = args
        .get("slots")
        .ok_or_else(|| Error::new("compile refused: needs a 'slots' array"))?;
    let values = slots_value
        .as_array()
        .ok_or_else(|| Error::new("compile refused: 'slots' must be an array"))?;
    let budget = args
        .get("budget")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::new("compile refused: needs a 'budget' number"))?;

    let slots = values
        .iter()
        .map(|v| {
            Slot::from_value(v).map_err(|e| Error::new(format!("compile refused: {}", e.message())))
        })
        .collect::<Result<Vec<_>>>()?;

    let previous_names = match args.get("previous") {
        Some(Value::Arr(items)) => Some(
            items
                .iter()
                .map(|item| {
                    item.as_str().map(str::to_owned).ok_or_else(|| {
                        Error::new("compile refused: previous names must be strings")
                    })
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        Some(_) => return Err(Error::new("compile refused: 'previous' must be an array")),
        None => None,
    };
    let verify = match args.get("verify") {
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(Error::new("compile refused: 'verify' must be a boolean")),
        None => false,
    };

    Ok(compile(&slots, budget, previous_names.as_deref(), verify))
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
