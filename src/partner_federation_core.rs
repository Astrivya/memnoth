//! Wave-6 F49 — partner-federated memory.
//!
//! The item's proof gate is "bilateral pilot signs + revokes cleanly", with
//! disclosure certificates named among its inputs. This module is the
//! bounded, I/O-free core of that gate: replay an ordered stream of sign and
//! revoke events into an effective grant state, requiring a disclosure
//! certificate for every sign, and report the active and revoked partners.
//!
//! A partner is active exactly when its latest event is a sign backed by a
//! certificate, and revoked after a revoke event. The core enforces two
//! invariants on the derived state: no active partner lacks a sign, and no
//! revoked partner is active. It does not perform any signing, networking or
//! storage, so it makes no claim about a live pilot — only about the event
//! stream it is given.
//!
//! [`run`] reads `{"events": [{"partner": str, "action": "sign"|"revoke"},
//! ...], "certs": {"partner": "cert-id", ...}}` and returns a named receipt,
//! or an error — never a partial receipt — when a sign has no certificate, an
//! action is unknown, or an entry is malformed.
//!
//! Pure over its arguments: no files, network, clock or model. The module is
//! self-contained (only `anyhow` and `serde_json`) so a test can include it by
//! path before any `lib.rs` wiring is applied.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-partner-federation/1";

/// Grant state a partner can be in after replaying its events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Signed,
    Revoked,
}

/// Replay sign/revoke events into the derived grant state.
///
/// A `sign` needs a non-blank certificate for the partner in `certs`; a
/// `revoke` does not. Re-signing after a revoke starts a fresh active grant,
/// so the latest event decides the state.
fn replay(events: &[Value], certs: &BTreeMap<String, String>) -> Result<BTreeMap<String, State>> {
    let mut state: BTreeMap<String, State> = BTreeMap::new();

    for (index, event) in events.iter().enumerate() {
        let object = event
            .as_object()
            .ok_or_else(|| anyhow!("events[{index}] must be an object"))?;
        let partner = object
            .get("partner")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("events[{index}] missing 'partner'"))?;
        if partner.trim().is_empty() {
            bail!("events[{index}] has a blank partner");
        }
        let action = object
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("events[{index}] missing 'action'"))?;

        match action {
            "sign" => {
                if certs.get(partner).is_none_or(|cert| cert.trim().is_empty()) {
                    bail!("events[{index}] sign for '{partner}' has no disclosure certificate");
                }
                state.insert(partner.to_string(), State::Signed);
            }
            "revoke" => {
                state.insert(partner.to_string(), State::Revoked);
            }
            other => bail!("events[{index}] has unknown action '{other}'"),
        }
    }

    Ok(state)
}

/// Replay federation events and return the effective-grant receipt.
///
/// Accepted shape: `{"events": [{"partner": str, "action": "sign"|"revoke"},
/// ...], "certs": {"partner": "cert-id", ...}}`. `certs` may be omitted when
/// there are no sign events.
///
/// Active partners are those in `Signed` state; revoked partners are those in
/// `Revoked` state, each in deterministic order. With no events both lists are
/// empty and the receipt says so explicitly.
///
/// # Errors
///
/// Returns an error and emits no receipt when `events` is missing or not an
/// array, `certs` is present but not an object, an event is malformed or has
/// an unknown action, or a sign has no disclosure certificate.
pub fn run(args: &Value) -> Result<Value> {
    let raw_events = args
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'events' array"))?;

    let mut certs = BTreeMap::new();
    if let Some(certs_value) = args.get("certs") {
        let object = certs_value
            .as_object()
            .ok_or_else(|| anyhow!("'certs' must be an object"))?;
        for (partner, cert) in object {
            let cert = cert
                .as_str()
                .ok_or_else(|| anyhow!("certs['{partner}'] must be a string"))?;
            certs.insert(partner.clone(), cert.to_string());
        }
    }

    let state = replay(raw_events, &certs)?;

    let active: Vec<&str> = state
        .iter()
        .filter(|(_, value)| **value == State::Signed)
        .map(|(partner, _)| partner.as_str())
        .collect();
    let revoked: Vec<&str> = state
        .iter()
        .filter(|(_, value)| **value == State::Revoked)
        .map(|(partner, _)| partner.as_str())
        .collect();

    // Invariants hold by construction; fail closed if that ever changes.
    if active
        .iter()
        .any(|partner| state.get(*partner) != Some(&State::Signed))
        || revoked
            .iter()
            .any(|partner| state.get(*partner) != Some(&State::Revoked))
    {
        bail!("grant state violates the sign/revoke invariants");
    }

    Ok(json!({
        "schema": SCHEMA,
        "empty": raw_events.is_empty(),
        "event_count": raw_events.len(),
        "active": active,
        "revoked": revoked,
        "clean": true,
    }))
}
