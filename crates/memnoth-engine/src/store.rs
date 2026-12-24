//! The vault store: SQLite-backed temporal property graph with
//! supersede/revoke/as-of semantics.

use crate::audit::AuditLedger;
use crate::model::{Entity, EntityKind, Observation, Relation, Stats};
use crate::now_ms;
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
mod schema;
use schema::{PRAGMA_SQL, SCHEMA_SQL};
// --------------------------------------------------------------- W1 helpers
// Phase W1 — ADD-only + supersede atom (correctness floor).
// All helpers are additive and never delete: zero destructive overwrites,
// zero omissions. Half-open intervals [valid_from, valid_to) throughout.

pub mod belief_events;
mod graph;
mod history;
pub mod invariants;
pub mod proposals;
mod scoring;
mod search;
#[cfg(test)]
mod store_counts_tests;
// --------------------------------------------------------------- W2 helpers
// Phase W2 — contradiction resolver + consolidation runner (engine side).
// The LLM call itself lives with the caller (small-model triage); the engine
// owns candidates, range validation, apply primitives, witness rows,
// stale-verify, checksums and the generation fence. All additive, never delete.

#[cfg(test)]
mod tests;

include!("store/core.rs");
include!("store/model_1.rs");
include!("store/model_2.rs");
include!("store/ops.rs");
