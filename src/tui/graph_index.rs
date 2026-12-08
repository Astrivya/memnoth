//! The home screen's live graph index.
//!
//! The graph is a derived artifact, so launching a session is enough of a
//! decision to rebuild it: `run` starts this when the graph is missing or
//! behind, on its own thread, and the home row reports the stages until it is
//! done. First paint never waits for it.
//!
//! The row is an instrument, not a mood. Every frame of the spinner is chosen
//! from the clock so the screen moves between reports, but the counts and the
//! bar only ever come from what `kg::index` actually reported: no phase invents
//! a percentage it does not have. When the run ends, its receipt holds the row
//! for one beat, so an index that took milliseconds is still legible.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::context::AppContext;

/// The stage the indexer is in, in the order it reports them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Walking the tree; no file total is known yet.
    #[default]
    Discovering,
    /// Parsing and extracting the files that changed.
    Parsing,
    /// Writing symbols and scanning for mentions.
    Linking,
}

/// How long a finished run's receipt stays on the home row.
const SETTLE: Duration = Duration::from_millis(1400);

/// What a finished run is worth: the numbers its receipt prints.
#[derive(Debug)]
struct Report {
    files: usize,
    symbols: usize,
    elapsed_ms: u64,
}

/// What the graph row says while a background index runs.
#[derive(Debug)]
pub(crate) struct Live {
    /// The phase `kg::index` last reported.
    stage: Stage,
    /// Files finished in the current phase.
    done: usize,
    /// Files in the current phase, when the indexer knows the total.
    total: usize,
    /// When this run started. The spinner and the elapsed clock read it.
    started: Instant,
    /// Set when the run finished: the row becomes a receipt until the hold
    /// expires, instead of snapping to the ready row before anyone sees it.
    settled: Option<Report>,
}

impl Stage {
    /// The word the row uses for this phase.
    fn label(self) -> &'static str {
        match self {
            Stage::Discovering => "discovering files",
            Stage::Parsing => "parsing",
            Stage::Linking => "linking",
        }
    }
}

impl Live {
    /// The row's value: a spinner, the stage, real counts, and the bar those
    /// counts earn — trimmed to `room` by [`stage_value`].
    pub fn value(&self, room: usize, motion: &crate::motion::MotionPolicy) -> String {
        if let Some(report) = &self.settled {
            return settle_value(report, room);
        }
        let elapsed = self.started.elapsed();
        stage_value(
            self.stage.label(),
            self.done,
            self.total,
            elapsed,
            room,
            motion.live_glyph(elapsed),
        )
    }

    /// Fold one progress line from `kg::index` into the stage.
    ///
    /// The vocabulary is produced by that function and nowhere else, so this
    /// match and those `progress(...)` calls change together.
    fn apply(&mut self, line: &str) {
        if line.starts_with("walking ") {
            self.stage = Stage::Discovering;
            self.done = 0;
            self.total = 0;
        } else if let Some(rest) = line.strip_prefix("extracting ") {
            if let Some((done, total)) = rest.split_once('/') {
                self.stage = Stage::Parsing;
                self.done = done.trim().parse().unwrap_or(self.done);
                self.total = total.trim().parse().unwrap_or(self.total);
            } else if rest.starts_with("symbols from") {
                self.stage = Stage::Parsing;
            }
        } else if line.starts_with("parsed ") {
            self.stage = Stage::Parsing;
            self.done = self.total;
        } else if line.starts_with("finding references") {
            // The mention scan covers every file, not the changed subset the
            // parse bar counted: reset rather than flash a full bar.
            self.stage = Stage::Linking;
            self.done = 0;
            self.total = 0;
        } else if line.starts_with("wrote the graph") {
            self.stage = Stage::Linking;
            self.done = self.total;
        } else if let Some(rest) = line.strip_prefix("indexing mentions ")
            && let Some((done, total)) = rest.split_once('/')
        {
            self.stage = Stage::Linking;
            self.done = done.trim().parse().unwrap_or(self.done);
            self.total = total.trim().parse().unwrap_or(self.total);
        }
    }
}

/// A stage line that gives up its ornaments in a fixed order as the window
/// narrows: the bar first, then the counts, then the clock. The words stay.
///
/// `room` is the value column — the frame minus the label and glyph columns —
/// so the line fits the row it is drawn in instead of wrapping into a second
/// one, which would double the height of the section.
pub(crate) fn stage_value(
    stage: &str,
    done: usize,
    total: usize,
    elapsed: Duration,
    room: usize,
    glyph: &str,
) -> String {
    let mut value = format!("{glyph} {stage}");
    let base = value.chars().count();
    let clock = format!(" · {:.1}s", elapsed.as_secs_f64());
    let counts = (total > 0).then(|| format!(" {done}/{total}"));
    let meter = (total > 0).then(|| format!(" {}", bar(done, total)));
    let counts_len = counts.as_ref().map_or(0, |text| text.chars().count());
    let meter_len = meter.as_ref().map_or(0, |text| text.chars().count());
    let clock_len = clock.chars().count();

    if base + counts_len + meter_len + clock_len <= room {
        value.push_str(counts.as_deref().unwrap_or_default());
        value.push_str(meter.as_deref().unwrap_or_default());
    } else if base + counts_len + clock_len <= room {
        value.push_str(counts.as_deref().unwrap_or_default());
    } else if base + clock_len > room {
        // No room even for the clock: the stage word is the last thing kept.
        return value;
    }
    value.push_str(&clock);
    value
}

