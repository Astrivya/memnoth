use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn connected() -> ConnectOverlay {
    let mut overlay = ConnectOverlay::new();
    // `show` only; `on_open` reads the credential store, which no test
    // should touch.
    overlay.show();
    overlay
}

/// Two rows, built by hand: the active provider with a key, and one without.
fn sample() -> ConnectOverlay {
    let mut overlay = connected();
    overlay.rows = vec![
        ProviderRow {
            name: "kilo",
            display: "Kilo Gateway",
            kind: Kind::Kilo,
            base_url: "https://ai-gateway.kilo.ai/api/v1".to_string(),
            probe_model: "anthropic/claude-sonnet-4.5".to_string(),
            has_key: true,
            key_source: "stored".to_string(),
            active: true,
            testing: false,
            last: Some((true, "120 ms · 42 models".to_string())),
            model_count: 42,
        },
        ProviderRow {
            name: "anthropic",
            display: "Anthropic (Claude)",
            kind: Kind::Anthropic,
            base_url: "https://api.anthropic.com".to_string(),
            probe_model: "claude-3-5-sonnet-20241022".to_string(),
            has_key: false,
            key_source: "—".to_string(),
            active: false,
            testing: false,
            last: None,
            model_count: 0,
        },
    ];
    overlay.selected = Some("kilo");
    overlay
}

fn frame_text(terminal: &Terminal<TestBackend>) -> String {
    let buffer = terminal.backend().buffer();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_only_thing_to_edit_is_the_key() {
    let mut app = App::new("s", false);
    let mut overlay = sample();

    for key in ['e', 'b', 'm'] {
        overlay.handle_key(KeyEvent::from(KeyCode::Char(key)), &mut app);
        assert_eq!(overlay.mode(), Mode::Browse, "{key} opened an editor");
    }

    overlay.handle_key(KeyEvent::from(KeyCode::Char('k')), &mut app);
    assert_eq!(overlay.mode(), Mode::Key, "k starts the key prompt");
    overlay.handle_key(KeyEvent::from(KeyCode::Char('a')), &mut app);
    assert_eq!(
        overlay.key.as_ref().map(|form| form.masked()),
        Some("•".to_string()),
        "the key is collected, not the model"
    );

    overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
    assert_eq!(overlay.mode(), Mode::Browse);
    assert!(overlay.key.is_none(), "escaping forgets what was typed");
}

#[test]
fn a_pasted_key_arrives_without_its_newline() {
    let mut app = App::new("s", false);
    let mut overlay = sample();

    // Nothing is being typed, so the paste belongs to nobody here.
    assert!(!overlay.handle_paste("sk-kilo-123\n"));

    overlay.handle_key(KeyEvent::from(KeyCode::Char('k')), &mut app);
    assert!(overlay.handle_paste("sk-kilo-123\n"));
    assert_eq!(
        overlay.key.as_ref().map(|form| form.masked()),
        Some("•".repeat(11)),
        "the paste arrives, and only as bullets"
    );
}

#[test]
fn enter_without_a_key_asks_for_one_instead_of_failing_later() {
    let mut app = App::new("s", false);
    let mut overlay = sample();
    overlay.selected = Some("anthropic");

    overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);

    assert_eq!(
        overlay.mode(),
        Mode::Key,
        "a provider with no key asks for the key right there"
    );
    let (tone, text) = overlay.note.clone().expect("it says why the field opened");
    assert_eq!(tone, Tone::Info);
    assert!(text.contains("Anthropic"), "{text}");
}

#[test]
fn the_caret_sits_in_the_key_field_and_nowhere_else() {
    let mut overlay = sample();
    let row = Rect::new(4, 20, 80, 1);

    assert_eq!(overlay.key_caret(row), None, "browsing has no caret");

    let mut form = KeyForm::new("anthropic", "Anthropic (Claude)");
    form.paste("sk-kilo-123");
    overlay.key = Some(form);
    let caret = overlay.key_caret(row).expect("typing has a caret");
    let prefix = overlay.key_field_prefix().chars().count() as u16;
    assert_eq!(caret.y, 20, "the caret is on the field's own row");
    assert_eq!(caret.x, 4 + prefix + 11);
}

