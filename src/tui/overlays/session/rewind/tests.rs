use super::*;

fn turn(index: usize, role: &'static str, text: &str) -> TurnEntry {
    TurnEntry {
        index,
        role,
        text: text.to_string(),
    }
}

#[test]
fn only_the_tabs_this_overlay_can_fill_exist() {
    let overlay = RewindOverlay::new();
    assert_eq!(
        overlay.tabs,
        vec![RewindTab::Sessions, RewindTab::Turns],
        "checkpoints and branches were invented by the old screen"
    );
}

#[test]
fn an_empty_session_list_is_words_not_an_empty_table() {
    let overlay = RewindOverlay::new();
    assert!(overlay.state_text().contains("no sessions on disk"));
}

/// The overlay opens on Sessions — the tab with rows a person can act on —
/// so a test about turns has to say which tab it is looking at.
fn on_turns(turns: Vec<TurnEntry>) -> RewindOverlay {
    let mut overlay = RewindOverlay::new();
    overlay.active_tab = overlay
        .tabs
        .iter()
        .position(|tab| *tab == RewindTab::Turns)
        .expect("a Turns tab exists");
    overlay.turns = turns;
    overlay.clamp();
    overlay
}

#[test]
fn turns_come_from_the_transcript_that_is_on_screen() {
    let mut overlay = on_turns(vec![
        turn(0, "you", "/help"),
        turn(1, "answer", "the commands are below"),
    ]);
    overlay.select(1);
    overlay.open_detail();
    assert!(overlay.detail_view);
    assert!(overlay.detail_content.contains("the commands are below"));
    assert!(overlay.detail_content.contains("answer"));
}

#[test]
fn selection_stops_at_the_last_row() {
    let mut overlay = on_turns(vec![turn(0, "you", "a"), turn(1, "you", "b")]);
    overlay.select(7);
    assert_eq!(overlay.selected, 1);
    overlay.select(0);
    assert_eq!(overlay.selected, 0);
}

#[test]
fn a_title_with_a_newline_still_draws_one_row() {
    assert_eq!(ellipsize("first line\nsecond", 40), "first line");
    assert_eq!(ellipsize("abcdef", 4), "abc…");
}

#[test]
fn selection_stays_visible_without_colour() {
    let plain = selection(Tokens::for_palette(crate::tui::theme::Palette::NoColor));
    assert_eq!(plain.fg, None);
    assert_eq!(plain.bg, None);
    assert!(
        plain.add_modifier.contains(Modifier::REVERSED),
        "reverse video is the only thing marking the row when colour is gone"
    );

    let t = Tokens::for_palette(crate::tui::theme::Palette::Dark);
    let themed = selection(t);
    // Ink-only: accent foreground + bold, never a selected_bg band.
    assert_eq!(
        themed.fg,
        Some(t.accent),
        "selection is accent ink, not near-black selected_fg"
    );
    assert_eq!(themed.bg, None, "a selected row must have no fill");
    assert!(
        themed.add_modifier.contains(Modifier::BOLD),
        "bold carries the selection in ink"
    );
}

#[test]
fn turn_roles_are_semantic_and_never_the_only_signal() {
    let plain = Tokens::for_palette(crate::tui::theme::Palette::NoColor);
    for role in ["you", "answer", "error", "tool", "tool done", "tool failed"] {
        assert_eq!(
            role_color(role, plain),
            Color::Reset,
            "{role} must have no colour under NO_COLOR"
        );
    }

    let t = Tokens::for_palette(crate::tui::theme::Palette::Dark);
    assert_eq!(role_color("error", t), t.error);
    assert_eq!(role_color("tool failed", t), t.error);
    assert_eq!(role_color("tool done", t), t.success);
    assert_eq!(role_color("you", t), t.text);
    assert_eq!(role_color("answer", t), t.text);
    assert_eq!(role_color("tool", t), t.muted);
}

