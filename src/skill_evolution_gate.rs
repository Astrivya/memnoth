//! Wave-6 F84 — skill evolution: the bounded promote/rollback gate.
//!
//! The item's proof gate is "precision at the bar; rollback drill clean".
//! This module is the I/O-free core of that gate. It computes the measured
//! precision with its denominator and checks recorded rollback events; it
//! never claims the bar is met.
//!
//! The contract enforced here:
//!
//! - a patch is data until a named human promotes it; the proposer cannot
//!   promote its own patch;
//! - promotion needs a completed shadow trial, a non-empty replay set and no
//!   unresolved counterevidence; a higher-risk class needs elevated approval;
//! - automation may only demote — every uphill move carries a promoter name;
//! - a rollback is a recorded channel event that re-points to a prior digest
//!   while the bad version stays in history, and must carry an actor and a
//!   reason;
//! - the receipt reconciles `proposed = promoted + refused + held`.
//!
//! [`run`] reads `{"proposals": [...], "rollbacks": [...]}` and returns one
//! named receipt, or an error and no receipt on malformed input.
//!
//! Pure over its arguments: no vault, channel store, clock, network or model.
//! Self-contained (standard library only) so a test can include it by path
//! before any `lib.rs` wiring is applied.

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-skill-evolution-gate/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// The risk classes a patch may carry, in ascending order of blast radius.
const RISK_CLASSES: &[&str] = &[
    "evidence-repair",
    "scope-narrow",
    "step-change",
    "requires-change",
];

/// One proposal handed to [`decide`].
struct Proposal<'a> {
    attempted: bool,
    shadow: &'a str,
    replay_nonempty: bool,
    counterevidence_open: bool,
    proposer: &'a str,
    promoter: Option<&'a str>,
    risk_class: &'a str,
    elevated_approval: bool,
}

/// Decide one proposal. A refusal reason is returned as data; malformed
/// fields are rejected earlier, when the row is parsed.
fn decide(proposal: Proposal<'_>) -> (&'static str, Option<&'static str>) {
    let Proposal {
        attempted,
        shadow,
        replay_nonempty,
        counterevidence_open,
        proposer,
        promoter,
        risk_class,
        elevated_approval,
    } = proposal;
    if !attempted {
        return ("held", None);
    }
    if promoter.is_none_or(|name| name.trim().is_empty()) {
        return ("refused", Some("promoter-required"));
    }
    if promoter == Some(proposer) {
        return ("refused", Some("proposer-is-promoter"));
    }
    if shadow != "trialled" {
        return ("refused", Some("shadow-not-trialled"));
    }
    if !replay_nonempty {
        return ("refused", Some("empty-replay-set"));
    }
    if counterevidence_open {
        return ("refused", Some("counterevidence-open"));
    }
    if risk_class == "requires-change" && !elevated_approval {
        return ("refused", Some("elevated-approval-required"));
    }
    ("promoted", None)
}

