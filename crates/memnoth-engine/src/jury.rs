//! Code-review jury core: sealed juror votes, an evidence-weighted
//! quorum, and dissent records that survive the verdict.
//!
//! This module is pure computation — no I/O, no clock reads, no storage.
//! Callers supply the votes, the path-scoped policies, and the current
//! time (`now_ms`); the same inputs always produce the same result, so a
//! verdict can be recomputed by hand from its printed weights.
//!
//! # Weighting
//!
//! A vote's weight is the product of three capped factors:
//! `evidence × calibration × independence`. A vote with no evidence refs
//! is inadmissible: its weight is zero and it is reported under
//! `withheld`, never silently dropped. [`evidence_strength_for_refs`]
//! maps ref kinds to the evidence factor (a lone file:line pointer is
//! weaker than a test receipt), and the factor ranges from the design
//! are enforced by clamping in [`JurorVote::weight`]; a non-finite
//! factor makes the vote weigh zero.
//!
//! # Quorum
//!
//! [`compute_quorum`] selects the first policy whose path globs match
//! the cluster's path (list stricter policies first; a policy with no
//! globs matches every path), sums admitted weights per verdict in a
//! deterministic order, and maps the plurality verdict weighted total,
//! the policy threshold, the minimum admitted-juror count, and the
//! dissent floor to one outcome. The floor is the load-bearing rule: on
//! a merge outcome, any dissenting vote at or above the floor severity
//! converts the result to `NoQuorum` (investigate) instead of letting
//! the weighted total outvote it. Dissenting votes are returned as
//! [`DissentRecord`]s in every outcome — preserved, not reconciled away.
//!
//! The preset thresholds and factor ranges are starting constants to be
//! tuned against outcomes, not measured values.
//!
//! # Runner
//!
//! [`run_jury`] is the pure single-panel entry point: it takes ballots
//! that are already cast (no model calls, no clock reads) plus one
//! already-selected policy, sorts the ballots into a deterministic
//! order, and wraps [`compute_quorum`] into the three-way gate-facing
//! [`JuryOutcome`]. The plurality verdict's weighted total, threshold,
//! admitted-juror minimum, and dissent floor decide `Merge` vs
//! `Block` vs `NoQuorum`; an investigate plurality collapses to
//! `NoQuorum`, because needing a closer look is neither a merge nor a
//! block. Every ballot is accounted for exactly once:
//! `offered == admitted.len() + withheld.len()`. Losing admitted
//! votes come back as dissent records in every outcome, stamped
//! `valid_from = 0` (the runner reads no clock; a caller that needs a
//! real timestamp uses [`compute_quorum`] with its own `now_ms`).
//! Ballots spanning more than one cluster are not a panel and fail
//! closed to `NoQuorum` with nothing admitted.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
#[cfg(test)]
mod tests;

include!("jury/core.rs");
include!("jury/model.rs");
include!("jury/ops.rs");
include!("jury/view.rs");
