use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn draw(overlay: &mut ContextVerifyOverlay) -> String {
    overlay.visible = true;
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
        text.push('\n');
    }
    text
}

#[test]
fn bare_screen_lists_sessions_and_enter_verifies_the_selected_one() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("empty.jsonl"), "").unwrap();
    let store = SessionStore::new(dir.path());
    let mut overlay = ContextVerifyOverlay::new();
    overlay.read_sessions(&store);
    assert_eq!(overlay.rows.len(), 1);
    assert!(overlay.rows[0].path.ends_with("empty.jsonl"));

    let text = draw(&mut overlay);
    assert!(text.contains("empty"), "{text}");
    assert!(text.contains("enter verify"), "{text}");

    overlay.handle_key(key(KeyCode::Enter), &mut App::new("s", false));
    let report = overlay
        .report
        .as_ref()
        .expect("an empty session still yields a report");
    assert_eq!(report["verdict"], "unreconstructable:turn-not-recorded");
    let text = draw(&mut overlay);
    assert!(text.contains("no settled turn"), "{text}");
    assert!(text.contains("esc close"), "{text}");
}

#[test]
fn a_missing_session_is_a_note_not_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gone.jsonl");
    let mut overlay = ContextVerifyOverlay::with_request(Some(path.clone()), None);
    overlay.show();
    overlay.verify(path, None);
    assert!(overlay.report.is_none());
    let note = overlay.note.as_deref().unwrap_or("");
    assert!(note.contains("cannot read session"), "{note}");
}

#[test]
fn b_returns_to_the_picker_after_a_report_and_esc_closes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.jsonl");
    std::fs::write(&path, "").unwrap();
    let mut overlay = ContextVerifyOverlay::with_request(Some(path.clone()), None);
    overlay.show();
    overlay.verify(path, None);
    assert!(overlay.report.is_some());
    let mut app = App::new("s", false);
    assert_eq!(
        overlay.handle_key(key(KeyCode::Char('b')), &mut app),
        OverlayAction::None
    );
    assert!(overlay.report.is_none());
    assert_eq!(
        overlay.handle_key(key(KeyCode::Esc), &mut app),
        OverlayAction::Close
    );
}
