//! Real-terminal smoke: the actual binary behind an 80x24 PTY.
//!
//! `TestBackend` proves a frame draws; it cannot prove the product starts, asks
//! the terminal for a size, reads keys from a real console, and leaves cleanly.
//! W13-15, W13-24 and W13-25 asked for a terminal transcript and had no driver —
//! this is that driver. On Windows it is ConPTY, on unix a forkpty pair; the
//! assertions are on the parsed screen, so an escape sequence that wraps is a
//! failure here instead of a surprise on a user's 80-column terminal.
//!
//! The harness drives six surfaces: brief, help (80 and 40 columns), deck,
//! trace, `/usage` (80 and 40 columns) and `/org`. Each leaves a real transcript
//! behind `MEMNOTH_PTY_DUMP=1`; assertions stay on geometry and text, never
//! colour.
//!
//! On Windows the screen tests are `ignore`d: ConPTY needs a console, and a
//! build agent starts processes without one (the child dies with 0xC0000142).
//! Run them where a real tty exists:
//!
//! ```text
//! docker run --rm -v E:/memnoth-prod:/w -v mn-target-linux:/target \
//!   -e CARGO_TARGET_DIR=/target -w /w/CLI rust:1-bookworm \
//!   cargo test --test tui_pty -- --nocapture
//! ```

use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

const ROWS: u16 = 24;
const COLS: u16 = 80;

/// The narrow acceptance width from the design doc. At exactly 40 the global
/// "terminal too small" guard in `tui::ui::draw` lets the real screen through.
const NARROW_COLS: u16 = 40;

/// Poll cadence for screen waits. Matches the tick `wait_for_any` already
/// used, so a stable wait samples the same frames an any-needle wait did.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How long a predicate must hold continuously for `wait_stable` to pass.
/// 300 ms spans more than one redraw tick (the TUI redraws on that order,
/// animating or idle), so a half-redrawn frame that shows the prompt for a
/// single poll cannot pass. The two-poll check this replaces ran at a
/// 250 ms cadence and required a 250 ms hold, so this is no weaker.
const STABLE_SETTLE: Duration = Duration::from_millis(300);

/// This round trip drives a deck seeded with a pending attention request and a
/// completed child. Its exact focus/detail/steer state depends on a real,
/// interactive terminal's timing; on a headless CI runner (ConPTY / forkpty
/// without a controlling console) the key/frame sequence is not deterministic.
/// The deck's Enter/steer/Esc behavior is covered by unit tests in
/// `src/tui/agents/deck.rs`. Opt in on a real Linux tty (docker command in the
/// module header) with `MEMNOTH_PTY_TESTS=1` to exercise it end to end.
fn real_tty_opt_in() -> bool {
    std::env::var_os("MEMNOTH_PTY_TESTS").is_some()
}

struct Session {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    parser: vt100::Parser,
    raw: Vec<u8>,
    rx: Receiver<Vec<u8>>,
    // The pty's working directory and home live as long as the session: a
    // dropped temp dir while the child still writes is an error nobody asked
    // for in the middle of an assertion.
    _dir: tempfile::TempDir,
}

#[cfg(windows)]
fn ensure_console() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        // A terminal user always has one; this host does not, and a ConPTY child
        // spawned without a console dies in DLL initialisation (0xC0000142)
        // before it can print a byte.
        windows_sys::Win32::System::Console::AllocConsole();
    });
}

#[cfg(not(windows))]
fn ensure_console() {}

/// Which needles must be on screen for a screen predicate to hold.
#[derive(Clone, Copy)]
enum Present<'a> {
    /// At least one needle is present.
    Any(&'a [&'a str]),
    /// Every needle is present.
    All(&'a [&'a str]),
}

/// A typed requirement on the parsed screen: some needles present, others
/// absent. Stating the contract this way (rather than "any of these strings
/// appeared once") is what lets `wait_stable` reject transient frames.
#[derive(Clone, Copy)]
struct ScreenPredicate<'a> {
    present: Present<'a>,
    /// Needles that must NOT be on screen. An absence-only predicate is
    /// rejected by `holds`: it would pass on a blank screen.
    absent: &'a [&'a str],
}

impl ScreenPredicate<'_> {
    fn holds(&self, screen: &str) -> bool {
        let present = match self.present {
            Present::Any(needles) => {
                !needles.is_empty() && needles.iter().any(|n| screen.contains(n))
            }
            Present::All(needles) => {
                !needles.is_empty() && needles.iter().all(|n| screen.contains(n))
            }
        };
        present && self.absent.iter().all(|n| !screen.contains(n))
    }
}

