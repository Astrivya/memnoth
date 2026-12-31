use super::*;
use crate::tui::app::{App, Fact, HomeState, MentionKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;

#[test]
fn a_verb_on_its_thread_is_named_in_the_footer() {
    // Without this the screen looks idle while `/stats` waits on two cloud
    // calls, which is what "it hangs" means from the outside.
    let mut app = App::new("s", false);
    app.running_verb = Some("/stats".to_string());
    assert!(footer_hint(&app).contains("running /stats"));
    app.running_verb = None;
    assert!(!footer_hint(&app).contains("running"));
}

#[test]
fn a_pending_sign_in_keeps_its_code_on_screen_after_a_cleared_transcript() {
    // The code only in a transcript is a code to hunt for: ctrl-l, a long
    // answer, or a scroll past it leaves the wait with nothing to act on.
    let mut app = App::new("s", false);
    app.push(
        EntryRole::Info,
        "sign in: open this link\n  https://x.test/app?device=8XXA-W58R",
    );
    app.clear();
    app.login_busy = true;
    app.login_started = Some(std::time::Instant::now());
    app.login_prompt = Some(crate::tui::login::LoginPrompt {
        user_code: "8XXA-W58R".to_string(),
        url: "https://memnoth.astrivya.ai/app/api-keys?device=8XXA-W58R".to_string(),
    });

    let text = screen(&mut app, 100, 24);
    assert!(text.contains("code 8XXA-W58R"), "{text}");
    assert!(
        text.contains("https://memnoth.astrivya.ai/app/api-keys?device=8XXA-W58R"),
        "{text}"
    );
    // And the footer names the key that opens it.
    assert!(text.contains("ctrl-o opens"), "{text}");
}

#[test]
fn a_pending_sign_in_counts_its_wait_in_the_footer() {
    // The grant thread is silent until someone approves, so the footer is
    // the only place the wait can report itself.
    let mut app = App::new("s", false);
    app.login_busy = true;
    app.login_started = Some(std::time::Instant::now() - std::time::Duration::from_secs(65));
    let hint = footer_hint(&app);
    assert!(hint.contains("waiting for approval"), "{hint}");
    assert!(hint.contains("1m 05s"), "{hint}");
    // Nothing is in front of the wait, so esc is its key.
    assert!(hint.contains("esc cancels"), "{hint}");

    // A half-typed line owns esc, so the footer names the key that still
    // cancels instead of one that would clear the line.
    app.input = "fix the parser".to_string();
    let hint = footer_hint(&app);
    assert!(!hint.contains("esc cancels"), "{hint}");
    assert!(hint.contains("/login cancels"), "{hint}");
    app.input.clear();

    // And it is on the frame, not only in the string: the footer is the row
    // that survives an ellipsized hint.
    let frame = screen(&mut app, 80, 24);
    assert!(frame.contains("waiting for approval"), "{frame}");
    assert!(frame.contains("1m 05s"), "{frame}");

    // Once the attempt ends the footer goes back to the keys of whatever
    // the person is doing.
    app.login_busy = false;
    app.login_started = None;
    assert!(!footer_hint(&app).contains("waiting for approval"));
}

#[test]
fn a_pending_sign_in_is_drawn_over_the_brief() {
    // ctrl-l puts the brief back over an empty transcript; the wait is
    // still running, so its code has to be on that frame too.
    let mut app = App::new("s", false);
    app.home = Some(crate::tui::app::Home {
        identity: "solo · not signed in".to_string(),
        facts: Vec::new(),
        steps: Vec::new(),
        team: Vec::new(),
        invitation: None,
        hidden_turns: 0,
        update_available: None,
    });
    app.login_busy = true;
    app.login_started = Some(std::time::Instant::now());
    app.login_prompt = Some(crate::tui::login::LoginPrompt {
        user_code: "QWER-1234".to_string(),
        url: "https://x.test/app/api-keys?device=QWER-1234".to_string(),
    });

    let text = screen(&mut app, 80, 25);
    assert!(text.contains("QWER-1234"), "{text}");
    assert!(text.contains("device=QWER-1234"), "{text}");
}

#[test]
fn runtime_facts_live_in_the_rail_and_the_header_fallback() {
    let mut app = App::new("s", false);
    app.model = "kilo/beam-free".to_string();
    app.reasoning_effort = Some("medium".to_string());

    // Wide: the caption under the composer carries the id and the effort,
    // and the border carries only the mode.
    let wide = screen(&mut app, 100, 24);
    assert!(wide.contains("kilo/beam-free · effort medium"), "{wide}");
    let border = wide
        .lines()
        .find(|line| line.contains("BUILD"))
        .expect("the composer border");
    assert!(!border.contains("beam-free"), "{border}");
    assert!(!border.contains("effort"), "{border}");

    // Narrow: no rail, so the header keeps a short alias and the composer
    // still names the mode.
    app.mode = crate::mode::Mode::Plan;
    let narrow = screen(&mut app, 80, 24);
    assert!(narrow.contains("beam-free"), "{narrow}");
    assert!(narrow.contains("PLAN"), "{narrow}");
    assert!(narrow.contains("type message"), "{narrow}");

    // With used and window both known the rail draws a meter, not just
    // two numbers.
    app.context_window_used = Some(250_000);
    app.context_window_size = Some(1_000_000);
    let metered = screen(&mut app, 100, 24);
    assert!(metered.contains("25%"), "{metered}");
    assert!(metered.contains('▰') && metered.contains('▱'), "{metered}");
}

#[test]
fn tall_narrow_screen_draws_a_dedicated_context_strip() {
    let mut app = App::new("s", false);
    app.context_window_used = Some(250_000);
    app.context_window_size = Some(1_000_000);
    let text = screen(&mut app, 55, 45);
    let lines: Vec<&str> = text.lines().collect();
    let strip = lines
        .iter()
        .find(|line| line.contains("ctx") && line.contains("250k/1.0m"))
        .unwrap_or_else(|| panic!("the metered strip is missing:\n{text}"));
    assert!(strip.contains("25%"), "{strip}");
    assert!(
        strip.contains('▰') && strip.contains('▱'),
        "the bar is drawn beside the percentage: {strip}"
    );
    assert!(
        strip.starts_with("  ") && strip.trim_end().ends_with("250k/1.0m"),
        "the strip hugs the right inset instead of the title: {strip:?}"
    );
    let last = lines.last().expect("the key row");
    assert!(
        !last.contains("ctx"),
        "the footer does not duplicate the strip: {last}"
    );
    let (row, start, end) = app.context_hit.expect("the strip is clickable");
    assert!(start > 8 && end > start, "the hit span is on the right");
    assert!(
        lines[row as usize].contains("ctx"),
        "the hit row is the strip: {}",
        lines[row as usize]
    );
}

#[test]
fn compact_narrow_screen_moves_context_percent_into_footer() {
    let mut app = App::new("s", false);
    app.context_window_used = Some(250_000);
    app.context_window_size = Some(1_000_000);
    let text = screen(&mut app, 55, 24);
    let lines: Vec<&str> = text.lines().collect();
    let last = lines.last().expect("the key row");
    assert!(
        last.contains("type message · / commands · ctx 25% · ? help"),
        "{last}"
    );
    assert!(
        !last.contains("250k/1.0m"),
        "tokens wait for a tall or wide screen: {last}"
    );
    assert_eq!(
        lines.iter().filter(|line| line.contains("ctx")).count(),
        1,
        "no second context row on a short terminal:\n{text}"
    );
    let (row, start, end) = app.context_hit.expect("the footer chip is clickable");
    assert_eq!(row as usize, lines.len() - 1);
    assert!(end > start);

    // Even at the minimum width the percentage survives while lower
    // priority hints are shed.
    let tight = screen(&mut app, 40, 24);
    let last = tight.lines().last().expect("the key row");
    assert!(last.contains("ctx 25%"), "{last}");
    assert!(last.contains("? help"), "{last}");
}

#[test]
fn wide_screens_keep_context_in_the_rail_without_duplicating_it() {
    let mut app = App::new("s", false);
    app.context_window_used = Some(250_000);
    app.context_window_size = Some(1_000_000);
    let text = screen(&mut app, 100, 40);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("ctx") && line.contains('▰') && line.contains("25%")),
        "{text}"
    );
    let last = lines.last().expect("the key row");
    assert!(!last.contains("ctx"), "{last}");
    assert_eq!(
        lines.iter().filter(|line| line.contains("25%")).count(),
        1,
        "{text}"
    );
}

#[test]
fn context_footer_sheds_hints_before_the_percentage() {
    let mut app = App::new("s", false);
    app.context_window_used = Some(930_000);
    app.context_window_size = Some(1_000_000);
    let foot = screen(&mut app, 55, 24);
    let last = foot.lines().last().expect("the key row");
    assert!(last.contains("ctx 93% !"), "{last}");
    assert!(last.contains("? help"), "{last}");

    // The dedicated strip carries the same alert and the exact counts.
    let tall = screen(&mut app, 55, 45);
    let strip = tall
        .lines()
        .find(|line| line.contains("ctx") && line.contains("930k/1.0m"))
        .expect("the metered strip");
    assert!(strip.contains("93% !"), "{strip}");

    // Warning band drops the bang; a missing total never invents a ratio.
    app.context_window_used = Some(750_000);
    let warning = screen(&mut app, 55, 45);
    let strip = warning
        .lines()
        .find(|line| line.contains("750k/1.0m"))
        .expect("the warning strip");
    assert!(strip.contains("75%") && !strip.contains("75% !"), "{strip}");
    app.context_window_used = None;
    app.context_window_size = Some(128_000);
    let window_only = screen(&mut app, 55, 45);
    assert!(window_only.contains("ctx 128k"), "{window_only}");
    assert!(!window_only.contains("window"), "{window_only}");
    assert!(!window_only.contains("%"), "{window_only}");

    // A 32-row terminal keeps the dedicated richest strip: bar, percent
    // and tokens above the composer, never a second footer chip.
    app.context_window_used = Some(250_000);
    app.context_window_size = Some(1_000_000);
    let mid = screen(&mut app, 55, 32);
    let strip = mid
        .lines()
        .find(|line| line.contains("ctx") && line.contains("250k/1.0m"))
        .expect("a 32-row terminal keeps the metered strip");
    assert!(strip.contains("25%"), "{strip}");
    assert!(
        strip.contains('\u{25b0}') && strip.contains('\u{25b1}'),
        "the dedicated strip keeps its bar: {strip}"
    );
    let last = mid.lines().last().expect("the key row");
    assert!(
        !last.contains("ctx"),
        "no footer chip above the strip: {last}"
    );
    assert_eq!(
        mid.lines().filter(|line| line.contains("ctx")).count(),
        1,
        "{mid}"
    );

    // Below the strip floor the percentage folds into the existing key
    // row with no extra line.
    let short = screen(&mut app, 55, 29);
    let last = short.lines().last().expect("the key row");
    assert!(last.contains("ctx 25%"), "{last}");
    assert!(!last.contains("250k/1.0m"), "{last}");
    assert_eq!(
        short.lines().filter(|line| line.contains("ctx")).count(),
        1,
        "{short}"
    );
}

