//! Pure exponential memory decay.
//!
//! A weight starts at `base` and halves once per half-life. The functions
//! here read no clock and perform no IO: the caller supplies the age and the
//! half-life, so the same inputs always produce the same weight.

/// Weight of `base` after `age_ms`, halving every `half_life_ms`.
///
/// A negative age is treated as `0`. A non-positive half-life disables
/// decay and returns `base` unchanged. Very large ages saturate to `0.0`
/// once the halving factor underflows, rather than overflowing.
pub fn decay_weight(base: f64, age_ms: i64, half_life_ms: i64) -> f64 {
    if half_life_ms <= 0 {
        return base;
    }
    let age_ms = age_ms.max(0);
    let whole_half_lives = age_ms / half_life_ms;
    let remainder_ms = age_ms % half_life_ms;
    // 2^-1075 is below the smallest subnormal f64 (2^-1074), so any age of
    // 1075 or more whole half-lives has already decayed to zero.
    if whole_half_lives >= 1075 {
        return 0.0;
    }
    let whole_factor = 0.5_f64.powi(whole_half_lives as i32);
    let fraction = remainder_ms as f64 / half_life_ms as f64;
    let remainder_factor = (-fraction).exp2();
    base * whole_factor * remainder_factor
}

/// Whether `base`, decayed over `age_ms` at `half_life_ms`, is below `floor`.
///
/// A decayed weight exactly equal to `floor` is not stale.
pub fn is_stale(base: f64, age_ms: i64, half_life_ms: i64, floor: f64) -> bool {
    decay_weight(base, age_ms, half_life_ms) < floor
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALF_LIFE_MS: i64 = 1_000;

    #[test]
    fn zero_age_returns_base() {
        assert_eq!(decay_weight(8.0, 0, HALF_LIFE_MS), 8.0);
        assert_eq!(decay_weight(8.0, -1, HALF_LIFE_MS), 8.0);
    }

    #[test]
    fn one_half_life_returns_half_the_base() {
        assert_eq!(decay_weight(8.0, HALF_LIFE_MS, HALF_LIFE_MS), 4.0);
    }

    #[test]
    fn two_half_lives_return_a_quarter_of_the_base() {
        assert_eq!(decay_weight(8.0, 2 * HALF_LIFE_MS, HALF_LIFE_MS), 2.0);
    }

    #[test]
    fn non_positive_half_life_returns_base() {
        assert_eq!(decay_weight(8.0, 10 * HALF_LIFE_MS, 0), 8.0);
        assert_eq!(decay_weight(8.0, 10 * HALF_LIFE_MS, -1), 8.0);
    }

    #[test]
    fn huge_age_saturates_to_zero() {
        assert_eq!(decay_weight(8.0, i64::MAX, 1), 0.0);
    }

    #[test]
    fn stale_boundary_is_exclusive() {
        // One half-life: weight is exactly the floor, so not stale.
        assert!(!is_stale(8.0, HALF_LIFE_MS, HALF_LIFE_MS, 4.0));
        // Two half-lives: weight is below the floor, so stale.
        assert!(is_stale(8.0, 2 * HALF_LIFE_MS, HALF_LIFE_MS, 4.0));
        // Zero age at the base weight is not stale against a lower floor.
        assert!(!is_stale(8.0, 0, HALF_LIFE_MS, 4.0));
    }
}
