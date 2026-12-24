//! Wave-6 F69 — key inheritance and the dead-man switch: the timer alone never releases.
//!
//! A switch names a deadline and the heirs who may receive a key after it.
//! [`may_release`] is the whole rule and it is a conjunction: the deadline
//! must have been reached *and* an heir must have acted to claim the release.
//! Expiry by itself releases nothing, so a missed heartbeat, a long trip and a
//! dead machine all look the same to the timer — and none of them hands a key
//! to whoever happens to notice first.
//!
//! [`heartbeat`] is how the owner postpones that moment: each heartbeat
//! records liveness and pushes the deadline out by [`HEARTBEAT_EXTEND_MS`].
//!
//! The module is pure: no files, no network, no clock read inside
//! [`may_release`]. A caller supplies `now_ms` and whether an heir acted, and
//! turns the verdict into an auditable receipt with [`run`].

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-key-inheritance/1";

/// How far one heartbeat pushes the deadline out: thirty days, in milliseconds.
pub const HEARTBEAT_EXTEND_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// Reason code when release is allowed: deadline reached and an heir acted.
pub const REASON_HEIR_AFTER_DEADLINE: &str = "heir_after_deadline";
/// Reason code when the deadline has passed but no heir acted.
pub const REASON_TIMER_ALONE_NEVER_RELEASES: &str = "timer_alone_never_releases";
/// Reason code when the deadline has not been reached yet.
pub const REASON_DEADLINE_NOT_REACHED: &str = "deadline_not_reached";
/// Reason code for a receipt produced by recording a heartbeat.
pub const REASON_HEARTBEAT_RECORDED: &str = "heartbeat_recorded";

/// A dead-man switch over a key: who may claim it, and from when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    /// Earliest instant, in milliseconds since the epoch, at which an heir
    /// may claim the key. Reaching it never releases anything on its own.
    pub deadline_ms: u64,
    /// Identifiers of the heirs entitled to claim the key after the deadline.
    pub heirs: Vec<String>,
    /// How many heartbeats the owner has recorded against this switch.
    pub heartbeats: u64,
}

impl Switch {
    /// Read a [`Switch`] from a JSON object with `deadline_ms`, `heirs` and
    /// `heartbeats` fields. `deadline_ms` is required; `heirs` defaults to an
    /// empty list and `heartbeats` to zero when absent, but a field that is
    /// present with the wrong type is an error, not a silent default.
    pub fn from_value(value: &Value) -> Result<Self> {
        let deadline_ms = value
            .get("deadline_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("switch.deadline_ms must be an unsigned integer"))?;
        let heirs = match value.get("heirs") {
            None => Vec::new(),
            Some(Value::Array(rows)) => rows
                .iter()
                .map(|row| {
                    row.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| anyhow!("switch.heirs entries must be strings"))
                })
                .collect::<Result<Vec<_>>>()?,
            Some(_) => anyhow::bail!("switch.heirs must be an array"),
        };
        let heartbeats = match value.get("heartbeats") {
            None => 0,
            Some(row) => row
                .as_u64()
                .ok_or_else(|| anyhow!("switch.heartbeats must be an unsigned integer"))?,
        };
        Ok(Self {
            deadline_ms,
            heirs,
            heartbeats,
        })
    }
}

/// Whether the key under `s` may be released at `now_ms`.
///
/// Both halves of the rule must hold: the deadline must have been reached
/// (`now_ms >= s.deadline_ms`) *and* an heir must have acted
/// (`released_by_heir`). The timer alone is never enough — a switch whose
/// deadline passed with no heir action stays locked.
pub fn may_release(s: &Switch, now_ms: u64, released_by_heir: bool) -> bool {
    released_by_heir && now_ms >= s.deadline_ms
}

/// Record a heartbeat from the owner: count it and extend the deadline.
///
/// Each heartbeat postpones the deadline by [`HEARTBEAT_EXTEND_MS`], so an
/// owner who keeps checking in keeps the switch from ever becoming claimable.
pub fn heartbeat(s: &mut Switch) {
    s.heartbeats = s.heartbeats.saturating_add(1);
    s.deadline_ms = s.deadline_ms.saturating_add(HEARTBEAT_EXTEND_MS);
}

