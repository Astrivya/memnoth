//! Wave-6 F14 — architecture drift alarms.
//!
//! This is a pure core. It answers one narrow question: when an architecture
//! rule is reported as drifting, which alarms exist and what state is each one
//! in? Every input arrives as a value; there is no I/O, no clock, no network and
//! no model work.
//!
//! The module is self-contained — it depends only on `anyhow` and `serde_json`
//! and names no other module — so it can be compiled on its own or pulled into
//! a test directly with `#[path]`.
//!
//! # Alarm rules
//!
//! * [`raise`] adds one alarm per rule. Raising a rule that already has an
//!   alarm is a no-op, so a repeated drift report cannot pile up duplicates.
//!   Each new alarm gets a stable, sequential id and starts live: neither
//!   acknowledged nor suppressed.
//! * [`ack`] records that a human has seen a live alarm. It is idempotent and
//!   takes a live alarm out of the active set, but it does not seal it.
//! * [`suppress`] is terminal: it clears any acknowledgement and seals the
//!   alarm. A sealed alarm can never be acknowledged afterwards and never
//!   re-enters the active set; suppressing it again is a no-op.
//! * An alarm is *active* only while it is neither acknowledged nor suppressed.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-drift-alarms/1";

/// One architecture drift alarm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alarm {
    /// Stable machine id, assigned in raise order.
    pub id: String,
    /// The architecture rule this alarm reports as drifting.
    pub rule: String,
    /// Whether a human has acknowledged the alarm.
    pub acknowledged: bool,
    /// Whether the alarm has been suppressed (a terminal, sealed state).
    pub suppressed: bool,
}

impl Alarm {
    /// Build a fresh, live alarm for `rule` with the given id.
    fn new(id: String, rule: &str) -> Self {
        Self {
            id,
            rule: rule.to_owned(),
            acknowledged: false,
            suppressed: false,
        }
    }

    /// An alarm is active only while nobody has acknowledged or suppressed it.
    pub fn active(&self) -> bool {
        !self.acknowledged && !self.suppressed
    }

    /// The auditable receipt callers actually see for this alarm.
    pub fn to_receipt(&self) -> Value {
        json!({
            "id": self.id,
            "rule": self.rule,
            "acknowledged": self.acknowledged,
            "suppressed": self.suppressed,
            "active": self.active(),
        })
    }
}

/// Raise one alarm for `rule` in `alarms`.
///
/// Idempotent per rule: a rule that already has an alarm is left untouched, so
/// a repeated drift report never creates a duplicate. A new alarm starts live.
pub fn raise(alarms: &mut Vec<Alarm>, rule: &str) {
    if alarms.iter().any(|alarm| alarm.rule == rule) {
        return;
    }
    let id = format!("drift-{:04}", alarms.len() + 1);
    alarms.push(Alarm::new(id, rule));
}

/// Acknowledge a live alarm.
///
/// Idempotent. A suppressed (sealed) alarm cannot be acknowledged: the call is
/// a no-op on it, so suppression stays authoritative.
pub fn ack(a: &mut Alarm) {
    if a.suppressed {
        return;
    }
    a.acknowledged = true;
}

/// Suppress an alarm, sealing it.
///
/// Terminal and idempotent: any acknowledgement is cleared and the alarm stays
/// suppressed. A sealed alarm cannot be re-opened by a later [`ack`].
pub fn suppress(a: &mut Alarm) {
    a.acknowledged = false;
    a.suppressed = true;
}

/// CLI-shaped entry point: apply a set of drift reports and alarm actions and
/// return the resulting alarm register as a receipt.
///
/// Input is an object with two optional fields:
///
/// * `rules` — an array of rule names to [`raise`].
/// * `actions` — an array of `{"op": "ack"|"suppress", "rule": "..."}` applied
///   in order to the alarm for that rule.
///
/// Errors on malformed input, an unknown op, or an action naming a rule with no
/// alarm, so a bad call can never be mistaken for a healthy, empty register.
pub fn run(args: &Value) -> Result<Value> {
    let mut alarms: Vec<Alarm> = Vec::new();

    if let Some(rules) = args.get("rules") {
        let rules = rules
            .as_array()
            .ok_or_else(|| anyhow!("'rules' must be an array"))?;
        for rule in rules {
            let rule = rule
                .as_str()
                .ok_or_else(|| anyhow!("each rule must be a string"))?;
            raise(&mut alarms, rule);
        }
    }

    if let Some(actions) = args.get("actions") {
        let actions = actions
            .as_array()
            .ok_or_else(|| anyhow!("'actions' must be an array"))?;
        for action in actions {
            let op = action
                .get("op")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("each action needs an 'op' string"))?;
            let rule = action
                .get("rule")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("each action needs a 'rule' string"))?;
            let alarm = alarms
                .iter_mut()
                .find(|alarm| alarm.rule == rule)
                .ok_or_else(|| anyhow!("no alarm for rule '{rule}'"))?;
            match op {
                "ack" => ack(alarm),
                "suppress" => suppress(alarm),
                other => return Err(anyhow!("unknown alarm op '{other}'")),
            }
        }
    }

    let active = alarms.iter().filter(|alarm| alarm.active()).count();
    let acknowledged = alarms.iter().filter(|alarm| alarm.acknowledged).count();
    let suppressed = alarms.iter().filter(|alarm| alarm.suppressed).count();
    let receipts: Vec<Value> = alarms.iter().map(Alarm::to_receipt).collect();

    Ok(json!({
        "kind": "drift_alarms",
        "schema": SCHEMA,
        "raised": alarms.len(),
        "active": active,
        "acknowledged": acknowledged,
        "suppressed": suppressed,
        "alarms": receipts,
    }))
}
