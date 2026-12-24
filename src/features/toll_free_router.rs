//! Wave-6 F57 — toll-free inference router policy plane.
//!
//! A team may refuse token tolls in writing. When it has, routing is
//! local-first in the strong sense: every request is forced onto the local
//! lane at zero toll, whatever lane was asked for, so a written refusal can
//! never be overruled by a caller naming the hosted lane.
//!
//! When no toll refusal is in writing, the hosted lane is admitted — but
//! only at its named price. One hosted call costs 200 micros, and the
//! receipt says so in the `micros`, `charged`, `charge` and `reason`
//! fields. A charge is never silent: any receipt that tolls a call names
//! the exact micros it tolls.
//!
//! This module is a pure policy plane: it reads no files, touches no
//! network and holds no state. [`decide`] turns a requested lane and the
//! written-refusal fact into a routing receipt, and [`run`] is its
//! CLI-shaped entry point over a JSON object.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Declared schema of the routing receipt document.
pub const SCHEMA: &str = "mn-toll-free-router/1";

/// The named toll for one admitted hosted call, in micros.
pub const HOSTED_MICROS: u64 = 200;

/// A local call is toll-free: zero micros, always.
pub const LOCAL_MICROS: u64 = 0;

/// The lane a request is routed through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    /// Runs on this machine. Toll-free by construction.
    Local,
    /// Runs hosted. Admitted only at the named charge in [`HOSTED_MICROS`].
    Hosted,
}

impl Lane {
    /// Stable machine-readable name for this lane.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Hosted => "hosted",
        }
    }
}

/// Parse a lane name. Surrounding whitespace and letter case are ignored,
/// so `Hosted` and ` hosted ` name the hosted lane. Anything else is not a
/// lane: it parses to `None` rather than guessing a routing for it.
fn parse_lane(name: &str) -> Option<Lane> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("local") {
        Some(Lane::Local)
    } else if name.eq_ignore_ascii_case("hosted") {
        Some(Lane::Hosted)
    } else {
        None
    }
}

/// One routing decision handed to [`receipt`].
struct Receipt<'a> {
    requested_lane: &'a str,
    lane: &'a str,
    decision: &'a str,
    admitted: bool,
    forced_local: bool,
    toll_refused_in_writing: bool,
    micros: u64,
    charge: &'a str,
    reason: String,
}

/// One routing receipt, in the single shape every branch emits.
fn receipt(r: Receipt<'_>) -> Value {
    let Receipt {
        requested_lane,
        lane,
        decision,
        admitted,
        forced_local,
        toll_refused_in_writing,
        micros,
        charge,
        reason,
    } = r;
    json!({
        "schema": SCHEMA,
        "requested_lane": requested_lane,
        "lane": lane,
        "decision": decision,
        "admitted": admitted,
        "forced_local": forced_local,
        "toll_refused_in_writing": toll_refused_in_writing,
        "micros": micros,
        "charged": micros > 0,
        "charge": charge,
        "reason": reason,
    })
}

/// Route one request: a lane name plus the written-refusal fact.
///
/// * Toll refused in writing forces the local lane at zero toll, whatever
///   lane was requested. The receipt records `forced_local` so the
///   diversion is auditable rather than silent.
/// * Otherwise a hosted request is admitted at the named charge of
///   [`HOSTED_MICROS`] micros per call, stated in the receipt.
/// * A local request is admitted at zero toll.
/// * An unknown lane is refused outright, before the toll question is
///   reached: the receipt admits nothing and charges nothing, and a typo
///   can never be routed somewhere by guesswork.
///
/// Unknown-lane refusal takes precedence over toll forcing, so `decide`
/// is total: every input yields a receipt naming what was decided.
pub fn decide(lane: &str, toll_refused_in_writing: bool) -> Value {
    let Some(requested) = parse_lane(lane) else {
        return receipt(Receipt {
            requested_lane: lane,
            lane,
            decision: "refused",
            admitted: false,
            forced_local: false,
            toll_refused_in_writing,
            micros: LOCAL_MICROS,
            charge: "0 micros: refused, no call admitted",
            reason: format!("unknown lane '{lane}': expected 'local' or 'hosted'"),
        });
    };
    if toll_refused_in_writing {
        return receipt(Receipt {
            requested_lane: requested.as_str(),
            lane: Lane::Local.as_str(),
            decision: "local",
            admitted: true,
            forced_local: requested == Lane::Hosted,
            toll_refused_in_writing: true,
            micros: LOCAL_MICROS,
            charge: "0 micros: toll-free local lane",
            reason: "toll refused in writing: routed to the local lane at zero toll".to_string(),
        });
    }
    match requested {
        Lane::Local => receipt(Receipt {
            requested_lane: requested.as_str(),
            lane: Lane::Local.as_str(),
            decision: "local",
            admitted: true,
            forced_local: false,
            toll_refused_in_writing: false,
            micros: LOCAL_MICROS,
            charge: "0 micros: toll-free local lane",
            reason: "local lane admitted at zero toll".to_string(),
        }),
        Lane::Hosted => receipt(Receipt {
            requested_lane: requested.as_str(),
            lane: Lane::Hosted.as_str(),
            decision: "hosted",
            admitted: true,
            forced_local: false,
            toll_refused_in_writing: false,
            micros: HOSTED_MICROS,
            charge: "200 micros per hosted call",
            reason: "hosted lane admitted at the named charge of 200 micros per call".to_string(),
        }),
    }
}

/// CLI-shaped entry point: read `lane` and `toll_refused_in_writing` from a
/// JSON object and return the routing receipt.
///
/// An unknown lane is an error here, not a receipt a caller might route
/// on. A missing `toll_refused_in_writing` is also an error: its absence
/// must never be read as consent to be tolled.
pub fn run(args: &Value) -> Result<Value> {
    let lane = args
        .get("lane")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'lane' string"))?;
    let toll_refused_in_writing = args
        .get("toll_refused_in_writing")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("missing 'toll_refused_in_writing' boolean"))?;
    parse_lane(lane)
        .ok_or_else(|| anyhow!("unknown lane '{lane}': expected 'local' or 'hosted'"))?;
    Ok(decide(lane, toll_refused_in_writing))
}
