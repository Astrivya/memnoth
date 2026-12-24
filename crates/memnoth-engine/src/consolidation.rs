//! Audited entity resolution: finding duplicate identities, and merging them
//! without losing the ability to explain what happened.
//!
//! Every system in this category eventually learns that `Postgres`,
//! `postgres` and `PostgreSQL` are one thing. The leaders do it with an LLM
//! similarity call inside the ingest path, which has two consequences a user
//! lives with: the merge is **silent** (two nodes become one and nothing says
//! so), and it is **irreversible in practice** (the reason lives in a prompt,
//! not in the database).
//!
//! This module takes the other position, which the vault's append-only journal
//! already makes cheap:
//!
//! * **Detection is separate from action.** [`duplicate_candidates`] reports
//!   what looks like a duplicate and why. It never merges.
//! * **A merge is explicit and journalled.** [`merge_entities`] writes a
//!   consolidation job plus one action row per effect, closes the losing
//!   entity through the same journal as every other change, and records the
//!   losing names as aliases so old names still resolve.
//! * **The losing entity is closed, not deleted.** `graph as-of` before the
//!   merge still shows two entities, because at that time there were two.
//!
//! The matching itself is deterministic — a normalised form and a bounded
//! prefix rule — because a false merge is much more expensive than a missed
//! one, and a missed one shows up in the next candidate report.

use crate::model::Entity;
use crate::now_ms;
use crate::scheduler::{
    ConsolidationCandidate, ConsolidationKind, ConsolidationPolicy, plan_consolidation,
};
use crate::store::MemoryEngine;
use anyhow::{Context, Result};
use rusqlite::params;
#[cfg(test)]
mod policy_runner_tests;
#[cfg(test)]
mod tests;

include!("consolidation/core.rs");
include!("consolidation/model.rs");
include!("consolidation/ops.rs");
include!("consolidation/view.rs");
