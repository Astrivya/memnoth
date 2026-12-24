//! Wave-6 F58 — enterprise evidence packs pilot gate.
//!
//! The gate is deliberately narrow: the bundle stays live only when at
//! least [`REQUIRED_PACK_CLOSES`] pilots closed *using* a pack. A pilot
//! that closed without a pack is real progress for that pilot, but it is
//! not evidence that the pack closed it, so it never counts toward the
//! threshold. Every kill carries a named [`KillReason`], so a killed
//! bundle is auditable rather than silent. Live and kill are disjoint,
//! and `reason` is non-null exactly when the verdict is kill.
//!
//! This module is self-contained (`anyhow`/`serde_json` only) so it can
//! be included by path from `tests/evidence_packs.rs` before any CLI
//! wiring lands. The parent owns the `pub mod evidence_packs;` line in
//! `src/lib.rs`.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-evidence-packs/1";

/// Number of pilots that must close using a pack for the bundle to live.
pub const REQUIRED_PACK_CLOSES: usize = 2;

/// One pilot in the evidence-pack trial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pilot {
    /// Caller-stable pilot identifier.
    pub id: String,
    /// Whether this pilot used an evidence pack.
    pub used_pack: bool,
    /// Whether this pilot closed.
    pub closed: bool,
}

impl Pilot {
    /// Whether this pilot counts toward the live threshold: it closed
    /// using a pack. Used-but-open and closed-without-pack both miss.
    pub fn counts_toward_live(&self) -> bool {
        self.closed && self.used_pack
    }
}

/// The two disjoint outcomes of the pilot gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// At least [`REQUIRED_PACK_CLOSES`] pilots closed using a pack.
    Live,
    /// Fewer than [`REQUIRED_PACK_CLOSES`] pilots closed using a pack.
    Kill,
}

impl Decision {
    /// Stable snake-case name for the decision.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Kill => "kill",
        }
    }

    /// Whether the bundle stays live.
    pub fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }
}

/// Why the evidence-pack bundle was killed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillReason {
    /// Fewer than [`REQUIRED_PACK_CLOSES`] pilots closed using a pack,
    /// and no pilot closed without a pack to explain the shortfall.
    InsufficientPackCloses,
    /// A pilot closed without using a pack. That close does not count
    /// toward the threshold, so the pack-close count stayed short.
    ClosedWithoutPack,
}

impl KillReason {
    /// Stable snake-case name for the reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InsufficientPackCloses => "insufficient_pack_closes",
            Self::ClosedWithoutPack => "closed_without_pack_does_not_count",
        }
    }

    /// Human-readable detail for the reason.
    pub fn detail(self) -> &'static str {
        match self {
            Self::InsufficientPackCloses => "fewer than two pilots closed using an evidence pack",
            Self::ClosedWithoutPack => {
                "a pilot closed without an evidence pack; that close does not count"
            }
        }
    }
}

/// How many pilots count toward live: closed *and* used a pack.
pub fn pack_closes(pilots: &[Pilot]) -> usize {
    pilots
        .iter()
        .filter(|pilot| pilot.counts_toward_live())
        .count()
}

/// How many pilots closed without using a pack. These never count.
pub fn closed_without_pack(pilots: &[Pilot]) -> usize {
    pilots
        .iter()
        .filter(|pilot| pilot.closed && !pilot.used_pack)
        .count()
}

/// Decide the bundle from the pilot slice.
///
/// Live only when at least [`REQUIRED_PACK_CLOSES`] pilots closed using
/// a pack. Closed-without-pack pilots are excluded from the count, so
/// two such closes still kill.
pub fn decide(pilots: &[Pilot]) -> Decision {
    if pack_closes(pilots) >= REQUIRED_PACK_CLOSES {
        Decision::Live
    } else {
        Decision::Kill
    }
}

/// Named kill reason for a pilot slice, or `None` when it is live.
pub fn kill_reason(pilots: &[Pilot]) -> Option<KillReason> {
    match decide(pilots) {
        Decision::Live => None,
        Decision::Kill if closed_without_pack(pilots) > 0 => Some(KillReason::ClosedWithoutPack),
        Decision::Kill => Some(KillReason::InsufficientPackCloses),
    }
}

/// Build the verdict receipt for a pilot slice.
///
/// Pure: no network, no state, no clock. `verdict` and `decision` carry
/// the same snake-case outcome; `reason` is non-null exactly on kill.
pub fn verdict(pilots: &[Pilot]) -> Value {
    let decision = decide(pilots);
    let reason = kill_reason(pilots);
    let counted_ids: Vec<&str> = pilots
        .iter()
        .filter(|pilot| pilot.counts_toward_live())
        .map(|pilot| pilot.id.as_str())
        .collect();
    let detail: Vec<Value> = pilots
        .iter()
        .map(|pilot| {
            json!({
                "id": pilot.id,
                "used_pack": pilot.used_pack,
                "closed": pilot.closed,
                "counted": pilot.counts_toward_live(),
            })
        })
        .collect();

    json!({
        "schema": SCHEMA,
        "verdict": decision.as_str(),
        "decision": decision.as_str(),
        "live": decision.is_live(),
        "reason": reason.map(KillReason::as_str),
        "reason_detail": reason.map(KillReason::detail),
        "required_pack_closes": REQUIRED_PACK_CLOSES,
        "pack_closes": pack_closes(pilots),
        "closed_without_pack": closed_without_pack(pilots),
        "pilots": pilots.len(),
        "counted_pilot_ids": counted_ids,
        "pilot_detail": detail,
    })
}

/// CLI-shaped entry point: read a JSON object with a `pilots` array (or
/// pass the array directly) and return the verdict receipt. Missing or
/// null `pilots` is an empty slice, which kills; a malformed row is an
/// error rather than a silently skipped one.
pub fn run(args: &Value) -> Result<Value> {
    let raw = if args.is_array() {
        args
    } else {
        args.get("pilots").unwrap_or(&Value::Null)
    };
    let pilots = match raw {
        Value::Null => Vec::new(),
        Value::Array(items) => items.iter().map(parse_pilot).collect::<Result<Vec<_>>>()?,
        _ => bail!("`pilots` must be an array"),
    };
    Ok(verdict(&pilots))
}

/// Decode one pilot from `{id, used_pack, closed}`. `used_pack` and
/// `closed` default to `false` when absent; a present non-boolean is an
/// error, as is a missing or non-string `id`.
fn parse_pilot(value: &Value) -> Result<Pilot> {
    if !value.is_object() {
        bail!("each pilot must be an object");
    }
    let id = value
        .get("id")
        .ok_or_else(|| anyhow!("pilot.id is required"))?
        .as_str()
        .context("pilot.id must be a string")?
        .to_owned();
    let used_pack = parse_bool(value, "used_pack")?;
    let closed = parse_bool(value, "closed")?;
    Ok(Pilot {
        id,
        used_pack,
        closed,
    })
}

fn parse_bool(value: &Value, key: &str) -> Result<bool> {
    match value.get(key) {
        None => Ok(false),
        Some(flag) => flag
            .as_bool()
            .with_context(|| format!("pilot.{key} must be a boolean")),
    }
}
