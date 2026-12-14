//! Wave-6 F134 — context usage analytics: rank sources, never people.
//!
//! A turn offers candidate context. Each candidate lands in exactly one of two
//! dispositions: `shown` (admitted to the prompt) or `skipped` (dropped, with a
//! reason recorded by the assembler). The three counts therefore form a
//! partition — `offered == shown + skipped`. [`reconcile`] refuses a batch whose
//! counts do not add up, so a chart can never be drawn from numbers that
//! disagree with themselves.
//!
//! [`report`] ranks *sources*: the dispositions that candidate context can take,
//! ordered by count. It has no field for a person, author, user id, owner or
//! session member — the document answers "which source", never "who". A
//! per-person leaderboard is not a shape this module can emit, by construction
//! rather than by a render-time filter.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Declared schema of the report document.
pub const SCHEMA: &str = "mn-usage-analytics/1";

/// The three disjoint counts for one turn, or for one bounded rollup of turns.
///
/// `offered` is the number of candidates considered; every candidate is either
/// `shown` or `skipped`. Counts are measured, not inferred: an absent
/// measurement is not silently filled with a plausible number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Offer {
    /// Candidates considered by the assembler.
    pub offered: usize,
    /// Candidates admitted to the prompt.
    pub shown: usize,
    /// Candidates dropped, with the drop reason recorded elsewhere.
    pub skipped: usize,
}

/// Refuse an offer whose counts do not partition `offered`.
///
/// The error names all three counts, so a caller that reads the failure learns
/// which side of the partition is wrong rather than only that a check failed.
pub fn reconcile(o: &Offer) -> Result<()> {
    let Some(accounted) = o.shown.checked_add(o.skipped) else {
        bail!(
            "context offer counts overflow: shown {} + skipped {}",
            o.shown,
            o.skipped
        );
    };
    if accounted != o.offered {
        bail!(
            "context offer does not reconcile: offered {}, but shown {} + skipped {} = {}",
            o.offered,
            o.shown,
            o.skipped,
            accounted
        );
    }
    Ok(())
}

/// Build a report that ranks sources by count and carries no identity fields.
///
/// Rows are sorted by count descending; a tie keeps `shown` before `skipped`,
/// so the same counts always produce the same text chart. Each row carries only
/// `source`, `disposition` and `count` — there is no person-shaped key to sort
/// on, and no name is derived from a session or an author.
pub fn report(o: &Offer) -> Value {
    let mut rows = [
        ("shown", "admitted", o.shown),
        ("skipped", "dropped", o.skipped),
    ];
    rows.sort_by_key(|a| std::cmp::Reverse(a.2));
    let ranked_sources: Vec<Value> = rows
        .into_iter()
        .map(|(source, disposition, count)| {
            json!({"source": source, "disposition": disposition, "count": count})
        })
        .collect();
    json!({
        "schema": SCHEMA,
        "offered": o.offered,
        "shown": o.shown,
        "skipped": o.skipped,
        "ranked_sources": ranked_sources,
    })
}
