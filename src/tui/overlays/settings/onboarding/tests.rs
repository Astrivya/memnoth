use super::*;
use crossterm::event::KeyModifiers;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn a_replayed_tour_does_not_record_itself() {
    assert!(!OnboardingOverlay::replay().record_on_close);
    assert!(OnboardingOverlay::first_run().record_on_close);
}

/// Esc is the one key that must always work: the reachability test drives
/// it, and a tour that cannot be left is a trap.
#[test]
fn escape_closes_from_every_stage_and_records_what_was_left() {
    for stage in [
        Stage::Trust,
        Stage::Prove,
        Stage::Answer,
        Stage::Model,
        Stage::Key,
        Stage::Code,
        Stage::Agents,
        Stage::Set,
    ] {
        let mut tour = OnboardingOverlay::first_run();
        let mut app = App::new("s", false);
        tour.visible = true;
        tour.stage = stage;
        let action = tour.handle_key(key(KeyCode::Esc), &mut app);
        assert!(
            matches!(action, OverlayAction::Close),
            "{stage:?} ignores Esc"
        );
    }
}

/// `s` moves one stage and names it in `skipped`, so the set page can say
/// what was left behind instead of pretending the tour was complete.
#[test]
fn skip_advances_one_stage_and_names_it() {
    let mut tour = OnboardingOverlay::first_run();
    let mut app = App::new("s", false);
    tour.visible = true;
    tour.stage = Stage::Trust;
    let action = tour.handle_key(key(KeyCode::Char('s')), &mut app);
    assert_eq!(action, OverlayAction::None);
    assert_eq!(tour.stage, Stage::Prove);
    assert_eq!(tour.skipped, vec!["trust".to_string()]);
    // Esc then records the rest without repeating the first skip.
    assert!(matches!(
        tour.handle_key(key(KeyCode::Esc), &mut app),
        OverlayAction::Close
    ));
    assert_eq!(
        tour.skipped,
        vec![
            "trust".to_string(),
            "prove".to_string(),
            "model".to_string(),
            "code".to_string(),
            "agents".to_string()
        ]
    );
}

/// The hairline counts five stops, and a sub-page does not add one.
#[test]
fn the_progress_bar_counts_five_stops() {
    assert_eq!(Stage::Trust.order(), 0);
    assert_eq!(Stage::Prove.order(), 1);
    assert_eq!(Stage::Answer.order(), 1);
    assert_eq!(Stage::Key.order(), 2);
    assert_eq!(Stage::Agents.order(), 4);
    assert_eq!(Stage::Set.order(), 5);

    let mut tour = OnboardingOverlay::first_run();
    tour.stage = Stage::Trust;
    assert_eq!(tour.counter(), "1 / 5");
    tour.stage = Stage::Set;
    assert_eq!(tour.counter(), "", "the last page has nowhere to go");
}

/// The selection wraps at both ends; an empty ladder is a no-op rather than
/// a panic, because the page draws before the store answers.
#[test]
fn the_ladder_selection_wraps_and_survives_empty_rows() {
    let mut tour = OnboardingOverlay::first_run();
    tour.ladder = vec![LadderRow::Paste, LadderRow::Skip];
    tour.move_ladder(-1);
    assert_eq!(tour.selected, 1);
    tour.move_ladder(1);
    assert_eq!(tour.selected, 0);

    tour.ladder.clear();
    tour.move_ladder(1);
    assert_eq!(tour.selected, 0);
}

/// The model page is the whole catalogue, searchable; a local router is
/// one row away instead of being hidden behind `/connect`.
#[test]
fn the_model_page_lists_every_preset_and_searches_them() {
    let mut tour = OnboardingOverlay::first_run();
    tour.rebuild_ladder();
    assert!(
        tour.ladder.len() > 20,
        "the catalogue did not reach the tour: {} rows",
        tour.ladder.len()
    );
    assert!(
        tour.ladder
            .iter()
            .any(|row| matches!(row, LadderRow::Preset { provider } if *provider == "ollama"))
    );

    tour.stage = Stage::Model;
    tour.query = "ollama".to_string();
    let visible = tour.visible_indices();
    assert_eq!(visible.len(), 1, "search did not narrow the ladder");
    assert!(matches!(
        tour.ladder[visible[0]],
        LadderRow::Preset { provider } if provider == "ollama"
    ));

    tour.query.clear();
    let window = tour.ladder_lines(7);
    assert_eq!(window.len(), 7, "the ladder does not scroll");
    assert!(
        window.iter().any(|line| {
            let text: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            text.contains('┆') || text.contains('█') || text.contains('▲') || text.contains('▼')
        }),
        "the scroll rail is missing"
    );
}

