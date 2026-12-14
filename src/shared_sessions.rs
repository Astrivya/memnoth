//! Wave-6 F148 — shared sessions: provenance packets and team memory review.
//!
//! A shared session produces claims that many people can see. A claim becomes
//! shared memory only when a second person has reviewed it: the packet that
//! carries the claim names its `author` and its `approver`, and those must be
//! different people.
//!
//! * [`admit`] is the pure gate. It returns `true` only when an approver is
//!   present **and** the approver differs from the author. A packet with no
//!   approver is refused, and a packet whose approver is its own author
//!   (self-approval) is refused with the same finality.
//! * Comparison is exact: no trimming and no case folding, so `alice` and
//!   `Alice` are different identities on paper and ` alice` is not `alice`.
//!   Identity strings are owned by the caller; this module does not invent a
//!   normalisation the team never agreed to.
//!
//! Two honesty rules shape the output:
//!
//! * **A refusal still names the packet.** A self-approved or unreviewed
//!   claim is reported with its author, its (missing or self) approver and
//!   its claim text, alongside a stable reason code — never dropped in
//!   silence. A caller can always audit why a claim stayed out of shared
//!   memory.
//! * **An admission states why.** An admitted packet names both the author
//!   and the distinct approver who reviewed it, so "checked by a second
//!   person" is never confused with "submitted by one person".
//!
//! The module is deliberately self-contained (only `anyhow` and `serde_json`)
//! so it can be included straight from a test with `#[path]`, before it is
//! wired into `lib.rs`. The exact one-line wiring diff is reported separately.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-shared-sessions/1";

/// Stable reason code for an admitted packet: a distinct approver reviewed it.
pub const REASON_ADMITTED: &str = "admitted";
/// Stable reason code for a refused packet: the approver is the author.
pub const REASON_SELF_APPROVAL: &str = "self_approval";
/// Stable reason code for a refused packet: no approver is present.
pub const REASON_MISSING_APPROVER: &str = "missing_approver";

/// One shared-memory provenance packet: a claim, who wrote it, and — for the
/// claim to be admitted — who reviewed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// Who authored the claim. Recorded on every verdict, admitted or not.
    pub author: String,
    /// Who approved the claim into shared memory. `None` (a missing or null
    /// field in JSON) means nobody reviewed it, so the packet is refused.
    pub approver: Option<String>,
    /// The claim text this packet carries into shared memory.
    pub claim: String,
}

impl Packet {
    /// Read a [`Packet`] from a JSON object with `author`, `approver` and
    /// `claim` fields. `author` and `claim` are required strings; `approver`
    /// may be absent or null, which reads as `None` and is refused by
    /// [`admit`] rather than dropped as a parse error — a missing reviewer is
    /// a verdict, not a malformed packet.
    pub fn from_value(value: &Value) -> Result<Self> {
        let author = value
            .get("author")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("packet.author must be a string"))?
            .to_string();
        let claim = value
            .get("claim")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("packet.claim must be a string"))?
            .to_string();
        let approver = match value.get("approver") {
            None | Some(Value::Null) => None,
            Some(other) => Some(
                other
                    .as_str()
                    .ok_or_else(|| anyhow!("packet.approver must be a string or null"))?
                    .to_string(),
            ),
        };
        Ok(Self {
            author,
            approver,
            claim,
        })
    }

    /// This packet's verdict row: who wrote it, who (if anyone) approved it,
    /// whether it is admitted, and a stable machine reason code with a human
    /// reason. A refusal keeps the author, the approver-or-absence and the
    /// claim, so the refusal is auditable rather than silent.
    pub fn verdict(&self) -> Value {
        let admitted = admit(self);
        let (status, reason_code, reason) = match &self.approver {
            None => (
                "refused",
                REASON_MISSING_APPROVER,
                format!(
                    "claim by '{}' has no approver; a second person must review it \
                     before it enters shared memory",
                    self.author
                ),
            ),
            Some(approver) if approver == &self.author => (
                "refused",
                REASON_SELF_APPROVAL,
                format!(
                    "author '{approver}' cannot approve their own claim; the approver \
                     must differ from the author"
                ),
            ),
            Some(approver) => (
                "admitted",
                REASON_ADMITTED,
                format!(
                    "claim by '{}' reviewed by a different approver, '{approver}'",
                    self.author
                ),
            ),
        };
        json!({
            "author": self.author,
            "approver": self.approver,
            "claim": self.claim,
            "admitted": admitted,
            "status": status,
            "verdict": status,
            "reason_code": reason_code,
            "reason": reason,
        })
    }
}

/// Whether one packet may enter shared memory.
///
/// Pure and fail-closed: no clock, no I/O, no state. A packet is admitted
/// only when an approver is present **and** the approver differs from the
/// author (exact string comparison). A missing approver refuses, and
/// self-approval — approver equal to author — refuses.
pub fn admit(p: &Packet) -> bool {
    p.approver
        .as_ref()
        .is_some_and(|approver| approver != &p.author)
}

fn parse_packets(args: &Value) -> Result<Vec<Packet>> {
    let rows: Vec<&Value> = match args {
        Value::Array(rows) => rows.iter().collect(),
        _ => match args.get("packets") {
            Some(Value::Array(rows)) => rows.iter().collect(),
            Some(_) => return Err(anyhow!("shared-sessions.run 'packets' must be an array")),
            None => match args.get("packet") {
                Some(packet) => vec![packet],
                None => vec![args],
            },
        },
    };
    rows.iter().map(|row| Packet::from_value(row)).collect()
}

/// CLI-shaped entry point: read provenance packets from a JSON object and
/// return the `mn-shared-sessions/1` receipt with a verdict per packet.
///
/// Accepted shapes are `{"packets": […]}`, `{"packet": {…}}`, a bare array
/// of packets, or one flat packet object. Each packet needs `author`, `claim`
/// and may carry `approver` (absent or null means unreviewed). A packet
/// missing `author` or `claim` is an error by name; a packet missing its
/// approver, or approving itself, is a refused verdict in the receipt.
pub fn run(args: &Value) -> Result<Value> {
    let packets = parse_packets(args)?;
    let admitted_count = packets.iter().filter(|packet| admit(packet)).count();
    let refused_count = packets.len() - admitted_count;
    let verdicts: Vec<Value> = packets.iter().map(Packet::verdict).collect();
    Ok(json!({
        "schema": SCHEMA,
        "packets": verdicts.clone(),
        "verdicts": verdicts,
        "count": packets.len(),
        "admitted_count": admitted_count,
        "refused_count": refused_count,
        "counts": {
            "total": packets.len(),
            "admitted": admitted_count,
            "refused": refused_count,
        },
    }))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid shared-sessions arguments: {err}"))?;
    run(&args)
}
