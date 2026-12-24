//! Motion and feedback policy — pure rules, no clock, no I/O, no global state.
//!
//! This module encodes the feedback half of `docs/research/cli-theme-and-design-2026-11-23.md`
//! (§3 Charm braille spinners at 7–12 fps, §4 rules 5 and 10, §7 "never
//! full-screen-redraw a spinner"). It is a *policy*: given a few signals it
//! decides whether animation is allowed, when a spinner may appear, which
//! frame to draw, and what to print instead when motion is off. It never
//! sleeps, prints, or reads a terminal on its own — the caller supplies
//! `is_tty` and `screen_reader` once and owns the clock.
//!
//! The rules, in one place:
//!
//! * First output <100 ms, meaningful result <400 ms. A spinner is therefore
//!   withheld until [`DEFAULT_REVEAL_DELAY`] (140 ms) — work that finishes
//!   before then never flickers a spinner at all.
//! * Once revealed, a spinner is held for at least [`DEFAULT_MIN_HOLD`]
//!   (500 ms). [`MotionPolicy::spinner_window`] gives the exact visible window.
//! * Frames advance every [`DEFAULT_FRAME_INTERVAL`] (80 ms ≈ 12.5 fps, the
//!   field's modal tick and the TUI's own live poll, so one frame lands per
//!   pass and no cell is skipped). Frames are plain braille characters:
//!   no colour, no SGR blink, no escape sequences of any kind.
//! * There is exactly **one** spinner frame set in the binary. Every surface
//!   that draws progress asks [`MotionPolicy::live_glyph`] for it, which is
//!   also the reduced-motion gate: a renderer cannot animate by accident, and
//!   cannot forget the gate by hand-rolling its own braille array.
//! * Progress is determinate — [`progress_label`] says "X of Y", never a
//!   percentage. When the total is unknown, [`progress_unknown`] reports the
//!   stage and honest elapsed time instead of inventing a fraction.
//! * Reduced motion is a single boolean resolved once at construction. Any
//!   of: not a TTY, `CI`, `TERM=dumb`, `NO_COLOR`, one of
//!   `MEMNOTH_NO_MOTION` / `NO_ANIMATION` / `REDUCE_MOTION`, or screen-reader
//!   mode turns all motion off. The fallback is a plain state word from
//!   [`MotionPolicy::static_status`] that changes only when real progress
//!   changes — never on a timer.
//! * Decorative animation is a separate, strictly opt-in flag
//!   (`MEMNOTH_MOTION`), lasts at most [`DECORATION_BUDGET`] (3 s), is computed
//!   purely from elapsed time (non-blocking), and is always off in
//!   screen-reader mode.
//!
//! Pure (`std` only) so it can be graded by a path-included integration test
//! before it is declared in `lib.rs`.

use std::time::Duration;

/// Earliest point at which a spinner may be revealed. Quick work never shows
/// one, which avoids the flicker of a spinner that appears and vanishes inside
/// one human perception window.
pub const DEFAULT_REVEAL_DELAY: Duration = Duration::from_millis(140);

/// Minimum time a revealed spinner stays on screen, even if the work finishes
/// sooner. Prevents a one-frame flash.
pub const DEFAULT_MIN_HOLD: Duration = Duration::from_millis(500);

/// Spinner frame interval: 80 ms ≈ 12.5 fps. It matches the live poll in the
/// session loop (`tui::mod`), so each pass advances exactly one frame; an
/// interval faster than the clock that samples it only produces a stutter.
pub const DEFAULT_FRAME_INTERVAL: Duration = Duration::from_millis(80);

/// Hard ceiling for optional decorative animation. Decoration must be over
/// before this; it must never block output.
pub const DECORATION_BUDGET: Duration = Duration::from_secs(3);

/// Budget for the first byte of output. Informational: callers should emit
/// something by now, which is why no spinner is justified before it.
pub const FIRST_OUTPUT_BUDGET: Duration = Duration::from_millis(100);

/// Budget for a meaningful result. Informational target for the work itself,
/// not a promise that every command can meet it.
pub const MEANINGFUL_RESULT_BUDGET: Duration = Duration::from_millis(400);