#[test]
fn a_long_key_never_pushes_the_caret_off_the_screen() {
    let mut overlay = sample();
    let mut form = KeyForm::new("anthropic", "Anthropic (Claude)");
    form.paste(&"k".repeat(400));
    overlay.key = Some(form);
    let row = Rect::new(0, 0, 40, 1);
    let caret = overlay.key_caret(row).expect("typing has a caret");
    assert_eq!(caret.x, 39, "clamped to the last column");
}

#[test]
fn the_screen_shows_providers_and_never_a_model() {
    let app = App::new("t", false);
    let mut overlay = sample();
    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            overlay.render(frame, area, &app);
        })
        .unwrap();

    let text = frame_text(&terminal);
    assert!(text.contains("Kilo Gateway"), "{text}");
    assert!(text.contains("Anthropic (Claude)"), "{text}");
    assert!(text.contains("providers"), "{text}");
    assert!(
        !text.contains("claude-"),
        "no model id belongs on this screen:\n{text}"
    );
    // The header row of the table is the column contract.
    let header = text
        .lines()
        .find(|line| line.contains("last test"))
        .expect("the table header is drawn");
    assert!(!header.contains("model"), "no model column:\n{header}");
}

#[test]
fn a_note_does_not_push_the_layout_around() {
    let app = App::new("t", false);
    let mut quiet = sample();
    let mut loud = sample();
    loud.note = Some((Tone::Good, "key stored for Anthropic (Claude)".to_string()));

    let frame = |overlay: &mut ConnectOverlay| {
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                let area = f.area();
                overlay.render(f, area, &app);
            })
            .unwrap();
        frame_text(&terminal)
    };

    let quiet_rows = lines_of(&frame(&mut quiet));
    let loud_rows = lines_of(&frame(&mut loud));
    assert_eq!(
        quiet_rows.len(),
        loud_rows.len(),
        "the same number of rows either way"
    );
    // The table and its header sit on the same lines in both frames.
    let quiet_table = quiet_rows
        .iter()
        .position(|line| line.contains("providers"));
    let loud_table = loud_rows.iter().position(|line| line.contains("providers"));
    assert_eq!(quiet_table, loud_table);
    assert!(loud_rows.iter().any(|line| line.contains("key stored")));
    assert!(
        loud_rows.iter().any(|line| line.contains("esc close")),
        "the hints stay visible beside a note:\n{}",
        loud_rows.join("\n")
    );
}

fn lines_of(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

fn cell_style(buffer: &ratatui::buffer::Buffer, symbol: &str) -> Option<(Color, Color, Modifier)> {
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            if buffer[(x, y)].symbol() == symbol {
                let cell = &buffer[(x, y)];
                return Some((cell.fg, cell.bg, cell.modifier));
            }
        }
    }
    None
}

#[test]
fn status_labels_stay_literal_and_use_semantic_roles() {
    let t = tokens();
    let mut overlay = sample();

    // The labels are a contract; only the role behind them is themed.
    assert_eq!(overlay.rows[0].status(), ("● ready", t.success));
    assert_eq!(overlay.rows[1].status(), ("○ no key", t.warning));

    overlay.rows[1].testing = true;
    assert_eq!(overlay.rows[1].status(), ("◐ testing", t.muted));
    overlay.rows[1].testing = false;
    overlay.rows[1].last = Some((false, "boom".to_string()));
    assert_eq!(overlay.rows[1].status(), ("✗ failed", t.error));
    overlay.rows[1].last = None;
    overlay.rows[1].has_key = true;
    assert_eq!(overlay.rows[1].status(), ("● key set", t.success));
    overlay.rows[1].active = true;
    assert_eq!(overlay.rows[1].status(), ("● active", t.success));
}

