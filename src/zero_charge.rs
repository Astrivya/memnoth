//! Wave-6 F99 — Zero-charge metering for hosted calls.
//!
//! A hosted call is metered only when it is admitted. A call that is refused
//! (denied) or that is only a discovery/read-only probe performs no metered
//! work, so it must cost zero micros. This module is the single, pure source
//! of truth for that rule: no files, no network, no clock, no model.
//!
//! The unit matches the published meter definition: one admitted hosted call
//! is 200 micros; every non-admitted category stays at zero. A CLI caller
//! reads an `outcome` name from a JSON object and turns it into an auditable
//! receipt with [`run`]. The receipt states the charge *and* why it was or was
//! not charged, so a free call is reported rather than silently omitted.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-zero-charge/1";

/// The only metered outcome: one admitted hosted call costs 200 micros.
pub const ADMITTED_MICROS: u64 = 200;

/// Refused, discovery and other non-admitted calls are unmetered.
pub const UNMETERED_MICROS: u64 = 0;

/// The metering bucket a hosted call ended in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallOutcome {
    /// The call was admitted and did real work; the only charged outcome.
    Admitted,
    /// The call was refused (denied); nothing ran, so nothing is charged.
    Refused,
    /// The call was a discovery/read-only probe; it is unmetered.
    Discovery,
}

impl CallOutcome {
    /// Stable machine-readable name for this outcome.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Refused => "refused",
            Self::Discovery => "discovery",
        }
    }

    /// Why this outcome is charged or not, stated explicitly for audits.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Admitted => "admitted hosted call is the metering unit",
            Self::Refused => "refused call ran no work and is unmetered",
            Self::Discovery => "discovery probe is unmetered",
        }
    }

    /// Build the auditable receipt callers actually see.
    pub fn to_receipt(self) -> Value {
        let charge = micros(&self);
        json!({
            "schema": SCHEMA,
            "outcome": self.as_str(),
            "admitted": matches!(self, Self::Admitted),
            "micros": charge,
            "charged": charge > 0,
            "reason": self.reason(),
        })
    }
}

/// Charge in micros for `o`.
///
/// Only an admitted hosted call is metered (200 micros); a refused or
/// discovery call costs zero. This is the one place the rule lives, so a
/// denied or discovery call can never be charged by accident.
pub fn micros(o: &CallOutcome) -> u64 {
    match o {
        CallOutcome::Admitted => ADMITTED_MICROS,
        CallOutcome::Refused | CallOutcome::Discovery => UNMETERED_MICROS,
    }
}

/// Parse an outcome name. Unknown names are an error rather than a silent
/// default: an unrecognised outcome must never quietly become a free call.
fn parse(name: &str) -> Result<CallOutcome> {
    match name {
        "admitted" => Ok(CallOutcome::Admitted),
        "refused" => Ok(CallOutcome::Refused),
        "discovery" => Ok(CallOutcome::Discovery),
        other => Err(anyhow!("unknown call outcome '{other}'")),
    }
}

/// CLI-shaped entry point: read an `outcome` string from a JSON object and
/// return its metering receipt.
///
/// Errors when `outcome` is missing, not a string, or not a known outcome, so
/// malformed input can never be mistaken for an unmetered (free) call.
pub fn run(args: &Value) -> Result<Value> {
    let name = args
        .get("outcome")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'outcome' string"))?;
    Ok(parse(name)?.to_receipt())
}
