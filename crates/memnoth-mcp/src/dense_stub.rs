//! Dense (embedding) retrieval arm — not compiled in.
//!
//! This file is the `semantic`-off counterpart of [`dense`](super::dense). A
//! minimal-profile build has no ONNX runtime, so there is no embedder to load
//! and no vectors to score; the whole module reduces to one honest answer.
//!
//! Keeping the module name and the function signature identical means every
//! call site is unconditional, and "no dense arm" travels the same path it
//! already travels when no model is installed — the lexical rank list and its
//! graph tail stand on their own, and nothing pretends a fusion happened.

use anyhow::Result;
use memnoth_engine::MemoryEngine;

/// Always `None`: no embedder is compiled into this build.
///
/// Same contract as the real implementation — `None` means "the dense arm is
/// unavailable, fall back to the lexical order", which is exactly what a build
/// without the semantic stack must say.
/// `(id, score)` pairs plus whether the scores were truncated to a prefix of the corpus. Spelled
/// out here too because `dense` is not compiled in this profile.
type DenseRanking = (Vec<(i64, f32)>, bool);

/// Render one arm's answer as a single deterministic line from the fields it
/// actually carries: whether an answer exists, how many `(id, score)` pairs it
/// holds, and whether those scores were truncated to a corpus prefix.
///
/// Pure formatting — no embedder, vault, or clock, so the same ranking always
/// renders to the same bytes. `None` is spelled `unavailable`, the word this
/// file already uses for a build without the semantic stack; booleans are
/// lowercase, which is what Rust prints and what callers compare byte-for-byte.
fn render_dense_summary(ranking: Option<&DenseRanking>) -> String {
    match ranking {
        None => "dense unavailable".to_string(),
        Some((pairs, truncated)) => {
            format!("dense pairs={} truncated={}", pairs.len(), truncated)
        }
    }
}

pub(crate) fn dense_ranking(
    _engine: &MemoryEngine,
    _query: &str,
    _now: i64,
) -> Result<Option<DenseRanking>> {
    // One source of truth for this build's only answer. If the summary ever
    // stops saying "unavailable", a stub that pretends to have a ranking it
    // cannot compute is caught instead of shipping a fabricated fusion.
    let ranking: Option<DenseRanking> = None;
    debug_assert_eq!(render_dense_summary(ranking.as_ref()), "dense unavailable");
    Ok(ranking)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact, table-driven cases: arm disabled, enabled with zero pairs,
    /// enabled with a small ranking, and enabled with a large one (including
    /// extreme ids and scores, which are not part of the summary).
    #[test]
    fn render_dense_summary_exact_cases() {
        let cases: [(Option<DenseRanking>, &str); 6] = [
            (None, "dense unavailable"),
            (Some((Vec::new(), false)), "dense pairs=0 truncated=false"),
            (Some((Vec::new(), true)), "dense pairs=0 truncated=true"),
            (
                Some((vec![(1, 0.25), (2, 0.5), (3, 1.0)], false)),
                "dense pairs=3 truncated=false",
            ),
            (
                Some((vec![(i64::MAX, f32::MAX); 10_000], false)),
                "dense pairs=10000 truncated=false",
            ),
            (
                Some((vec![(i64::MIN, f32::MIN_POSITIVE); 1_000_000], true)),
                "dense pairs=1000000 truncated=true",
            ),
        ];
        for (ranking, expected) in cases {
            assert_eq!(
                render_dense_summary(ranking.as_ref()),
                expected,
                "{ranking:?}"
            );
        }
    }

    #[test]
    fn render_dense_summary_is_a_single_line() {
        for rendered in [
            render_dense_summary(None),
            render_dense_summary(Some((vec![(7, 0.5)], true)).as_ref()),
        ] {
            assert!(!rendered.contains('\n'));
            assert!(!rendered.contains('\r'));
            assert_eq!(rendered.lines().count(), 1);
        }
    }
}