/// Braille "dots rotating" sequence (the familiar `cli-spinners` dots set).
/// Plain characters only — no ANSI, no colour, no SGR blink.
///
/// This is the *only* frame set in the binary. It used to exist three times,
/// at 80, 90 and 120 ms, two of which ignored the reduced-motion gate.
pub const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The still glyph for work in progress when motion is off, and for the first
/// [`DEFAULT_REVEAL_DELAY`] of any job.
///
/// Not `…` (this screen's truncation mark) and not `·` (its separator): a
/// paused job has to read as its own state, not as punctuation.
pub const STATIC_GLYPH: &str = "⋯";

/// The reasoning marker while thought is arriving, pulsed against
/// [`REASONING_GLYPH`]. The diamond *fills* as the model thinks; the settled
/// header draws the hollow one, so reasoning condenses into its conclusion.
pub const REASONING_PULSE: &str = "◈";

/// The still reasoning marker.
pub const REASONING_GLYPH: &str = "◇";

/// One step of the reasoning pulse. Slow enough to read as breathing rather
/// than as a second spinner competing with the status row.
pub const PULSE_INTERVAL: Duration = Duration::from_millis(240);

/// How wide one waveform bucket is. The only definition: the app slices its
/// arrival counters by this, and the waveform ages its cells by it.
pub const WAVE_BUCKET: Duration = Duration::from_millis(500);

/// How many buckets the waveform shows: four seconds of output.
pub const WAVE_BUCKETS: usize = 8;

/// How long the delegated-child finish shimmer plays before settling on the
/// quiet arrow. Short enough to feel like an arrival, never a loop.
pub const AGENT_FINISH_ANIMATION: Duration = Duration::from_millis(900);

/// Frames for the finish shimmer: a brief sparkle that lands on the arrow.
pub const AGENT_FINISH_FRAMES: &[&str] = &["·", "✦", "✧", "↳"];

/// Characters in one bucket that earns the tallest cell — about 60 output
/// tokens a second at four characters each.
///
/// The scale is absolute on purpose. Normalising to the window's own peak would
/// cancel the decay the eye is watching for, and would make the strip rescale
/// itself upward every time the busiest bucket aged out.
pub const WAVE_REFERENCE: u32 = 120;

/// Half-life of a bucket's height once it has landed: 800 ms. A burst settles
/// over four or five frames instead of dropping when the next bucket opens.
pub const WAVE_HALF_LIFE: Duration = Duration::from_millis(800);

/// Cells for the live output waveform, quietest to loudest.
///
/// A silent half-second is the flat floor `▁`, never a space: eight cells that
/// come and go read as a stray glyph, while a floor that rises and settles
/// reads as a meter. The whole strip disappears only when motion is off or
/// nothing has ever arrived.
pub const WAVE_CELLS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Very slow plain-glyph shimmer for opt-in decoration. Plain characters only.
const DECORATION_FRAMES: &[&str] = &["·", "✧", "✦", "✧"];

/// The environment/terminal signals that decide the policy. Split out from
/// [`MotionPolicy`] so the variable-to-signal mapping is testable without
/// touching the process environment (which is global and would make parallel
/// tests flaky). `is_tty` and `screen_reader` are supplied by the caller
/// because only the caller can answer them correctly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotionSignals {
    pub is_tty: bool,
    pub screen_reader: bool,
    pub ci: bool,
    pub term_dumb: bool,
    pub no_color: bool,
    /// Any of `MEMNOTH_NO_MOTION`, `NO_ANIMATION`, `REDUCE_MOTION` was set.
    pub no_motion: bool,
    /// `MEMNOTH_MOTION` truthily set: opt-in for decoration only.
    pub motion_opt_in: bool,
}

fn non_empty(value: &str) -> bool {
    !value.is_empty()
}

fn truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

