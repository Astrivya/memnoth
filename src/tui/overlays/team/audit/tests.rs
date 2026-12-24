use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn no_context_is_a_named_note_not_a_verified_chain() {
    let mut overlay = AuditOverlay::new();
    overlay.show();
    overlay.on_open(&mut App::new("s", false));
    assert!(!overlay.broken);
    assert!(overlay.events.is_empty());
    assert!(
        overlay
            .status
            .as_deref()
            .unwrap_or("")
            .contains("no workspace context"),
        "{:?}",
        overlay.status
    );
}

#[test]
fn navigation_on_an_empty_trail_never_panics() {
    let mut overlay = AuditOverlay::new();
    overlay.show();
    let mut app = App::new("s", false);
    for code in [KeyCode::Down, KeyCode::Up, KeyCode::PageDown, KeyCode::End] {
        assert_eq!(overlay.handle_key(key(code), &mut app), OverlayAction::None);
    }
    assert_eq!(overlay.selected, 0);
    assert_eq!(
        overlay.handle_key(key(KeyCode::Esc), &mut app),
        OverlayAction::Close
    );
}

#[test]
fn renders_eighty_by_twentyfour_with_keys_visible() {
    let mut overlay = AuditOverlay::new();
    overlay.show();
    overlay.on_open(&mut App::new("s", false));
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
    assert!(text.contains("Audit Trail"), "{text}");
    assert!(text.contains("no workspace context"), "{text}");
    assert!(text.contains("esc close"), "key hint was clipped: {text}");
}