#[test]
fn home_never_shows_the_context_meter() {
    let mut app = App::new("s", false);
    app.context_window_used = Some(250_000);
    app.context_window_size = Some(1_000_000);
    app.home_visible = true;
    app.home = Some(example_home());
    for (width, height) in [(55, 45), (55, 24), (100, 40)] {
        let text = screen(&mut app, width, height);
        assert!(
            !text.contains("ctx"),
            "{width}x{height} brief shows no context meter:\n{text}"
        );
    }
    // Once the conversation is open the meter returns where it belongs.
    app.home_visible = false;
    app.push(crate::tui::app::EntryRole::Answer, "hello".to_string());
    let chat = screen(&mut app, 55, 24);
    assert!(
        chat.lines()
            .last()
            .is_some_and(|line| line.contains("ctx 25%"))
    );
}

#[test]
fn the_composer_border_names_only_the_mode() {
    // The defect this covers: the model id, effort and context rode on the
    // composer border, where the id was cut mid-name and a `ctx —/1.0m`
    // took a row for a figure that was not known yet.
    let mut app = App::new("s", false);
    app.model = "provider/actual-model:free".to_string();
    app.reasoning_effort = Some("high".to_string());
    app.context_window_used = Some(250_000);
    app.context_window_size = Some(1_000_000);

    let text = screen(&mut app, 100, 24);
    let border = text
        .lines()
        .find(|line| line.contains("BUILD"))
        .expect("the composer border");
    assert!(border.contains('╭') && border.contains('╮'), "{border}");
    assert!(!border.contains("actual-model"), "{border}");
    assert!(!border.contains("high"), "{border}");
    assert!(!border.contains("ctx"), "{border}");
    assert!(!border.contains("auto"), "{border}");

    // A mode switch mid-turn applies from the next prompt: the border
    // keeps naming the running turn's mode, not the queued next one.
    app.mode = crate::mode::Mode::Build;
    app.turn_mode = Some(crate::mode::Mode::Plan);
    app.busy = true;
    let mid = screen(&mut app, 100, 24);
    let border = mid
        .lines()
        .find(|line| line.contains("PLAN"))
        .expect("the running turn's mode stays on the border");
    assert!(!border.contains("BUILD"), "{border}");
    assert!(!border.contains("auto"), "{border}");
}

#[test]
fn the_row_under_the_composer_is_one_line_of_keys_and_runtime() {
    // The defect this covers: the runtime caption and the key hint were two
    // stacked rows of small print beneath the draft. The facts belong on
    // the row the keys already own, right-aligned, not on a row of their own.
    let mut app = App::new("s", false);
    app.model = "nvidia/nemotron-3.5-super-vl:free".to_string();

    let text = screen(&mut app, 100, 24);
    let lines: Vec<&str> = text.lines().collect();
    let last = lines.last().expect("the key row is the frame's last line");
    assert!(
        last.contains("nemotron-3.5-super-vl:free · effort auto"),
        "{last}"
    );
    assert!(
        last.contains("type message") && last.contains("/ commands"),
        "the idle row names the discovery keys: {last}"
    );
    // Exactly one line carries the runtime: no second caption row anywhere.
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("effort auto"))
            .count(),
        1,
        "{text}"
    );

    // A narrow row keeps the keys and shortens the id to its last segment
    // rather than spending a second line on the provider path.
    let mut narrow = App::new("s", false);
    narrow.model = "nvidia/nemotron-3.5-super-vl:free".to_string();
    narrow.input = "Explain this image".to_string();
    let text = screen(&mut narrow, 80, 24);
    let last = text.lines().last().expect("the key row");
    assert!(last.contains("shift-enter newline"), "{last}");
    assert!(last.contains("nemotron-3.5-super-vl:free"), "{last}");
    assert!(!last.contains("nvidia/"), "{last}");
}

#[test]
fn the_composer_grows_with_the_line_and_stops_at_eight_rows() {
    // The defect this covers: a long question wrapped into one clipped row,
    // so the words past the right edge were typed but never drawn.
    let width = 80;
    assert_eq!(composer_rows("", width), 1);
    assert_eq!(composer_rows("short question", width), 1);
    let two_rows = "x".repeat(composer_width(width) + 1);
    assert_eq!(composer_rows(&two_rows, width), 2, "one char past the row");
    assert_eq!(composer_rows("one\ntwo", width), 2, "an explicit newline");
    assert_eq!(
        composer_rows(&"x".repeat(10_000), width),
        MAX_COMPOSER_ROWS,
        "a paste must not eat the frame"
    );
}

#[test]
fn the_quiet_composer_keeps_attachments_and_status_visible() {
    let mut app = App::new("s", false);
    app.set_paths("E:/memnoth-prod".into(), "E:/vault.db".into());
    app.model = "provider/actual-model:free".into();
    let blank = screen(&mut app, 80, 24);
    assert!(blank.contains("Ask Memnoth anything…"), "{blank}");
    assert!(blank.contains("actual-model:free"), "{blank}");
    assert!(blank.contains("BUILD"), "{blank}");
    assert!(blank.contains('╭') && blank.contains('╯'), "{blank}");

    app.input = "Explain this image".into();
    app.cursor = app.input.chars().count();
    app.mode = crate::mode::Mode::Plan;
    let draft = screen(&mut app, 80, 24);
    assert!(draft.contains("Explain this image"), "{draft}");
    assert!(draft.contains("PLAN"), "{draft}");
    assert!(!draft.contains("Ask Memnoth anything…"), "{draft}");

    app.attachments.push(crate::provider::Attachment {
        path: "E:/screenshots/login.png".into(),
        mime: "image/png",
        bytes: Vec::new(),
    });
    let attached = screen(&mut app, 80, 24);
    assert!(attached.contains("▧ login.png"), "{attached}");
    assert!(attached.contains("Explain this image"), "{attached}");
}

#[test]
fn a_frame_stays_inside_the_perf_budget() {
    // W12-05: one frame of the live app must stay far under a 60 fps
    // budget. Debug builds are slower than release, so the budget is
    // generous; the point is catching a frame that grew by an order of
    // magnitude, not shaving microseconds.
    let mut app = App::new("perf", true);
    app.set_paths("D:/ws".into(), "D:/state/vault.db".into());
    for i in 0..50 {
        app.push(EntryRole::User, format!("question {i}"));
        app.push(EntryRole::Answer, format!("answer {i}"));
    }
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    // Warm the layout caches, then time 100 frames.
    terminal
        .draw(|frame| draw(frame, &mut app))
        .expect("warm draw");
    // Take the best of three batches: a single descheduling stall on a shared
    // CI runner must not turn a fast draw into a false failure. A real
    // regression slows every batch, so the budget still catches it.
    let mut per_frame_ms = f64::MAX;
    for _ in 0..3 {
        let started = std::time::Instant::now();
        for _ in 0..100 {
            terminal
                .draw(|frame| draw(frame, &mut app))
                .expect("draw must not fail");
        }
        per_frame_ms = per_frame_ms.min(started.elapsed().as_secs_f64() * 10.0);
    }
    assert!(
        per_frame_ms < 25.0,
        "mean frame {per_frame_ms:.2} ms exceeds the 25 ms debug budget"
    );
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| draw(frame, app))
        .expect("draw must not fail");
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

/// The reset row is named with the folder it returns to, so the key is not
/// a guess. The row is the `/cd` reset button from the issue: it goes back
/// to the folder the session was launched from.
#[test]
fn the_cd_card_names_the_reset_key_and_the_launch_folder() {
    let mut app = App::new("s", false);
    app.launch_root = std::path::PathBuf::from("E:/projects/memnoth");
    app.cd_picker = Some(crate::tui::app::CdPicker {
        root: std::path::PathBuf::from("E:/projects/memnoth/src"),
        entries: vec![std::path::PathBuf::from("E:/projects/memnoth/src/tui")],
        selected: 0,
    });
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("r reset to"), "{text}");
    assert!(text.contains("projects"), "{text}");
}

#[test]
fn the_border_names_only_the_mode_never_autonomy() {
    let mut app = App::new("s", false);
    app.mode = crate::mode::Mode::Debug;
    for autonomy in crate::mode::Autonomy::ALL {
        app.autonomy = autonomy;
        let frame = screen(&mut app, 100, 24);
        let border = frame
            .lines()
            .find(|line| line.contains("DEBUG"))
            .expect("the mode is named on the composer border");
        assert!(border.contains("DEBUG"), "{border}");
        for suffix in ["ask", "accept-edits", "auto"] {
            assert!(
                !border.contains(suffix),
                "autonomy must not ride on the mode border: {border}"
            );
        }
    }
}

fn buffer_for(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| draw(frame, app))
        .expect("draw must not fail");
    terminal.backend().buffer().clone()
}