/// A finished stage is not also reported as skipped, whichever order the
/// two arrive in.
#[test]
fn a_completed_stage_leaves_the_skipped_list() {
    let mut tour = OnboardingOverlay::first_run();
    tour.skip_stage("model");
    tour.record("model");
    assert!(tour.skipped.is_empty());
    assert_eq!(tour.completed, vec!["model".to_string()]);
    tour.skip_stage("model");
    assert_eq!(tour.completed, vec!["model".to_string()]);
    assert!(tour.skipped.is_empty());
}

/// The measure is 72 columns at 100 wide, centred: the column never drifts
/// between pages, which is what makes eight screens read as one document.
#[test]
fn the_measure_is_capped_and_centred() {
    let measure = |width: u16| (width.saturating_sub(8) as u32).min(MEASURE as u32).max(24) as u16;
    assert_eq!(measure(100), 72);
    assert_eq!(measure(160), 72);
    assert_eq!(measure(80), 72, "80 columns still gets the full column");
    assert_eq!(measure(60), 52);
    assert_eq!((100 - measure(100)) / 2, 14);
}

/// Leaving writes both records: `[onboarding]` says what was finished and
/// what was left, and `ui.onboarded` keeps the old gate working for one
/// release.
#[test]
fn leaving_records_the_stages_in_the_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new("s", false);
    app.config_path = dir.path().join("config.toml");

    let mut tour = OnboardingOverlay::first_run();
    tour.visible = true;
    tour.record("trust");
    tour.stage = Stage::Model;
    assert!(matches!(
        tour.handle_key(key(KeyCode::Esc), &mut app),
        OverlayAction::Close
    ));

    let text = std::fs::read_to_string(&app.config_path).unwrap();
    assert!(text.contains("[onboarding]"), "{text}");
    assert!(text.contains("version = 2"), "{text}");
    assert!(text.contains("completed = [\"trust\"]"), "{text}");
    assert!(text.contains("\"model\""), "{text}");
    assert!(text.contains("onboarded = true"), "{text}");
    assert_eq!(app.config.onboarding.as_ref().unwrap().version, 2);
}

/// A replayed tour is a view: it writes nothing, not even a skip.
#[test]
fn a_replayed_tour_leaves_the_config_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new("s", false);
    app.config_path = dir.path().join("config.toml");
    let mut tour = OnboardingOverlay::replay();
    tour.visible = true;
    assert!(matches!(
        tour.handle_key(key(KeyCode::Esc), &mut app),
        OverlayAction::Close
    ));
    assert!(!app.config_path.exists(), "a replay wrote the config");
    assert!(app.config.onboarding.is_none());
}

/// The five stops are the names `[onboarding]` stores, so a reader of the
/// file can tell a skipped stage from a finished one years later.
#[test]
fn the_five_stops_are_named_for_the_record() {
    assert_eq!(Stage::Trust.name(), Some("trust"));
    assert_eq!(Stage::Answer.name(), Some("prove"));
    assert_eq!(Stage::Key.name(), Some("model"));
    assert_eq!(Stage::Code.name(), Some("code"));
    assert_eq!(Stage::Agents.name(), Some("agents"));
    assert_eq!(Stage::Set.name(), None);

    assert_eq!(Stage::Trust.remaining().len(), 5);
    assert_eq!(Stage::Model.remaining(), &["model", "code", "agents"]);
    assert!(Stage::Set.remaining().is_empty());
}

/// Draw a page into a test terminal and return it as text.
fn frame_text(stage: Stage, width: u16, height: u16) -> String {
    let mut tour = OnboardingOverlay::first_run();
    tour.visible = true;
    tour.stage = stage;
    let app = App::new("s", false);
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| tour.render(frame, frame.area(), &app))
        .expect("draw the tour");
    let buffer = terminal.backend().buffer();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The page is laid out on the fixed grid: the eyebrow on its baseline, the
