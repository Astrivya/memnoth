use super::*;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Two conversations, the second written after the first so its mtime is
/// later. The gap is a few milliseconds: every filesystem this ships on
/// timestamps finer than that.
fn two_sessions(dir: &std::path::Path) -> SessionStore {
    let store = SessionStore::new(dir);
    let mut first = store.create("older").unwrap();
    store
        .record(&mut first, "the older question", "an answer")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut second = store.create("newer").unwrap();
    store
        .record(&mut second, "the newer question", "another answer")
        .unwrap();
    store
}

#[test]
fn rows_are_newest_activity_first_and_carry_the_first_prompt_as_a_title() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_sessions(dir.path());
    let mut overlay = SessionsOverlay::new();
    overlay.read(&store, "newer");

    assert_eq!(overlay.rows.len(), 2);
    assert_eq!(overlay.rows[0].name, "newer", "most recent activity leads");
    assert_eq!(overlay.rows[0].title, "the newer question");
    assert_eq!(overlay.rows[1].title, "the older question");
    assert!(overlay.rows[0].is_current);
    assert!(!overlay.rows[1].is_current);
}

#[test]
fn filtering_by_a_subsequence_keeps_matching_rows_and_the_selection_in_range() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_sessions(dir.path());
    let mut overlay = SessionsOverlay::new();
    overlay.read(&store, "newer");
    overlay.selected = 1;

    // Subsequence, not prefix: `oqn` is inside "the older question".
    overlay.filter = "oqn".to_string();
    overlay.rebuild();
    assert_eq!(overlay.shown.len(), 1);
    assert_eq!(
        overlay.current().map(|row| row.name.as_str()),
        Some("older")
    );
    assert_eq!(overlay.selected, 0, "the cursor cannot point past the end");

    overlay.filter = "zzz".to_string();
    overlay.rebuild();
    assert!(overlay.shown.is_empty());
    assert_eq!(overlay.selected, 0);
}

#[test]
fn delete_takes_two_presses_and_never_deletes_the_open_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_sessions(dir.path());
    let mut overlay = SessionsOverlay::new();
    overlay.visible = true;
    overlay.store = Some(store.clone());
    overlay.read(&store, "newer");
    let mut app = App::new("newer", false);

    // The open conversation is refused even by a second press: its file is
    // the one the next answer rewrites.
    let open_path = store.path("newer").unwrap();
    overlay.handle_key(key(KeyCode::Char('d')), &mut app);
    overlay.handle_key(key(KeyCode::Char('d')), &mut app);
    assert!(open_path.exists(), "the recorded conversation stays");
    assert!(
        overlay
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("being recorded")
    );

    // The other row takes two presses: the first only arms.
    overlay.selected = 1;
    overlay.clamp();
    let doomed = overlay.current().unwrap().name.clone();
    let path = store.path(&doomed).unwrap();
    overlay.handle_key(key(KeyCode::Char('d')), &mut app);
    assert!(path.exists(), "one press must not delete anything");
    assert_eq!(overlay.confirm_delete.as_deref(), Some(doomed.as_str()));

    overlay.handle_key(key(KeyCode::Char('d')), &mut app);
    assert!(!path.exists(), "the second press is the one that deletes");
    assert!(overlay.confirm_delete.is_none());
}

/// Draw the overlay the way the screen does and read the frame back.
fn draw(overlay: &mut SessionsOverlay, width: u16, height: u16) -> String {
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    let app = App::new("newer", false);
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .expect("draw must not fail");
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn rename_shows_an_editable_field_with_the_current_name() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_sessions(dir.path());
    let mut overlay = SessionsOverlay::new();
    overlay.visible = true;
    overlay.store = Some(store.clone());
    overlay.read(&store, "newer");
    overlay.load_preview();

    overlay.handle_key(key(KeyCode::Char('r')), &mut App::new("newer", false));
    assert_eq!(overlay.renaming.as_deref(), Some("newer"));
    let text = draw(&mut overlay, 80, 24);
    assert!(text.contains("rename"), "{text}");
    assert!(
        text.contains("newer"),
        "the field holds the current name: {text}"
    );
    assert!(
        text.contains('▌'),
        "the field shows a cursor where the next character lands: {text}"
    );
}