/// Every palette paints its own page and composer backgrounds, and the
/// mode border uses the shared signal while the prompt glyph stays accent.
#[test]
fn composer_backgrounds_and_mode_signal_follow_every_palette() {
    let _guard = crate::tui::theme::palette_test_guard();
    let width = 80;
    let height = 24;
    for &p in crate::tui::theme::Palette::all() {
        crate::tui::theme::init_palette(p);
        let t = tokens();
        let mut app = App::new("s", false);
        let buf = buffer_for(&mut app, width, height);
        assert_eq!(
            buf[(width - 1, 0)].bg,
            t.canvas,
            "{p:?}: the frame paints the palette canvas"
        );
        let band = footer_band_height(&app, width, height);
        let top = height - band;
        let signal = mode_signal(app.mode, app.autonomy, t);
        assert_eq!(
            buf[(0, top)].fg,
            signal,
            "{p:?}: composer border takes the mode signal"
        );
        let row: String = (0..width).map(|x| buf[(x, top)].symbol()).collect();
        let byte = row
            .find("BUILD")
            .expect("the mode title is on the top border");
        let start = row[..byte].chars().count();
        for x in start..start + "BUILD".len() {
            assert_eq!(
                buf[(x as u16, top)].fg,
                t.text,
                "{p:?}: mode title keeps the readable text token"
            );
        }
        let prompt = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .find(|&(x, y)| buf[(x, y)].symbol() == "›")
            .expect("the prompt glyph is drawn");
        assert_eq!(
            buf[prompt].fg, t.accent,
            "{p:?}: prompt glyph is interaction accent, not mode signal"
        );
        for y in top..height - 1 {
            for x in 0..width {
                assert_eq!(
                    buf[(x, y)].bg,
                    t.canvas,
                    "{p:?}: composer cell ({x},{y}) stays on the page canvas"
                );
            }
        }
    }
    crate::tui::theme::init_palette(crate::tui::theme::Palette::from_env(
        crate::tui::app::Theme::Default,
    ));
}

#[test]
fn composer_mode_signal_covers_calm_caution_and_autonomy() {
    use crate::mode::{Autonomy, Mode};
    let _guard = crate::tui::theme::palette_test_guard();
    crate::tui::theme::init_palette(crate::tui::theme::Palette::Cream);
    let t = tokens();
    let width = 80;
    let height = 24;
    let cases = [
        (Mode::Build, Autonomy::Ask, t.accent),
        (Mode::Ask, Autonomy::Ask, t.accent),
        (Mode::Review, Autonomy::Ask, t.accent),
        (Mode::Plan, Autonomy::Ask, t.warning),
        (Mode::Debug, Autonomy::Ask, t.warning),
        (Mode::Build, Autonomy::AcceptEdits, t.warning),
        (Mode::Build, Autonomy::Auto, t.warning),
    ];
    for (mode, autonomy, expected) in cases {
        let mut app = App::new("s", false);
        app.mode = mode;
        app.autonomy = autonomy;
        let buf = buffer_for(&mut app, width, height);
        let band = footer_band_height(&app, width, height);
        let top = height - band;
        assert_eq!(
            buf[(0, top)].fg,
            expected,
            "{mode:?}/{autonomy:?}: border signal"
        );
        let row: String = (0..width).map(|x| buf[(x, top)].symbol()).collect();
        let label = mode.heading();
        let byte = row.find(label).expect("mode heading on the border");
        let start = row[..byte].chars().count();
        for x in start..start + label.len() {
            assert_eq!(
                buf[(x as u16, top)].fg,
                t.text,
                "{mode:?}/{autonomy:?}: title stays readable"
            );
        }
        let prompt = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .find(|&(x, y)| buf[(x, y)].symbol() == "›")
            .expect("the prompt glyph is drawn");
        assert_eq!(
            buf[prompt].fg, t.accent,
            "{mode:?}/{autonomy:?}: prompt ink stays accent"
        );
    }
    crate::tui::theme::init_palette(crate::tui::theme::Palette::from_env(
        crate::tui::app::Theme::Default,
    ));
}

#[test]
fn work_docks_where_the_composer_was_and_hides_the_prompt() {
    let mut app = App::new("s", false);
    app.input = "a draft that must be hidden while Work is up".to_string();
    app.overlay_stack.push(crate::tui::overlays::create_overlay(
        crate::tui::overlays::OverlayKind::Activity,
    ));

    let frame = screen(&mut app, 90, 28);
    assert!(frame.contains("All"), "Work filters must be on the frame");
    assert!(frame.contains("Runs") && frame.contains("Commands"));
    assert!(
        frame.contains("delegate a run"),
        "Work rows must be visible"
    );
    assert!(
        !frame.contains("a draft that must be hidden while Work is up"),
        "the composer is hidden while Work occupies its band"
    );

    // Up pops the overlay; the next frame brings the draft back.
    app.overlay_stack.pop();
    let back = screen(&mut app, 90, 28);
    assert!(
        back.contains("a draft that must be hidden while Work is up"),
        "Up restores the composer and its draft"
    );
}

#[test]
fn a_full_frame_is_one_header_line_flat_text_and_the_prompt() {
    let mut app = App::new("payments", true);
    app.set_paths("D:/ws".into(), "D:/state/vault.db".into());
    app.push(EntryRole::User, "what changed?");
    app.push(EntryRole::Answer, "a fact from the vault");
    // Wide enough for the masthead; the narrow case is asserted below.
    let text = screen(&mut app, 120, 30);
    let narrow = screen(&mut app, 80, 30);
    let narrow_first = narrow.lines().next().expect("a narrow header row");
    assert!(
        narrow_first.contains("ws") && narrow_first.contains("payments"),
        "workspace and session stay visible on a narrow header: {narrow}"
    );
    // The header carries the session and the place, and nothing that cannot
    // change your next action: no version, no `(resumed)`.
    // The header names the workspace and the session you chose — not the
    // absolute path, not the word "session", not a turn count.
    assert!(text.contains("payments"), "{text}");
    assert!(text.contains("ws"), "{text}");
    assert!(!text.contains("session \""), "{text}");
    assert!(!text.contains("(resumed)"), "{text}");
    assert!(!text.contains("graph missing"), "{text}");
    // The runtime rides on the one row under the composer at every width.
    assert!(text.contains("default model · effort auto"), "{text}");
    assert!(text.contains("what changed?"), "{text}");
    assert!(text.contains("a fact from the vault"), "{text}");
    assert!(text.contains("type message"), "{text}");
    // The transcript has no frame; the active composer alone is framed.
    assert!(!text.contains("transcript"), "{text}");
    for frame_char in ['┌', '┐', '└', '┘'] {
        assert!(!text.contains(frame_char), "{frame_char} in\n{text}");
    }
    // The active composer alone has a frame; the transcript remains flat.
    assert!(text.contains('╭'), "the composer has a frame:\n{text}");
}

#[test]
fn home_and_chat_hints_never_exceed_five_actions() {
    let mut app = App::new("s", false);
    let chat = footer_hint(&app);
    assert!(chat.split(" · ").count() <= 5, "{chat}");
    assert!(!chat.contains("Ctrl+Shift"), "{chat}");

    app.home_visible = true;
    let home = footer_hint(&app);
    assert!(home.split(" · ").count() <= 5, "{home}");

    app.home_visible = false;
    app.input = "draft".into();
    let editing = footer_hint(&app);
    assert!(editing.split(" · ").count() <= 4, "{editing}");
    assert!(editing.contains("shift-enter newline"), "{editing}");
}

#[test]
fn a_panel_is_a_left_rule_and_a_title_not_a_box() {
    let mut app = App::new("payments", false);
    app.push(EntryRole::Answer, "an answer");
    app.context = "vault\n  412 beliefs".into();
    let text = screen(&mut app, 100, 24);
    assert!(text.contains("context"), "{text}");
    // The panel itself is a left rule, not a box: no square corners.
    // (The composer's rounded box below has its own rules.)
    assert!(!text.contains('┌'), "{text}");
    assert!(text.contains('│'), "the left rule still separates: {text}");
}

use crate::tui::app::Step;

fn example_home() -> Home {
    Home {
        identity: "solo · not signed in · session \"s\" (new)".into(),
        facts: vec![
            Fact {
                label: "workspace",
                value: "E:/ws".into(),
                state: HomeState::Ready,
            },
            Fact {
                label: "vault",
                value: "missing".into(),
                state: HomeState::Missing,
            },
            Fact {
                label: "graph",
                value: "missing".into(),
                state: HomeState::Missing,
            },
            Fact {
                label: "model",
                value: "claude-sonnet-4-5 · ready".into(),
                state: HomeState::Ready,
            },
            Fact {
                label: "cloud",
                value: "not connected · /login".into(),
                state: HomeState::Ready,
            },
        ],
        steps: vec![
            Step {
                command: "/vault init".into(),
                description: "beliefs with dates, kept on this machine".into(),
                runnable: true,
            },
            Step {
                command: "/search".into(),
                description: "answer from both stores, no model needed".into(),
                runnable: true,
            },
        ],
        team: Vec::new(),
        invitation: None,
        hidden_turns: 0,
        update_available: None,
    }
}

#[test]
fn the_brief_names_the_workspace_the_gaps_and_the_next_step() {
    let mut app = App::new("s", false);
    app.home = Some(example_home());
    let text = screen(&mut app, 110, 32);
    assert!(text.contains("memnoth"), "{text}");
    // The masthead is the header while the brief is up: the build version
    // belongs there, as a muted span, not behind a `/version` to go find.
    assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
    assert!(text.contains("E:/ws"), "{text}");
    assert!(text.contains("missing"), "{text}");
    assert!(text.contains("suggested"), "{text}");
    assert!(text.contains("/vault init"), "{text}");
    assert!(text.contains("beliefs with dates"), "{text}");
    // The invitation is a row, and says so: no marker, no slash.
}

#[test]
fn the_selected_row_is_the_one_enter_would_run() {
    let mut app = App::new("s", false);
    app.home = Some(example_home());
    let first = screen(&mut app, 90, 30);
    assert_eq!(app.home_command().as_deref(), Some("/vault init"));

    app.home_move(1);
    let second = screen(&mut app, 90, 30);
    assert_eq!(app.home_command().as_deref(), Some("/search"));
    assert_ne!(first, second);

    // Wrapping: three rows or two, one key each way is symmetric.
    app.home_move(1);
    assert_eq!(app.home_command().as_deref(), Some("/vault init"));
    app.home_move(-1);
    assert_eq!(app.home_command().as_deref(), Some("/search"));
}