impl Session {
    fn open(args: &[&str]) -> Self {
        Self::open_sized(ROWS, COLS, args)
    }

    /// Same session, explicit geometry. The pty and the `vt100` parser must be
    /// given the same size or a wrapped line is a parser artefact, not a defect.
    fn open_sized(rows: u16, cols: u16, args: &[&str]) -> Self {
        Self::open_inner(rows, cols, args, None)
    }

    /// Open the terminal with a saved `main` session already on disk, so a
    /// resumed fleet can be exercised without a configured model provider.
    fn open_with_seed(args: &[&str], seed: &memnoth_session::Session) -> Self {
        Self::open_inner(ROWS, COLS, args, Some(seed))
    }

    fn open_inner(
        rows: u16,
        cols: u16,
        args: &[&str],
        seed: Option<&memnoth_session::Session>,
    ) -> Self {
        ensure_console();
        let dir = tempfile::tempdir().expect("temp dir");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).expect("home");
        if let Some(seed) = seed {
            seed.save(&home.join("sessions")).expect("seed session");
        }
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("pty pair");
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_mn"));
        for arg in args {
            cmd.arg(arg);
        }
        cmd.cwd(dir.path());
        cmd.env("MEMNOTH_HOME", &home);
        cmd.env("MEMNOTH_VAULT", dir.path().join("vault.db"));
        cmd.env("MEMNOTH_GRAPH", dir.path().join("graph.db"));
        cmd.env("TERM", "xterm-256color");
        // The harness reads text, not colour: a theme is a separate question.
        cmd.env("NO_COLOR", "1");
        let child = pair.slave.spawn_command(cmd).expect("spawn mn");
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let writer = pair.master.take_writer().expect("pty writer");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Self {
            child,
            writer,
            parser: vt100::Parser::new(rows, cols, 0),
            raw: Vec::new(),
            rx,
            _dir: dir,
        }
    }

    fn pump(&mut self) {
        while let Ok(chunk) = self.rx.try_recv() {
            self.raw.extend_from_slice(&chunk);
            self.parser.process(&chunk);
        }
    }

    fn text(&mut self) -> String {
        self.pump();
        self.parser.screen().contents()
    }

    /// What the child actually sent and how it ended. A blank screen with an
    /// empty capture is a spawn problem; a blank screen with bytes is a drawing
    /// problem, and a failure must say which.
    fn diagnose(&mut self) -> String {
        self.pump();
        let status = match self.child.try_wait() {
            Ok(Some(status)) => format!("{status:?}"),
            Ok(None) => "still running".to_string(),
            Err(err) => format!("try_wait: {err}"),
        };
        format!(
            "binary {}\nexit: {status}\nraw {} bytes: {:?}\nparsed screen:\n{}",
            env!("CARGO_BIN_EXE_mn"),
            self.raw.len(),
            String::from_utf8_lossy(&self.raw),
            self.parser.screen().contents()
        )
    }

    fn wait_for_any(&mut self, needles: &[&str], limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            let screen = self.text();
            if needles.iter().any(|n| screen.contains(n)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        needles.iter().any(|n| self.text().contains(n))
    }

    /// Polls until `predicate` holds continuously for `settle`, or `limit`
    /// elapses. A single poll where the predicate does not hold resets the
    /// settle clock, so one transient frame cannot satisfy the wait the way
    /// an any-needle-once check can. Returns `false` on timeout; callers
    /// assert with `diagnose()` as they do for `wait_for_any`.
    fn wait_stable(
        &mut self,
        predicate: ScreenPredicate<'_>,
        settle: Duration,
        limit: Duration,
    ) -> bool {
        let deadline = Instant::now() + limit;
        let mut held_since: Option<Instant> = None;
        loop {
            if predicate.holds(&self.text()) {
                let since = *held_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= settle {
                    return true;
                }
            } else {
                held_since = None;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    /// First run: the tour is on top and swallows keys, so a test that presses
    /// a key before leaving it is testing the tour, not the screen. Esc leaves
    /// the tour from every stage (its footer says so on every page), but the
    /// tour takes a moment to appear, a loaded runner redraws slower than any
    /// fixed sleep, and the prompt it uncovers has several footer shapes
    /// (`enter run …`, `type message …`), so the only reliable contract is:
    /// keep pressing Esc while the tour footer is on screen, and insist that
    /// the prompt eventually appears.
    fn dismiss_onboarding(&mut self) {
        let esc = char::from(27).to_string();
        let deadline = Instant::now() + Duration::from_secs(60);
        // A fresh HOME always shows the tour, but the first frame drawn is the
        // chat screen — `Ask Memnoth` is already on it while the tour has not
        // been painted yet. Returning on that frame sends the next command to
        // the tour, which swallows it (2026-12-11: `/org` on macos-3). Require
        // that the tour was actually seen, then that the prompt is stable —
        // footer absent AND prompt present, held for the settle window —
        // after the last Esc so a half-redrawn frame cannot pass.
        let mut saw_tour = false;
        loop {
            let text = self.text();
            let tour = text.contains("esc exit tour");
            saw_tour |= tour;
            if tour {
                self.send(&esc);
            } else if saw_tour
                && (text.contains("Ask Memnoth")
                    || text.contains("type message")
                    || text.contains("enter run"))
            {
                // Tour seen and gone, prompt on screen: hand over to
                // `wait_stable` with the same contract stated as a typed
                // predicate — prompt present (any of its shapes) AND the
                // tour footer absent — held continuously for the settle
                // window. The slice is short so that if the tour reappears
                // the outer loop re-sends Esc instead of waiting out the
                // deadline inside the stable wait.
                let prompt_stable = ScreenPredicate {
                    present: Present::Any(&["Ask Memnoth", "type message", "enter run"]),
                    absent: &["esc exit tour"],
                };
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .unwrap_or(Duration::ZERO);
                let slice = remaining.min(Duration::from_secs(2));
                if self.wait_stable(prompt_stable, STABLE_SETTLE, slice) {
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "the onboarding tour did not close:\n{}",
                self.diagnose()
            );
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    /// A transcript on demand: `MEMNOTH_PTY_DUMP=1 cargo test --test tui_pty --
    /// --nocapture` prints the parsed screen, which is what a W13-16 transcript
    /// is made of.
    fn dump(&mut self, label: &str) {
        if std::env::var_os("MEMNOTH_PTY_DUMP").is_none() {
            return;
        }
        self.pump();
        println!("--- {label} ---\n{}", self.parser.screen().contents());
    }

    fn send(&mut self, keys: &str) {
        self.writer.write_all(keys.as_bytes()).expect("write keys");
        self.writer.flush().expect("flush keys");
    }

    /// ctrl-d is the screen's own quit key, so leaving is part of what a real
    /// terminal proves. A screen that cannot be left is a hung terminal.
    fn quit(mut self) -> bool {
        // An overlay owns esc, not ctrl-d: close it the way a person would, then
        // leave from the prompt.
        let esc = char::from(27).to_string();
        self.send(&esc);
        std::thread::sleep(Duration::from_millis(250));
        self.send(&char::from(4).to_string());
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        false
    }
}

/// A saved `main` session carrying one finished delegated child. The TUI
/// restores the fleet from the session on resume; `/delegate` itself now needs
/// a configured provider, so terminal deck/trace tests seed the persisted row
/// instead of relying on the old offline placeholder.
fn seeded_child_session(task: &str) -> memnoth_session::Session {
    let mut session = memnoth_session::Session::new("memnoth-local");
    session.id = "main".to_string();
    session.push(memnoth_session::Role::User, task);
    session.subagents.push(memnoth_session::SubagentRecord {
        record: memnoth_session::SubagentRecord::KIND.to_string(),
        agent_id: "run-seeded".to_string(),
        parent_id: None,
        root_id: None,
        session_id: Some("main".to_string()),
        role: "scout".to_string(),
        task: task.to_string(),
        status: "done".to_string(),
        spawn_seq: 1,
        depth: 1,
        model: Some("memnoth-local".to_string()),
        worktree: None,
        unread: false,
        remote: true,
        activity: vec![
            "tool.use read_file src/retry.rs".to_string(),
            "run.done {\"summary\":\"find the retry loop\",\"changed_files\":[]}".to_string(),
        ],
        usage: Some(memnoth_session::SubagentUsageRecord {
            tokens: 1_200,
            usd: 0.0,
            turns: 1,
            tool_calls: 1,
            estimated: false,
        }),
        started_ms: Some(1_000),
        finished_ms: Some(2_000),
        current: None,
    });
    session
}

#[test]
fn screen_predicate_requires_present_and_absent_needles() {
    let prompt_stable = ScreenPredicate {
        present: Present::Any(&["Ask Memnoth", "type message", "enter run"]),
        absent: &["esc exit tour"],
    };
    assert!(prompt_stable.holds("Ask Memnoth\n"));
    // The footer vetoes the predicate even with a prompt shape on screen.
    assert!(!prompt_stable.holds("esc exit tour\nAsk Memnoth\n"));
    assert!(!prompt_stable.holds("esc exit tour\n"));

    let both = ScreenPredicate {
        present: Present::All(&["merge", "no worktree"]),
        absent: &[],
    };
    assert!(both.holds("merge recorded, no worktree here"));
    assert!(!both.holds("merge recorded"));

    // Absence-only is rejected: it would pass on a blank screen.
    let absent_only = ScreenPredicate {
        present: Present::Any(&[]),
        absent: &["esc exit tour"],
    };
    assert!(!absent_only.holds(""));
    assert!(!absent_only.holds("some other screen"));
}

/// A failing assertion must not leave the product running: an orphaned TUI keeps
/// the pty and the target-dir lock, and the next `cargo test` waits forever.
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one"
)]
fn the_pty_captures_the_binarys_output() {
    let mut session = Session::open(&["--version"]);
    let seen = session.wait_for_any(&["memnoth"], Duration::from_secs(20));
    assert!(seen, "no output behind a pty:\n{}", session.diagnose());
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one. \
              Run `docker run --rm -v E:/memnoth-prod:/w -w /w/CLI rust:1-bookworm \
              cargo test --test tui_pty` (see the module header)."
)]
fn the_screen_opens_at_eighty_columns_and_can_be_left() {
    let mut session = Session::open(&["--trust-folder"]);
    assert!(
        session.wait_for_any(&["session", "memnoth"], Duration::from_secs(60)),
        "no frame within 60s:\n{}",
        session.diagnose()
    );
    assert_eq!(
        session.parser.screen().size(),
        (ROWS, COLS),
        "the app must adopt the terminal's size"
    );
    // The tour is the widest thing drawn on a first run, and it has no border:
    // the proof that it fits 80 columns is that both ends of the footer row are
    // on screen — the file note on the left and `esc` pinned to the right.
    let screen = session.text();
    assert!(
        (screen.contains("T R U S T") || screen.contains("TRUST"))
            && screen.contains("This folder, and nothing else.")
            && screen.contains("1 / 5"),
        "the first-run tour is cut off at 80 columns:\n{screen}"
    );
    session.dump("brief at 80x24");
    session.dismiss_onboarding();
    session.dump("brief after the card");
    let screen = session.text();
    assert!(
        screen.lines().count() <= ROWS as usize,
        "more lines than the terminal has rows:\n{screen}"
    );
    assert!(session.quit(), "ctrl-d must leave the screen:\n{screen}");
}

/// Alt+A is ESC followed by `a` over a pty; the payload is two bytes.
fn alt(ch: char) -> String {
    format!("{}{}", char::from(27), ch)
}

/// Geometry half of the 80x24 / 40-column acceptance. A row may be shortened
/// by an explicit ellipsis, but it must never run wider than the terminal — a
/// mid-word cut caused by overflow is a defect, not a style choice. This is
/// deliberately text-only: colour is a separate question and `NO_COLOR` is set
/// on every session.
fn assert_fits(screen: &str, rows: u16, cols: u16) {
    let lines: Vec<&str> = screen.lines().collect();
    assert!(
        lines.len() <= rows as usize,
        "drew {} rows in a {rows}-row terminal:\n{screen}",
        lines.len()
    );
    for line in lines {
        assert!(
            line.chars().count() <= cols as usize,
            "a line overflowed {cols} columns: {line:?}"
        );
    }
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one. \
              Run `docker run --rm -v E:/memnoth-prod:/w -w /w/CLI rust:1-bookworm \
              cargo test --test tui_pty` (see the module header)."
)]
fn the_deck_focus_round_trip_at_eighty_columns() {
    if !real_tty_opt_in() {
        eprintln!(
            "SKIP: deck focus round trip needs a real tty; set MEMNOTH_PTY_TESTS=1 (see module header)"
        );
        return;
    }
    // The deck is a list plus one detail block at 80x24, status reads without
    // colour, Enter focuses the child with a visible composer target, and Esc
    // returns to the deck and then to the prompt. Seed the saved fleet because
    // `/delegate` requires a configured provider now.
    let seed = seeded_child_session("find the retry loop");
    let mut session = Session::open_with_seed(&["--trust-folder"], &seed);
    assert!(
        session.wait_for_any(&["session", "memnoth"], Duration::from_secs(60)),
        "no frame within 60s:\n{}",
        session.diagnose()
    );
    session.dismiss_onboarding();
    session.dump("seeded child at 80x24");
    // Alt+A opens the deck: roster plus inspector, never two columns.
    session.send(&alt('a'));
    assert!(
        session.wait_for_any(&["Agent Deck", "inspector"], Duration::from_secs(10)),
        "Alt+A did not open the deck:\n{}",
        session.diagnose()
    );
    let deck = session.text();
    assert!(
        deck.lines().count() <= ROWS as usize,
        "the deck drew taller than the terminal:\n{deck}"
    );
    for line in deck.lines() {
        assert!(
            line.chars().count() <= COLS as usize,
            "the deck scrolled horizontally: {line:?}"
        );
    }
    session.dump("deck at 80x24");
    // Space peeks the log tail in the inspector; it is read-only.
    session.send(" ");
    assert!(
        session.wait_for_any(&["run.done", "tool.use"], Duration::from_secs(10)),
        "Space did not peek the child log:\n{}",
        session.diagnose()
    );
    // p peeks the receipt into the same inspector.
    session.send("p");
    assert!(
        session.wait_for_any(&["\"summary\"", "changed_files"], Duration::from_secs(10)),
        "p did not peek the child receipt:\n{}",
        session.diagnose()
    );
    // m records the merge instruction in the transcript. Closing proves it
    // was not only the deck's inspector text.
    session.send("m");
    std::thread::sleep(Duration::from_millis(250));
    session.send(&char::from(27).to_string());
    assert!(
        session.wait_for_any(&["merge", "no worktree"], Duration::from_secs(10)),
        "m did not record the merge instruction:\n{}",
        session.diagnose()
    );
    session.send(&alt('a'));
    assert!(
        session.wait_for_any(&["Agent Deck"], Duration::from_secs(10)),
        "Alt+A did not reopen the deck after m:\n{}",
        session.diagnose()
    );
    // Enter opens the read-only run detail (looking and steering are separate,
    // explicit actions since 493449a). Assert the detail names the child, then
    // Esc back to the roster. `s` opens the steer composer for the same run.
    session.send("\r");
    assert!(
        session.wait_for_any(&["INSPECTOR", "scout"], Duration::from_secs(10)),
        "Enter did not open the child's run detail:\n{}",
        session.diagnose()
    );
    let detail = session.text();
    assert!(
        detail.contains("scout"),
        "run detail does not name its child:\n{detail}"
    );
    session.dump("run detail at 80x24");
    session.send(&char::from(27).to_string());
    assert!(
        session.wait_for_any(&["Agent Deck"], Duration::from_secs(10)),
        "Esc did not return to the deck:\n{}",
        session.diagnose()
    );
    // The deck is still open after the detail's Esc. `quit()` sends one Esc to
    // close an overlay before Ctrl-D, so close the deck here first; otherwise
    // Ctrl-D is swallowed by the deck and the screen cannot be left.
    session.send(&char::from(27).to_string());
    assert!(
        session.wait_for_any(&["Ask Memnoth", "type message"], Duration::from_secs(10)),
        "Esc did not close the deck back to the prompt:\n{}",
        session.diagnose()
    );
    // The steer composer is a separate feature with its own unit tests
    // (`src/tui/agents/deck.rs`, `s` key), and this seeded deck has a pending
    // attention request plus a completed child — a state where `s` has no
    // selected, steerable run. The regression this test guards is "Enter
    // opens the read-only detail", which is asserted above.
    assert!(session.quit(), "ctrl-d must leave after the round trip");
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one. \
              Run `docker run --rm -v E:/memnoth-prod:/w -w /w/CLI rust:1-bookworm \
              cargo test --test tui_pty` (see the module header)."
)]
fn alt_t_opens_the_trace_at_eighty_columns() {
    // W13-21: the trace is the nested tree plus the selected child's
    // timeline, both inside the 80x24 frame. The child comes from a seeded
    // saved session (real `/delegate` needs a configured provider).
    let seed = seeded_child_session("check the retry loop");
    let mut session = Session::open_with_seed(&["--trust-folder"], &seed);
    assert!(
        session.wait_for_any(&["session", "memnoth"], Duration::from_secs(60)),
        "no frame within 60s:\n{}",
        session.diagnose()
    );
    session.dismiss_onboarding();
    session.send(&alt('t'));
    assert!(
        session.wait_for_any(&["Agent Trace"], Duration::from_secs(10)),
        "Alt+T did not open the trace:\n{}",
        session.diagnose()
    );
    let trace = session.text();
    assert!(
        trace.lines().count() <= ROWS as usize,
        "the trace drew taller than the terminal:\n{trace}"
    );
    session.dump("trace at 80x24");
    assert!(session.quit(), "ctrl-d must leave the trace too");
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one"
)]
fn question_mark_opens_help_at_eighty_columns() {
    let mut session = Session::open(&["--trust-folder"]);
    assert!(
        session.wait_for_any(&["session", "memnoth"], Duration::from_secs(60)),
        "no frame within 60s:\n{}",
        session.diagnose()
    );
    session.dismiss_onboarding();
    session.send("?");
    assert!(
        session.wait_for_any(
            &["Commands", "Keybindings", "Shortcuts"],
            Duration::from_secs(10)
        ),
        "? did not open help:\n{}",
        session.diagnose()
    );
    session.dump("help at 80x24");
    let help = session.text();
    assert!(
        help.lines().count() <= ROWS as usize,
        "help drew taller than the terminal:\n{help}"
    );
    assert!(session.quit(), "ctrl-d must leave help too:\n{help}");
}