fn draw(overlay: &mut RewindOverlay, width: u16, height: u16) -> String {
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    let app = App::new("s", false);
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

/// Failure and completion are written out, not encoded in a colour, so a
/// reader with every token Reset still knows what each turn was.
#[test]
fn turn_roles_are_written_out_in_the_rendered_frame() {
    let mut overlay = on_turns(vec![
        turn(0, "error", "the model refused"),
        turn(1, "tool failed", "exit code 1"),
        turn(2, "tool done", "ok"),
    ]);
    overlay.visible = true;
    let text = draw(&mut overlay, 90, 20);
    assert!(text.contains("[error]"), "{text}");
    assert!(text.contains("[tool failed]"), "{text}");
    assert!(text.contains("[tool done]"), "{text}");
    assert!(text.contains("the model refused"), "{text}");
}

#[test]
fn session_rows_keep_their_facts_in_words() {
    let mut overlay = RewindOverlay::new();
    overlay.visible = true;
    overlay.sessions.push(SessionEntry {
        name: "demo".into(),
        title: String::new(),
        model: String::new(),
        created: "2026-11-23 10:00 UTC".into(),
        message_count: 2,
        path: "/tmp/demo.json".into(),
        is_current: true,
    });
    overlay.clamp();
    let text = draw(&mut overlay, 90, 20);
    assert!(text.contains("demo"), "{text}");
    assert!(text.contains("here"), "{text}");
    assert!(text.contains("2 msgs"), "{text}");
    assert!(text.contains("unreadable"), "{text}");
    assert!(text.contains("2026-11-23 10:00 UTC"), "{text}");
}

/// `c` hands the clipboard the turn itself, not the drawn row: the row is
/// cut at 100 characters and flattened to one line, and a copy of that
/// would be a copy of the display rather than of the message.
#[test]
fn copy_takes_the_selected_turn_whole() {
    let mut overlay = on_turns(vec![
        turn(0, "you", "first"),
        turn(1, "answer", "line one\nline two"),
    ]);
    overlay.select(1);
    assert_eq!(
        overlay.copy_text(),
        Ok((1, "line one\nline two".to_string()))
    );

    overlay.select(0);
    assert_eq!(overlay.copy_text(), Ok((0, "first".to_string())));
}

/// Sessions rows are files, not turns: there is no text to copy, and the
/// footer says so instead of copying a name the person did not pick.
#[test]
fn copy_off_the_turns_tab_is_refused_in_words() {
    let overlay = RewindOverlay::new();
    let reason = overlay.copy_text().expect_err("sessions are not copyable");
    assert!(reason.contains("Turns tab"), "{reason}");
}

#[test]
fn edit_on_a_turn_the_person_did_not_type_is_refused_in_words() {
    let mut overlay = on_turns(vec![turn(0, "answer", "the model said this")]);
    overlay.visible = true;
    let mut app = App::new("s", false);

    let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('e')), &mut app);

    assert!(
        matches!(action, OverlayAction::None),
        "the screen stays open"
    );
    assert!(
        app.input.is_empty(),
        "a refusal must not touch the composer"
    );
    let status = overlay
        .status
        .as_deref()
        .expect("a refused key writes why it refused");
    assert!(status.contains("only a `you` turn"), "{status}");
    assert!(
        status.contains("answer"),
        "the status names the role: {status}"
    );
}

#[test]
fn edit_puts_the_selected_message_into_the_composer() {
    let mut overlay = on_turns(vec![turn(0, "you", "explain the parser\nplease")]);
    overlay.visible = true;
    let mut app = App::new("s", false);

    let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('e')), &mut app);

    assert!(
        matches!(action, OverlayAction::Close),
        "the composer is behind the overlay, so the overlay gets out of the way"
    );
    assert_eq!(app.input, "explain the parser\nplease");
    assert_eq!(
        app.cursor,
        app.input.chars().count(),
        "the cursor sits at the end of the restored text"
    );
    assert!(overlay.status.is_none(), "a rescued turn needs no warning");
    assert_eq!(
        app.pending_edit
            .as_ref()
            .map(|edit| (edit.entry, edit.occurrence)),
        Some((0, 0)),
        "the next submit knows which message it replaces"
    );
}

/// An edit replaces what is in the composer, so a draft is the one thing
/// this key must not silently eat.
#[test]
fn edit_never_replaces_a_draft() {
    let mut overlay = on_turns(vec![turn(0, "you", "an old message")]);
    overlay.visible = true;
    let mut app = App::new("s", false);
    app.input = "half a thought".to_string();
    app.cursor = 4;

    let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('e')), &mut app);

    assert!(matches!(action, OverlayAction::None));
    assert_eq!(app.input, "half a thought");
    assert_eq!(app.cursor, 4);
    let status = overlay
        .status
        .as_deref()
        .expect("the refusal is written out");
    assert!(status.contains("draft"), "{status}");
}

#[test]
fn fork_hands_the_picked_message_to_the_run_loop() {
    let mut overlay = on_turns(vec![turn(0, "you", "try it another way")]);
    overlay.visible = true;
    let mut app = App::new("s", false);
    app.input = "a draft".to_string();

    let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('f')), &mut app);

    assert!(matches!(action, OverlayAction::Close));
    assert_eq!(
        app.pending_fork.as_ref().map(|pick| pick.text.as_str()),
        Some("try it another way")
    );
    assert_eq!(app.input, "a draft", "a fork leaves the composer alone");
    assert!(app.pending_edit.is_none());
}

#[test]
fn fork_on_a_turn_the_person_did_not_type_is_refused_in_words() {
    let mut overlay = on_turns(vec![turn(0, "answer", "the model said this")]);
    overlay.visible = true;
    let mut app = App::new("s", false);

    let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('f')), &mut app);

    assert!(matches!(action, OverlayAction::None));
    assert!(app.pending_fork.is_none());
    let status = overlay
        .status
        .as_deref()
        .expect("the refusal is written out");
    assert!(status.contains("to fork"), "{status}");
}

#[test]
fn the_copy_receipt_is_drawn_where_the_hints_were() {
    let mut overlay = on_turns(vec![turn(0, "you", "/help")]);
    overlay.visible = true;
    overlay.status = Some("copied #0 · 5 characters to the clipboard".into());

    let text = draw(&mut overlay, 90, 20);

    assert!(text.contains("copied #0"), "{text}");
    assert!(
        !text.contains("r: reread"),
        "the receipt takes the footer line the hints were on: {text}"
    );
}