#[test]
fn tone_markers_keep_their_meaning_and_use_semantic_roles() {
    let t = tokens();
    assert_eq!(Tone::Info.marker(), "›");
    assert_eq!(Tone::Good.marker(), "✓");
    assert_eq!(Tone::Bad.marker(), "✗");
    assert_eq!(Tone::Info.color(), t.muted);
    assert_eq!(Tone::Good.color(), t.success);
    assert_eq!(Tone::Bad.color(), t.error);
}

#[test]
fn key_field_prefix_is_the_focused_accent_marker() {
    let t = tokens();
    let mut overlay = sample();
    let (name, display) = overlay
        .row()
        .map(|row| (row.name, row.display))
        .expect("a selected provider");
    overlay.key = Some(KeyForm::new(name, display));

    let line = overlay.status(80);
    assert_eq!(line.spans[0].content, overlay.key_field_prefix());
    assert_eq!(line.spans[0].style.fg, Some(t.accent));
    assert_eq!(line.spans[1].content, "paste the key");
    assert_eq!(line.spans[1].style.fg, Some(t.muted));

    overlay
        .key
        .as_mut()
        .expect("the field is open")
        .paste("secret");
    let line = overlay.status(80);
    assert_eq!(line.spans[1].style.fg, Some(t.text)); // masked secret
    assert_eq!(line.spans[2].style.fg, Some(t.muted)); // char count
}

#[test]
fn selected_row_is_ink_only_with_no_orange_fill() {
    let t = tokens();
    let app = App::new("t", false);
    let mut overlay = sample();
    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .unwrap();
    let buffer = terminal.backend().buffer();
    // No cell anywhere may carry the bright selection fill. `Color::Reset`
    // is ratatui's "no background" for a buffer cell.
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            assert_ne!(
                buffer[(x, y)].bg,
                t.selected_bg,
                "a row still has the orange band"
            );
        }
    }
    // `›` is the dedicated highlight-symbol column: it tracks the cursor
    // row even when selection moves off the active (`★`) provider, so it is
    // the glyph cue that survives NO_COLOR.
    assert!(
        cell_style(buffer, "›").is_some(),
        "no selection glyph rendered"
    );
    // `★` renders only on the active provider; its cell carries accent ink
    // and weight with no fill.
    let (fg, bg, modifier) = cell_style(buffer, "★").expect("the active provider's marker");
    assert_eq!(
        bg, t.surface,
        "selection is ink on the panel surface, not a fill"
    );
    assert_eq!(fg, t.accent, "selection uses accent ink");
    assert_ne!(fg, t.selected_fg, "near-black ink would vanish");
    assert!(modifier.contains(Modifier::BOLD), "BOLD survives NO_COLOR");
}

/// D16: the info popup dismisses only on Esc/i/q; arrows scroll it and
/// no key acts on the table behind it.
#[test]
fn the_info_popup_dismisses_only_on_esc_i_q_and_arrows_scroll() {
    let mut app = App::new("t", false);
    let mut overlay = sample();
    overlay.info = Some("kilo");
    let selected_before = overlay.selected;
    let action = overlay.handle_key(KeyEvent::from(KeyCode::Down), &mut app);
    assert!(matches!(action, OverlayAction::None));
    assert!(
        overlay.info.is_some(),
        "an arrow scrolls, it does not dismiss"
    );
    assert_eq!(overlay.info_scroll, 1);
    assert_eq!(overlay.selected, selected_before, "the table does not move");
    overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
    assert!(overlay.info.is_some(), "enter does not dismiss or act");
    overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
    assert!(overlay.info.is_none(), "esc dismisses only the popup");
    assert!(overlay.visible, "the connect screen itself stays open");
}

