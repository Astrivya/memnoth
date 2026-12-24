use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn digest() -> DreamsTab {
    let mut overlay = DreamsTab::with_input(Some(
            r#"{"drafts":[{"id":"dream/0002","content":"second thought","approved":true},{"id":"dream/0001","content":"first thought"}]}"#
                .to_string(),
        ));
    overlay.load();
    overlay
}

#[test]
fn supplied_drafts_list_pending_first_with_honest_counts() {
    let overlay = digest();
    assert_eq!(overlay.counts(), (1, 1));
    assert_eq!(overlay.rows[0].id, "dream/0001", "pending rows come first");
    let note = overlay.note.as_deref().unwrap_or("");
    assert!(note.contains("hidden from recall"), "{note}");
    assert!(note.contains("nothing is stored"), "{note}");
}

#[test]
fn enter_drafts_the_approve_command_once_and_closes() {
    let mut overlay = digest();
    let action = overlay.handle_key(key(KeyCode::Enter));
    assert_eq!(action, OverlayAction::Close);
    let draft = overlay.take_prompt().expect("enter drafts a line");
    assert!(draft.starts_with("/dreaming '"), "{draft}");
    assert!(draft.contains(r#""action":"approve""#), "{draft}");
    assert!(draft.contains(r#""id":"dream/0001""#), "{draft}");
    assert_eq!(overlay.take_prompt(), None, "a prompt is handed over once");
}

#[test]
fn an_approved_row_has_no_enter_to_give() {
    let mut overlay = digest();
    overlay.selected = 1;
    let action = overlay.handle_key(key(KeyCode::Enter));
    assert_eq!(action, OverlayAction::None);
    assert_eq!(overlay.take_prompt(), None);
    assert!(
        overlay
            .note
            .as_deref()
            .unwrap_or("")
            .contains("already approved"),
        "{:?}",
        overlay.note
    );
}

#[test]
fn the_core_receipt_shape_renders_too() {
    // `{"action": …}` is the terminal verb's own shape: the receipt it
    // returns is what this surface renders, drafts and all.
    let mut overlay = DreamsTab::with_input(Some(
            r#"{"action":"recall","drafts":[{"id":"dream/0001","content":"kept","approved":true},{"id":"dream/0002","content":"held"}]}"#
                .to_string(),
        ));
    overlay.load();
    assert_eq!(overlay.counts(), (0, 1));
    assert!(
        overlay.note.as_deref().unwrap_or("").contains("1 hidden"),
        "{:?}",
        overlay.note
    );
}

#[test]
fn bare_opening_is_a_usage_note_not_fake_rows() {
    let mut overlay = DreamsTab::new();
    overlay.load();
    assert!(overlay.rows.is_empty());
    assert!(
        overlay
            .note
            .as_deref()
            .unwrap_or("")
            .contains("no drafts supplied"),
        "{:?}",
        overlay.note
    );
    // Navigation on an empty list must not panic or move.
    for code in [KeyCode::Down, KeyCode::Up, KeyCode::PageDown, KeyCode::End] {
        assert_eq!(overlay.handle_key(key(code)), OverlayAction::None);
    }
    assert_eq!(overlay.selected, 0);
}

#[test]
fn renders_eighty_by_twentyfour_with_keys_visible() {
    let mut overlay = digest();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    terminal
        .draw(|frame| overlay.render_body(frame, frame.area()))
        .expect("render");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
    }
    assert!(text.contains("source: supplied drafts"), "{text}");
    assert!(text.contains("[pending] dream/0001"), "{text}");
    assert!(text.contains("esc close"), "key hint was clipped: {text}");
}
