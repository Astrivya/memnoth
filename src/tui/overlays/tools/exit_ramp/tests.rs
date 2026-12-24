use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn draw(overlay: &mut ExitRampOverlay) -> String {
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
fn the_picker_imports_an_export_without_leaking_secret_values() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("export.json"),
        r#"{"items":[{"id":"n1","kind":"symbol"},{"id":"n2","api_key":"sk-do-not-display"}]}"#,
    )
    .unwrap();
    let mut overlay = ExitRampOverlay::new();
    overlay.root = dir.path().to_path_buf();
    overlay.read_files("");
    let index = overlay
        .files
        .iter()
        .position(|path| path.ends_with("export.json"))
        .expect("export.json should be listed");
    overlay.selected = index;

    overlay.import_selected();
    let report = overlay.report.as_ref().expect("an import receipt");
    assert_eq!(report["counts"]["imported"], 1);
    assert_eq!(report["counts"]["quarantined"], 1);
    let text = draw(&mut overlay);
    assert!(text.contains("n1"), "{text}");
    assert!(text.contains("secret fields: api_key"), "{text}");
    assert!(
        !text.contains("sk-do-not-display"),
        "secret value leaked to the frame: {text}"
    );
    assert!(text.contains("esc close"), "{text}");
}

#[test]
fn a_missing_export_is_a_note_and_esc_still_closes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.json");
    let mut overlay = ExitRampOverlay::with_request(Some(path.clone()));
    overlay.show();
    overlay.import_path(path);
    assert!(overlay.report.is_none());
    let note = overlay.note.as_deref().unwrap_or("");
    assert!(
        note.contains("could not read the code-index export"),
        "{note}"
    );
    let mut app = App::new("s", false);
    assert_eq!(
        overlay.handle_key(key(KeyCode::Esc), &mut app),
        OverlayAction::Close
    );
}

#[test]
fn typing_filters_and_b_returns_to_the_picker_from_a_receipt() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("alpha.json"), r#"[{"id":"a1"}]"#).unwrap();
    std::fs::write(dir.path().join("beta.json"), r#"[{"id":"b1"}]"#).unwrap();
    let mut overlay = ExitRampOverlay::new();
    overlay.visible = true;
    overlay.root = dir.path().to_path_buf();
    overlay.read_files("");
    let mut app = App::new("s", false);
    for ch in "beta".chars() {
        overlay.handle_key(key(KeyCode::Char(ch)), &mut app);
    }
    assert_eq!(overlay.filter, "beta");
    assert_eq!(overlay.files, vec![PathBuf::from("beta.json")]);
    overlay.handle_key(key(KeyCode::Enter), &mut app);
    assert!(overlay.report.is_some());
    assert_eq!(
        overlay.handle_key(key(KeyCode::Char('b')), &mut app),
        OverlayAction::None
    );
    assert!(overlay.report.is_none());
    assert!(overlay.filter.is_empty());
    assert_eq!(overlay.files.len(), 2);
}