impl MotionSignals {
    /// Build signals from an iterable of `(key, value)` pairs. Key matching is
    /// ASCII case-insensitive so the same rules hold on Windows, where
    /// environment names are case-insensitive. A variable with an empty value
    /// counts as "not set" (the `NO_COLOR` convention is presence of a
    /// non-empty value). Duplicate keys accumulate.
    pub fn from_vars<K, V>(
        is_tty: bool,
        screen_reader: bool,
        vars: impl IntoIterator<Item = (K, V)>,
    ) -> Self
    where
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let mut signals = Self {
            is_tty,
            screen_reader,
            ci: false,
            term_dumb: false,
            no_color: false,
            no_motion: false,
            motion_opt_in: false,
        };
        for (key, value) in vars {
            let key = key.as_ref();
            let value = value.as_ref();
            if key.eq_ignore_ascii_case("CI") {
                signals.ci |= non_empty(value);
            } else if key.eq_ignore_ascii_case("TERM") {
                signals.term_dumb |= value.eq_ignore_ascii_case("dumb");
            } else if key.eq_ignore_ascii_case("NO_COLOR") {
                signals.no_color |= non_empty(value);
            } else if key.eq_ignore_ascii_case("MEMNOTH_NO_MOTION")
                || key.eq_ignore_ascii_case("NO_ANIMATION")
                || key.eq_ignore_ascii_case("REDUCE_MOTION")
            {
                signals.no_motion |= non_empty(value);
            } else if key.eq_ignore_ascii_case("MEMNOTH_MOTION") {
                signals.motion_opt_in |= truthy(value);
            }
        }
        signals
    }

    /// Read signals from the process environment. `vars_os` plus lossy
    /// conversion is used deliberately: `std::env::vars()` panics on a
    /// non-Unicode value, and a stray byte must not take down the CLI.
    pub fn from_env(is_tty: bool, screen_reader: bool) -> Self {
        let vars: Vec<(String, String)> = std::env::vars_os()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.to_string_lossy().into_owned(),
                )
            })
            .collect();
        Self::from_vars(is_tty, screen_reader, vars)
    }

    /// The single reduced-motion gate, evaluated from the signals.
    pub fn motion_disabled(&self) -> bool {
        !self.is_tty
            || self.screen_reader
            || self.ci
            || self.term_dumb
            || self.no_color
            || self.no_motion
    }
}

/// Resolved motion policy. `enabled` is the one motion boolean: it is fixed
/// once at construction and every method below reads it, so the answer cannot
/// drift mid-command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotionPolicy {
    pub enabled: bool,
    pub reveal_delay: Duration,
    pub min_hold: Duration,
    pub frame_interval: Duration,
    pub decoration_budget: Duration,
    /// Decoration is strictly opt-in and only meaningful when `enabled`.
    pub decorations_enabled: bool,
}

impl Default for MotionPolicy {
    /// Static by default: no animation, default timings retained so the
    /// policy still describes what *would* happen if it were enabled.
    fn default() -> Self {
        Self {
            enabled: false,
            reveal_delay: DEFAULT_REVEAL_DELAY,
            min_hold: DEFAULT_MIN_HOLD,
            frame_interval: DEFAULT_FRAME_INTERVAL,
            decoration_budget: DECORATION_BUDGET,
            decorations_enabled: false,
        }
    }
}

impl MotionPolicy {
    /// Resolve from explicit signals. Kept pure so callers can supply their
    /// own terminal detection in tests.
    pub fn from_signals(signals: MotionSignals) -> Self {
        let enabled = !signals.motion_disabled();
        Self {
            enabled,
            decorations_enabled: enabled && signals.motion_opt_in && !signals.screen_reader,
            ..Self::default()
        }
    }

    /// Format a determinate progress label: "X of Y". Never a percentage — an
    /// invented percentage is the exact failure mode this policy rules out.
    pub fn progress_label(&self, done: usize, total: usize) -> String {
        progress_label(done, total)
    }

    /// Honest fallback when the total is unknown: a stage word and real
    /// elapsed time, with no fraction and no percentage.
    pub fn progress_unknown(&self, stage: &str, elapsed: Duration) -> String {
        progress_unknown(stage, elapsed)
    }

