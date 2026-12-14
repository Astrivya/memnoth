//! Wave-6 P0-10 — unpaid-mandate freeze: CLI-side receipt checker.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it grades one caller-supplied mandate and one
//! requested action against a narrow rule and returns a receipt. It never reads
//! a clock, opens a window, mutates a mandate, sweeps a row or proves a gate
//! passed. The caller measures dates, holds balances and decides effects.
//!
//! The narrow rule mirrors the paid-window contract that freezes unpaid
//! mandates to the free tier. A status of `created`, `expired` or anything
//! unrecognised has no paid window: writes and sync bytes are paused, no grace
//! date is promised and seats floor to the free tier, even if the caller
//! claims the window is open. A paid status admits writes only inside the
//! caller-reported window. Reads never depend on payment state. No mandate at
//! all is the free floor, not a debt. Amounts, dates and seat counts are caller
//! inputs; no plan price or entitlement number appears here.
//!
//! Std-only, with its own `Value` and `Result`, so it compiles and tests with
//! plain `rustc`; no workspace crate is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-paid-window/1";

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

/// The caller's stated mandate. `status` null means no mandate exists; the
/// window and date flags are measurements the caller supplies, not decisions.
#[derive(Debug, Clone, PartialEq)]
struct Mandate {
    status: Option<String>,
    window_open: bool,
    date_present: bool,
}

/// Neutral receipt: no mandate was supplied, so nothing was graded.
fn no_mandate() -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(false)),
        field("status", s("no mandate evidence")),
        field("outcome", Value::Null),
        field("reason", Value::Null),
        field("action", Value::Null),
        field("mandate_status", Value::Null),
        field("writes_paused", b(false)),
        field("grace_date_promised", b(false)),
        field("seats_allowed", Value::Null),
        field("checked", b(false)),
        field("receipt_only", b(true)),
    ])
}

fn parse_mandate(value: &Value) -> Result<Mandate> {
    if !matches!(value, Value::Obj(_)) {
        return Err("paid_window_receipt: 'mandate' must be an object".to_owned());
    }
    let status = match value.get("status") {
        Some(Value::Null) => None,
        Some(Value::Str(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::Str(_)) => {
            return Err("paid_window_receipt: mandate.status must not be empty".to_owned());
        }
        Some(_) => {
            return Err("paid_window_receipt: mandate.status must be a string or null".to_owned());
        }
        None => return Err("paid_window_receipt: mandate.status is required".to_owned()),
    };
    Ok(Mandate {
        status,
        window_open: required_bool(value, "window_open", "mandate")?,
        date_present: required_bool(value, "date_present", "mandate")?,
    })
}

/// Grade one caller-supplied mandate and action against the paid-window rule.
///
/// Fields: `mandate` (an object with `status` as a string or null and the
/// measured booleans `window_open` and `date_present`) and `action` (one of
/// `read`, `write`, `sync_bytes`, `seat`). A `seat` action also needs the
/// caller-supplied numbers `seats_claimed` and `free_seat_floor`. An absent or
/// null `mandate`
/// yields the honest-empty receipt; malformed fields are named errors with no
/// receipt.
///
/// `outcome` names the graded case and `reason` names a refusal only. A
/// `created`, `expired` or unrecognised status is frozen: writes and sync are
/// paused, no date is promised, and a claim above the free seat floor is
/// refused as `seat_above_unpaid_floor`. These words describe the supplied
/// evidence; nothing here is persisted or entitled.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("paid_window_receipt: arguments must be an object".to_owned());
    }
    match args.get("mandate") {
        None | Some(Value::Null) => return Ok(no_mandate()),
        Some(Value::Obj(_)) => {}
        Some(_) => return Err("paid_window_receipt: 'mandate' must be an object".to_owned()),
    }
    let mandate = parse_mandate(args.get("mandate").expect("mandate was checked above"))?;
    let action = required_action(args)?;

    // (writes_paused, grace_date_promised, unpaid_floor, outcome)
    let (paused, dated, floor, window_outcome) = match mandate.status.as_deref() {
        None => (false, false, true, "free_floor"),
        Some("active" | "failed" | "cancelled" | "on_hold") => (
            !mandate.window_open,
            mandate.date_present,
            false,
            "paid_status",
        ),
        Some("created" | "expired") | Some(_) => (true, false, true, "unpaid_frozen"),
    };

    let (seats_claimed, free_seat_floor) = if action == "seat" {
        (
            Some(required_num(args, "seats_claimed")?),
            Some(required_num(args, "free_seat_floor")?),
        )
    } else {
        (None, None)
    };

    let (ok, outcome, reason, seats_allowed) = match action.as_str() {
        "read" => (true, "read_independent_of_writes", None, None),
        "write" | "sync_bytes" if paused => {
            let reason = if floor {
                "unpaid_writes_paused"
            } else {
                "write_window_closed"
            };
            (false, "writes_paused", Some(reason), None)
        }
        "write" => (true, "write_window_open", None, None),
        "sync_bytes" => (true, "sync_window_open", None, None),
        "seat" => {
            let claimed = seats_claimed.expect("seat action was parsed above");
            let free = free_seat_floor.expect("seat action was parsed above");
            if floor && claimed > free {
                (
                    false,
                    "seat_refused",
                    Some("seat_above_unpaid_floor"),
                    Some(free),
                )
            } else if floor {
                (true, "seat_floor", None, Some(free))
            } else if paused {
                (
                    false,
                    "seat_refused",
                    Some("write_window_closed"),
                    Some(claimed),
                )
            } else {
                (true, "seat_from_plan", None, Some(claimed))
            }
        }
        _ => return Err(format!("paid_window_receipt: unknown action '{action}'")),
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(ok)),
        field("status", s(if ok { "conforms" } else { "refused" })),
        field("outcome", s(outcome)),
        field("reason", reason.map(s).unwrap_or(Value::Null)),
        field("action", s(&action)),
        field(
            "mandate_status",
            mandate.status.as_deref().map(s).unwrap_or(Value::Null),
        ),
        field("writes_paused", b(paused)),
        field("grace_date_promised", b(dated)),
        field("seats_allowed", seats_allowed.map(n).unwrap_or(Value::Null)),
        field("window_outcome", s(window_outcome)),
        field("checked", b(true)),
        field("receipt_only", b(true)),
    ]))
}

fn required_action(args: &Value) -> Result<String> {
    match args.get("action") {
        Some(Value::Str(name))
            if ["read", "write", "sync_bytes", "seat"].contains(&name.as_str()) =>
        {
            Ok(name.clone())
        }
        Some(Value::Str(name)) => Err(format!("paid_window_receipt: unknown action '{name}'")),
        Some(_) => Err("paid_window_receipt: 'action' must be a string".to_owned()),
        None => Err("paid_window_receipt: 'action' is required".to_owned()),
    }
}

fn required_bool(object: &Value, key: &str, label: &str) -> Result<bool> {
    match object.get(key) {
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!(
            "paid_window_receipt: {label}.{key} must be a boolean"
        )),
        None => Err(format!("paid_window_receipt: {label}.{key} is required")),
    }
}

fn required_num(args: &Value, key: &str) -> Result<u64> {
    match args.get(key) {
        Some(Value::Num(value)) => Ok(*value),
        Some(_) => Err(format!("paid_window_receipt: '{key}' must be a number")),
        None => Err(format!("paid_window_receipt: '{key}' is required")),
    }
}
