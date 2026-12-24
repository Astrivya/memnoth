use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn fixture() -> Snapshot {
    let now = memnoth_session::now_ms();
    let today = stats::local_day(now);
    let days: Vec<DayActivity> = (0..stats::HEATMAP_DAYS)
        .map(|offset| {
            let day = today - (stats::HEATMAP_DAYS as i64 - 1) + offset as i64;
            let messages = if offset % 11 == 0 {
                0
            } else {
                (offset % 9) as u64
            };
            DayActivity {
                day,
                messages,
                mcp_calls: (offset % 4) as u64,
                sessions: u64::from(messages > 0),
                edits: u64::from(offset % 13 == 0),
                ..DayActivity::default()
            }
        })
        .collect();
    let mut snapshot = Snapshot {
        at_ms: now,
        vault: stats::VaultStats {
            present: true,
            path: "C:/Users/me/.memnoth/vault.db".into(),
            entities: 128,
            relations: 64,
            observations: 32,
            bytes: 2_048_000,
        },
        graph: stats::GraphStats {
            present: true,
            files: 40,
            symbols: 900,
            references: 4_200,
            stale_files: 2,
            built_at_ms: now - 3_600_000,
        },
        mcp: stats::McpStats {
            present: true,
            calls: 12,
            errors: 2,
            avg_ms: 6,
            p95_ms: 18,
            last_ms: Some(now - 60_000),
            top_tools: vec![("kg_search".into(), 7), ("mem_search".into(), 3)],
            top_clients: vec![("claude-code".into(), 9), ("cursor".into(), 3)],
            hourly: [0; 12],
            hourly24: [0; 24],
            daily: Default::default(),
            recent: vec![stats::McpCall {
                schema: 2,
                call_id: "mcp-1-0".into(),
                client: "claude-code".into(),
                client_version: Some("2.1.0".into()),
                workspace: Some("deadbeef".into()),
                at_ms: now - 60_000,
                tool: "kg_search".into(),
                ok: false,
                ms: 18,
            }],
        },
        ..Snapshot::default()
    };
    snapshot.history = stats::HistoryStats {
        present: true,
        sessions: 12,
        messages: 340,
        edits: 28,
        checkpoints: 9,
        turns: 41,
        tokens_in: 120_000,
        tokens_out: 30_000,
        cost_micros: 4_200_000,
        priced_turns: 30,
        active_days: 9,
        current_streak: 3,
        best_streak: 7,
        first_ms: now - 90 * 24 * 3_600_000,
        days,
        models: vec![stats::ModelRow {
            label: "anthropic/claude-sonnet-4-5".into(),
            turns: 30,
            tokens: 120_000,
            cost_micros: 3_000_000,
        }],
        recent: vec![stats::RecentSession {
            name: "payments".into(),
            title: "fix the login redirect".into(),
            model: "claude-sonnet-4-5".into(),
            modified_ms: now - 60_000,
            messages: 12,
            tokens: 4_200,
        }],
        found: 12,
        scanned: 12,
        ..stats::HistoryStats::default()
    };
    snapshot
}

fn render(overlay: &mut StatsOverlay, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
    let app = App::new("s", false);
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .expect("render");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
    }
    text
}

#[test]
fn the_overview_draws_a_hero_tabs_and_kpis() {
    let mut overlay = StatsOverlay::new(fixture());
    overlay.show();
    let text = render(&mut overlay, 120, 32);
    for expected in [
        "MEMNOTH",
        "/stats",
        "Overview",
        "Activity",
        "Memory",
        "Sessions",
        "ACTIVE DAYS",
        "MCP CALLS",
        "TOP TOOLS",
        "kg_search",
        "esc",
    ] {
        assert!(
            text.contains(expected),
            "overview missing {expected:?}: {text}"
        );
    }
    // The hero is block numerals, not a plain number.
    assert!(text.contains("███"), "the hero did not draw: {text}");
}

#[test]
fn the_activity_tab_draws_a_heatmap_and_a_selected_day() {
    let mut overlay = StatsOverlay::new(fixture());
    overlay.show();
    overlay.tab = Tab::Activity;
    let text = render(&mut overlay, 120, 32);
    for expected in ["less", "more", "7-DAY PULSE", "messages"] {
        assert!(
            text.contains(expected),
            "activity missing {expected:?}: {text}"
        );
    }
    assert!(
        text.contains(&stats::full_day_label(overlay.today()).to_uppercase()),
        "the selected day was not named: {text}"
    );
}