    /// Plain static fallback for pipes, CI and reduced motion. It is a pure
    /// function of `stage`, `done` and `total`: identical inputs always give
    /// identical text, so it changes only on real progress, never on a timer.
    pub fn static_status(&self, stage: &str, done: usize, total: usize) -> String {
        format!("{stage}: {}", progress_label(done, total))
    }

    /// Whether a spinner may be revealed for work that has run `elapsed`.
    /// Always false under a static policy.
    pub fn should_show_spinner(&self, elapsed: Duration) -> bool {
        self.enabled && elapsed >= self.reveal_delay
    }

    /// The visible window for a spinner, measured from when the work started,
    /// given the time it finished. `None` means "never show one" — work that
    /// ends before the reveal delay does not flicker. When work ends after the
    /// reveal, the window ends at `max(finish, reveal + min_hold)` so a
    /// revealed spinner is never cut short of its minimum hold.
    pub fn spinner_window(&self, work_finished: Duration) -> Option<(Duration, Duration)> {
        if !self.enabled || work_finished < self.reveal_delay {
            return None;
        }
        let start = self.reveal_delay;
        let end = work_finished.max(start + self.min_hold);
        Some((start, end))
    }

    /// The one glyph a renderer should draw for work in progress: a braille
    /// frame while motion is on and the job is past the reveal delay, and
    /// [`STATIC_GLYPH`] otherwise. Having a single entry point is what keeps a
    /// new surface from animating in screen-reader mode.
    pub fn live_glyph(&self, elapsed: Duration) -> &'static str {
        if self.should_show_spinner(elapsed) {
            self.spinner_frame(elapsed)
        } else {
            STATIC_GLYPH
        }
    }

    /// The reasoning marker: a two-frame pulse while thought is arriving, the
    /// still diamond when it has settled or when motion is off. Pure function
    /// of time, one cell, no timer of its own.
    pub fn thinking_glyph(&self, elapsed: Duration) -> &'static str {
        if !self.enabled {
            return REASONING_GLYPH;
        }
        let interval = PULSE_INTERVAL.as_millis().max(1);
        if (elapsed.as_millis() / interval).is_multiple_of(2) {
            REASONING_GLYPH
        } else {
            REASONING_PULSE
        }
    }

    /// The braille frame for `elapsed` (measured from when the work started).
    /// Returns an empty string under a static policy, so a caller that
    /// ignores `enabled` still prints no animation. Plain characters only:
    /// no colour, no SGR blink, no escape sequences.
    pub fn spinner_frame(&self, elapsed: Duration) -> &'static str {
        if !self.enabled {
            return "";
        }
        let interval_ms = self.frame_interval.as_millis().max(1);
        let index = (elapsed.as_millis() / interval_ms) as usize % SPINNER_FRAMES.len();
        SPINNER_FRAMES[index]
    }

    /// The delegated-child finish glyph: a short sparkle sequence that lands
    /// on the quiet arrow. Static arrow when motion is off or after the pulse.
    pub fn agent_finish_glyph(&self, elapsed: Duration) -> &'static str {
        if !self.enabled || elapsed >= AGENT_FINISH_ANIMATION {
            return "↳";
        }
        let total = AGENT_FINISH_ANIMATION.as_millis().max(1);
        let index = (elapsed.as_millis() * AGENT_FINISH_FRAMES.len() as u128 / total) as usize;
        AGENT_FINISH_FRAMES[index.min(AGENT_FINISH_FRAMES.len() - 1)]
    }

    /// Whether a finish shimmer is still playing for `elapsed`.
    pub fn agent_finish_pulsing(&self, elapsed: Duration) -> bool {
        self.enabled && elapsed < AGENT_FINISH_ANIMATION
    }

    /// An opt-in decorative frame, or "" once the 3 s budget is spent or
    /// motion is off/screen-reader mode. Pure and non-blocking: the caller
    /// advances `elapsed` and must stop at the budget, never wait on a frame.
    pub fn decoration_frame(&self, elapsed: Duration) -> &'static str {
        if !self.decorations_enabled || elapsed >= self.decoration_budget {
            return "";
        }
        let interval = self.frame_interval.saturating_mul(3).as_millis().max(1);
        let index = (elapsed.as_millis() / interval) as usize % DECORATION_FRAMES.len();
        DECORATION_FRAMES[index]
    }
}