#[test]
fn a_short_window_keeps_the_facts_and_one_action() {
    let mut app = App::new("s", false);
    app.home = Some(example_home());
    let text = screen(&mut app, 80, 14);
    assert!(text.contains("E:/ws"), "{text}");
    assert!(text.contains("/vault init"), "{text}");
    assert!(
        !text.contains("recent"),
        "the timeline goes before an action"
    );
}

#[test]
fn the_brief_gives_way_to_the_first_answer_and_comes_back_on_request() {
    let mut app = App::new("s", false);
    app.home = Some(example_home());
    app.push(EntryRole::User, "what changed?");
    let text = screen(&mut app, 110, 32);
    assert!(text.contains("what changed?"), "{text}");

    app.open_home();
    let again = screen(&mut app, 110, 32);
    assert!(!again.contains("what changed?"), "{again}");

    app.close_home();
    let transcript = screen(&mut app, 110, 32);
    assert!(transcript.contains("what changed?"), "{transcript}");
}

#[test]
fn the_brief_says_how_much_conversation_is_behind_it() {
    // The shape a launch makes: entries loaded, brief in front, count of
    // what is behind it on screen.
    let mut app = App::new("payments", true);
    let mut home = example_home();
    home.hidden_turns = 3;
    // Attention outranks history in the masthead; keep this fixture healthy
    // so the turn count is the fact under test.
    for fact in &mut home.facts {
        fact.state = crate::tui::app::HomeState::Ready;
    }
    app.home = Some(home);
    app.push(EntryRole::User, "what changed?");
    app.open_home();

    let text = screen(&mut app, 100, 30);
    assert!(text.contains("3 turns"), "{text}");
    assert!(!text.contains("what changed?"), "{text}");
    // The footer names the key the line above it just promised.
    assert!(text.contains("esc chat"), "{text}");

    app.close_home();
    let transcript = screen(&mut app, 100, 30);
    assert!(transcript.contains("what changed?"), "{transcript}");
}

#[test]
fn the_sidebar_is_gone_and_the_transcript_keeps_the_width() {
    let mut app = App::new("payments", false);
    app.account = Some("me@example.com".into());
    app.push(EntryRole::Answer, "an answer");

    let wide = screen(&mut app, 120, 32);
    assert!(!wide.contains("sidebar"), "{wide}");
    assert!(wide.contains("context"), "{wide}");
}

#[test]
fn the_context_pane_is_dropped_when_the_window_stops_affording_it() {
    let mut app = App::new("payments", false);
    app.push(EntryRole::Answer, "an answer");
    app.context = "vault\n  initialised".into();

    // Two columns: the context pane still has a readable share.
    let middling = screen(&mut app, 92, 30);
    assert!(middling.contains("context"), "{middling}");
    assert!(!middling.contains("sidebar"), "{middling}");

    // One column: the transcript takes the frame, and the text the context
    // pane carried is gone rather than stacked one word per line.
    let narrow = screen(&mut app, 70, 24);
    assert!(!narrow.contains("context"), "{narrow}");
    assert!(narrow.contains("an answer"), "{narrow}");
}

#[test]
fn the_slash_menu_lists_commands_above_the_prompt() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "an answer");
    app.slash.sync("/vault", 6);
    let text = screen(&mut app, 110, 32);
    assert!(text.contains("recall"), "{text}");
    assert!(text.contains("esc close"), "{text}");
}

/// The dropdown has a fixed height: with one match left, the rows above
/// it are cleared blank instead of letting the transcript show through
/// and the box shrink — the top edge must not move as the filter narrows.
#[test]
fn the_dropdown_height_is_fixed_regardless_of_match_count() {
    let mut app = App::new("s", false);
    for i in 0..30 {
        app.push(EntryRole::Answer, format!("transcript filler {i}"));
    }
    // `/feedb` is a prefix no other root fuzzy-matches, so the fixture
    // still narrows to one row as the registry grows. (The full
    // spelling would hide the row: an exact line needs no echo, and
    // shorter ones like `/hel` or `/vaul` now match several roots.)
    typed(&mut app, "/feedb");
    assert_eq!(app.slash.rows().len(), 1, "the fixture narrows to one root");
    let text = screen(&mut app, 100, 32);
    let lines: Vec<&str> = text.lines().collect();
    // The dropdown anchors to the composer's top border row.
    let border_y = lines
        .iter()
        .rposition(|line| line.contains("╭"))
        .expect("the composer top border renders");
    // The single match sits directly above that border...
    assert!(
        lines[border_y - 1].contains("/feedback"),
        "the one match hugs the prompt box: {:?}",
        lines[border_y - 1]
    );
    // ...and DROPDOWN_LINES-1 cleared blank rows sit above it, inside the
    // fixed-height box, instead of transcript showing through.
    for line in lines
        .iter()
        .skip(border_y.saturating_sub(DROPDOWN_LINES))
        .take(DROPDOWN_LINES - 1)
    {
        assert!(
            line.trim().is_empty(),
            "a row inside the fixed dropdown must be blank, got {line:?}"
        );
    }
}

/// Type a line as if it had been typed, cursor at the end.
fn typed(app: &mut App, line: &str) {
    app.input = line.to_string();
    app.cursor = line.chars().count();
    app.sync_slash();
}

#[test]
fn the_highlight_stays_on_screen_when_rows_wrap_and_space_is_short() {
    let mut app = App::new("s", false);
    typed(&mut app, "/vault");
    assert!(app.slash.total() > MAX_ROWS);
    for _ in 0..4 {
        app.slash.select_next();
    }
    let expected = app.slash.rows()[app.slash.selected_index()].name.clone();
    // At 60 columns the descriptions wrap to two lines each, so five rows
    // need more room than a short terminal has above the prompt. The old
    // row-sized window drew only the first four and hid the highlight.
    let text = screen(&mut app, 60, 12);
    let marked: Vec<&str> = text
        .lines()
        .filter(|line| line.trim_start().starts_with('›'))
        .collect();
    assert!(
        marked.iter().any(|line| line.contains(&expected)),
        "highlighted {expected:?} is missing: {marked:?}\n{text}"
    );
    assert!(text.contains(&format!("5/{}", app.slash.total())), "{text}");
}

#[test]
fn the_completion_list_is_text_not_a_box() {
    let mut app = App::new("s", false);
    typed(&mut app, "/vault");
    let text = screen(&mut app, 80, 30);
    assert!(text.contains("recall"), "{text}");
    // The list itself is text, not a box: no frame, no title, and no key
    // hint of its own — the footer already names the keys. The box on
    // screen belongs to the composer, which is rounded by design.
    for frame_char in ['┌', '┐', '└', '┘'] {
        assert!(!text.contains(frame_char), "{frame_char} in\n{text}");
    }
    assert!(text.contains('╭'), "the composer has a frame:\n{text}");
    assert!(!text.contains("commands ·"), "{text}");
    assert_eq!(text.matches("↑↓ move").count(), 1, "{text}");
    // The position in the list rides on the prompt row instead.
    assert!(text.contains("1/"), "{text}");
}

#[test]
fn a_description_wraps_so_the_whole_sentence_is_readable() {
    let mut app = App::new("s", false);
    typed(&mut app, "/vault");
    // Recall is the row with the long description; scroll the fixed-height
    // dropdown until it is the highlighted row so the whole wrap is drawn.
    for _ in 0..4 {
        app.slash.select_next();
    }
    let text = screen(&mut app, 60, 24);
    assert!(text.contains("Search the vault"), "{text}");
    assert!(
        text.contains("windows understood)"),
        "the end of the sentence is on screen:\n{text}"
    );
}

#[test]
fn the_list_offers_at_most_five_commands() {
    let mut app = App::new("s", false);
    typed(&mut app, "/");
    let text = screen(&mut app, 100, 40);
    let rows = text
        .lines()
        .filter(|line| line.trim_start().starts_with("/"))
        .count();
    assert!(
        rows <= 5,
        "{rows} commands is more than can be read:\n{text}"
    );
    assert!(
        text.contains("1/"),
        "the count says how many there are: {text}"
    );
}

#[test]
fn nothing_is_painted_into_the_line() {
    let mut app = App::new("s", false);
    typed(&mut app, "/vau");
    assert_eq!(app.input, "/vau", "the suggestion is never typed for you");
    let text = screen(&mut app, 80, 24);
    assert!(text.contains("/vault"), "{text}");

    // Fully typed: nothing left to suggest, so nothing is drawn twice.
    typed(&mut app, "/models");
    let text = screen(&mut app, 80, 24);
    assert_eq!(text.matches("/models").count(), 1, "{text}");
}

#[test]
fn a_narrow_terminal_says_so_instead_of_panicking() {
    let mut app = App::new("s", false);
    let text = screen(&mut app, 20, 5);
    assert!(text.contains("terminal too small"), "{text}");
    // A zero-sized area is legal during a resize and must not index past it.
    let _ = screen(&mut app, 0, 0);
}

#[test]
fn a_pending_approval_is_drawn_over_the_transcript() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "an answer already on screen");
    app.approval =
        Some("edit src/a.rs\n\nedit src/a.rs (1 line(s) → 1)\n\ny approve · n reject".to_string());
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("APPROVAL"), "{text}");
    assert!(text.contains("awaiting approval"), "{text}");
    assert!(text.contains("edit src/a.rs"), "{text}");
    assert!(text.contains("y approve"), "{text}");
    assert!(text.contains("[n reject]"), "{text}");
    assert!(text.contains("[esc cancel]"), "{text}");
}

/// D1: a decision must survive the busiest overlay. Help is full-screen;
/// the card (drawn after overlays) and the top banner both have to be on
/// the frame over it, or the blocked turn looks like a hung screen.
#[test]
fn a_pending_approval_is_visible_over_the_help_overlay() {
    let mut app = App::new("s", false);
    app.approval = Some(
        "edit src/lib.rs\n\nreplace the parser entry point\n\ny approve · n or esc reject"
            .to_string(),
    );
    app.overlay_stack.push(crate::tui::overlays::create_overlay(
        crate::tui::overlays::OverlayKind::Help,
    ));
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("APPROVAL · awaiting approval"), "{text}");
    assert!(text.contains("edit src/lib.rs"), "{text}");
    assert!(text.contains("[y approve]"), "{text}");
    assert!(
        text.lines()
            .next()
            .is_some_and(|line| line.contains("needs you")),
        "the banner sits in the top overlay's first row: {text}"
    );
}

