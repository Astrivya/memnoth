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

/// One entry after decay, with its staleness against the caller's floor.
#[derive(Debug, Clone, PartialEq)]
pub struct DecayedEntry {
    /// Identifier of the decayed entry, carried through unchanged.
    pub id: String,
    /// Decayed weight after applying [`decay_weight`].
    pub weight: f64,
    /// Whether the decayed weight is below the caller's stale floor.
    pub stale: bool,
}

/// Decay a batch of `(id, base_weight, last_accessed_ms)` entries as of
/// `now_ms`, preserving input order.
///
/// Age is `now_ms.saturating_sub(last_accessed_ms)`; a future
/// `last_accessed_ms` yields a negative age, which [`decay_weight`] clamps
/// to the base weight.
pub fn decay_entries(
    entries: &[(String, f64, i64)],
    half_life_ms: i64,
    floor: f64,
    now_ms: i64,
) -> Vec<DecayedEntry> {
    entries
        .iter()
        .map(|(id, base_weight, last_accessed_ms)| {
            let age_ms = now_ms.saturating_sub(*last_accessed_ms);
            DecayedEntry {
                id: id.clone(),
                weight: decay_weight(*base_weight, age_ms, half_life_ms),
                stale: is_stale(*base_weight, age_ms, half_life_ms, floor),
            }
        })
        .collect()
}

