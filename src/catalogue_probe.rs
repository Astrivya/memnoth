//! Wave-6 HA-47 signed catalogue feed probe decision core.
//!
//! The caller probes the catalogue feed (over loopback in tests and local
//! runs) and supplies the outcome as a [`Feed`]: whether the feed was
//! signed, whether it was reachable, and how many entries it carried.
//! [`probe`] turns that outcome into a receipt and names the kill criterion
//! when the feed is not live.
//!
//! A feed is live only when all three hold: it is signed, it is reachable,
//! and it carries at least one entry. The criteria are checked in that
//! order, so an unsigned feed is refused as `unsigned-feed` even when it
//! also happens to be unreachable or empty — provenance is decided before
//! availability. An unreachable feed is named `unreachable-feed` and an
//! empty signed, reachable feed is named `empty-feed`.
//!
//! [`probe`] returns the receipt as a [`Value`] (live or refused);
//! [`run`] is the JSON-shaped entry point over the same core and returns
//! an error only for malformed arguments.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-catalogue-probe/1";

/// Receipt status: the feed is signed, reachable, and carries entries.
pub const STATUS_LIVE: &str = "live";
/// Receipt status: a kill criterion refused the feed.
pub const STATUS_REFUSED: &str = "refused";

/// Kill criterion: the feed carried no signature and is refused outright.
pub const KILL_UNSIGNED_FEED: &str = "unsigned-feed";
/// Kill criterion: the feed could not be reached at all.
pub const KILL_UNREACHABLE_FEED: &str = "unreachable-feed";
/// Kill criterion: the feed was signed and reachable but carried no entries.
pub const KILL_EMPTY_FEED: &str = "empty-feed";

/// One loopback probe outcome for a catalogue feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feed {
    /// Whether the feed presented a valid signature.
    pub signed: bool,
    /// Whether the feed endpoint answered the probe.
    pub reachable: bool,
    /// How many entries the feed carried.
    pub entries: usize,
}

/// Receipt for one probe outcome, live or refused by a named criterion.
fn receipt(f: &Feed, kill_criterion: Option<&str>, reason: String) -> Value {
    let live = kill_criterion.is_none();
    json!({
        "schema": SCHEMA,
        "status": if live { STATUS_LIVE } else { STATUS_REFUSED },
        "verdict": if live { STATUS_LIVE } else { STATUS_REFUSED },
        "ok": live,
        "live": live,
        "refused": !live,
        "signed": f.signed,
        "reachable": f.reachable,
        "entries": f.entries,
        "feed": {
            "signed": f.signed,
            "reachable": f.reachable,
            "entries": f.entries,
        },
        "kill_criterion": kill_criterion,
        "kill_criteria": kill_criterion.map(|name| json!([name])).unwrap_or_else(|| json!([])),
        "reason": reason,
    })
}

/// Probe one catalogue feed outcome and return its receipt.
///
/// The feed is live only when it is signed, reachable, and carries at
/// least one entry. Anything else is refused and the receipt names the
/// first kill criterion that fired, in the order `unsigned-feed`,
/// `unreachable-feed`, `empty-feed`.
pub fn probe(f: &Feed) -> Value {
    if !f.signed {
        receipt(
            f,
            Some(KILL_UNSIGNED_FEED),
            format!(
                "refused {KILL_UNSIGNED_FEED}: catalogue feed is not signed; \
                 an unsigned feed is never accepted, reachable or not"
            ),
        )
    } else if !f.reachable {
        receipt(
            f,
            Some(KILL_UNREACHABLE_FEED),
            format!(
                "refused {KILL_UNREACHABLE_FEED}: catalogue feed is unreachable; \
                 the signed feed did not answer the probe"
            ),
        )
    } else if f.entries == 0 {
        receipt(
            f,
            Some(KILL_EMPTY_FEED),
            format!(
                "refused {KILL_EMPTY_FEED}: catalogue feed is empty; \
                 a signed, reachable feed with 0 entries carries no catalogue"
            ),
        )
    } else {
        receipt(
            f,
            None,
            format!(
                "live: signed, reachable catalogue feed with {} entries",
                f.entries
            ),
        )
    }
}

/// Read one optional boolean field, defaulting to `false` — a missing
/// flag is never read as proof the feed was signed or reachable.
fn bool_field(args: &Value, name: &str) -> Result<bool> {
    match args.get(name) {
        Some(raw) => raw
            .as_bool()
            .ok_or_else(|| anyhow!("'{name}' must be a boolean")),
        None => Ok(false),
    }
}

/// CLI-shaped entry point: read `signed`, `reachable`, and `entries` from
/// a JSON object and return the [`probe`] receipt for that feed.
///
/// Missing `signed`/`reachable` default to `false` and missing `entries`
/// to `0`, so an absent field is refused by name rather than read as a
/// live feed. Malformed arguments (a non-object, a non-boolean flag, or
/// a negative/non-integer `entries`) are errors; a well-formed but
/// unacceptable feed is an `Ok` receipt with `refused: true`.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("catalogue probe args must be a JSON object");
    }
    let signed = bool_field(args, "signed")?;
    let reachable = bool_field(args, "reachable")?;
    let entries = match args.get("entries") {
        Some(raw) => {
            let count = raw
                .as_u64()
                .ok_or_else(|| anyhow!("'entries' must be a non-negative integer"))?;
            usize::try_from(count).map_err(|_| anyhow!("'entries' is too large"))?
        }
        None => 0,
    };
    Ok(probe(&Feed {
        signed,
        reachable,
        entries,
    }))
}