#[test]
fn the_memory_tab_names_both_stores() {
    let mut overlay = StatsOverlay::new(fixture());
    overlay.show();
    overlay.tab = Tab::Memory;
    let text = render(&mut overlay, 120, 32);
    assert!(text.contains("TEMPORAL VAULT"), "{text}");
    assert!(text.contains("CODE GRAPH"), "{text}");
    assert!(text.contains("128"), "entities missing: {text}");
    assert!(text.contains("stale"), "freshness missing: {text}");
}

#[test]
fn the_mcp_tab_keeps_errors_and_tools_visible() {
    let mut overlay = StatsOverlay::new(fixture());
    overlay.show();
    overlay.tab = Tab::Mcp;
    let text = render(&mut overlay, 120, 32);
    for expected in [
        "CALLS",
        "SUCCESS",
        "2 errors",
        "kg_search",
        "BY CALLING AGENT",
        "claude-code",
    ] {
        assert!(text.contains(expected), "mcp missing {expected:?}: {text}");
    }
}

#[test]
fn the_sessions_tab_lists_a_conversation() {
    let mut overlay = StatsOverlay::new(fixture());
    overlay.show();
    overlay.tab = Tab::Sessions;
    let text = render(&mut overlay, 120, 32);
    assert!(text.contains("RECENT CONVERSATIONS"), "{text}");
    assert!(text.contains("fix the login redirect"), "{text}");
}

#[test]
fn number_and_tab_keys_move_between_the_five_pages() {
    let mut overlay = StatsOverlay::new(fixture());
    let mut app = App::new("s", false);
    assert_eq!(overlay.tab, Tab::Overview);
    overlay.handle_key(KeyEvent::from(KeyCode::Char('3')), &mut app);
    assert_eq!(overlay.tab, Tab::Memory);
    overlay.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
    assert_eq!(overlay.tab, Tab::Mcp);
    overlay.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
    assert_eq!(overlay.tab, Tab::Memory);
    overlay.handle_key(KeyEvent::from(KeyCode::Char('5')), &mut app);
    assert_eq!(overlay.tab, Tab::Sessions);
    let action = overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
    assert_eq!(action, OverlayAction::Close);
}

#[test]
fn arrows_walk_days_and_never_leave_the_window() {
    let mut overlay = StatsOverlay::new(fixture());
    let mut app = App::new("s", false);
    overlay.tab = Tab::Activity;
    let today = overlay.today();
    overlay.handle_key(KeyEvent::from(KeyCode::Left), &mut app);
    assert_eq!(overlay.cursor, today - 1);
    overlay.handle_key(KeyEvent::from(KeyCode::Up), &mut app);
    assert_eq!(overlay.cursor, today - 8);
    for _ in 0..200 {
        overlay.handle_key(KeyEvent::from(KeyCode::Right), &mut app);
    }
    assert_eq!(overlay.cursor, today, "the cursor cannot enter the future");
    for _ in 0..400 {
        overlay.handle_key(KeyEvent::from(KeyCode::Left), &mut app);
    }
    assert!(
        overlay.cursor >= today - (52 * 7 - 1),
        "the cursor left the 52-week window"
    );
}

#[test]
fn the_range_key_cycles_and_resets_the_cursor() {
    let mut overlay = StatsOverlay::new(fixture());
    let mut app = App::new("s", false);
    assert_eq!(overlay.weeks, 52);
    overlay.handle_key(KeyEvent::from(KeyCode::Char('w')), &mut app);
    assert_eq!(overlay.weeks, 12);
    overlay.handle_key(KeyEvent::from(KeyCode::Char('w')), &mut app);
    assert_eq!(overlay.weeks, 26);
    overlay.handle_key(KeyEvent::from(KeyCode::Char('w')), &mut app);
    assert_eq!(overlay.weeks, 52);
}

#[test]
fn an_empty_page_still_opens_and_says_so() {
    let mut overlay = StatsOverlay::new(Snapshot::default());
    overlay.show();
    let text = render(&mut overlay, 100, 28);
    assert!(
        text.contains("N O T H I N G   M E A S U R E D   Y E T"),
        "{text}"
    );
    assert!(
        overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut App::new("s", false))
            == OverlayAction::Close
    );
}

#[test]
fn compact_numbers_use_one_decimal_and_a_suffix() {
    assert_eq!(compact(999), "999");
    assert_eq!(compact(1_500), "1.5k");
    assert_eq!(compact(2_400_000), "2.4m");
}

#[test]
fn the_hero_keeps_five_rows_for_any_count() {
    for value in [0, 7, 1_234, 9_999_999] {
        assert_eq!(big_count(value).len(), 5);
    }
    assert!(big_count(9_999_999)[0].contains('M') || big_count(9_999_999)[0].contains("██"));
}

#[test]
fn a_sparkline_keeps_one_glyph_per_bucket() {
    let spark = sparkline(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9], Color::Green);
    assert_eq!(spark.content.chars().count(), 10);
}