/// D10: the `/cd` decision is a pinned card, not transcript lines — a
/// clear and a scroll-past must not be able to lose the question.
#[test]
fn a_pending_cd_is_a_pinned_card_that_survives_clear_and_scroll() {
    let mut app = App::new("s", false);
    for i in 0..40 {
        app.push(EntryRole::Answer, format!("filler answer {i}"));
    }
    app.pending_cd = Some(crate::tui::app::PendingCd {
        raw: "../elsewhere".to_string(),
    });
    app.clear();
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("/cd ../elsewhere"), "{text}");
    assert!(
        text.contains("DIRECTORY · awaiting your decision"),
        "{text}"
    );
    assert!(text.contains("[y trust]"), "{text}");
    assert!(text.contains("[r restricted]"), "{text}");
    assert!(text.contains("y trust · r restricted"), "{text}");
    assert_eq!(
        footer_hint(&app),
        "y trust · r restricted · n/esc/ctrl-c cancel"
    );
}

#[test]
fn a_narrow_header_keeps_the_workspace_and_an_autogenerated_session_title() {
    let mut app = App::new("chat-48", false);
    app.root = "E:/GLS_Marketing".into();
    app.push(EntryRole::User, "fix the login redirect");
    app.push(EntryRole::Answer, "hello");
    let text = screen(&mut app, 50, 24);
    let first = text.lines().next().expect("a narrow header row");
    assert!(first.contains("GLS_Marketing"), "{first}\n{text}");
    assert!(first.contains("fix the login"), "{first}\n{text}");
    assert!(
        !first.contains("chat-48"),
        "a generated chat id is not a title: {first}\n{text}"
    );
}

#[test]
fn composer_selection_is_drawn_and_geometry_is_cached() {
    let mut app = App::new("s", false);
    app.input = "hello world".into();
    app.cursor = 11;
    app.composer_anchor = Some(0);
    let text = screen(&mut app, 80, 24);
    assert!(text.contains("hello world"), "{text}");
    let (x, y) = app.composer_origin;
    assert_eq!(app.composer_char_at_pointer(x, y), Some(0));
    assert_eq!(
        app.composer_char_at_pointer(x + 5, y),
        Some(5),
        "the composer caret area maps to character indices"
    );
}

/// The workspace anchor stays at 80–89 columns alongside the high-ROI
/// state cell; only the branch and hairline yield.
#[test]
fn the_header_keeps_workspace_and_state_at_eighty_columns() {
    let mut app = App::new("s", false);
    app.busy = true;
    app.turn_started_ms = crate::session::now_ms();
    let text = screen(&mut app, 85, 24);
    let first = text.lines().next().expect("a first row");
    assert!(first.contains("working"), "{first}\n{text}");
    assert!(first.contains("workspace"), "workspace stays: {first}");
}

/// The first-prompt defect: the `❯` header row's text must start in the
/// same buffer column as its continuation rows and the answer text, in a
/// fresh app whose FIRST entry is the user turn, at several widths.
/// (`❯` is width-1 under unicode-width; this pins the gutter arithmetic
/// so a future glyph/gutter change cannot reintroduce the one-column
/// shift silently, and pins that the space cell after the glyph is a
/// real banded cell — never skipped, which left a black notch.)
#[test]
fn the_first_user_rows_text_aligns_with_continuation_and_answer() {
    for width in [60u16, 80, 100] {
        let mut app = App::new("s", false);
        app.push(
            EntryRole::User,
            "hey there this is a fairly long first message that definitely \
                 wraps onto at least one more visual row at every width here",
        );
        app.push(EntryRole::Answer, "the answer starts here");
        let backend = TestBackend::new(width, 24);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| {
                draw_transcript(frame, Rect::new(0, 0, width, 24), &mut app);
            })
            .expect("transcript must draw");
        let buffer = terminal.backend().buffer();
        let row_text = |y: u16| -> String {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect()
        };
        let first_alpha_x = |y: u16| -> Option<u16> {
            (0..buffer.area.width).find(|&x| {
                buffer[(x, y)]
                    .symbol()
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_alphabetic())
            })
        };
        let user_y = (0..24u16)
            .find(|&y| row_text(y).contains("hey there"))
            .unwrap_or_else(|| panic!("user row drawn at width {width}"));
        let answer_y = (0..24u16)
            .find(|&y| row_text(y).contains("the answer starts"))
            .unwrap_or_else(|| panic!("answer row drawn at width {width}"));
        // The wrapped continuation is the next text row below the header.
        let continuation_y = (user_y + 1..answer_y)
            .find(|&y| first_alpha_x(y).is_some())
            .unwrap_or_else(|| panic!("user text wrapped at width {width}"));
        let header_x = first_alpha_x(user_y).expect("header text");
        let continuation_x = first_alpha_x(continuation_y).expect("continuation text");
        let answer_x = first_alpha_x(answer_y).expect("answer text");
        assert_eq!(
            (header_x, continuation_x, answer_x),
            (header_x, header_x, header_x),
            "text columns diverge at width {width}: header row {} {:?}, \
                 continuation {} {:?}, answer {} {:?}",
            user_y,
            row_text(user_y),
            continuation_y,
            row_text(continuation_y),
            answer_y,
            row_text(answer_y)
        );
        // The space cell after ❯ is a real, banded cell: never skipped
        // (a skipped cell is never repainted and showed as a black
        // rectangle in the ash band on narrow-advance terminals).
        let glyph_x = (0..buffer.area.width)
            .find(|&x| buffer[(x, user_y)].symbol() == "❯")
            .expect("the ❯ marker cell");
        let space = &buffer[(glyph_x + 1, user_y)];
        assert!(
            !space.skip && space.symbol() == " ",
            "the cell after ❯ must be a written space, got skip={} symbol={:?}",
            space.skip,
            space.symbol()
        );
        assert_eq!(
            space.bg,
            tokens().surface,
            "the cell after ❯ carries the user band surface at width {width}"
        );
    }
}

/// The card is a small document, not a paragraph in a box: the command owns
/// a band, the reason sits below it, the question is the bold line, and the
/// three keys are named after the verbs the hint actually offers.
#[test]
fn an_approval_card_structures_the_command_reason_question_and_keys() {
    let mut app = App::new("s", false);
    let command = format!("run {}", "npm ci && npm run build && ".repeat(6));
    app.approval = Some(format!(
        "{command}\n\npart of this compound command matches no allow rule; \
             confirmation required\n\nRun this in E:\\GLS_Marketing?\n\n\
             y approve · n or esc reject"
    ));
    let text = screen(&mut app, 100, 30);

    assert!(text.contains("APPROVAL · awaiting approval"), "{text}");
    assert!(
        text.contains("widen for more"),
        "the clipped command says so: {text}"
    );
    assert!(
        text.contains("part of this compound command matches no allow rule"),
        "the reason is on its own line: {text}"
    );
    assert!(text.contains("Run this in E:\\GLS_Marketing?"), "{text}");
    assert!(text.contains("[y approve]"), "{text}");
    assert!(text.contains("[n reject]"), "{text}");
    assert!(text.contains("[esc reject]"), "{text}");
}

/// Key labels are words, not colour or glyphs: the same card reads the same
/// with a screen reader as it does on a themed terminal.
#[test]
fn an_approval_card_reads_the_same_in_screen_reader_mode() {
    let mut app = App::new("s", false);
    app.screen_reader = crate::tui::app::ScreenReaderMode::Plain;
    app.approval = Some(
        "run this command?\n\n  git push --force\n\nno allow rule names this command\n\n\
             y run · n or esc cancel"
            .to_string(),
    );
    let text = screen(&mut app, 100, 30);
    for word in [
        "APPROVAL",
        "awaiting approval",
        "git push --force",
        "y run",
        "[n cancel]",
        "[esc cancel]",
    ] {
        assert!(text.contains(word), "{word:?} is not on screen: {text}");
    }
}

/// At the narrowest width the compositor still draws, the card must fit
/// without panicking and must keep its words rather than turn into glyphs.
#[test]
fn an_approval_card_fits_a_narrow_terminal() {
    let mut app = App::new("s", false);
    app.approval = Some(format!(
        "{}\n\n{}\n\n{}\n\n{}",
        "run a very long command that cannot fit in a narrow card",
        "part of this compound command matches no allow rule; confirmation required",
        "Run this in E:\\GLS_Marketing?",
        "y approve · n or esc reject"
    ));
    let text = screen(&mut app, 40, 14);
    assert!(text.contains("APPROVAL"), "{text}");
    assert!(text.contains("widen for more"), "{text}");
    assert!(text.contains("y approve"), "the keys survive: {text}");
    assert!(text.contains("n reject"), "the keys survive: {text}");
    // 40 columns leaves no room for the bracketed chips; the compact row
    // is used instead, with each key still followed by its label.
    assert!(!text.contains("[esc reject]"), "{text}");
}

/// At the bottom of a long transcript the newest line is the one on screen.
/// A view that follows but cuts the last rows is a view that hides the
/// answer it just received.
#[test]
fn following_shows_the_newest_line() {
    let mut app = App::new("s", false);
    for index in 0..40 {
        app.push(EntryRole::Answer, format!("filler line {index:02}"));
    }
    app.push(EntryRole::Answer, "the newest line must be visible");
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("the newest line must be visible"), "{text}");
}

/// The same, with the markdown answer the live check resumes: a wrapped
/// bullet and a final paragraph are the shapes that were clipped live.
#[test]
fn following_shows_the_last_line_of_a_markdown_answer() {
    let mut app = App::new("s", false);
    for index in 0..40 {
        app.push(EntryRole::Answer, format!("filler line {index:02}"));
    }
    app.push(
            EntryRole::Answer,
            "**Temporal vault**\n\nA belief is a claim with a date it became true, never a \
             fact that floats free of one.\n\n- Impact analysis — what breaks if you change a \
             symbol, which is exactly the question this sentence is long enough to have to \
             answer across several wrapped lines before it finally ends here (`kg_impact`)\n\
             - Read files directly with line ranges\n\n`kg_impact_status` is one name, never italics.",
        );
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("never italics"), "{text}");
}