/// hairline on the top row, and the action on the same row of every stage,
/// so moving forward never moves what the eye is on.
#[test]
fn every_stage_keeps_the_action_on_the_same_row() {
    let height = 28u16;
    let action_row = (height as u32 * ACTION_ROW / 100) as usize;
    for stage in [
        Stage::Trust,
        Stage::Prove,
        Stage::Model,
        Stage::Code,
        Stage::Agents,
        Stage::Set,
    ] {
        let text = frame_text(stage, 100, height);
        let rows: Vec<&str> = text.lines().collect();
        let found = rows
            .iter()
            .position(|row| row.contains('↵'))
            .unwrap_or_else(|| panic!("{stage:?} draws no action:\n{text}"));
        assert_eq!(found, action_row, "{stage:?} moved its action:\n{text}");
        assert!(
            rows.last().is_some_and(|row| row.contains("esc")),
            "{stage:?} lost the way out:\n{text}"
        );
        assert!(
            rows.first()
                .is_some_and(|row| { row.starts_with("▌ memnoth ") && row.contains('━') }),
            "{stage:?} lost the progress hairline:\n{text}"
        );
        // The measure is a column, not the whole terminal: nothing but the
        // hairline may be drawn in the margins.
        let margin = ((100u32 * MEASURE as u32 / 100).min(MEASURE as u32)) as usize;
        let left = (100 - margin) / 2;
        for row in rows.iter().skip(1) {
            // Columns, not bytes: an arrow is three bytes and one cell.
            let ink = row.trim_end().chars().count();
            assert!(
                ink <= left + margin,
                "{stage:?} drew past the measure \"{row}\""
            );
        }
    }
}

/// The first page says what it must, and the progress hairline fills by a
/// fifth per stage rather than claiming the whole screen is progress.
#[test]
fn the_first_page_and_the_hairline_fill() {
    let text = frame_text(Stage::Trust, 100, 28);
    for needle in [
        "▌ TRUST",
        "1 / 5",
        "This folder, and nothing else.",
        "reads",
        "writes",
        "never",
        "e  the exact rules",
        "s skip page",
        "esc exit tour",
    ] {
        assert!(text.contains(needle), "missing {needle:?}:\n{text}");
    }
    assert!(
        !text.contains("T R U S T"),
        "the eyebrow is letter-spaced again:\n{text}"
    );
    let top = text.lines().next().unwrap_or_default();
    assert!(top.contains("▌ memnoth"), "the brand is gone: {top}");
    assert_eq!(top.chars().filter(|ch| *ch == '━').count(), 18);
    let last = frame_text(Stage::Agents, 100, 28);
    let top = last.lines().next().unwrap_or_default();
    assert_eq!(top.chars().filter(|ch| *ch == '━').count(), 86);
    assert_eq!(top.matches('┆').count(), 4, "the stations are gone: {top}");
}

/// The hairline is five stations, not a thermometer: the stage you are on
/// is its own segment, and a tick marks every boundary, so the count reads
/// off the rule without finding the number on the right.
#[test]
fn the_hairline_marks_the_stage_you_are_on() {
    let rule = |stage| {
        frame_text(stage, 100, 28)
            .lines()
            .next()
            .unwrap_or_default()
            .to_string()
    };
    for (stage, filled) in [
        (Stage::Trust, 18),
        (Stage::Prove, 35),
        (Stage::Model, 52),
        (Stage::Code, 69),
        (Stage::Agents, 86),
    ] {
        let text = rule(stage);
        assert_eq!(
            text.matches('┆').count(),
            4,
            "{stage:?} lost a station: {text}"
        );
        assert_eq!(text.chars().count(), 100, "{stage:?} broke the rule");
        assert_eq!(
            text.chars().filter(|ch| *ch == '━').count(),
            filled,
            "{stage:?} fills the wrong stops: {text}"
        );
    }
    // The last stop is `Set`; it must not fall off the end of the rule.
    let set = rule(Stage::Set);
    assert_eq!(set.chars().count(), 100);
    assert_eq!(set.matches('┆').count(), 4);
}

/// 80 columns is a supported window: the body keeps its authored lines
/// instead of leaving one word alone on a row, and the block follows it.
#[test]
fn eighty_columns_keeps_the_body_on_its_own_lines() {
    let text = frame_text(Stage::Trust, 80, 24);
    for line in [
        "Mennoth remembers decisions across sessions. To do that it reads",
        "the code in front of you, and keeps what it learns in one store",
    ] {
        assert!(text.contains(line), "80 columns split {line:?}:\n{text}");
    }
    assert!(
        !text.lines().any(|row| row.trim() == "it reads"),
        "the body left an orphan row:\n{text}"
    );
}