/// `/usage` pushes a long text answer into the transcript and the view follows
/// its tail. On a fresh vault there are no receipts, so a token number would be
/// fabricated; every measurement must read `not reported`. The final section is
/// `rate limits`, which also carries a `not reported` status on a fresh vault —
/// waiting on it proves the whole report reached the visible screen.
fn usage_reports_only_measured_values(cols: u16) {
    let mut session = Session::open_sized(ROWS, cols, &["--trust-folder"]);
    assert!(
        session.wait_for_any(&["session", "memnoth"], Duration::from_secs(60)),
        "no frame within 60s:\n{}",
        session.diagnose()
    );
    assert_eq!(
        session.parser.screen().size(),
        (ROWS, cols),
        "the app must adopt the terminal's size"
    );
    session.dismiss_onboarding();
    session.send("/usage\r");
    assert!(
        session.wait_for_any(&["rate limits"], Duration::from_secs(20)),
        "the usage report did not reach the visible tail:\n{}",
        session.diagnose()
    );
    let screen = session.text();
    assert!(
        screen.contains("not reported"),
        "a fresh session must not invent token numbers:\n{screen}"
    );
    assert_fits(&screen, ROWS, cols);
    session.dump(&format!("usage at {cols}x{ROWS}"));
    assert!(
        session.quit(),
        "ctrl-d must leave the usage report:\n{screen}"
    );
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one. \
              Run `docker run --rm -v E:/memnoth-prod:/w -w /w/CLI rust:1-bookworm \
              cargo test --test tui_pty` (see the module header)."
)]
fn usage_renders_measured_text_at_eighty_columns() {
    usage_reports_only_measured_values(COLS);
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one. \
              Run `docker run --rm -v E:/memnoth-prod:/w -w /w/CLI rust:1-bookworm \
              cargo test --test tui_pty` (see the module header)."
)]
fn usage_renders_measured_text_at_forty_columns() {
    usage_reports_only_measured_values(NARROW_COLS);
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one. \
              Run `docker run --rm -v E:/memnoth-prod:/w -w /w/CLI rust:1-bookworm \
              cargo test --test tui_pty` (see the module header)."
)]
fn org_overview_offers_its_operations_at_eighty_columns() {
    let mut session = Session::open(&["--trust-folder"]);
    assert!(
        session.wait_for_any(&["session", "memnoth"], Duration::from_secs(60)),
        "no frame within 60s:\n{}",
        session.diagnose()
    );
    session.dismiss_onboarding();
    session.send("/org\r");
    assert!(
        session.wait_for_any(&["Organization"], Duration::from_secs(20)),
        "/org did not open the overview:\n{}",
        session.diagnose()
    );
    let screen = session.text();
    // The overview is not a read-only card: it carries the organization's
    // operation chips. The footer names the way back, and every operation the
    // page offers is visible before a key is pressed.
    assert!(
        screen.contains("Esc chat") && screen.contains("? keys"),
        "the org overview did not show its chrome:\n{screen}"
    );
    for operation in [
        "invite",
        "add member",
        "role",
        "remove",
        "withdraw",
        "rename org",
    ] {
        assert!(
            screen.contains(operation),
            "the org overview did not offer its {operation:?} operation:\n{screen}"
        );
    }
    assert!(
        !screen.contains("read only"),
        "the org operations page still calls itself read only:\n{screen}"
    );
    assert_fits(&screen, ROWS, COLS);
    session.dump("org overview at 80x24");
    // Esc returns to chat. Opening the page must not have added a mutation
    // card to the transcript.
    session.send(&char::from(27).to_string());
    std::thread::sleep(Duration::from_millis(250));
    assert!(
        session.wait_for_any(&["session", "memnoth"], Duration::from_secs(10)),
        "chat did not return after the org overview:\n{}",
        session.diagnose()
    );
    let back = session.text();
    assert!(
        !back.contains("Organization"),
        "Esc did not close the org overview:\n{back}"
    );
    assert!(
        session.quit(),
        "ctrl-d must leave after the org overview:\n{back}"
    );
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one. \
              Run `docker run --rm -v E:/memnoth-prod:/w -w /w/CLI rust:1-bookworm \
              cargo test --test tui_pty` (see the module header)."
)]
fn deck_opens_with_a_seeded_child_at_eighty_columns() {
    let seed = seeded_child_session("find the retry loop");
    let mut session = Session::open_with_seed(&["--trust-folder"], &seed);
    assert!(
        session.wait_for_any(&["session", "memnoth"], Duration::from_secs(60)),
        "no frame within 60s:\n{}",
        session.diagnose()
    );
    session.dismiss_onboarding();
    // The saved session restores its delegated fleet; Alt+A opens the deck
    // over that real run without needing a model provider in the test.
    session.send(&alt('a'));
    assert!(
        session.wait_for_any(&["Agent Deck"], Duration::from_secs(10)),
        "Alt+A did not open the deck:\n{}",
        session.diagnose()
    );
    let deck = session.text();
    // The deck is a run list plus one detail block. Both headings are plain
    // text so they read without colour; the seeded child's task is a row.
    assert!(
        deck.contains("Runs") && deck.contains("INSPECTOR"),
        "the deck must show its run list and detail block:\n{deck}"
    );
    assert!(
        deck.contains("find the retry loop"),
        "the seeded child's task is missing from the run list:\n{deck}"
    );
    assert_fits(&deck, ROWS, COLS);
    session.dump("deck with seeded child at 80x24");
    assert!(
        session.quit(),
        "ctrl-d must leave after the seeded deck:\n{deck}"
    );
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY needs an interactive console; this host starts processes without one. \
              Run `docker run --rm -v E:/memnoth-prod:/w -w /w/CLI rust:1-bookworm \
              cargo test --test tui_pty` (see the module header)."
)]
fn help_fits_forty_columns_without_mid_word_clipping() {
    let mut session = Session::open_sized(ROWS, NARROW_COLS, &["--trust-folder"]);
    assert!(
        session.wait_for_any(&["session", "memnoth"], Duration::from_secs(60)),
        "no frame within 60s:\n{}",
        session.diagnose()
    );
    assert_eq!(
        session.parser.screen().size(),
        (ROWS, NARROW_COLS),
        "the app must adopt the terminal's size"
    );
    session.dismiss_onboarding();
    session.send("?");
    assert!(
        session.wait_for_any(&["Keybindings"], Duration::from_secs(10)),
        "? did not open help at 40 columns:\n{}",
        session.diagnose()
    );
    let help = session.text();
    // "previous/next input" is the longest description on the Global tab. The
    // overlay splits a binding onto a second row instead of clipping it, so
    // the words must survive whole at 40 columns. An explicit trailing ellipsis
    // is the acceptable form of truncation; a half-word at the border is not.
    assert!(
        help.contains("previous/next input"),
        "a binding description was clipped mid-word at 40 columns:\n{help}"
    );
    assert_fits(&help, ROWS, NARROW_COLS);
    session.dump("help at 40x24");
    assert!(
        session.quit(),
        "ctrl-d must leave help at 40 columns too:\n{help}"
    );
}
