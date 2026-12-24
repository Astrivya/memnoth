use super::*;

#[test]
fn sums_three_components_exactly() {
    let c = store_counts(2, 3, 4);
    assert_eq!(c.beliefs, 2);
    assert_eq!(c.episodes, 3);
    assert_eq!(c.edges, 4);
    assert_eq!(c.total, 9);
}

#[test]
fn all_zero_is_zero() {
    assert_eq!(
        store_counts(0, 0, 0),
        StoreCounts {
            beliefs: 0,
            episodes: 0,
            edges: 0,
            total: 0,
        }
    );
}

#[test]
fn saturates_when_all_components_are_max() {
    // usize::MAX in every slot must not panic (debug) or wrap (release).
    let c = store_counts(usize::MAX, usize::MAX, usize::MAX);
    assert_eq!(c.beliefs, usize::MAX);
    assert_eq!(c.episodes, usize::MAX);
    assert_eq!(c.edges, usize::MAX);
    assert_eq!(c.total, usize::MAX);
}

#[test]
fn saturates_on_partial_overflow() {
    assert_eq!(store_counts(usize::MAX, 1, 0).total, usize::MAX);
    assert_eq!(store_counts(0, usize::MAX, 1).total, usize::MAX);
    assert_eq!(store_counts(1, 0, usize::MAX).total, usize::MAX);
    // Just below the boundary still adds exactly.
    assert_eq!(store_counts(usize::MAX - 1, 1, 0).total, usize::MAX);
}