/// A tall terminal gets margins, not gaps: the page is a band of at most
/// `PAGE_ROWS` rows, centred, so the action never drifts a screen away from
/// the body it belongs to.
#[test]
fn a_tall_terminal_keeps_the_page_as_one_band() {
    let text = frame_text(Stage::Trust, 160, 50);
    let rows: Vec<&str> = text.lines().collect();
    let action = rows
        .iter()
        .position(|row| row.contains('↵'))
        .expect("an action row");
    assert_eq!(action, 10 + (30 * ACTION_ROW / 100) as usize);
    let footer = rows
        .iter()
        .position(|row| row.contains("esc exit tour"))
        .expect("a footer row");
    assert_eq!(footer, 10 + 29, "the footer left the page band");
    assert!(
        rows.iter()
            .skip(footer + 1)
            .all(|row| row.trim().is_empty()),
        "the page was glued to the last row:\n{text}"
    );
    let eyebrow = rows
        .iter()
        .position(|row| row.contains("▌ TRUST"))
        .expect("an eyebrow");
    assert_eq!(eyebrow, 10 + (30 * EYEBROW_ROW / 100) as usize);
    assert_eq!(
        rows[eyebrow].find('▌'),
        Some(44),
        "the column is not centred at 160"
    );
}

/// `b` walks one page back on every page that has one, and walking back is
/// not a rewrite: a stop already reached stays reached.
#[test]
fn b_walks_back_one_page_and_never_off_the_first() {
    let mut tour = OnboardingOverlay::first_run();
    let mut app = App::new("s", false);
    tour.visible = true;

    tour.stage = Stage::Trust;
    tour.handle_key(key(KeyCode::Char('b')), &mut app);
    assert_eq!(
        tour.stage,
        Stage::Trust,
        "there is no page before the first"
    );

    tour.record("trust");
    for (from, to) in [
        (Stage::Prove, Stage::Trust),
        (Stage::Answer, Stage::Prove),
        (Stage::Model, Stage::Answer),
        (Stage::Code, Stage::Model),
        (Stage::Agents, Stage::Code),
        (Stage::Set, Stage::Agents),
    ] {
        tour.stage = from;
        tour.handle_key(key(KeyCode::Char('b')), &mut app);
        assert_eq!(tour.stage, to, "{from:?} went back to the wrong page");
    }
    assert_eq!(
        tour.completed,
        vec!["trust".to_string()],
        "walking back rewrote the record"
    );
}

/// The page that has a page behind it names the key, and the first page
/// does not promise a key that would do nothing.
#[test]
fn the_back_key_is_named_only_where_it_works() {
    assert!(frame_text(Stage::Prove, 100, 28).contains("b  back"));
    assert!(!frame_text(Stage::Trust, 100, 28).contains("b  back"));
}

/// A narrow page keeps the way out and drops the secondary key instead of
/// letting the two halves of the footer print over each other.
#[test]
fn the_footer_keeps_the_way_out_when_the_page_is_narrow() {
    // 48 columns leaves a 40-cell measure: `tab exits the tour` and
    // `b back · s skip page · esc exit tour` cannot share the row.
    let text = frame_text(Stage::Prove, 48, 24);
    assert!(text.contains("esc exit tour"), "{text}");
    assert!(text.contains("tab  exits the tour"), "{text}");
    assert!(
        !text.contains("b  back"),
        "the narrow footer overlaps itself:\n{text}"
    );
}

/// Too small to be a page says so, instead of drawing a blank screen a
/// live keyboard could be mistaken for a hang.
#[test]
fn a_terminal_too_small_for_a_page_draws_a_resize_note() {
    let text = frame_text(Stage::Trust, 39, 14);
    assert!(text.contains("resize to at least 40×14"), "{text}");
    let short = frame_text(Stage::Trust, 60, 12);
    assert!(short.contains("resize to at least 40×14"), "{short}");
}

/// The host list is stable when there is nothing installed: the page says
/// so instead of offering an empty tick list.
#[test]
fn an_empty_host_list_still_renders_two_lines() {
    let tour = OnboardingOverlay::first_run();
    let lines = tour.host_lines();
    assert_eq!(lines.len(), 2);
}

/// The tour offers the whole registry catalogue (via `known_providers`),
/// so the new presets appear without a second hard-coded list here.
#[test]
fn the_ladder_and_paste_list_offer_the_new_presets() {
    let mut tour = OnboardingOverlay::first_run();
    tour.rebuild_ladder();
    let offered: Vec<&str> = tour
        .ladder
        .iter()
        .filter_map(|row| match row {
            LadderRow::Env { provider, .. }
            | LadderRow::Stored { provider }
            | LadderRow::Preset { provider } => Some(*provider),
            LadderRow::Paste | LadderRow::Skip => None,
        })
        .collect();
    for name in ["opencode-console", "opencode-go", "command-code", "mistral"] {
        assert!(offered.contains(&name), "{name} missing from the ladder");
    }
    let paste: Vec<&str> = providers_for_paste().iter().map(|info| info.name).collect();
    for name in ["opencode-console", "opencode-go", "command-code", "mistral"] {
        assert!(paste.contains(&name), "{name} missing from paste-a-key");
    }
}
