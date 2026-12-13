//! Frame instrumentation for the session screen.
//!
//! The run loop redraws on a fixed poll and refreshes through several
//! landings per pass, and until now nothing counted any of it: whether a
//! frame was drawn or skipped, whether the transcript was re-wrapped, and
//! how often a refresh re-opened the vault or re-walked the tree were all
//! invisible, so a slow screen could only be reported as "it got slow".
//! These counters are the smallest useful version of that visibility:
//! operation counts the loop can assert on, recorded where the work happens.
//!
//! Recording is counting only: a single relaxed atomic increment per event,
//! with no allocation, locking or formatting, so a caller may record on
//! the frame path without changing what the frame does. Turning a snapshot
//! into a line of text is a separate, pure step ([`format_snapshot`]) that
//! does no I/O; whether that line reaches a debug line, a log file or a
//! test assertion remains the caller's choice.
//!
//! The ordering is `Relaxed` throughout, matching the session screen's
//! existing atomic flag: the counts synchronise nothing, they only ever need
//! to be approximately current while running and exact when read after the
//! writers have stopped.

use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
use serde::{Deserialize, Serialize};

/// Counts of the frame-loop operations worth knowing about.
///
/// Each field counts one kind of event, recorded by its `record_*` method at
/// the site where the event happens. The fields are private so the counts
/// can only move through those methods; readers take a [`PerfSnapshot`].
#[derive(Debug, Default)]
pub(crate) struct FrameCounters {
    /// Frames actually drawn.
    draws: AtomicU64,
    /// Draws skipped because nothing had changed, or because several
    /// pending updates were coalesced into one frame.
    coalesced_skips: AtomicU64,
    /// Transcript re-wraps: each rebuild of the wrapped visual lines.
    #[cfg(test)]
    rewraps: AtomicU64,
    /// Vault opens, including the opens a refresh makes only to read the
    /// brief and the context pane.
    #[cfg(test)]
    vault_opens: AtomicU64,
    /// Graph status walks: each pass that re-reads the tree to decide
    /// whether the index is behind.
    #[cfg(test)]
    graph_walks: AtomicU64,
}

impl FrameCounters {
    /// A counter set with every count at zero.
    pub(crate) const fn new() -> Self {
        Self {
            draws: AtomicU64::new(0),
            coalesced_skips: AtomicU64::new(0),
            #[cfg(test)]
            rewraps: AtomicU64::new(0),
            #[cfg(test)]
            vault_opens: AtomicU64::new(0),
            #[cfg(test)]
            graph_walks: AtomicU64::new(0),
        }
    }

    /// Record one drawn frame.
    pub(crate) fn record_draw(&self) {
        self.draws.fetch_add(1, Ordering::Relaxed);
    }

    /// Record one draw skipped as redundant or coalesced.
    pub(crate) fn record_coalesced_skip(&self) {
        self.coalesced_skips.fetch_add(1, Ordering::Relaxed);
    }

    /// Record one transcript re-wrap.
    #[cfg(test)]
    pub(crate) fn record_rewrap(&self) {
        self.rewraps.fetch_add(1, Ordering::Relaxed);
    }

    /// Record one vault open.
    #[cfg(test)]
    pub(crate) fn record_vault_open(&self) {
        self.vault_opens.fetch_add(1, Ordering::Relaxed);
    }

    /// Record one graph status walk.
    #[cfg(test)]
    pub(crate) fn record_graph_walk(&self) {
        self.graph_walks.fetch_add(1, Ordering::Relaxed);
    }

    /// Every count as it stands now, as plain values a caller may keep,
    /// compare, print or serialise without holding the counters.
    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> PerfSnapshot {
        PerfSnapshot {
            draws: self.draws.load(Ordering::Relaxed),
            coalesced_skips: self.coalesced_skips.load(Ordering::Relaxed),
            rewraps: self.rewraps.load(Ordering::Relaxed),
            vault_opens: self.vault_opens.load(Ordering::Relaxed),
            graph_walks: self.graph_walks.load(Ordering::Relaxed),
        }
    }

    /// Zero every count, so a measurement window starts empty.
    #[cfg(test)]
    pub(crate) fn reset(&self) {
        self.draws.store(0, Ordering::Relaxed);
        self.coalesced_skips.store(0, Ordering::Relaxed);
        self.rewraps.store(0, Ordering::Relaxed);
        self.vault_opens.store(0, Ordering::Relaxed);
        self.graph_walks.store(0, Ordering::Relaxed);
    }
}