/// The receipt a finished run leaves for one beat: a check, what the graph now
/// holds, and how long it took. No spinner and no bar — the work is over.
fn settle_value(report: &Report, room: usize) -> String {
    let base = format!("✓ indexed {} files", report.files);
    let symbols = format!(" · {} symbols", report.symbols);
    let clock = format!(" · {:.1}s", report.elapsed_ms as f64 / 1000.0);
    let base_len = base.chars().count();
    let symbols_len = symbols.chars().count();
    let clock_len = clock.chars().count();
    if base_len + symbols_len + clock_len <= room {
        return format!("{base}{symbols}{clock}");
    }
    if base_len + symbols_len <= room {
        return format!("{base}{symbols}");
    }
    if base_len + clock_len <= room {
        return format!("{base}{clock}");
    }
    base
}

/// A row that is working because a verb is running: the vault being created,
/// the sandbox being probed. No counts, because those verbs report none.
#[derive(Debug)]
pub(crate) struct VerbRow {
    label: &'static str,
    stage: &'static str,
    started: Instant,
}

impl VerbRow {
    pub fn new(label: &'static str, stage: &'static str) -> Self {
        Self {
            label,
            stage,
            started: Instant::now(),
        }
    }

    /// The fact this row belongs to (`vault`, `sandbox`).
    pub fn label(&self) -> &'static str {
        self.label
    }

    pub fn value(&self, room: usize, motion: &crate::motion::MotionPolicy) -> String {
        let elapsed = self.started.elapsed();
        stage_value(self.stage, 0, 0, elapsed, room, motion.live_glyph(elapsed))
    }
}

/// A ten-cell meter that moves only when a real count moves.
fn bar(done: usize, total: usize) -> String {
    const WIDTH: usize = 10;
    let filled = done
        .saturating_mul(WIDTH)
        .checked_div(total)
        .map(|cells| cells.min(WIDTH))
        .unwrap_or(0);
    format!("{}{}", "█".repeat(filled), "░".repeat(WIDTH - filled))
}

/// How a background run ended.
#[derive(Debug)]
pub(crate) enum Finished {
    /// The graph is current; the caller re-reads `kg status` for the counts.
    Indexed,
    /// The run failed; the home row says so and offers the manual verb.
    Failed(String),
}

/// One event from the index thread.
#[derive(Debug)]
enum Event {
    Line(String),
    Done(Result<Report, String>),
}

/// The background run, if one is in flight.
#[derive(Debug, Default)]
pub(crate) struct GraphIndex {
    rx: Option<Receiver<Event>>,
    live: Option<Live>,
    /// When the last run finished, so its receipt can hold the row briefly.
    settled_at: Option<Instant>,
}

impl GraphIndex {
    /// No run in flight.
    pub fn idle() -> Self {
        Self::default()
    }

    /// Start an incremental index off the UI thread.
    ///
    /// Returns `false` when a run is already in flight or the thread could not
    /// be spawned; either way the screen keeps working.
    pub fn start(&mut self, ctx: &AppContext) -> bool {
        if self.live.is_some() {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("memnoth-kg-index".to_string())
            .spawn(move || {
                let mut emit = |line: &str| {
                    let _ = tx.send(Event::Line(line.to_string()));
                };
                let result = crate::kg::index(&ctx, false, true, &mut emit)
                    .map(|report| Report {
                        files: report.files,
                        symbols: report.symbols,
                        elapsed_ms: report.elapsed_ms,
                    })
                    .map_err(|error| format!("{error:#}"));
                let _ = tx.send(Event::Done(result));
            });
        if spawned.is_err() {
            return false;
        }
        self.rx = Some(rx);
        self.live = Some(Live {
            stage: Stage::Discovering,
            done: 0,
            total: 0,
            started: Instant::now(),
            settled: None,
        });
        self.settled_at = None;
        true
    }

    /// The state the row should draw this frame, when a run is in flight.
    pub fn live(&self) -> Option<&Live> {
        self.live.as_ref()
    }

    /// Drain the indexer's reports. Returns the end of the run exactly once.
    pub fn poll(&mut self) -> Option<Finished> {
        // A finished run keeps its receipt on screen for a beat: an index that
        // took forty milliseconds otherwise snaps to the ready row before
        // anyone can read what it did.
        if let Some(settled_at) = self.settled_at
            && settled_at.elapsed() < SETTLE
        {
            return None;
        }
        if self.settled_at.is_some() {
            self.live = None;
            self.settled_at = None;
            return Some(Finished::Indexed);
        }

        let rx = self.rx.take()?;
        let mut failed = None;
        loop {
            match rx.try_recv() {
                Ok(Event::Line(line)) => {
                    if let Some(live) = &mut self.live {
                        live.apply(&line);
                    }
                }
                Ok(Event::Done(Ok(report))) => {
                    if let Some(live) = &mut self.live {
                        live.settled = Some(report);
                    }
                    self.settled_at = Some(Instant::now());
                    self.rx = None;
                    return None;
                }
                Ok(Event::Done(Err(error))) => {
                    failed = Some(Finished::Failed(error));
                    self.rx = None;
                    break;
                }
                Err(TryRecvError::Empty) => {
                    self.rx = Some(rx);
                    break;
                }
                // The thread went away without reporting: say so rather than
                // leaving the row spinning forever.
                Err(TryRecvError::Disconnected) => {
                    failed = Some(Finished::Failed(
                        "the indexer stopped without an answer".to_string(),
                    ));
                    self.rx = None;
                    break;
                }
            }
        }
        if failed.is_some() {
            self.live = None;
            self.settled_at = None;
        }
        failed
    }
}