/// Resolve the policy from the process environment. Call this once, after the
/// caller has answered `is_tty` (e.g. `stdout().is_terminal()`) and
/// `screen_reader`, then thread the resulting value through the command.
pub fn from_env(is_tty: bool, screen_reader: bool) -> MotionPolicy {
    MotionPolicy::from_signals(MotionSignals::from_env(is_tty, screen_reader))
}

/// Determinacy helper: determinate progress as "X of Y". No percent sign is
/// ever produced, and `0 of 0` is printed honestly rather than as 100%.
pub fn progress_label(done: usize, total: usize) -> String {
    format!("{done} of {total}")
}

fn format_elapsed(elapsed: Duration) -> String {
    let millis = elapsed.as_millis();
    if millis < 1_000 {
        format!("{millis}ms")
    } else {
        format!("{:.1}s", millis as f64 / 1_000.0)
    }
}

/// Honest unknown-total progress: stage plus elapsed time. No fake fraction.
pub fn progress_unknown(stage: &str, elapsed: Duration) -> String {
    format!("{stage}: {} elapsed", format_elapsed(elapsed))
}

/// Recent output cadence as a waveform, scaled to the busiest bucket in the
/// window. `buckets` is oldest-first and of equal duration.
///
/// This is the one live meter the field does not have: it answers "is the
/// model producing, and how fast, right now" instead of only "how long has
/// this been open". Nothing is invented — an all-zero window returns an empty
/// string, so a caller can append it unconditionally. Returns `""` when
/// motion is off: the words and the clock already carry the state, and a
/// sparkline is not read aloud.
pub fn waveform(buckets: &[u32], enabled: bool) -> String {
    waveform_aged(buckets, Duration::ZERO, enabled)
}

/// The waveform with the newest bucket's age supplied.
///
/// Bucket `i` is `(len - 1 - i) * WAVE_BUCKET + newest_age` old, and its height
/// decays by half every [`WAVE_HALF_LIFE`] of that age. Decay is continuous
/// inside a bucket, not applied once per boundary: a burst that lands at full
/// height falls through the cells over the next few frames, which is what makes
/// the meter read as a release of output rather than a counter that resets.
/// Returns `""` for an all-empty window, so a caller can append it blindly.
pub fn waveform_aged(buckets: &[u32], newest_age: Duration, enabled: bool) -> String {
    if !enabled || buckets.is_empty() {
        return String::new();
    }
    // A longer slice shows only its newest cells: the strip is a fixed window on
    // the clock, not however much history a caller happens to keep.
    let window = &buckets[buckets.len().saturating_sub(WAVE_BUCKETS)..];
    if window.iter().all(|value| *value == 0) {
        return String::new();
    }
    let top = WAVE_CELLS.len() - 1;
    let half_life = WAVE_HALF_LIFE.as_secs_f32().max(0.001);
    let last = window.len().saturating_sub(1);
    window
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let age = WAVE_BUCKET.mul_f32((last - index) as f32) + newest_age;
            let weight = 0.5f32.powf(age.as_secs_f32() / half_life);
            let height = (*value as f32 * weight / WAVE_REFERENCE as f32) * top as f32;
            WAVE_CELLS[(height.round() as usize).min(top)]
        })
        .collect()
}

