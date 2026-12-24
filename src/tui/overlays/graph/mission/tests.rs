use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn supplied() -> MissionOverlay {
    let mut overlay = MissionOverlay::with_input(Some(
            r#"{"items":[{"id":"w1","state":"running","needs_human":true},{"id":"w2","state":"running"},{"id":"w3","state":"queued"}]}"#
                .to_string(),
        ));
    overlay.show();
    overlay.on_open(&mut App::new("s", false));
    overlay
}

#[test]
fn the_core_partition_draws_all_three_lanes_with_counts() {
    let overlay = supplied();
    let board = overlay.board.as_ref().expect("board");
    assert_eq!(board["counts"]["needs_you"], 1);
    assert_eq!(board["counts"]["running"], 1);
    assert_eq!(board["counts"]["queued"], 1);
    assert_eq!(board["counts"]["total"], 3);
    let lines = overlay.lines();
    // Headers are always present, needs-you first.
    let headers: Vec<&str> = lines
        .iter()
        .filter_map(|line| match line {
            BoardLine::Header { label, .. } => Some(label.as_str()),
            BoardLine::Item { .. } => None,
        })
        .collect();
    assert_eq!(headers, ["needs you", "running", "queued"]);
    // needs_human wins over the running state, per the core's rule.
    match &lines[1] {
        BoardLine::Item { id, state, .. } => {
            assert_eq!(id, "w1");
            assert_eq!(state, "running");
        }
        other => panic!("expected w1 under needs-you, got {other:?}"),
    }
}

#[test]
fn bare_mission_boards_the_live_roster_honestly() {
    // A fresh app has delegated nothing and started no job: the board
    // is three empty lanes and the note says the source and counts the
    // finished items it left off (zero here), rather than inventing work.
    let mut overlay = MissionOverlay::new();
    overlay.show();
    overlay.on_open(&mut App::new("s", false));
    let board = overlay.board.as_ref().expect("board");
    assert_eq!(board["counts"]["total"], 0);
    assert_eq!(overlay.item_count(), 0);
    assert!(
        overlay
            .note
            .as_deref()
            .unwrap_or("")
            .contains("live session roster"),
        "{:?}",
        overlay.note
    );
}

#[test]
fn refresh_reruns_and_navigation_clamps_at_the_ends() {
    let mut overlay = supplied();
    let app = App::new("s", false);
    assert_eq!(
        overlay.handle_key(key(KeyCode::Char('r')), &mut App::new("s", false)),
        OverlayAction::None
    );
    assert_eq!(overlay.item_count(), 3);
    let _ = app;
    for _ in 0..5 {
        overlay.handle_key(key(KeyCode::Down), &mut App::new("s", false));
    }
    assert_eq!(overlay.selected, 2);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        &mut App::new("s", false),
    );
    assert_eq!(overlay.selected, 0);
}

#[test]
fn renders_eighty_by_twentyfour_with_every_lane_visible() {
    let mut overlay = supplied();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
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
    assert!(text.contains("Mission Board"), "{text}");
    assert!(text.contains("needs you (1)"), "{text}");
    assert!(text.contains("running (1)"), "{text}");
    assert!(text.contains("queued (1)"), "{text}");
    assert!(text.contains("esc close"), "key hint was clipped: {text}");
}
