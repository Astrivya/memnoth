//! Shared dreaming fleet — pure proposal core.
//!
//! Sessions that ran a campaign each seal a slice of evidence and propose
//! consolidation candidates from it. A coordinator merges those candidates
//! into one reviewable proposal; a human decides per fact; only then may the
//! coordinator apply the approved facts to shared truth. This module is the
//! pure core of that flow: sealed slice references, one consolidated
//! proposal carrying per-fact approval states, the coordinator apply gate,
//! and a compounding guard that makes replaying a proposal idempotent.
//!
//! The core is data and predicates — no vault access, no I/O, no clock, no
//! model calls. [`apply_ready`] is the one impure bridge: on the coordinator
//! side it evaluates the gate, offers the proposal to the compounding guard,
//! and enqueues each approved fact as a proposal through the engine's
//! existing propose path. Leasing, persistence of the guard across
//! processes, and review surfaces land in later slices.
//!
//! Fail-closed rules baked into the gate:
//!
//! * a slice with no sealed evidence hashes does not count as present;
//! * a fact with no approval state, or a `Pending`/`Edited` state, is
//!   withheld rather than applied;
//! * a duplicate slice, duplicate fact binding or approval naming an
//!   unknown fact blocks the whole proposal;
//! * an empty proposal — or one with nothing approved — is never ready.
//!
//! Rejected facts are decided and excluded: they stay on record as
//! evidence and never enter the apply set.

use crate::model::EntityKind;
use crate::reflect::DREAM_KIND;
use crate::store::MemoryEngine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
mod tests;

include!("shared_dreaming/core.rs");
include!("shared_dreaming/model.rs");
include!("shared_dreaming/ops.rs");
include!("shared_dreaming/view.rs");
