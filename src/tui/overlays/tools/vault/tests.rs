use super::*;

fn entry(name: &str) -> VaultEntry {
    VaultEntry {
        id: 1,
        kind: "concept".into(),
        name: name.into(),
        summary: String::new(),
        valid_from: 0,
        valid_to: None,
        supersedes: None,
        superseded_by: None,
        beliefs: Vec::new(),
    }
}

fn rendered(overlay: &mut VaultOverlay) -> String {
    let backend = ratatui::backend::TestBackend::new(110, 26);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let app = App::new("s", false);
    terminal
        .draw(|frame| {
            let area = frame.area();
            overlay.render(frame, area, &app);
        })
        .unwrap();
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

/// D13: below the pane floor the vault draws a resize note, not a
/// blank bordered box.
#[test]
fn below_the_floor_the_vault_draws_a_resize_note() {
    let mut overlay = VaultOverlay::new();
    overlay.show();
    let app = App::new("s", false);
    let backend = ratatui::backend::TestBackend::new(20, 6);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("resize"), "{text}");
}

#[test]
fn search_narrows_the_rail_and_escape_closes() {
    let mut overlay = VaultOverlay::new();
    let mut app = App::new("s", false);
    overlay.show();
    overlay.listing = crate::vault::VaultListing {
        entities: 2,
        total_beliefs: 1,
        superseded: 0,
        entries: vec![
            crate::vault::VaultEntry {
                beliefs: vec![crate::vault::VaultBelief {
                    id: 9,
                    kind: "fact".into(),
                    content: "builds go to the D cache".into(),
                    confidence: Some(0.7),
                    valid_from: 0,
                    valid_to: None,
                }],
                ..entry("alpha")
            },
            VaultEntry {
                id: 2,
                kind: "file".into(),
                ..entry("beta")
            },
        ],
    };
    assert_eq!(overlay.visible_entities().len(), 2);

    for ch in "beta".chars() {
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &mut app,
        );
    }
    // Typing outside the search box is movement, not text; `/` owns text.
    assert_eq!(overlay.query, "");

    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        &mut app,
    );
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
        &mut app,
    );
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &mut app,
    );
    overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
    assert_eq!(overlay.query, "be");
    let narrowed = overlay.visible_entities();
    assert_eq!(narrowed.len(), 1);
    assert_eq!(narrowed[0].name, "beta");

    let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(matches!(action, OverlayAction::Close));
}

#[test]
fn a_closed_belief_is_counted_but_not_drawn() {
    let mut overlay = VaultOverlay::new();
    overlay.loaded = true;
    overlay.visible = true;
    overlay.listing = crate::vault::VaultListing {
        entities: 1,
        total_beliefs: 2,
        superseded: 1,
        entries: vec![crate::vault::VaultEntry {
            beliefs: vec![
                crate::vault::VaultBelief {
                    id: 1,
                    kind: "fact".into(),
                    content: "the current belief".into(),
                    confidence: None,
                    valid_from: 0,
                    valid_to: None,
                },
                crate::vault::VaultBelief {
                    id: 2,
                    kind: "fact".into(),
                    content: "the withdrawn belief".into(),
                    confidence: Some(0.4),
                    valid_from: 0,
                    valid_to: Some(10),
                },
            ],
            ..entry("alpha")
        }],
    };
    let text = rendered(&mut overlay);
    assert!(text.contains("the current belief"), "{text}");
    assert!(
        !text.contains("the withdrawn belief"),
        "history stays behind an explicit act: {text}"
    );
    assert!(
        text.contains("1 closed"),
        "the count is the header's job: {text}"
    );
}

#[test]
fn correct_and_retract_hand_a_line_to_the_composer() {
    let mut overlay = VaultOverlay::new();
    overlay.loaded = true;
    overlay.visible = true;
    overlay.listing = VaultListing {
        entities: 1,
        total_beliefs: 0,
        superseded: 0,
        entries: vec![entry("alpha")],
    };
    let mut app = App::new("s", false);

    let action = overlay.handle_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &mut app,
    );
    assert!(matches!(action, OverlayAction::Close), "correct closes");
    assert_eq!(
        overlay.take_prompt().as_deref(),
        Some("/vault correct alpha --summary "),
        "the surface never writes: it writes a line for the composer"
    );
    assert_eq!(overlay.take_prompt(), None, "a prompt is handed over once");

    let action = overlay.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &mut app,
    );
    assert!(matches!(action, OverlayAction::Close), "retract closes");
    assert_eq!(
        overlay.take_prompt().as_deref(),
        Some("/vault forget alpha --reason "),
        "retraction starts as a dry run; --apply is the receipt's line"
    );
}

#[test]
fn a_chain_names_the_replacement_in_both_directions() {
    let mut overlay = VaultOverlay::new();
    overlay.loaded = true;
    overlay.visible = true;
    overlay.chain = Some(Chain {
        subject: "alpha".into(),
        versions: vec![
            VaultEntry {
                id: 1,
                valid_to: Some(10),
                superseded_by: Some(2),
                beliefs: vec![crate::vault::VaultBelief {
                    id: 4,
                    kind: "fact".into(),
                    content: "the old belief".into(),
                    confidence: None,
                    valid_from: 0,
                    valid_to: None,
                }],
                ..entry("alpha")
            },
            VaultEntry {
                id: 2,
                supersedes: Some(1),
                summary: "the corrected belief".into(),
                ..entry("alpha")
            },
        ],
    });
    let text = rendered(&mut overlay);
    assert!(text.contains("vault · chain · alpha"), "{text}");
    assert!(text.contains("superseded by #2"), "{text}");
    assert!(text.contains("supersedes #1"), "{text}");
    assert!(
        text.contains("the old belief"),
        "the chain is where history is allowed: {text}"
    );

    let mut app = App::new("s", false);
    let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(
        matches!(action, OverlayAction::None),
        "esc backs out of the chain before it closes the surface"
    );
    assert!(overlay.chain.is_none());
    let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(matches!(action, OverlayAction::Close));
}
