use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;

use crate::vault::{VaultBelief, VaultEntry};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn fixture() -> MemoryOverlay {
    let mut overlay = MemoryOverlay::new();
    overlay.visible = true;
    overlay.rows = vec![
        MemoryRow {
            subject: "alpha".into(),
            claim: "builds go to the D cache".into(),
            kind: "fact".into(),
            valid_from: 200,
            contradicted: false,
        },
        MemoryRow {
            subject: "beta".into(),
            claim: "the cache is shared".into(),
            kind: "inference".into(),
            valid_from: 100,
            contradicted: true,
        },
    ];
    overlay
}

fn listing() -> VaultListing {
    VaultListing {
        entities: 2,
        total_beliefs: 3,
        superseded: 1,
        entries: vec![
            VaultEntry {
                id: 1,
                kind: "concept".into(),
                name: "alpha".into(),
                summary: String::new(),
                valid_from: 0,
                valid_to: None,
                supersedes: None,
                superseded_by: None,
                beliefs: vec![
                    VaultBelief {
                        id: 11,
                        kind: "fact".into(),
                        content: "builds go to the D cache".into(),
                        confidence: Some(0.9),
                        valid_from: 200,
                        valid_to: None,
                    },
                    VaultBelief {
                        id: 12,
                        kind: "fact".into(),
                        content: "the withdrawn claim".into(),
                        confidence: None,
                        valid_from: 300,
                        valid_to: Some(400),
                    },
                ],
            },
            VaultEntry {
                id: 2,
                kind: "concept".into(),
                name: "beta".into(),
                summary: String::new(),
                valid_from: 0,
                valid_to: None,
                supersedes: None,
                superseded_by: None,
                beliefs: vec![VaultBelief {
                    id: 21,
                    kind: "inference".into(),
                    content: "the cache is shared".into(),
                    confidence: None,
                    valid_from: 100,
                    valid_to: None,
                }],
            },
        ],
    }
}

fn render(overlay: &mut MemoryOverlay) -> String {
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
fn flattening_keeps_only_current_beliefs_newest_first() {
    let contradicted: HashSet<String> = ["beta".to_string()].into_iter().collect();
    let rows = MemoryOverlay::rows_from_listing(&listing(), &contradicted);
    assert_eq!(rows.len(), 2, "the closed belief is history, not a row");
    assert_eq!(rows[0].subject, "alpha", "newest (200) before older (100)");
    assert_eq!(
        rows[0].text(),
        "builds go to the D cache · via fact · alpha"
    );
    assert_eq!(rows[1].subject, "beta");
    assert!(rows[1].contradicted);
    assert!(
        rows[1].text().contains("contradicted"),
        "the flag is a word in the row: {}",
        rows[1].text()
    );
}

#[test]
fn contradiction_subjects_read_previous_name_source_and_target() {
    let data = json!({
        "contradictions": [
            {"previous_name": "Gamma", "reason": "corrected"},
            {"source": "delta", "target": "epsilon", "kind": "depends-on"},
            {"kind": "relation"},
        ]
    });
    let subjects = MemoryOverlay::contradiction_subjects(&data);
    assert!(subjects.contains("gamma"), "{subjects:?}");
    assert!(subjects.contains("delta"), "{subjects:?}");
    assert!(subjects.contains("epsilon"), "{subjects:?}");
    assert_eq!(subjects.len(), 3, "a row with no name flags nobody");
}

#[test]
fn renders_eighty_by_twentyfour_with_rows_flag_and_keys() {
    let text = render(&mut fixture());
    assert!(text.contains("Memory"), "{text}");
    assert!(
        text.contains("builds go to the D cache · via fact · alpha"),
        "{text}"
    );
    assert!(
        text.contains("the cache is shared · via inference · beta · contradicted"),
        "{text}"
    );
    assert!(text.contains("enter evidence"), "key hint clipped: {text}");
    assert!(text.contains("esc close"), "key hint clipped: {text}");
}

#[test]
fn enter_drafts_the_evidence_line_and_f_drafts_forget() {
    let mut overlay = fixture();
    let mut app = App::new("s", false);
    assert_eq!(
        overlay.handle_key(key(KeyCode::Enter), &mut app),
        OverlayAction::Close
    );
    assert_eq!(
        overlay.take_prompt().as_deref(),
        Some("/evidence alpha"),
        "enter drafts the selected row's subject, for the composer to hold"
    );
    assert_eq!(overlay.take_prompt(), None, "a prompt is handed over once");

    overlay.handle_key(key(KeyCode::Down), &mut app);
    assert_eq!(
        overlay.handle_key(key(KeyCode::Char('f')), &mut app),
        OverlayAction::Close
    );
    assert_eq!(
        overlay.take_prompt().as_deref(),
        Some("/vault forget beta --reason "),
        "f drafts the dry-run forget line for the moved-to row"
    );
}

#[test]
fn the_empty_state_names_the_vault_path() {
    let mut overlay = MemoryOverlay::new();
    overlay.visible = true;
    let empty = VaultListing {
        entities: 0,
        total_beliefs: 0,
        superseded: 0,
        entries: Vec::new(),
    };
    overlay.set_listing(
        &empty,
        &HashSet::new(),
        Path::new(r"C:\vaults\ws\memnoth.db"),
    );
    assert!(overlay.rows.is_empty());
    let text = render(&mut overlay);
    assert!(
        text.contains(r"C:\vaults\ws\memnoth.db"),
        "an empty vault names where it was read from, never fake rows: {text}"
    );
}

#[test]
fn no_context_is_an_honest_note_and_navigation_never_panics() {
    let mut overlay = MemoryOverlay::new();
    overlay.show();
    overlay.on_open(&mut App::new("s", false));
    assert!(overlay.rows.is_empty());
    assert!(
        overlay
            .status
            .as_deref()
            .unwrap_or("")
            .contains("no vault in this process"),
        "{:?}",
        overlay.status
    );
    let mut app = App::new("s", false);
    for code in [
        KeyCode::Down,
        KeyCode::Up,
        KeyCode::PageDown,
        KeyCode::PageUp,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::Enter,
    ] {
        let _ = overlay.handle_key(key(code), &mut app);
    }
    assert_eq!(overlay.take_prompt(), None, "no row, no draft");
    assert_eq!(
        overlay.handle_key(key(KeyCode::Esc), &mut app),
        OverlayAction::Close
    );
    assert_eq!(
        overlay.handle_key(key(KeyCode::Char('q')), &mut app),
        OverlayAction::Close
    );
}

#[test]
fn kind_label_and_help_name_the_keys() {
    let overlay = fixture();
    assert_eq!(overlay.kind(), OverlayKind::Memory);
    let help: Vec<String> = overlay
        .help_text()
        .iter()
        .map(|(key, what)| format!("{key} {what}"))
        .collect();
    assert!(
        help.iter().any(|row| row.contains("/evidence <subject>")),
        "{help:?}"
    );
    assert!(
        help.iter().any(|row| row.contains("/vault forget")),
        "{help:?}"
    );
}
