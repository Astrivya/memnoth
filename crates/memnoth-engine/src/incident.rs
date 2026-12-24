//! Incident packets: one investigation result, and the approval lifecycle
//! of each write-shaped action it carries.
//!
//! This module is pure data plus pure checks. It reads no files, opens no
//! store, runs no command, and talks to no network. An incident packet
//! names a sealed-resolution bundle revision by reference (the bundle
//! itself lives outside these types), lists the hypothesis refs it rests
//! on, carries evidence anchors, and holds one [`ActionPacket`] per
//! proposed action. Each action is data only: a pull-request draft (W1), a
//! command draft (W2), a comms draft (W3), or a hypothesis-accept (W4).
//! Constructing, approving, or consuming a packet here executes nothing —
//! in particular a W2 command draft is text a human may run elsewhere,
//! never something this module runs.
//!
//! The approval wall is a state machine, not a prompt promise:
//! `Draft -> Approved { approver, expires } -> Executed`, or `-> Refused`
//! when a check fails. Approval mints an [`ApprovalCapability`] bound to
//! the action's packet hash, its scope (write class + target), and an
//! expiry. Consumption is single-use: once an action is `Executed` its
//! capability is spent, and a second consume fails. Consumption is also
//! refuse-on-drift: if the packet's recomputed hash differs from the hash
//! stored at draft time or bound into the capability — because the diff,
//! evidence, rollback, or any other core field changed after approval —
//! consumption is refused and the action moves to `Refused`.
//!
//! Integrity here is SHA-256 over the canonical JSON of each action's
//! core fields (everything except the hash, lifecycle state, and
//! capability). That is tamper evidence only: anyone can recompute the
//! hash, so this slice carries **no signing keys and no secret capability
//! material**. The capability id is a deterministic derivation over the
//! binding fields, useful as an identifier; minting a secret, verifiable
//! credential (for example an HMAC over those fields under a key held
//! outside this module) belongs to the slice that wires approval to an
//! executor. Until then an `Executed` state proves "these pure checks
//! passed in order", never "a credential was presented".
//!
//! Role separation is recorded as data and checked where the spec makes
//! it mechanical: the approver is never the packet's author; a verifier
//! is never the author whose work is verified; a W1 draft is authored by
//! the fixer role, a W3 draft by the comms role, and a W4 acceptance by
//! an investigator. Roles ride on [`ActorRef`] alongside the principal
//! and session identifiers, so a later slice can render who proposed,
//! who verified, and who approved without re-deriving anything.
//!
//! Times are milliseconds since the epoch, by parameter: every check
//! takes `now_ms` rather than reading a clock, so the whole lifecycle is
//! deterministic and testable. A capability is valid strictly while
//! `now_ms < expires_at_ms`.
//!
//! Empty-state honesty lives with callers (an investigation with no
//! anchored evidence drafts no fix packet); this slice's job is narrower:
//! whatever packets exist are internally consistent, hash-bound, and
//! impossible to execute out of lifecycle order.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt;
use std::str::FromStr;
#[cfg(test)]
mod tests;

include!("incident/core.rs");
include!("incident/model_1.rs");
include!("incident/model_2.rs");
include!("incident/ops.rs");
include!("incident/view.rs");