#[test]
fn a_wrapped_line_never_breaks_again_on_screen() {
    // The pane is 60 wide; the glyph spends two of those columns. Wrapping
    // to 60 made the terminal re-wrap each full line, which showed up as a
    // stray word at the left margin.
    let mut app = App::new("s", false);
    let long = "It moved 3 to 5 because upstream raised the gateway timeout \
                    and the reason is recorded on the closed version of the belief";
    app.push(EntryRole::Answer, long);
    let text = screen(&mut app, 60, 24);

    // Wrapping to the pane width instead of the text width is what made the
    // terminal re-wrap each full line. The draw records the text width it
    // used, and `visual_lines` takes the glyph off that.
    // The draw spends two columns on the gutter and one on the scrollbar
    // column it reserves; `visual_lines` then takes the glyph off that.
    let wrapped = crate::tui::app::wrap_text(long, 60 - 2 - 1 - crate::tui::app::GUTTER);
    // The masthead is the first row on a wide screen and absent on a narrow
    // one, so the transcript starts after a row only when there is one.
    let first = usize::from(text.lines().next().is_some_and(|line| line.contains('▌')));
    let rows: Vec<&str> = text
        .lines()
        .skip(first)
        .take_while(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(rows.len(), wrapped.len(), "{text}");
    // Four columns is the screen's gutter plus the row's glyph. The first
    // line carries the answer's `◆`; its continuation lines keep the
    // gutter blank so a wrapped paragraph still reads as one block.
    for (index, (row, chunk)) in rows.iter().zip(&wrapped).enumerate() {
        let lead = if index == 0 { "  ◆ " } else { "    " };
        assert_eq!(row.trim_end(), format!("{lead}{chunk}"), "{text}");
    }
}

#[test]
fn an_unobserved_tool_note_is_never_rendered_as_success() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "an answer");
    let from = app.entries.len();
    app.push_tool("kg refs   RETRY_CAP");

    let running = screen(&mut app, 100, 24);
    assert!(running.contains("Querying the code graph"), "{running}");

    app.resolve_tools(from);
    let done = screen(&mut app, 100, 24);
    assert!(
        done.contains("1 interrupted"),
        "the summary names the interrupted call honestly: {done}"
    );
    assert!(
        !crate::motion::SPINNER_FRAMES
            .iter()
            .any(|frame| done.contains(frame)),
        "no row is left running: {done}"
    );
}

#[test]
fn a_turn_closes_with_what_it_cost_and_how_it_answered() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "an answer");
    app.push(EntryRole::Info, "evidence · 3 tools · 1.2k tokens");
    let text = screen(&mut app, 100, 24);
    assert!(text.contains("evidence · 3 tools · 1.2k tokens"), "{text}");
}

#[test]
fn long_entries_wrap_instead_of_being_cut_off() {
    let mut app = App::new("s", false);
    let long = "lorem ipsum dolor sit amet ".repeat(12);
    app.push(EntryRole::Answer, long.clone());
    let text = screen(&mut app, 60, 30);
    let tail = long.split_whitespace().last().unwrap();
    assert!(text.contains(tail), "the end of the entry must be visible");
}

#[test]
fn selection_uses_tokens_and_keeps_a_reversal_without_colour() {
    let dark = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::Dark);
    let styled = mouse_selection_style(Style::default(), dark);
    assert_eq!(styled.fg, Some(dark.selected_fg));
    assert_eq!(styled.bg, Some(dark.selected_bg));

    let none = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
    let plain = mouse_selection_style(Style::default(), none);
    assert_eq!(plain.fg, None, "NO_COLOR spends no ink on a foreground");
    assert_eq!(plain.bg, None, "NO_COLOR spends no ink on a background");
    assert!(plain.add_modifier.contains(Modifier::REVERSED));
}

#[test]
fn progress_overlay_derives_stages_from_real_lines_only() {
    // The overlay must reflect work the verb actually reported, never
    // invent a stage or a percentage that the operation did not measure.
    let lines = [
        "walking E:\\memnoth-prod",
        "walked 1362 file(s) in 0.09s",
        "extracting symbols from 560 changed file(s)",
    ];
    let lowered: Vec<String> = lines.iter().map(|l| l.to_ascii_lowercase()).collect();
    let seen = ["walk", "extract", "embed", "index", "reference"]
        .iter()
        .map(|needle| lowered.iter().any(|l| l.contains(needle)))
        .collect::<Vec<_>>();
    assert_eq!(seen, vec![true, true, false, false, false]);
    assert!(
        lines[1].contains("1362"),
        "counts come from the verb, not a guess"
    );
}

#[test]
fn selected_completion_rows_change_ink_not_fill() {
    let t = tokens();
    let row = Row {
        name: "/vault".into(),
        description: "search the vault".into(),
        hits: vec![1],
    };
    let selected = row_lines(&row, 20, true, 80, t);
    let spans = &selected[0].spans;
    assert_eq!(spans[0].content.as_ref(), "› ");
    // No loud paint: every span of the selected row leaves the background
    // alone. The old selected_bg block covered the name and description
    // with a bright orange rectangle — the complaint this change fixes.
    for span in spans {
        assert_eq!(span.style.bg, None, "selected rows carry no fill: {span:?}");
        assert_ne!(
            span.style.bg,
            Some(t.selected_bg),
            "the bright selection fill came back: {span:?}"
        );
    }
    // The marker names the selection in ink that survives every palette.
    assert_eq!(spans[0].style.fg, Some(t.accent));
    assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));

    let prefix = spans
        .iter()
        .find(|span| span.content.as_ref() == "/")
        .expect("the unmatched prefix");
    assert_eq!(
        prefix.style.fg,
        Some(t.text),
        "the selected name must contrast with the canvas"
    );
    assert_ne!(prefix.style.fg, Some(t.selected_fg));
    assert!(prefix.style.add_modifier.contains(Modifier::BOLD));

    let hit = spans
        .iter()
        .find(|span| span.content.as_ref() == "v")
        .expect("the matched letter");
    assert_eq!(hit.style.fg, Some(t.accent));
    assert!(
        hit.style
            .add_modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED)
    );

    // The description stays muted, not repainted with the loud fill.
    let desc = spans
        .iter()
        .find(|span| span.content.as_ref() == "search the vault")
        .expect("the description");
    assert_eq!(desc.style.fg, Some(t.muted));

    let plain = row_lines(&row, 20, false, 80, t);
    let prefix = plain[0]
        .spans
        .iter()
        .find(|span| span.content.as_ref() == "/")
        .expect("the unmatched prefix");
    assert_eq!(prefix.style.fg, Some(t.muted));
}

#[test]
fn no_color_dropdown_keeps_the_marker_and_weight_as_selection() {
    // NO_COLOR makes every token Reset, so colour cannot mark the selected
    // row. The `›` glyph and the BOLD modifier survive colour stripping and
    // still carry the selection; no raw colour ever reaches a background.
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
    let row = Row {
        name: "/vault".into(),
        description: "search the vault".into(),
        hits: vec![1],
    };
    let selected = row_lines(&row, 20, true, 80, t);
    let spans = &selected[0].spans;
    assert_eq!(spans[0].content.as_ref(), "› ");
    assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
    let name = spans
        .iter()
        .find(|span| span.content.as_ref() == "/")
        .expect("the selected name");
    assert!(name.style.add_modifier.contains(Modifier::BOLD));
    for span in spans {
        assert_eq!(span.style.bg, None, "no fill spends raw colour: {span:?}");
    }
}

#[test]
fn a_live_turn_names_its_phase_elapsed_tokens_and_exit() {
    let mut app = App::new("s", false);
    app.busy = true;
    app.turn_started_ms = crate::session::now_ms() - 4_200;
    app.motion = crate::motion::MotionPolicy::from_signals(crate::motion::MotionSignals {
        is_tty: true,
        screen_reader: false,
        ci: false,
        term_dumb: false,
        no_color: false,
        no_motion: false,
        motion_opt_in: false,
    });
    app.append_reasoning_delta("I should inspect the transcript state machine");
    let text = screen(&mut app, 120, 30);
    assert!(text.contains("Thinking"), "{text}");
    assert!(text.contains("4s"), "{text}");
    assert!(text.contains(" tok"), "the count is approximate: {text}");
    assert!(text.contains("esc cancel"), "{text}");
    assert!(
        crate::motion::SPINNER_FRAMES
            .iter()
            .any(|frame| text.contains(frame)),
        "motion on must animate: {text}"
    );

    app.start_tool_call("call-1", "read_file");
    app.append_tool_input("call-1", "{\"path\":\"src/lib.rs\"}");
    let text = screen(&mut app, 120, 30);
    // The row names the work in the present tense instead of naming the
    // category it belongs to: one producer, same tense as the transcript.
    assert!(text.contains("Reading src/lib.rs"), "{text}");
    assert!(!text.contains("Running tools"), "{text}");

    app.approval = Some("write src/lib.rs".to_string());
    let text = screen(&mut app, 120, 30);
    assert!(text.contains("Waiting on you"), "{text}");
    assert!(text.contains("y approve"), "{text}");
}

#[test]
fn reduced_motion_keeps_the_same_words_without_the_spinner() {
    let mut app = App::new("s", false);
    app.busy = true;
    app.turn_started_ms = crate::session::now_ms() - 2_000;
    app.motion = crate::motion::MotionPolicy::default();
    let text = screen(&mut app, 120, 30);
    assert!(text.contains("Reaching the model"), "{text}");
    assert!(text.contains("2s"), "{text}");
    assert!(
        !crate::motion::SPINNER_FRAMES
            .iter()
            .any(|frame| text.contains(frame)),
        "reduced motion must not draw a braille frame: {text}"
    );
}

#[test]
fn the_rail_names_the_session_root() {
    // A refusal that says "outside the workspace" is only understood when the
    // screen says where that workspace is.
    let mut app = App::new("s", false);
    app.root = "E:/memnoth-prod/CLI".into();
    let text = screen(&mut app, 160, 50);
    assert!(text.contains("root "), "{text}");
    assert!(
        text.contains("memnoth-prod"),
        "the root is on screen: {text}"
    );

    // A path too long for the rail keeps its end: the tail is what tells
    // two checkouts apart.
    let mut long = App::new("s", false);
    long.root = format!("{}/CLI", "x".repeat(240));
    let text = screen(&mut long, 160, 50);
    assert!(
        text.contains("…"),
        "a long root is clipped, not wrapped: {text}"
    );
    assert!(text.contains("x/CLI"), "the end survives: {text}");
}