/// Stable reason code and human reason for a verdict, so a refusal always
/// says which half of the rule failed.
fn verdict(s: &Switch, now_ms: u64, released_by_heir: bool) -> (&'static str, String) {
    if may_release(s, now_ms, released_by_heir) {
        (
            REASON_HEIR_AFTER_DEADLINE,
            format!(
                "deadline {} reached at {} and an heir acted; release allowed",
                s.deadline_ms, now_ms
            ),
        )
    } else if now_ms >= s.deadline_ms {
        (
            REASON_TIMER_ALONE_NEVER_RELEASES,
            format!(
                "deadline {} reached at {} but no heir acted; the timer alone never releases",
                s.deadline_ms, now_ms
            ),
        )
    } else {
        (
            REASON_DEADLINE_NOT_REACHED,
            format!(
                "deadline {} not reached at {}; release refused",
                s.deadline_ms, now_ms
            ),
        )
    }
}

/// Receipt for a release check against `s` at `now_ms`.
pub fn receipt(s: &Switch, now_ms: u64, released_by_heir: bool) -> Value {
    let (reason_code, reason) = verdict(s, now_ms, released_by_heir);
    json!({
        "schema": SCHEMA,
        "op": "check",
        "may_release": may_release(s, now_ms, released_by_heir),
        "released_by_heir": released_by_heir,
        "now_ms": now_ms,
        "deadline_ms": s.deadline_ms,
        "deadline_reached": now_ms >= s.deadline_ms,
        "heirs": s.heirs,
        "heartbeats": s.heartbeats,
        "heartbeat_extend_ms": HEARTBEAT_EXTEND_MS,
        "reason_code": reason_code,
        "reason": reason,
    })
}

/// Read the switch from an arguments object: a nested `switch` object, or the
/// switch fields flat at the top level.
fn switch_from(args: &Value) -> Result<Switch> {
    Switch::from_value(args.get("switch").unwrap_or(args))
}

/// CLI-shaped entry point: check a release or record a heartbeat from JSON.
///
/// Accepted shapes share a switch (`{"switch": {...}}` or the switch fields
/// flat at the top level):
///   * `{"op":"check","now_ms":…,"released_by_heir":bool, …}` — the default op;
///     returns the [`receipt`]. `released_by_heir` defaults to `false`, so an
///     omitted heir action can never release by accident.
///   * `{"op":"heartbeat", …}` — records one heartbeat, extending the deadline
///     by [`HEARTBEAT_EXTEND_MS`], and returns the updated switch fields.
pub fn run(args: &Value) -> Result<Value> {
    let op = args.get("op").and_then(Value::as_str).unwrap_or("check");
    let mut switch = switch_from(args)?;
    match op {
        "check" => {
            let now_ms = args
                .get("now_ms")
                .and_then(Value::as_u64)
                .ok_or_else(|| anyhow!("missing 'now_ms' unsigned integer"))?;
            let released_by_heir = args
                .get("released_by_heir")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(receipt(&switch, now_ms, released_by_heir))
        }
        "heartbeat" => {
            let before = switch.deadline_ms;
            heartbeat(&mut switch);
            let now_ms = args.get("now_ms").and_then(Value::as_u64).unwrap_or(0);
            let released_by_heir = args
                .get("released_by_heir")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(json!({
                "schema": SCHEMA,
                "op": "heartbeat",
                "may_release": may_release(&switch, now_ms, released_by_heir),
                "released_by_heir": released_by_heir,
                "now_ms": now_ms,
                "deadline_ms": switch.deadline_ms,
                "previous_deadline_ms": before,
                "deadline_reached": now_ms >= switch.deadline_ms,
                "heirs": switch.heirs,
                "heartbeats": switch.heartbeats,
                "heartbeat_extend_ms": HEARTBEAT_EXTEND_MS,
                "reason_code": REASON_HEARTBEAT_RECORDED,
                "reason": format!(
                    "heartbeat {} recorded; deadline extended from {} to {}",
                    switch.heartbeats, before, switch.deadline_ms
                ),
            }))
        }
        other => Err(anyhow!("unknown key-inheritance op '{other}'")),
    }
}