/// The counter set for the running process.
///
/// The session screen is one per process, and later readers (tests, a
/// doctor report) may run after the loop that recorded the counts has
/// exited, so the counts live here rather than on the `App` the loop owns.
static FRAME_COUNTERS: FrameCounters = FrameCounters::new();

/// Record one drawn frame in the process counters.
pub(crate) fn record_draw() {
    FRAME_COUNTERS.record_draw();
}

/// Record one draw skipped as redundant or coalesced in the process counters.
pub(crate) fn record_coalesced_skip() {
    FRAME_COUNTERS.record_coalesced_skip();
}

/// The process counters as they stand now.
#[cfg(test)]
pub(crate) fn snapshot() -> PerfSnapshot {
    FRAME_COUNTERS.snapshot()
}

/// Zero the process counters, so a measurement window starts empty.
#[cfg(test)]
pub(crate) fn reset() {
    FRAME_COUNTERS.reset();
}

/// One reading of [`FrameCounters`]: the same counts, as plain values.
///
/// This is the serialisable shape. It owns no atomics, so it can be stored,
/// compared, written to a log or handed to a test; the counters themselves
/// stay where the events happen.
#[cfg(test)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PerfSnapshot {
    /// Frames actually drawn.
    pub draws: u64,
    /// Draws skipped as redundant or coalesced.
    pub coalesced_skips: u64,
    /// Transcript re-wraps.
    pub rewraps: u64,
    /// Vault opens.
    pub vault_opens: u64,
    /// Graph status walks.
    pub graph_walks: u64,
}

#[cfg(test)]
impl PerfSnapshot {
    /// Every recorded event in this reading, across all five counts.
    pub(crate) fn total_events(&self) -> u64 {
        self.draws
            .saturating_add(self.coalesced_skips)
            .saturating_add(self.rewraps)
            .saturating_add(self.vault_opens)
            .saturating_add(self.graph_walks)
    }
}

/// Every recorded event in `snapshot`, across all five counts.
#[cfg(test)]
pub(crate) fn total_events(snapshot: &PerfSnapshot) -> u64 {
    snapshot.total_events()
}

/// Every recorded event in `snapshot`, across all five counts.
///
/// Alias of [`total_events`] for callers that name the operation
/// `count_events` rather than `total_events`; the arithmetic is identical.
#[cfg(test)]
pub(crate) fn count_events(snapshot: &PerfSnapshot) -> u64 {
    total_events(snapshot)
}

/// One deterministic line for `snapshot`, in field order, with no trailing
/// newline: `draws=N coalesced_skips=N rewraps=N vault_opens=N graph_walks=N`.
#[cfg(test)]
pub(crate) fn format_snapshot(snapshot: &PerfSnapshot) -> String {
    format!(
        "draws={} coalesced_skips={} rewraps={} vault_opens={} graph_walks={}",
        snapshot.draws,
        snapshot.coalesced_skips,
        snapshot.rewraps,
        snapshot.vault_opens,
        snapshot.graph_walks
    )
}