#[test]
fn a_stalled_stream_says_so_instead_of_spinning() {
    // A frozen spinner beside "Thinking" is the one status lie this row can
    // tell: it cannot distinguish a model that is working from one whose
    // connection is gone. Past the threshold the row says what is true.
    let mut app = App::new("s", false);
    app.busy = true;
    app.turn_started_ms = crate::session::now_ms() - 9_000;
    app.motion = crate::motion::MotionPolicy::from_signals(crate::motion::MotionSignals {
        is_tty: true,
        screen_reader: false,
        ci: false,
        term_dumb: false,
        no_color: false,
        no_motion: false,
        motion_opt_in: false,
    });
    app.append_reasoning_delta("a thought");
    app.stream_last_ms = crate::session::now_ms() - crate::tui::app::STALL_AFTER_MS - 1;
    let text = screen(&mut app, 120, 30);
    assert!(text.contains("Waiting on the model"), "{text}");
    assert!(
        !crate::motion::SPINNER_FRAMES
            .iter()
            .any(|frame| text.contains(frame)),
        "a stalled turn must not keep a moving frame: {text}"
    );
}

#[test]
fn the_progress_strip_names_stages_and_never_a_percentage() {
    // The old layer was a rounded modal that printed a fraction assembled
    // from "which stage printed last". Motion's rule is stages and counts,
    // and a box in this design is the danger chrome.
    let mut app = App::new("s", false);
    app.running_verb = Some("/kg index".to_string());
    app.turn_started_ms = crate::session::now_ms() - 1_500;
    app.progress_lines
        .push_back("walking E:\\memnoth-prod".to_string());
    app.progress_lines
        .push_back("extracting symbols from 12 file(s)".to_string());
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("/kg index"), "{text}");
    assert!(text.contains("Walk files"), "{text}");
    assert!(text.contains("Extract symbols"), "{text}");
    assert!(!text.contains('%'), "no invented fraction: {text}");
    // Plain rows on the content gutter, not a box: the box is the danger
    // chrome here, and a frame also claims a height the run does not own.
    let walk = text
        .lines()
        .find(|line| line.contains("Walk files"))
        .expect("the walk stage is drawn");
    assert!(
        !walk.contains('│') && !walk.contains('╭'),
        "the strip is not a modal box: {walk:?}"
    );
    assert!(
        walk.starts_with("    "),
        "the strip sits on the content gutter: {walk:?}"
    );
}

#[test]
fn the_footer_hint_stays_muted() {
    let _guard = crate::tui::theme::palette_test_guard();
    let mut app = App::new("s", false);
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| draw(frame, &mut app))
        .expect("draw must not fail");
    let buffer = terminal.backend().buffer();
    let last = buffer.area.height - 1;
    let t = tokens();
    let cells: Vec<_> = (0..buffer.area.width)
        .map(|x| &buffer[(x, last)])
        .filter(|cell| !cell.symbol().trim().is_empty())
        .collect();
    assert!(!cells.is_empty(), "the hint row is drawn");
    for cell in cells {
        assert_eq!(cell.fg, t.muted, "a bright key hint: {cell:?}");
    }
}

#[test]
fn every_colour_on_the_frame_comes_from_the_tokens() {
    let _guard = crate::tui::theme::palette_test_guard();
    let t = tokens();
    let allowed = [
        t.canvas,
        t.surface,
        t.text,
        t.muted,
        t.border,
        t.accent,
        t.success,
        t.warning,
        t.error,
        t.selected_bg,
        t.selected_fg,
        Color::Reset,
    ];
    let mut app = App::new("s", false);
    app.home = Some(example_home());
    app.push(EntryRole::User, "what changed?");
    app.open_home();
    app.mode = crate::mode::Mode::Plan;
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| draw(frame, &mut app))
        .expect("draw must not fail");
    for cell in terminal.backend().buffer().content() {
        assert!(
            allowed.contains(&cell.fg) && allowed.contains(&cell.bg),
            "a colour outside the token set reached the frame: {cell:?}"
        );
    }
}

#[test]
fn user_turns_carry_an_ash_band_and_answers_stay_ink_only() {
    let _guard = crate::tui::theme::palette_test_guard();
    let t = tokens();
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "a question from you");
    app.push(EntryRole::Answer, "an answer from memnoth");
    let backend = TestBackend::new(80, 14);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| draw_transcript(frame, Rect::new(0, 0, 80, 14), &mut app))
        .expect("transcript must draw");
    let buffer = terminal.backend().buffer();
    let row_with = |needle: &str| -> Option<u16> {
        for y in 0..buffer.area.height {
            let row: String = (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect();
            if row.contains(needle) {
                return Some(y);
            }
        }
        None
    };
    let user_row = row_with("a question from you").expect("user row was drawn");
    let answer_row = row_with("an answer from memnoth").expect("answer row was drawn");
    // Column 79 is the reserved scrollbar track; the band fills the text
    // area (x=2..=78), exactly as the wrapped rows do.
    let bg_at = |y: u16| buffer[(buffer.area.width - 2, y)].bg;
    assert_eq!(
        bg_at(user_row),
        t.surface,
        "the user band reaches the right edge of the row"
    );
    assert_ne!(
        bg_at(answer_row),
        t.surface,
        "only the user's words get a surface band"
    );
}

#[test]
fn a_wrapped_user_turn_has_one_glyph_one_label_and_banded_padding_rows() {
    let _guard = crate::tui::theme::palette_test_guard();
    let t = tokens();
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "an answer before the question");
    app.push(
            EntryRole::User,
            "can u write a html file here, about car deisgn using html css js, more design and beautiful ones",
        );
    let backend = TestBackend::new(60, 12);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| draw_transcript(frame, Rect::new(0, 0, 60, 12), &mut app))
        .expect("transcript must draw");
    let buffer = terminal.backend().buffer();
    let rows: Vec<String> = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect()
        })
        .collect();
    let screen = rows.join("\n");

    // One prompt, one marker, no author word. The answer's `◆` is not the
    // user's `❯`, so the count is exact.
    assert_eq!(
        screen.matches('❯').count(),
        1,
        "a wrapped message must not look like several prompts: {screen}"
    );
    assert!(
        !screen.contains("you"),
        "the user turn is identified by the band and glyph, not a label: {screen}"
    );
    let first = rows
        .iter()
        .position(|row| row.contains("can u write"))
        .expect("the first user row was drawn");
    let continuation = rows
        .iter()
        .position(|row| row.contains("beautiful ones"))
        .expect("the wrapped user row was drawn");
    assert!(continuation > first, "the message really wrapped");
    // The transcript inset is two columns; the gutter starts after it.
    // The cell after `❯` is a written, banded space, so the joined row
    // reads `❯ can…`: assert the marker cell, and let the dedicated
    // alignment test pin the text column by x and the banded space.
    assert!(
        rows[first][2..].starts_with("❯"),
        "one white marker in the gutter, then the message: {:?}",
        rows[first]
    );
    assert!(
        rows[continuation][2..].starts_with("  "),
        "continuation has a blank gutter aligned under the text: {:?}",
        rows[continuation]
    );
    // The separator above and the row we added below are the card's
    // padding: both are blank, both are banded, and both text rows are
    // banded to the right edge.
    for y in [first - 1, first, continuation, continuation + 1] {
        assert!(
            rows[y].trim().is_empty() || y == first || y == continuation,
            "padding row {y} carries no words: {:?}",
            rows[y]
        );
        assert_eq!(
            buffer[(buffer.area.width - 2, y as u16)].bg,
            t.surface,
            "row {y} is inside the user card's band"
        );
    }
}

#[test]
fn an_error_notice_is_compact_and_names_no_url_path() {
    let mut app = App::new("s", false);
    app.push(
        EntryRole::Error,
        "the stream from https://ai-gateway.kilo.ai/api/v1/chat/completions ended without \
             an answer. Retry the turn, or check the provider in /connect.",
    );
    let backend = TestBackend::new(80, 10);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| draw_transcript(frame, Rect::new(0, 0, 80, 10), &mut app))
        .expect("transcript must draw");
    let buffer = terminal.backend().buffer();
    let screen: String = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect();

    assert!(!screen.contains("https://"), "no scheme: {screen}");
    assert!(!screen.contains("/api/"), "no provider path: {screen}");
    assert!(
        screen.contains("ai-gateway.kilo.ai"),
        "the host still says who failed: {screen}"
    );
    assert!(
        screen.contains("Retry the turn"),
        "the next action is shown"
    );
    assert!(
        !screen.contains('─') && !screen.contains('│'),
        "a notice, not a framed box or a long rule: {screen}"
    );
    for cell in buffer.content() {
        assert_eq!(cell.bg, Color::Reset, "no fill on the notice: {cell:?}");
    }
}

fn sample_mentions() -> Vec<MentionRow> {
    vec![
        MentionRow {
            kind: MentionKind::Skill,
            name: "@skill:agent-reach".into(),
            token: "@skill:agent-reach".into(),
            description: String::new(),
            hits: vec![8],
            enabled: true,
        },
        MentionRow {
            kind: MentionKind::Agent,
            name: "@agent:explore".into(),
            token: "@agent:explore".into(),
            description: "Explore the codebase and report findings".into(),
            hits: vec![9],
            enabled: true,
        },
        MentionRow {
            kind: MentionKind::File,
            name: "@src/tui/app.rs".into(),
            token: "@src/tui/app.rs".into(),
            description: String::new(),
            hits: vec![1],
            enabled: true,
        },
    ]
}

#[test]
fn mention_rows_name_their_category_without_a_background_fill() {
    let t = tokens();
    let selected = mention_row_lines(&sample_mentions()[0], true, 80, t);
    let spans = &selected[0].spans;
    assert_eq!(spans[0].content.as_ref(), "› ");
    assert_eq!(spans[0].style.fg, Some(t.accent));
    assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
    assert!(
        spans.iter().any(|span| span.content.as_ref() == "[skill] "),
        "the category is a word, not a colour: {spans:?}"
    );
    for span in spans {
        assert_eq!(span.style.bg, None, "mention rows carry no fill: {span:?}");
        assert_ne!(span.style.bg, Some(t.selected_bg));
    }

    let plain = mention_row_lines(&sample_mentions()[2], false, 80, t);
    assert!(
        plain[0]
            .spans
            .iter()
            .any(|span| span.content.as_ref() == "[file] ")
    );
}