/// Decide all proposals and check all rollback events, returning the
/// reconciliation receipt.
///
/// Accepted shape: `{"proposals": [{"id", "risk_class", "shadow",
/// "replay_nonempty", "counterevidence_open", "proposer", "promoter",
/// "elevated_approval" (optional), "attempted" (optional)}], "rollbacks":
/// [{"from_digest", "to_digest", "actor", "reason"}]}`.
///
/// `precision` is emitted as a numerator and denominator, never as a bare
/// percentage, and is null when no proposal was supplied. `rollback_drill_clean`
/// is null when no rollback event was supplied — an empty drill is not a
/// passed drill.
///
/// # Errors
///
/// Returns an error and emits no receipt when a required field is missing or
/// malformed, when a risk class or shadow verdict is unknown, or when a
/// rollback field is blank. Each error names the offending row and field.
pub fn run(args: &Value) -> Result<Value> {
    let proposals = match get(args, "proposals") {
        Some(value) => array_field(value, "proposals")?,
        None => return Err("missing 'proposals' array".to_owned()),
    };
    let rollbacks = match get(args, "rollbacks") {
        Some(value) => array_field(value, "rollbacks")?,
        None => return Err("missing 'rollbacks' array".to_owned()),
    };

    let mut rows = Vec::with_capacity(proposals.len());
    let (mut promoted, mut refused, mut held) = (0_u64, 0_u64, 0_u64);
    for (index, proposal) in proposals.iter().enumerate() {
        let at = format!("proposals[{index}]");
        if !matches!(proposal, Value::Obj(_)) {
            return Err(format!("{at} must be an object"));
        }
        let id = nonblank_str(get(proposal, "id"), &format!("{at}.id"))?.to_owned();
        let risk_class = nonblank_str(get(proposal, "risk_class"), &format!("{at}.risk_class"))?;
        if !RISK_CLASSES.contains(&risk_class) {
            return Err(format!("{at}.risk_class is unknown: {risk_class}"));
        }
        let shadow = nonblank_str(get(proposal, "shadow"), &format!("{at}.shadow"))?;
        if !matches!(shadow, "trialled" | "untrialled" | "failed") {
            return Err(format!(
                "{at}.shadow must be trialled, untrialled or failed"
            ));
        }
        let replay_nonempty = bool_field(
            get(proposal, "replay_nonempty"),
            &format!("{at}.replay_nonempty"),
        )?;
        let counterevidence_open = bool_field(
            get(proposal, "counterevidence_open"),
            &format!("{at}.counterevidence_open"),
        )?;
        let proposer =
            nonblank_str(get(proposal, "proposer"), &format!("{at}.proposer"))?.to_owned();
        let promoter = match get(proposal, "promoter") {
            None | Some(Value::Null) => None,
            Some(Value::Str(name)) => Some(name.as_str()),
            Some(_) => return Err(format!("{at}.promoter must be a string or null")),
        };
        let elevated_approval = match get(proposal, "elevated_approval") {
            None => false,
            Some(value) => bool_field(Some(value), &format!("{at}.elevated_approval"))?,
        };
        let attempted = match get(proposal, "attempted") {
            None => false,
            Some(value) => bool_field(Some(value), &format!("{at}.attempted"))?,
        };

        let (state, reason) = decide(Proposal {
            attempted,
            shadow,
            replay_nonempty,
            counterevidence_open,
            proposer: &proposer,
            promoter,
            risk_class,
            elevated_approval,
        });
        match state {
            "promoted" => promoted += 1,
            "refused" => refused += 1,
            _ => held += 1,
        }
        rows.push(Value::Obj(vec![
            field("id", s(&id)),
            field("risk_class", s(risk_class)),
            field("state", s(state)),
            field("reason", reason.map_or(Value::Null, s)),
        ]));
    }

    let mut events = Vec::with_capacity(rollbacks.len());
    for (index, rollback) in rollbacks.iter().enumerate() {
        let at = format!("rollbacks[{index}]");
        if !matches!(rollback, Value::Obj(_)) {
            return Err(format!("{at} must be an object"));
        }
        let from = nonblank_str(get(rollback, "from_digest"), &format!("{at}.from_digest"))?;
        let to = nonblank_str(get(rollback, "to_digest"), &format!("{at}.to_digest"))?;
        let actor = nonblank_str(get(rollback, "actor"), &format!("{at}.actor"))?;
        let reason = nonblank_str(get(rollback, "reason"), &format!("{at}.reason"))?;
        events.push(Value::Obj(vec![
            field("from_digest", s(from)),
            field("to_digest", s(to)),
            field("actor", s(actor)),
            field("reason", s(reason)),
            field("bad_version_kept", b(true)),
        ]));
    }

    let proposed = proposals.len() as u64;
    let reconciled = proposed == promoted + refused + held;
    let precision = if proposed == 0 {
        (Value::Null, Value::Null)
    } else {
        (n(promoted), n(proposed))
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("empty", b(proposals.is_empty() && rollbacks.is_empty())),
        field("proposed", n(proposed)),
        field("promoted", n(promoted)),
        field("refused", n(refused)),
        field("held", n(held)),
        field("precision_num", precision.0),
        field("precision_den", precision.1),
        field("reconciled", b(reconciled)),
        field(
            "rollback_drill_clean",
            (!rollbacks.is_empty())
                .then_some(true)
                .map_or(Value::Null, b),
        ),
        field("proposals", Value::Arr(rows)),
        field("rollback_events", Value::Arr(events)),
    ]))
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

/// Read an object field by name.
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn nonblank_str<'a>(value: Option<&'a Value>, what: &str) -> Result<&'a str> {
    match value {
        Some(Value::Str(text)) if !text.trim().is_empty() => Ok(text),
        _ => Err(format!("{what} must be a non-empty string")),
    }
}

fn bool_field(value: Option<&Value>, what: &str) -> Result<bool> {
    match value {
        Some(Value::Bool(flag)) => Ok(*flag),
        _ => Err(format!("{what} must be a boolean")),
    }
}

fn array_field<'a>(value: &'a Value, what: &str) -> Result<&'a [Value]> {
    match value {
        Value::Arr(items) => Ok(items),
        _ => Err(format!("{what} must be an array")),
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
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
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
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
        Value::Num(number) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{number}");
        }
        Value::Str(text) => write_json_string(text, out),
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

fn write_json_string(text: &str, out: &mut String) {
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
            c if c < '\u{20}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
