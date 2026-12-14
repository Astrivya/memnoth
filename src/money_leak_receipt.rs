//! Wave-6 P0-12 — money-leak tranche: CLI-side receipt checker.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it grades caller-supplied ledger events against
//! a narrow idempotency-and-floor rule and returns a receipt. It never grants
//! a balance, debits a wallet, freezes a bucket, reserves a budget or proves a
//! gate passed. The caller supplies applied keys, event refs, balances,
//! amounts and reservation states.
//!
//! The narrow rule mirrors the recorded money-integrity contract. A replayed
//! activation key or event ref is a no-op, not a second effect. An activation
//! without a payment reference is refused. A debit against a zero balance or
//! above the caller's held reservation is refused. A welcome grant is limited
//! by both the org and user latches the caller supplies. A settled refund is
//! terminal: a later settle is a no-op and a later freeze is refused. Every
//! amount and key is caller-supplied data; no price, rate or plan figure lives
//! in this module.
//!
//! Std-only, with its own `Value` and `Result`, so it compiles and tests with
//! plain `rustc`; no workspace crate is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-money-leak/1";

/// Result type local to this module so [`run`] compiles on its own with plain
/// `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// A small JSON-shaped value, insertion ordered so receipts render identically
/// on every run. Maps to `serde_json::Value` at the crate edge.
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
    /// Read an object field by name; non-objects have no fields.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }
}

fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

/// One caller-described ledger event. All amounts are caller inputs.
#[derive(Debug, Clone, PartialEq)]
struct Event {
    kind: String,
    key: String,
    payment_id: String,
    org_welcomed: bool,
    user_welcomed: bool,
    balance_micros: u64,
    amount_micros: u64,
    held_micros: u64,
    state: String,
}

#[derive(Debug, Clone, PartialEq)]
struct Grade {
    index: usize,
    outcome: &'static str,
    reason: Option<&'static str>,
}

/// Neutral receipt: no events were supplied, so no ledger rule was graded.
fn no_events() -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(false)),
        field("status", s("no ledger evidence")),
        field("events_checked", n(0)),
        field("effects_applied", n(0)),
        field("replays", n(0)),
        field("first_reason", Value::Null),
        field("refusals", Value::Arr(Vec::new())),
        field("checked", b(false)),
        field("receipt_only", b(true)),
    ])
}

/// Grade the caller's ledger events against the money-integrity rule.
///
/// Fields: `applied_period_keys` and `applied_event_refs` (arrays of strings),
/// and `events` (an array of objects). Each event has `kind` (one of
/// `activate`, `debit`, `welcome`, `refund_freeze`, `settle_refund`) and `key`
/// (a non-empty string), plus optional caller-supplied `payment_id` (string),
/// `org_welcomed`/`user_welcomed` (booleans), `balance_micros`, `amount_micros`
/// and `held_micros` (numbers), and `state` (string). An absent, null or empty
/// `events` array yields the honest-empty receipt; a malformed event is a
/// named error with no receipt.
///
/// A refusal is named as `missing_payment_id`, `zero_balance_refused`,
/// `over_reservation`, `velocity_refused` or `settled_terminal`. A replay ends
/// in `replay_noop` (no effect) and a conforming new event in `applied`. An
/// event that applies joins the caller's applied set for the rest of the batch,
/// so a later event with the same key is a replay. These words describe the
/// supplied evidence; nothing is granted, debited or frozen here.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("money_leak_receipt: arguments must be an object".to_owned());
    }
    let items = match args.get("events") {
        None | Some(Value::Null) => return Ok(no_events()),
        Some(Value::Arr(items)) if items.is_empty() => return Ok(no_events()),
        Some(Value::Arr(items)) => items,
        Some(_) => return Err("money_leak_receipt: 'events' must be an array".to_owned()),
    };
    let mut period_keys = string_set(args, "applied_period_keys")?;
    let mut event_refs = string_set(args, "applied_event_refs")?;
    let mut welcomed: Vec<String> = Vec::new();

    let mut grades = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let event = parse_event(item, &format!("events[{index}]"))?;
        let result = grade(&event, index, &period_keys, &event_refs, &welcomed)?;
        // An applied event joins the caller's applied set, so a later event
        // with the same key is a replay rather than a second effect.
        if result.outcome == "applied" {
            match event.kind.as_str() {
                "activate" => period_keys.push(event.key.clone()),
                "welcome" => welcomed.push(event.key.clone()),
                _ => event_refs.push(event.key.clone()),
            }
        }
        grades.push(result);
    }

    let first_reason = grades.iter().find_map(|grade| grade.reason.map(s));
    let effects = grades
        .iter()
        .filter(|grade| grade.outcome == "applied")
        .count();
    let replays = grades
        .iter()
        .filter(|grade| grade.outcome == "replay_noop")
        .count();
    let refusals = Value::Arr(
        grades
            .iter()
            .filter_map(|grade| {
                grade.reason.map(|reason| {
                    Value::Obj(vec![
                        field("index", n(grade.index as u64)),
                        field("reason", s(reason)),
                    ])
                })
            })
            .collect(),
    );

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(first_reason.is_none())),
        field(
            "status",
            s(if first_reason.is_none() {
                "conforms"
            } else {
                "refused"
            }),
        ),
        field("events_checked", n(grades.len() as u64)),
        field("effects_applied", n(effects as u64)),
        field("replays", n(replays as u64)),
        field("first_reason", first_reason.unwrap_or(Value::Null)),
        field("refusals", refusals),
        field("checked", b(true)),
        field("receipt_only", b(true)),
    ]))
}