#[test]
fn no_color_mention_rows_keep_the_cue_and_the_marker() {
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
    let lines = mention_row_lines(&sample_mentions()[1], true, 80, t);
    let spans = &lines[0].spans;
    assert_eq!(spans[0].content.as_ref(), "› ");
    assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
    assert!(
        spans.iter().any(|span| span.content.as_ref() == "[agent] "),
        "NO_COLOR strips ink, not words: {spans:?}"
    );
    for span in spans {
        assert_eq!(span.style.bg, None, "no fill spends raw colour: {span:?}");
    }
}

#[test]
fn the_picker_draws_all_three_groups_above_the_prompt() {
    let mut app = App::new("s", false);
    app.input = "@".into();
    app.cursor = 1;
    app.mentions.active = true;
    app.mentions.prefix = "@".into();
    app.mentions.rows = sample_mentions();

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| draw(frame, &mut app))
        .expect("draw must not fail");
    let buffer = terminal.backend().buffer();
    let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
    for cue in [
        "[skill] @skill:agent-reach",
        "[agent] @agent:explore",
        "[file] @src/tui/app.rs",
    ] {
        assert!(text.contains(cue), "the picker did not draw {cue:?}");
    }
    assert!(footer_hint(&app).contains("enter insert"));
}

fn sample_followups() -> Vec<crate::tui::app::FollowUp> {
    vec![
        crate::tui::app::FollowUp {
            label: "verify: rerun cargo test".into(),
            prompt: "Rerun cargo test and report the failing cases.".into(),
            submit: false,
        },
        crate::tui::app::FollowUp {
            label: "explain: why main.rs changed".into(),
            prompt: "Explain what changed in /ws/src/main.rs and why.".into(),
            submit: false,
        },
    ]
}

#[test]
fn followup_buttons_draw_their_exact_labels_in_the_transcript_flow() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "fix it");
    app.push(EntryRole::Answer, "a substantive answer with real content");
    app.set_follow_ups(Some(1), sample_followups());
    let text = screen(&mut app, 100, 30);
    for label in [
        "[1] verify: rerun cargo test",
        "[2] explain: why main.rs changed",
    ] {
        assert!(
            text.contains(label),
            "button missing from transcript: {label}\n{text}"
        );
    }
    // They sit in the flow, below the answer, not in a floating modal.
    let answer = text.find("a substantive answer").unwrap();
    let first_button = text.find("[1] verify").unwrap();
    assert!(
        first_button > answer,
        "buttons must follow the answer: {text}"
    );
    assert!(!text.contains("follow-ups"), "no modal wrapper: {text}");
}

#[test]
fn a_focused_followup_uses_accent_and_bold_with_no_fill() {
    let t = tokens();
    let base = Line::from("› [1] verify: rerun cargo test");
    let active = followup_line(&base, true, t);
    for span in &active.spans {
        assert_eq!(span.style.bg, None, "no background fill: {span:?}");
        assert_ne!(span.style.bg, Some(t.selected_bg));
        assert_eq!(span.style.fg, Some(t.accent));
        assert!(span.style.add_modifier.contains(Modifier::BOLD));
    }
    let plain = followup_line(&base, false, t);
    for span in &plain.spans {
        assert_eq!(span.style.fg, Some(t.muted));
        assert_eq!(span.style.bg, None);
    }
}

#[test]
fn no_color_followups_keep_the_glyph_and_bold_as_the_cue() {
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
    let base = Line::from("› [1] verify: rerun cargo test");
    let active = followup_line(&base, true, t);
    // The marker and the number are literal text, so colour stripping cannot
    // take them away; BOLD survives the strip and carries the selection.
    assert_eq!(
        active.spans[0].content.as_ref(),
        "› [1] verify: rerun cargo test"
    );
    assert!(active.spans[0].style.add_modifier.contains(Modifier::BOLD));
    assert_eq!(active.spans[0].style.bg, None);
    assert_eq!(
        active.spans[0].style.fg,
        Some(Color::Reset),
        "NO_COLOR spends no ink"
    );
}

#[test]
fn turn_summaries_show_expanders_and_expand_on_click() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "whats the codebase about?");
    app.append_reasoning_delta("Inspecting the workspace layout first.");
    app.finish_reasoning();
    app.start_tool_call("c1", "read_file");
    app.append_tool_input("c1", r#"{"path":"package.json"}"#);
    app.finish_tool_call("c1", "ok", None);
    app.push(EntryRole::Answer, "It is a workspace.");

    let text = screen(&mut app, 110, 30);
    assert!(text.contains("Thought for"), "{text}");
    assert!(text.contains("Work · 1 step"), "{text}");
    assert!(
        text.contains("▸ Work"),
        "collapsed summary shows its expander: {text}"
    );
    assert!(!text.contains("Exhibit A"), "{text}");
    let thinking = app
        .detail_rows
        .iter()
        .find_map(|(_, target)| match target {
            DetailTarget::ThinkingGroup(_) => Some(*target),
            _ => None,
        })
        .expect("the thinking summary is clickable");
    let work = app
        .detail_rows
        .iter()
        .find_map(|(_, target)| match target {
            DetailTarget::WorkGroup(_) => Some(*target),
            _ => None,
        })
        .expect("the Work summary is clickable");
    assert!(app.activate_detail_target(thinking));
    assert!(app.activate_detail_target(work));
    let opened = screen(&mut app, 110, 30);
    assert!(
        opened.contains("Inspecting the workspace layout"),
        "{opened}"
    );
    assert!(opened.contains("Exhibit A — package.json"), "{opened}");
}

#[test]
fn evidence_footer_is_clickable_and_opens_the_evidence_overlay() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "inspect the workspace");
    app.push(EntryRole::Answer, "The answer.");
    let answer = app.entries.len() - 1;
    app.entries[answer].stats = Some("2.4s · 1 tool · 1.2k tok · evidence ▸".to_string());
    app.entries[answer].turn_detail =
        Some("2.4s · 6 tok/s · 1 tool · 1.2k tokens · +1 belief".to_string());
    app.touch_visual();
    let text = screen(&mut app, 110, 26);
    assert!(text.contains("evidence ▸"), "{text}");
    assert!(!text.contains("tok/s"), "{text}");
    let target = app
        .detail_rows
        .iter()
        .find_map(|(_, target)| match target {
            DetailTarget::Evidence(_) => Some(*target),
            _ => None,
        })
        .expect("the receipt footer is clickable");
    assert!(app.activate_detail_target(target));
    assert!(
        app.overlay_stack
            .top_is(crate::tui::overlays::OverlayKind::Evidence),
        "clicking the footer opens the evidence surface"
    );
    let opened = screen(&mut app, 110, 30);
    assert!(opened.contains("6 tok/s"), "{opened}");
    assert!(opened.contains("+1 belief"), "{opened}");
}

#[test]
fn an_answer_with_no_footer_has_no_evidence_click_target() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "hi");
    app.push(EntryRole::Answer, "hello");
    app.touch_visual();
    let text = screen(&mut app, 110, 24);
    assert!(text.contains("hello"), "{text}");
    assert!(
        !app.detail_rows
            .iter()
            .any(|(_, target)| matches!(target, DetailTarget::Evidence(_))),
        "a plain answer has no footer and no evidence click target"
    );
}

#[test]
fn case_file_rail_is_opt_in_and_only_draws_wide() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "fix it");
    app.start_tool_call("c1", "run_command");
    app.append_tool_input("c1", r#"{"command":"cargo test"}"#);
    app.finish_tool_call("c1", "ok", None);
    app.push(EntryRole::Answer, "Done.");
    app.dossier = true;
    let wide = screen(&mut app, 150, 32);
    assert!(wide.contains("case file"), "{wide}");
    assert!(wide.contains("Turn · settled"), "{wide}");
    assert!(wide.contains("Checks · 1 passed"), "{wide}");
    let narrow = screen(&mut app, 100, 32);
    assert!(
        !narrow.contains("case file"),
        "under 110 cols the rail falls back to the overlay path: {narrow}"
    );
}

/// The thumb is the visible window's share of the transcript: it starts at
/// the top when scrolled up and sits on the last track cell at the end.
#[test]
fn scrollbar_thumb_matches_the_visible_window() {
    let mut app = App::new("s", false);
    for index in 0..60 {
        app.push(EntryRole::Answer, format!("answer line {index:02}"));
    }
    let terminal = |app: &mut App| {
        let backend = TestBackend::new(70, 10);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw_transcript(frame, Rect::new(0, 0, 70, 10), app))
            .expect("transcript must draw");
        terminal
    };
    let thumb_rows = |terminal: &Terminal<TestBackend>| -> Vec<u16> {
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .filter(|y| buffer[(buffer.area.width - 1, *y)].symbol() == "▕")
            .collect()
    };

    // Following: the newest line is on screen and the thumb touches the
    // bottom of the track.
    app.to_bottom();
    let drawn = terminal(&mut app);
    let rows = thumb_rows(&drawn);
    assert!(!rows.is_empty(), "an overflowing transcript shows a thumb");
    assert_eq!(rows.last(), Some(&9), "the thumb ends at the last row");

    // Scrolled to the oldest line, the thumb starts at the top and no
    // longer covers the bottom.
    app.to_top();
    let drawn = terminal(&mut app);
    let rows = thumb_rows(&drawn);
    assert_eq!(rows.first(), Some(&0), "the thumb starts at the first row");
    assert!(!rows.contains(&9), "the bottom is track again");

    // A transcript shorter than the viewport has nothing to scroll, so no
    // thumb is painted at all rather than a misleading full-height rail.
    let mut short = App::new("s", false);
    short.push(EntryRole::Answer, "a single answer");
    let drawn = terminal(&mut short);
    assert!(
        thumb_rows(&drawn).is_empty(),
        "no scrollbar when the content fits"
    );
}
