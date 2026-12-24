//! Memory dividend statements (`mn-dividend/1`): pure accounting core.
//!
//! A [`DividendStatement`] is one period's ledger document: an entry per
//! eligible cross-principal reuse, each split deterministically between
//! author, verifier, maintainer and the reusing project's pool, plus the
//! vesting state that decides whether a split has settled.
//!
//! Pure core only: no IO, no wall clock, no storage. Callers supply
//! timestamps in milliseconds (the crate's usual `i64` epoch form), the
//! policy-supplied base value for a source kind, and a freshness factor
//! already derived from the source's decay half-life. Registry verbs,
//! persistence, hashing and any pool settlement build on these types in
//! later slices.
//!
//! Accounting identities (spec §2.1, §5.2):
//! - per reuse, the four splits sum exactly to that reuse's points;
//! - `opening + issued - clawbacks - impairments == closing`;
//! - history is append-only: transitions return new entries and never
//!   mutate the entry they were handed.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
#[cfg(test)]
mod tests;

include!("dividends/core.rs");
include!("dividends/model.rs");
include!("dividends/ops.rs");
include!("dividends/view.rs");