/// Apply one event's rule, in the order the integrity checks run.
fn grade(
    event: &Event,
    index: usize,
    period_keys: &[String],
    event_refs: &[String],
    welcomed: &[String],
) -> Result<Grade> {
    let g = |outcome, reason| Grade {
        index,
        outcome,
        reason,
    };
    match event.kind.as_str() {
        "activate" => {
            if period_keys.contains(&event.key) {
                Ok(g("replay_noop", None))
            } else if event.payment_id.is_empty() {
                Ok(g("refused", Some("missing_payment_id")))
            } else {
                Ok(g("applied", None))
            }
        }
        "debit" => {
            if event_refs.contains(&event.key) {
                Ok(g("replay_noop", None))
            } else if event.balance_micros == 0 {
                Ok(g("refused", Some("zero_balance_refused")))
            } else if event.amount_micros > event.held_micros {
                Ok(g("refused", Some("over_reservation")))
            } else {
                Ok(g("applied", None))
            }
        }
        "welcome" => {
            if welcomed.contains(&event.key) {
                Ok(g("replay_noop", None))
            } else if event.org_welcomed || event.user_welcomed {
                Ok(g("refused", Some("velocity_refused")))
            } else {
                Ok(g("applied", None))
            }
        }
        "refund_freeze" => {
            if event.state == "settled" {
                Ok(g("refused", Some("settled_terminal")))
            } else if event_refs.contains(&event.key) {
                Ok(g("replay_noop", None))
            } else {
                Ok(g("applied", None))
            }
        }
        "settle_refund" => {
            if event.state == "settled" {
                Ok(g("replay_noop", None))
            } else {
                Ok(g("applied", None))
            }
        }
        other => Err(format!("money_leak_receipt: unknown kind '{other}'")),
    }
}

fn parse_event(value: &Value, label: &str) -> Result<Event> {
    if !matches!(value, Value::Obj(_)) {
        return Err(format!("money_leak_receipt: {label} must be an object"));
    }
    Ok(Event {
        kind: required_string(value, "kind", label)?,
        key: required_string(value, "key", label)?,
        payment_id: optional_string(value, "payment_id", label)?,
        org_welcomed: optional_bool(value, "org_welcomed", label)?,
        user_welcomed: optional_bool(value, "user_welcomed", label)?,
        balance_micros: optional_num(value, "balance_micros", label)?,
        amount_micros: optional_num(value, "amount_micros", label)?,
        held_micros: optional_num(value, "held_micros", label)?,
        state: optional_string(value, "state", label)?,
    })
}

fn string_set(args: &Value, key: &str) -> Result<Vec<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item {
                    Value::Str(text) if !text.is_empty() => out.push(text.clone()),
                    Value::Str(_) => {
                        return Err(format!(
                            "money_leak_receipt: {key}[{index}] must not be empty"
                        ));
                    }
                    _ => {
                        return Err(format!(
                            "money_leak_receipt: {key}[{index}] must be a string"
                        ));
                    }
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!("money_leak_receipt: '{key}' must be an array")),
    }
}

fn required_string(object: &Value, key: &str, label: &str) -> Result<String> {
    match object.get(key) {
        Some(Value::Str(text)) if !text.is_empty() => Ok(text.clone()),
        Some(Value::Str(_)) => Err(format!(
            "money_leak_receipt: {label}.{key} must not be empty"
        )),
        Some(_) => Err(format!(
            "money_leak_receipt: {label}.{key} must be a string"
        )),
        None => Err(format!("money_leak_receipt: {label}.{key} is required")),
    }
}

fn optional_string(object: &Value, key: &str, label: &str) -> Result<String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::Str(text)) => Ok(text.clone()),
        Some(_) => Err(format!(
            "money_leak_receipt: {label}.{key} must be a string"
        )),
    }
}

fn optional_bool(object: &Value, key: &str, label: &str) -> Result<bool> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!(
            "money_leak_receipt: {label}.{key} must be a boolean"
        )),
    }
}

fn optional_num(object: &Value, key: &str, label: &str) -> Result<u64> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Num(value)) => Ok(*value),
        Some(_) => Err(format!(
            "money_leak_receipt: {label}.{key} must be a number"
        )),
    }
}