/// One deterministic line for `snapshot`, byte-for-byte identical to
/// [`format_snapshot`].
///
/// A pure wrapper that gives callers a name describing the act of rendering
/// the perf counters. It delegates straight to [`format_snapshot`], formatting
/// the same five counts in the same field order and appending nothing, so the
/// rendered line is exactly the snapshot's canonical line.
#[cfg(test)]
pub(crate) fn render_perf_counters(snapshot: &PerfSnapshot) -> String {
    format_snapshot(snapshot)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn starts_at_zero() {
        let counters = FrameCounters::new();
        assert_eq!(counters.snapshot(), PerfSnapshot::default());
    }

    #[test]
    fn each_record_moves_only_its_own_counter() {
        let counters = FrameCounters::new();
        counters.record_draw();
        counters.record_draw();
        counters.record_coalesced_skip();
        counters.record_rewrap();
        counters.record_rewrap();
        counters.record_rewrap();
        counters.record_vault_open();
        counters.record_graph_walk();
        counters.record_graph_walk();
        assert_eq!(
            counters.snapshot(),
            PerfSnapshot {
                draws: 2,
                coalesced_skips: 1,
                rewraps: 3,
                vault_opens: 1,
                graph_walks: 2,
            }
        );
    }

    #[test]
    fn reset_zeroes_every_counter() {
        let counters = FrameCounters::new();
        counters.record_draw();
        counters.record_coalesced_skip();
        counters.record_rewrap();
        counters.record_vault_open();
        counters.record_graph_walk();
        counters.reset();
        assert_eq!(counters.snapshot(), PerfSnapshot::default());
        // Recording after a reset starts again from zero.
        counters.record_draw();
        assert_eq!(counters.snapshot().draws, 1);
    }

    #[test]
    fn snapshot_is_a_copy_that_later_records_do_not_move() {
        let counters = FrameCounters::new();
        counters.record_draw();
        let taken = counters.snapshot();
        counters.record_draw();
        counters.record_graph_walk();
        assert_eq!(taken.draws, 1);
        assert_eq!(taken.graph_walks, 0);
        assert_eq!(counters.snapshot().draws, 2);
    }

    #[test]
    fn counts_survive_concurrent_recording() {
        let counters = Arc::new(FrameCounters::new());
        let mut handles = Vec::new();
        for _ in 0..4 {
            let counters = Arc::clone(&counters);
            handles.push(std::thread::spawn(move || {
                for _ in 0..250 {
                    counters.record_draw();
                    counters.record_graph_walk();
                }
            }));
        }
        for handle in handles {
            handle.join().expect("recording thread panicked");
        }
        let snapshot = counters.snapshot();
        assert_eq!(snapshot.draws, 1000);
        assert_eq!(snapshot.graph_walks, 1000);
        assert_eq!(snapshot.coalesced_skips, 0);
        assert_eq!(snapshot.rewraps, 0);
        assert_eq!(snapshot.vault_opens, 0);
    }

    #[test]
    fn snapshot_serialises_with_its_field_names() {
        let counters = FrameCounters::new();
        counters.record_draw();
        counters.record_draw();
        counters.record_coalesced_skip();
        counters.record_rewrap();
        counters.record_vault_open();
        counters.record_vault_open();
        counters.record_vault_open();
        counters.record_graph_walk();
        let snapshot = counters.snapshot();
        let json = serde_json::to_string(&snapshot).expect("snapshot serialises");
        assert!(json.contains("\"draws\":2"), "{json}");
        assert!(json.contains("\"coalesced_skips\":1"), "{json}");
        assert!(json.contains("\"rewraps\":1"), "{json}");
        assert!(json.contains("\"vault_opens\":3"), "{json}");
        assert!(json.contains("\"graph_walks\":1"), "{json}");
        let round_trip: PerfSnapshot = serde_json::from_str(&json).expect("snapshot deserialises");
        assert_eq!(round_trip, snapshot);
    }

    #[test]
    fn format_snapshot_of_zero_snapshot_is_exact() {
        assert_eq!(
            format_snapshot(&PerfSnapshot::default()),
            "draws=0 coalesced_skips=0 rewraps=0 vault_opens=0 graph_walks=0"
        );
    }

    #[test]
    fn format_snapshot_lists_populated_counts_in_field_order() {
        let snapshot = PerfSnapshot {
            draws: 12,
            coalesced_skips: 3,
            rewraps: 7,
            vault_opens: 5,
            graph_walks: 9,
        };
        assert_eq!(
            format_snapshot(&snapshot),
            "draws=12 coalesced_skips=3 rewraps=7 vault_opens=5 graph_walks=9"
        );
    }

    #[test]
    fn render_perf_counters_matches_format_snapshot_for_zero() {
        let snapshot = PerfSnapshot::default();
        assert_eq!(render_perf_counters(&snapshot), format_snapshot(&snapshot));
    }

    #[test]
    fn render_perf_counters_matches_format_snapshot_for_populated() {
        let snapshot = PerfSnapshot {
            draws: 12,
            coalesced_skips: 3,
            rewraps: 7,
            vault_opens: 5,
            graph_walks: 9,
        };
        assert_eq!(render_perf_counters(&snapshot), format_snapshot(&snapshot));
    }

    #[test]
    fn count_events_aliases_total_events() {
        let zero = PerfSnapshot::default();
        assert_eq!(count_events(&zero), total_events(&zero));
        let snapshot = PerfSnapshot {
            draws: 12,
            coalesced_skips: 3,
            rewraps: 7,
            vault_opens: 5,
            graph_walks: 9,
        };
        assert_eq!(count_events(&snapshot), total_events(&snapshot));
    }

    #[test]
    fn total_events_sums_every_count() {
        assert_eq!(PerfSnapshot::default().total_events(), 0);
        assert_eq!(total_events(&PerfSnapshot::default()), 0);
        let snapshot = PerfSnapshot {
            draws: 12,
            coalesced_skips: 3,
            rewraps: 7,
            vault_opens: 5,
            graph_walks: 9,
        };
        assert_eq!(snapshot.total_events(), 36);
        assert_eq!(total_events(&snapshot), 36);
    }
}