#[test]
fn a_narrow_frame_puts_the_preview_under_the_list_with_its_context() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_sessions(dir.path());
    let mut overlay = SessionsOverlay::new();
    overlay.visible = true;
    overlay.store = Some(store.clone());
    overlay.read(&store, "newer");
    overlay.load_preview();

    let text = draw(&mut overlay, 80, 30);
    let mut lines = text.lines();
    let top = lines.by_ref().take(15).collect::<Vec<_>>().join("\n");
    let bottom = lines.collect::<Vec<_>>().join("\n");

    assert!(top.contains("the newer question"), "{top}");
    assert!(
        !top.contains("preview"),
        "a narrow frame must not spend a column on the preview: {top}"
    );
    assert!(bottom.contains("preview"), "{bottom}");
    assert!(bottom.contains("messages"), "{bottom}");
    assert!(bottom.contains("opened"), "{bottom}");
    assert!(bottom.contains("another answer"), "{bottom}");
}

#[test]
fn a_wide_frame_keeps_the_preview_beside_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_sessions(dir.path());
    let mut overlay = SessionsOverlay::new();
    overlay.visible = true;
    overlay.store = Some(store.clone());
    overlay.read(&store, "newer");
    overlay.load_preview();

    let text = draw(&mut overlay, 120, 30);
    assert!(
        text.lines()
            .any(|line| line.contains("preview") && line.contains("the newer question")),
        "the list and the preview share a row in a wide frame: {text}"
    );
}

#[test]
fn a_fuzzy_query_matches_characters_in_order_only() {
    assert!(fuzzy("fix the login guard", "lg"));
    assert!(fuzzy("fix the login guard", ""));
    assert!(!fuzzy("fix the login guard", "gl"));
    assert!(!fuzzy("", "a"));
}

#[test]
fn selection_stays_visible_without_colour() {
    let plain = selection(Tokens::for_palette(crate::tui::theme::Palette::NoColor));
    assert_eq!(plain.fg, None);
    assert_eq!(plain.bg, None);
    assert!(
        plain.add_modifier.contains(Modifier::REVERSED),
        "the cursor must be marked by reverse video when colour is gone"
    );

    let themed_tokens = Tokens::for_palette(crate::tui::theme::Palette::Dark);
    let themed = selection(themed_tokens);
    // Ink-only: accent foreground + bold, never a selected_bg band.
    assert_eq!(
        themed.fg,
        Some(themed_tokens.accent),
        "selection is accent ink, not near-black selected_fg"
    );
    assert_eq!(themed.bg, None, "a selected row must have no fill");
    assert!(
        themed.add_modifier.contains(Modifier::BOLD),
        "bold carries the selection in ink"
    );
}

#[test]
fn speaker_labels_are_text_and_survive_no_color() {
    let plain = Tokens::for_palette(crate::tui::theme::Palette::NoColor);
    for role in ["you", "memnoth", "tool", "system"] {
        assert_eq!(
            role_color(role, plain),
            Color::Reset,
            "{role} has no colour"
        );
    }
    let t = Tokens::for_palette(crate::tui::theme::Palette::Dark);
    assert_eq!(role_color("you", t), t.text);
    assert_eq!(role_color("memnoth", t), t.text);
    assert_eq!(role_color("tool", t), t.muted);
    assert_eq!(role_color("system", t), t.muted);
}

/// The rows carry their meaning in words — `current`, message counts and
/// ages — so a NO_COLOR reader is not asked to decode a colour to choose a
/// conversation.
#[test]
fn the_row_tail_states_its_facts_in_words() {
    let current = SessionEntry {
        name: "n".into(),
        title: "t".into(),
        model: "m".into(),
        messages: 3,
        age: "2h ago".into(),
        is_current: true,
    };
    assert_eq!(current.tail(), "current · 3 msgs");
    let recent = SessionEntry {
        is_current: false,
        ..current
    };
    assert!(recent.tail().contains("3 msgs"));
    assert!(recent.tail().contains("2h ago"));
}
