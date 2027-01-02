use super::*;

fn overlay() -> PermissionsOverlay {
    let mut overlay = PermissionsOverlay::new();
    overlay.show();
    // `reload` reads `provider::tool_descriptions` only; no context is
    // needed for the list itself, only for the denials.
    overlay.reload();
    overlay
}

#[test]
fn the_rows_are_the_tools_the_agent_actually_has() {
    let overlay = overlay();
    let names: Vec<&str> = overlay.rows.iter().map(|row| row.name).collect();

    // The real set, from `provider::tool_names()`.
    for real in crate::provider::tool_names() {
        assert!(names.contains(&real), "{real} is missing from the screen");
    }
    // The fiction this screen used to show, by name.
    for invented in ["vault_read", "shell_exec", "network_request", "file_write"] {
        assert!(
            !names.contains(&invented),
            "{invented} does not exist and must not be listed"
        );
    }
}

#[test]
fn the_writes_are_marked_asks_first_and_reads_are_not() {
    let overlay = overlay();
    for row in &overlay.rows {
        assert_eq!(
            row.asks_first,
            crate::provider::requires_approval(row.name),
            "{} disagrees with the gate",
            row.name
        );
    }
    let edit = overlay
        .rows
        .iter()
        .find(|row| row.name == "edit_file")
        .expect("edit_file is a tool");
    assert!(edit.asks_first);
    assert_eq!(edit.state(), "asks first");
}

#[test]
fn a_denial_is_written_to_the_config_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let mut app = App::new("s", false);
    app.config_path = config_path.clone();

    let mut overlay = overlay();
    overlay.path = Some(config_path.clone());
    let index = overlay
        .rows
        .iter()
        .position(|row| row.name == "edit_file")
        .expect("edit_file");
    overlay.selected = index;

    overlay.toggle(&mut app);
    assert!(overlay.rows[index].denied, "the row has to follow the file");
    let saved = crate::context::Config::load(&config_path).expect("config parses");
    assert_eq!(
        saved.tools.as_ref().map(|tools| tools.denied.clone()),
        Some(vec!["edit_file".to_string()])
    );
    assert!(
        overlay.note.as_deref().unwrap_or("").contains("denied"),
        "the screen says what it did: {:?}",
        overlay.note
    );

    // And back off again: the empty list is removed, not written as `[]`.
    overlay.toggle(&mut app);
    assert!(!overlay.rows[index].denied);
    let saved = crate::context::Config::load(&config_path).expect("config parses");
    assert!(saved.tools.is_none(), "an empty denial list is the default");
}

#[test]
fn the_detail_line_says_which_decision_belongs_to_whom() {
    let overlay = overlay();
    let text = overlay.detail_text();
    assert!(!text.is_empty());
    assert!(
        text.contains("asks") || text.contains("refused") || text.contains("may call"),
        "{text}"
    );
}

#[test]
fn a_small_window_shrinks_the_screen_instead_of_stopping_the_program() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let app = App::new("t", false);
    // The session asks for at least 40x10, so those are the smallest sizes.
    for (width, height) in [(40, 10), (40, 24), (45, 11), (80, 10), (110, 36)] {
        let mut overlay = overlay();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .expect("draw must not fail");
        let drawn: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            drawn.contains("permissions"),
            "nothing was drawn in a {width}x{height} window"
        );
    }
}