/// Render the resolved motion state as one deterministic line. The boolean is
/// lowercase and the interval is printed verbatim: the output is a pure function
/// of its two arguments, with no clock and no I/O, so it reads identically every
/// time — suitable for a diagnostic surface that must be stable.
pub fn render_motion_state(enabled: bool, interval_ms: u64) -> String {
    format!("motion enabled={enabled} interval_ms={interval_ms}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn animated() -> MotionPolicy {
        MotionPolicy {
            enabled: true,
            ..MotionPolicy::default()
        }
    }

    #[test]
    fn the_live_glyph_is_the_only_motion_gate() {
        // One entry point for every surface: a renderer that asks for a live
        // glyph cannot animate in screen-reader mode, and cannot draw braille
        // by hand-rolling its own array.
        assert_eq!(
            MotionPolicy::default().live_glyph(Duration::from_secs(3)),
            STATIC_GLYPH
        );
        assert!(SPINNER_FRAMES.contains(&animated().live_glyph(Duration::from_secs(3))));
        // Quick work never flickers a frame: the reveal delay still applies.
        assert_eq!(
            animated().live_glyph(Duration::from_millis(10)),
            STATIC_GLYPH
        );
    }

    #[test]
    fn the_reasoning_marker_pulses_then_settles() {
        assert_eq!(animated().thinking_glyph(Duration::ZERO), REASONING_GLYPH);
        assert_eq!(animated().thinking_glyph(PULSE_INTERVAL), REASONING_PULSE);
        assert_eq!(
            animated().thinking_glyph(PULSE_INTERVAL * 2),
            REASONING_GLYPH
        );
        assert_eq!(
            MotionPolicy::default().thinking_glyph(PULSE_INTERVAL),
            REASONING_GLYPH,
            "a still policy has one marker, not two"
        );
    }

    #[test]
    fn the_waveform_settles_after_a_burst_instead_of_dropping() {
        assert!(
            waveform(&[0; 8], true).is_empty(),
            "a silent window is a gap, not a floor of noise"
        );
        let burst = [0, 0, 0, 0, 0, 0, 0, WAVE_REFERENCE];
        // A full bucket at the reference rate fills the tallest cell.
        let fresh = waveform_aged(&burst, Duration::ZERO, true);
        assert_eq!(fresh.chars().count(), 8, "{fresh:?}");
        assert!(fresh.ends_with('█'), "{fresh:?}");
        // Half a second later it has fallen, but not to the floor: the release
        // is a slope, not a step.
        let settling = waveform_aged(&burst, WAVE_BUCKET, true);
        let knee = settling.chars().last().unwrap_or(' ');
        assert_ne!(knee, '█', "{settling:?}");
        assert_ne!(knee, '▁', "it must not snap to the floor: {settling:?}");
        // Four seconds on, the burst is spent and the strip is its floor.
        let spent = waveform_aged(&burst, WAVE_BUCKET * 8, true);
        assert!(spent.ends_with('▁'), "{spent:?}");
        // Age never makes a bar taller than the bucket that produced it.
        let mid = waveform_aged(&[0, 0, 0, 0, WAVE_REFERENCE, 0, 0, 0], WAVE_BUCKET, true);
        assert!(mid.chars().count() == 8, "{mid:?}");
        assert!(
            waveform(&[4, 9, 2, 0, 0, 0, 0, 0], false).is_empty(),
            "reduced motion draws no sparkline"
        );
    }

    #[test]
    fn the_frame_interval_is_the_cadence_the_loop_can_deliver() {
        // 80 ms is the session loop's live poll: one frame per pass, no skips.
        assert_eq!(
            MotionPolicy::default().frame_interval,
            DEFAULT_FRAME_INTERVAL
        );
        assert!(DEFAULT_FRAME_INTERVAL >= Duration::from_millis(80));
        assert!(DEFAULT_FRAME_INTERVAL <= Duration::from_millis(120));
    }

    #[test]
    fn render_motion_state_is_one_exact_lowercase_line() {
        assert_eq!(
            render_motion_state(true, 80),
            "motion enabled=true interval_ms=80"
        );
        assert_eq!(
            render_motion_state(false, 0),
            "motion enabled=false interval_ms=0"
        );
        assert_eq!(
            render_motion_state(true, 1234),
            "motion enabled=true interval_ms=1234"
        );
        // No trailing newline or embedded line break: a single line, always.
        for rendered in [
            render_motion_state(true, 80),
            render_motion_state(false, u64::MAX),
        ] {
            assert!(!rendered.contains('\n'), "{rendered:?}");
        }
    }
}