/// Render decayed entries as text, one line per entry in slice order.
///
/// Each line is `<id> weight=<weight at 6 decimal places> stale=<true|false>`,
/// lines are joined by `\n` with no trailing newline, and an empty slice
/// renders as an empty string. Pure.
pub fn render_decayed_text(entries: &[DecayedEntry]) -> String {
    entries
        .iter()
        .map(|entry| {
            format!(
                "{} weight={:.6} stale={}",
                entry.id, entry.weight, entry.stale
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render only the stale entries as text, one line per entry in slice order.
///
/// Each line uses the same format as [`render_decayed_text`]:
/// `<id> weight=<weight at 6 decimal places> stale=true`. Lines are joined
/// by `\n` with no trailing newline, and an empty stale set (including an
/// empty slice) renders as `no stale entries`. Pure.
pub fn render_stale_text(entries: &[DecayedEntry]) -> String {
    let lines: Vec<String> = entries
        .iter()
        .filter(|entry| entry.stale)
        .map(|entry| {
            format!(
                "{} weight={:.6} stale={}",
                entry.id, entry.weight, entry.stale
            )
        })
        .collect();
    if lines.is_empty() {
        return "no stale entries".to_string();
    }
    lines.join("\n")
}

/// Render a full decay report: a summary header followed by every entry.
///
/// The header is `entries=<total> stale=<stale count>`; when there are
/// entries it is followed by a newline and the lines from
/// [`render_decayed_text`] in slice order. An empty slice renders as just
/// `entries=0 stale=0` with no trailing newline. Pure.
pub fn render_decay_report_text(entries: &[DecayedEntry]) -> String {
    let header = format!(
        "entries={} stale={}",
        entries.len(),
        entries.iter().filter(|entry| entry.stale).count()
    );
    let body = render_decayed_text(entries);
    if body.is_empty() {
        header
    } else {
        format!("{}\n{}", header, body)
    }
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

    #[test]
    fn decay_entries_powers_of_two_preserve_order() {
        let now_ms = 10_000;
        let entries = vec![
            ("zero".to_string(), 8.0, now_ms),
            ("one".to_string(), 8.0, now_ms - HALF_LIFE_MS),
            ("two".to_string(), 8.0, now_ms - 2 * HALF_LIFE_MS),
            ("three".to_string(), 8.0, now_ms - 3 * HALF_LIFE_MS),
        ];
        let decayed = decay_entries(&entries, HALF_LIFE_MS, 0.0, now_ms);
        assert_eq!(
            decayed,
            vec![
                DecayedEntry {
                    id: "zero".to_string(),
                    weight: 8.0,
                    stale: false,
                },
                DecayedEntry {
                    id: "one".to_string(),
                    weight: 4.0,
                    stale: false,
                },
                DecayedEntry {
                    id: "two".to_string(),
                    weight: 2.0,
                    stale: false,
                },
                DecayedEntry {
                    id: "three".to_string(),
                    weight: 1.0,
                    stale: false,
                },
            ]
        );
    }

    #[test]
    fn decay_entries_stale_flags_at_floor() {
        let now_ms = 10_000;
        // Floor 2.0: exactly two half-lives lands on the floor (not stale);
        // three half-lives falls below it (stale).
        let entries = vec![
            ("at_floor".to_string(), 8.0, now_ms - 2 * HALF_LIFE_MS),
            ("below_floor".to_string(), 8.0, now_ms - 3 * HALF_LIFE_MS),
        ];
        let decayed = decay_entries(&entries, HALF_LIFE_MS, 2.0, now_ms);
        assert_eq!(decayed[0].weight, 2.0);
        assert!(!decayed[0].stale);
        assert_eq!(decayed[1].weight, 1.0);
        assert!(decayed[1].stale);
    }

    #[test]
    fn decay_entries_future_last_accessed_returns_base() {
        let now_ms = 10_000;
        let entries = vec![("future".to_string(), 8.0, now_ms + 5_000)];
        let decayed = decay_entries(&entries, HALF_LIFE_MS, 4.0, now_ms);
        assert_eq!(
            decayed,
            vec![DecayedEntry {
                id: "future".to_string(),
                weight: 8.0,
                stale: false,
            }]
        );
    }

    #[test]
    fn decay_entries_empty_returns_empty() {
        assert!(decay_entries(&[], HALF_LIFE_MS, 1.0, 10_000).is_empty());
    }

    #[test]
    fn render_decayed_text_populated_exact_powers_of_two() {
        let entries = vec![
            DecayedEntry {
                id: "zero".to_string(),
                weight: 8.0,
                stale: false,
            },
            DecayedEntry {
                id: "one".to_string(),
                weight: 4.0,
                stale: false,
            },
            DecayedEntry {
                id: "two".to_string(),
                weight: 2.0,
                stale: false,
            },
            DecayedEntry {
                id: "three".to_string(),
                weight: 1.0,
                stale: false,
            },
        ];
        assert_eq!(
            render_decayed_text(&entries),
            "zero weight=8.000000 stale=false\none weight=4.000000 stale=false\ntwo weight=2.000000 stale=false\nthree weight=1.000000 stale=false"
        );
    }

    #[test]
    fn render_decayed_text_empty_is_empty() {
        assert_eq!(render_decayed_text(&[]), "");
    }

    #[test]
    fn render_decayed_text_stale_flag_line() {
        let entries = vec![DecayedEntry {
            id: "below_floor".to_string(),
            weight: 1.0,
            stale: true,
        }];
        assert_eq!(
            render_decayed_text(&entries),
            "below_floor weight=1.000000 stale=true"
        );
    }

    #[test]
    fn render_stale_text_populated_exact_filters_non_stale() {
        let entries = vec![
            DecayedEntry {
                id: "zero".to_string(),
                weight: 8.0,
                stale: false,
            },
            DecayedEntry {
                id: "below_floor".to_string(),
                weight: 1.0,
                stale: true,
            },
            DecayedEntry {
                id: "one".to_string(),
                weight: 4.0,
                stale: false,
            },
            DecayedEntry {
                id: "older".to_string(),
                weight: 0.5,
                stale: true,
            },
        ];
        assert_eq!(
            render_stale_text(&entries),
            "below_floor weight=1.000000 stale=true\nolder weight=0.500000 stale=true"
        );
    }

    #[test]
    fn render_stale_text_none_stale_is_placeholder() {
        let entries = vec![
            DecayedEntry {
                id: "zero".to_string(),
                weight: 8.0,
                stale: false,
            },
            DecayedEntry {
                id: "one".to_string(),
                weight: 4.0,
                stale: false,
            },
        ];
        assert_eq!(render_stale_text(&entries), "no stale entries");
    }

    #[test]
    fn render_stale_text_empty_is_placeholder() {
        assert_eq!(render_stale_text(&[]), "no stale entries");
    }

    #[test]
    fn render_decay_report_text_mixed_is_exact() {
        let entries = vec![
            DecayedEntry {
                id: "fresh".to_string(),
                weight: 8.0,
                stale: false,
            },
            DecayedEntry {
                id: "edge".to_string(),
                weight: 2.0,
                stale: false,
            },
            DecayedEntry {
                id: "old".to_string(),
                weight: 1.0,
                stale: true,
            },
        ];
        assert_eq!(
            render_decay_report_text(&entries),
            "entries=3 stale=1\nfresh weight=8.000000 stale=false\nedge weight=2.000000 stale=false\nold weight=1.000000 stale=true"
        );
    }

    #[test]
    fn render_decay_report_text_empty_is_header_only() {
        assert_eq!(render_decay_report_text(&[]), "entries=0 stale=0");
    }
}
