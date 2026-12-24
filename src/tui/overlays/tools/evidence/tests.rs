use super::*;

#[test]
fn the_five_pages_and_all_keys_are_offered() {
    let overlay = EvidenceOverlay::with_subject("rate_limit");
    assert_eq!(overlay.kind(), OverlayKind::Evidence);
    let help: Vec<&str> = overlay.help_text().iter().map(|(key, _)| *key).collect();
    for key in ["tab / ]", "[", "↑ / ↓", "v", "l", "c", "i", "esc"] {
        assert!(help.contains(&key), "missing key {key}");
    }
    assert_eq!(PAGE_IDS.len(), 5);
}

#[test]
fn page_navigation_wraps_and_resets_selection() {
    let mut overlay = EvidenceOverlay::with_subject("x");
    overlay.selected = 4;
    overlay.previous_page();
    assert_eq!(overlay.page, 4);
    assert_eq!(overlay.selected, 0);
    overlay.next_page();
    assert_eq!(overlay.page, 0);
    overlay.set_page(99);
    assert_eq!(overlay.page, 4);
}

#[test]
fn esc_closes_and_jump_keys_choose_a_page() {
    let mut overlay = EvidenceOverlay::with_subject("x");
    overlay.show();
    assert!(overlay.is_visible());
    for (key, page) in [('l', 1), ('c', 3), ('i', 4)] {
        let action = overlay.handle_key(
            KeyEvent::from(KeyCode::Char(key)),
            &mut App::new("s", false),
        );
        assert_eq!(action, OverlayAction::None);
        assert_eq!(overlay.page, page, "key {key}");
    }
    let action = overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut App::new("s", false));
    assert_eq!(action, OverlayAction::Close);
    overlay.hide();
    assert!(!overlay.is_visible());
}

fn rendered_text(overlay: &mut EvidenceOverlay) -> String {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).expect("test terminal");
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
fn bare_evidence_opens_empty_and_names_the_missing_subject() {
    // The parser hands the empty subject through instead of refusing
    // the line, so the surface itself can say what it needs.
    let parsed = crate::tui::app::parse_line("/evidence");
    assert!(
        matches!(parsed, crate::tui::app::Parsed::Run(crate::cli::Verb::Evidence(args)) if args.subject.is_empty()),
        "bare /evidence must reach the evidence verb with an empty subject"
    );
    let mut overlay = EvidenceOverlay::new();
    overlay.show();
    let text = rendered_text(&mut overlay);
    assert!(text.contains("name a subject"), "{text}");
    assert!(text.contains("esc close"), "{text}");
}

#[test]
fn turn_detail_renders_under_the_state_line() {
    let mut overlay = EvidenceOverlay::with_subject("fix the footer").with_turn_detail(Some(
        "46s · 14 tok/s · 4 tools · 16.6k tokens · +1 belief".into(),
    ));
    overlay.document = Some(serde_json::json!({
        "pages": [{
            "id": "belief", "state": "measured", "state_reason": "one fact",
            "rows": []
        }]
    }));
    let text = rendered_text(&mut overlay);
    assert!(text.contains("14 tok/s"), "{text}");
    assert!(text.contains("+1 belief"), "{text}");
}

#[test]
fn detail_mode_shows_each_rows_source_span() {
    let mut overlay = EvidenceOverlay::with_subject("rate_limit");
    overlay.document = Some(serde_json::json!({
        "pages": [{
            "id": "belief", "state": "measured", "state_reason": "one fact",
            "rows": [{"label": "claim about limits", "state": "measured", "source": "vault.asof"}]
        }]
    }));
    overlay.show_reason = true;
    let text = rendered_text(&mut overlay);
    assert!(
        text.contains("claim about limits · via vault.asof"),
        "detail mode must name the source span: {text}"
    );
    overlay.show_reason = false;
    let text = rendered_text(&mut overlay);
    assert!(
        !text.contains("via vault.asof"),
        "the source span is detail, not the default row: {text}"
    );
}

#[test]
fn renders_eighty_by_twentyfour_with_no_document() {
    let mut overlay = EvidenceOverlay::with_subject("rate_limit");
    overlay.show();
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).expect("test terminal");
    let app = App::new("s", false);
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .expect("render");
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer.area, Rect::new(0, 0, 80, 24));
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
    }
    assert!(text.contains("Evidence"));
    assert!(text.contains("not_recorded"));
    assert!(
        text.contains("esc close"),
        "key hint was clipped off 80 columns"
    );
}
