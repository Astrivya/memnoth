//! Speculative branch tournament election: the pure scoring core.
//!
//! One goal is attempted on several branches. Each [`Entrant`] carries its
//! branch ref and the verifier hash pinned at seed time; a [`Scorecard`]
//! records, per entrant, pass/fail gate results and the quality inputs.
//! [`elect_winner`] is pure and deterministic: hard gates first (any
//! failure knocks the entrant out, unscored), then a weighted quality
//! total among survivors with capped criterion weights, then election
//! only when the leader beats the runner-up by more than the tie margin.
//! A tie is an explicit [`ElectionOutcome::NeedsRound2`], never a coin
//! flip; when nobody passes the gates the outcome is
//! [`ElectionOutcome::NoWinner`].
//!
//! Non-winners are retained as draft [`LoserLesson`] records built from
//! the recorded evidence. A draft is never injectable into a context
//! pack; only a promoted lesson is.
//!
//! This module depends only on `std` so the election rules can be
//! exercised standalone, before any store or wiring lands around them.
//!
//! [`run_tournament`] is the pure runner over already-collected
//! scorecards: it pairs entrants with scorecards by position (a missing
//! scorecard is an empty, fail-closed card; extra scorecards have no
//! entrant and are ignored), records a [`TamperRefusal`] per entrant
//! whose verifier pin mismatches the policy pin, elects via
//! [`elect_winner`], and retains drafted lessons for gated-out entrants
//! only. It runs no processes; collecting scorecards is the caller's job.
//!
//! [`render_tournament_text`] renders a [`TournamentOutcome`] as
//! deterministic plain text: election summary, then refusals, then
//! lessons. [`outcome_counts`] summarises an outcome as refusal,
//! lesson, and gated-out counts, and [`render_counts_text`] renders
//! those counts as a single line. [`render_full_text`] composes the
//! two, joining them with `\n`.

use std::collections::BTreeMap;
#[cfg(test)]
mod tests;

include!("tournament/core.rs");
include!("tournament/model.rs");
include!("tournament/ops.rs");
include!("tournament/view.rs");