#[test]
fn info_keeps_the_key_source_and_credential_store_wording_literal() {
    let app = App::new("t", false);
    let mut overlay = sample();
    overlay.info = Some("kilo");
    let backend = TestBackend::new(120, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .unwrap();
    let text = frame_text(&terminal);
    assert!(text.contains("key           stored"), "{text}");
    assert!(
        text.contains("keys live in the credential store (keyring, then file),"),
        "{text}"
    );
    assert!(text.contains("never in config.toml"), "{text}");
    assert!(
        !text.contains("no key"),
        "a keyed provider is never called keyless: {text}"
    );
}

#[test]
fn a_keyless_local_provider_is_selected_without_asking_for_a_key() {
    let mut overlay = connected();
    overlay.rows = vec![ProviderRow {
        name: "ollama",
        display: "Ollama (local)",
        kind: Kind::OpenAi,
        base_url: "http://127.0.0.1:11434/v1".to_string(),
        probe_model: "llama3.2".to_string(),
        has_key: false,
        key_source: "—".to_string(),
        active: false,
        testing: false,
        last: None,
        model_count: 0,
    }];
    overlay.selected = Some("ollama");
    let dir = tempfile::tempdir().unwrap();
    let mut app = crate::tui::app::App::new("s", false);
    app.config_path = dir.path().join("config.toml");
    overlay.save_active(&mut app);
    assert!(
        overlay.key.is_none(),
        "keyless local provider asked for a key"
    );
    assert_eq!(
        app.config.provider.as_ref().and_then(|p| p.name.as_deref()),
        Some("ollama")
    );
}

#[test]
fn the_new_presets_have_distinct_rows_env_vars_and_billing() {
    for name in ["opencode-console", "opencode-go", "command-code", "mistral"] {
        assert!(
            ConnectOverlay::preset(name).is_some(),
            "{name} must be a /connect row"
        );
    }
    let console = ConnectOverlay::preset("opencode-console").unwrap();
    let go = ConnectOverlay::preset("opencode-go").unwrap();
    assert_ne!(console.display_name, go.display_name);
    assert!(console.display_name.contains("pay as you go"));
    assert!(go.display_name.contains("included usage"));
    // Both OpenCode lanes share one key; the other two name their own.
    assert_eq!(
        ConnectOverlay::env_label("opencode-console"),
        "OPENCODE_API_KEY"
    );
    assert_eq!(ConnectOverlay::env_label("opencode-go"), "OPENCODE_API_KEY");
    assert_eq!(ConnectOverlay::env_label("mistral"), "MISTRAL_API_KEY");
    let command_code = ConnectOverlay::env_label("command-code");
    assert!(command_code.contains("CMD_API_KEY"), "{command_code}");
    assert!(
        command_code.contains("COMMAND_CODE_API_KEY"),
        "{command_code}"
    );
    // Included allowance is not a per-token price; the rest are payg.
    assert_eq!(
        ConnectOverlay::billing_label("opencode-go"),
        Some("included usage")
    );
    for name in ["opencode-console", "command-code", "mistral"] {
        assert_eq!(ConnectOverlay::billing_label(name), Some("payg"), "{name}");
    }
    assert_eq!(ConnectOverlay::billing_label("custom"), None);
}

#[test]
fn info_shows_the_billing_lane_for_the_included_usage_preset() {
    let app = App::new("t", false);
    let mut overlay = sample();
    overlay.rows[0].name = "opencode-go";
    overlay.rows[0].display = "OpenCode Go (included usage)";
    overlay.info = Some("opencode-go");
    let backend = TestBackend::new(120, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .unwrap();
    let text = frame_text(&terminal);
    assert!(text.contains("billing       included usage"), "{text}");
    assert!(text.contains("OPENCODE_API_KEY"), "{text}");
}

#[test]
fn the_info_popup_fits_a_narrow_window_instead_of_stopping_the_program() {
    let app = App::new("t", false);
    // The session asks for at least 40x10, so those are the smallest sizes.
    for (width, height) in [(40, 10), (45, 20), (51, 24), (52, 24)] {
        let mut overlay = sample();
        overlay.info = Some("kilo");
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .unwrap();
        let text = frame_text(&terminal);
        assert!(
            text.contains("preset"),
            "no info in a {width}x{height} window: {text}"
        );
    }
}
