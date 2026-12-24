use super::*;
use crossterm::event::{KeyEvent, KeyModifiers};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Open over a known palette so tests do not depend on the process's env.
fn open(p: Palette) -> (ThemePickerOverlay, App) {
    let mut overlay = ThemePickerOverlay::with_original(p);
    let app = App::new("s", false);
    overlay.show();
    (overlay, app)
}

#[test]
fn navigation_previews_the_palette_without_touching_config() {
    let _guard = crate::tui::theme::palette_test_guard();
    let all = Palette::all();
    assert!(all.len() >= 2, "the picker needs more than one theme");
    let original = all[0];
    let (mut overlay, mut app) = open(original);
    let expected = overlay.filtered[1];

    let action = overlay.handle_key(key(KeyCode::Down), &mut app);
    assert!(matches!(action, OverlayAction::None));
    assert_eq!(palette(), expected, "a cursor move previews immediately");
    assert_eq!(overlay.selected(), Some(expected));
    assert!(app.config.ui.is_none(), "preview must not write config");

    overlay.cancel();
    assert_eq!(palette(), original);
}

#[test]
fn j_and_k_preview_too() {
    let _guard = crate::tui::theme::palette_test_guard();
    let all = Palette::all();
    let (mut overlay, mut app) = open(all[0]);
    let down = overlay.filtered[1];
    overlay.handle_key(key(KeyCode::Char('j')), &mut app);
    assert_eq!(palette(), down);
    overlay.handle_key(key(KeyCode::Char('k')), &mut app);
    assert_eq!(palette(), all[0]);
    overlay.cancel();
}

#[test]
fn esc_after_preview_restores_the_original_palette() {
    let _guard = crate::tui::theme::palette_test_guard();
    let all = Palette::all();
    let original = all[0];
    let (mut overlay, mut app) = open(original);
    overlay.handle_key(key(KeyCode::Down), &mut app);
    assert_ne!(palette(), original, "preview changed the palette");

    let action = overlay.handle_key(key(KeyCode::Esc), &mut app);
    assert!(matches!(action, OverlayAction::Close));
    assert_eq!(palette(), original, "cancel restores the snapshot");
}

#[test]
fn esc_first_clears_the_filter_then_closes() {
    let _guard = crate::tui::theme::palette_test_guard();
    let all = Palette::all();
    let (mut overlay, mut app) = open(all[0]);
    overlay.handle_key(key(KeyCode::Char('/')), &mut app);
    for ch in "zzz".chars() {
        overlay.handle_key(key(KeyCode::Char(ch)), &mut app);
    }
    assert!(overlay.filtered.is_empty());

    let action = overlay.handle_key(key(KeyCode::Esc), &mut app);
    assert!(matches!(action, OverlayAction::None));
    assert!(overlay.filter.is_empty(), "the filter is cleared first");
    assert_eq!(overlay.filtered.len(), all.len());

    let action = overlay.handle_key(key(KeyCode::Esc), &mut app);
    assert!(matches!(action, OverlayAction::Close));
    assert_eq!(palette(), all[0]);
}

#[test]
fn ctrl_c_cancels_without_saving() {
    let _guard = crate::tui::theme::palette_test_guard();
    let all = Palette::all();
    let original = all[0];
    let (mut overlay, mut app) = open(original);
    overlay.handle_key(key(KeyCode::Down), &mut app);
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

    let action = overlay.handle_key(ctrl_c, &mut app);
    assert!(matches!(action, OverlayAction::Close));
    assert_eq!(palette(), original);
    assert!(app.config.ui.is_none());
}

#[test]
fn enter_commits_and_persists_once() {
    let _guard = crate::tui::theme::palette_test_guard();
    let all = Palette::all();
    let original = all[0];
    let (mut overlay, mut app) = open(original);
    let path =
        std::env::temp_dir().join(format!("memnoth-theme-picker-{}.toml", std::process::id()));
    let _ = std::fs::remove_file(&path);
    app.config_path = path.clone();
    overlay.handle_key(key(KeyCode::Down), &mut app);
    assert!(!path.exists(), "preview does not write the config");

    let chosen = overlay.selected().expect("a theme is highlighted");
    let action = overlay.handle_key(key(KeyCode::Enter), &mut app);
    assert!(matches!(action, OverlayAction::Close));
    assert_eq!(palette(), chosen);
    assert_eq!(
        app.config.ui.as_ref().and_then(|ui| ui.theme.as_deref()),
        Some(chosen.id())
    );
    let saved = std::fs::read_to_string(&path).expect("config was saved");
    assert!(saved.contains(chosen.id()));
    assert!(overlay.committed, "only one write can follow");

    // A second Enter or the stack's hide must not undo or re-save.
    let _ = overlay.handle_key(key(KeyCode::Enter), &mut app);
    overlay.hide();
    assert_eq!(palette(), chosen);
    assert_eq!(
        std::fs::read_to_string(&path).expect("config still parses"),
        saved
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn filtering_preserves_the_selection_by_id() {
    let _guard = crate::tui::theme::palette_test_guard();
    let (mut overlay, mut app) = open(Palette::Cream);
    let chosen = Palette::Gruvbox;
    overlay.selected_id = chosen.id();
    overlay.sync_list_state();
    overlay.preview();

    overlay.handle_key(key(KeyCode::Char('/')), &mut app);
    for ch in chosen.id().chars() {
        overlay.handle_key(key(KeyCode::Char(ch)), &mut app);
    }
    // "gruvbox" matches only one id; the mode word "dark" would match
    // several themes, so this proves id-specific narrowing.
    assert_eq!(overlay.filter, chosen.id());
    assert_eq!(overlay.filtered.len(), 1, "the filter narrows to one row");
    assert_eq!(overlay.selected_id, chosen.id(), "selection is id-based");
    assert_eq!(palette(), chosen, "filtering does not change the preview");

    let action = overlay.handle_key(key(KeyCode::Esc), &mut app);
    assert!(matches!(action, OverlayAction::None));
    assert_eq!(
        overlay.selected_id,
        chosen.id(),
        "selection survives clearing"
    );
    overlay.cancel();
}

#[test]
fn no_color_rows_carry_glyph_and_bold_instead_of_ink() {
    let _guard = crate::tui::theme::palette_test_guard();
    let (overlay, _app) = open(Palette::NoColor);
    let t = Tokens::for_palette(Palette::NoColor);
    assert!(!t.colored(), "NO_COLOR palette has no ink to rely on");

    let spans = overlay.row_spans(Palette::NoColor, t, t.colored());
    let rendered: String = spans.iter().map(|s| s.content.as_ref()).collect();
    assert!(
        rendered.contains(SELECTED),
        "selection glyph is always drawn"
    );
    assert!(rendered.contains(CURRENT), "current marker is always drawn");
    assert!(rendered.contains("(current)"));
    assert!(rendered.contains("Aa 123"));
    assert!(
        spans
            .iter()
            .any(|s| s.style.add_modifier.contains(Modifier::BOLD))
    );
    for span in &spans {
        assert!(
            span.style.fg.is_none_or(|c| c == Color::Reset),
            "no row cue may depend on colour"
        );
        assert!(
            span.style.bg.is_none_or(|c| c == Color::Reset),
            "no row cue may depend on a fill"
        );
    }
}

#[test]
fn popup_geometry_leaves_the_composer_band_visible() {
    let area = Rect::new(0, 0, 80, 24);
    for band in 0..=8 {
        let popup = popup_rect(area, band);
        assert!(
            popup.y + popup.height <= area.height.saturating_sub(band),
            "band {band}: popup {popup:?} overlaps composer"
        );
        assert!(popup.width <= area.width && popup.height <= area.height);
    }
    let tall = popup_rect(Rect::new(0, 0, 100, 30), 6);
    assert!(
        tall.y + tall.height <= 24,
        "100x30 popup must stop above composer"
    );
}

#[test]
fn render_keeps_the_composer_visible_and_previews_mode_colours() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let _guard = crate::tui::theme::palette_test_guard();
    crate::tui::theme::init_palette(Palette::CatppuccinMocha);
    let (mut overlay, mut app) = open(Palette::CatppuccinMocha);
    app.mode = crate::mode::Mode::Plan;
    app.autonomy = crate::mode::Autonomy::AcceptEdits;
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| {
            crate::tui::ui::draw(frame, &mut app);
            overlay.render(frame, frame.area(), &app);
        })
        .expect("draw must not fail");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(
        text.contains("PLAN · accept-edits"),
        "the composer mode title must remain visible below the picker:\n{text}"
    );
    assert!(
        text.contains("Plan / raised autonomy"),
        "the picker must preview the mode signal:\n{text}"
    );
    let view = Tokens::for_palette(overlay.selected().unwrap_or(Palette::CatppuccinMocha));
    let reserved = crate::tui::ui::footer_band_height(&app, 80, 24);
    let composer_top = 24 - reserved;
    let mut saw_surface = false;
    for y in 0..composer_top {
        for x in 0..80 {
            let cell = &buffer[(x, y)];
            if cell.symbol().trim().is_empty() && cell.bg == view.surface {
                saw_surface = true;
            }
        }
    }
    assert!(
        saw_surface,
        "picker popup must paint the active surface token"
    );
    crate::tui::theme::init_palette(crate::tui::theme::Palette::from_env(
        crate::tui::app::Theme::Default,
    ));
}

#[test]
fn the_overlay_closes_and_restores_from_a_plain_show() {
    let _guard = crate::tui::theme::palette_test_guard();
    // The reachability suite opens overlays with `show` alone. That path
    // must still snapshot a palette and leave via Esc.
    let (mut overlay, mut app) = open(Palette::Dark);
    assert!(overlay.is_visible());
    let action = overlay.handle_key(key(KeyCode::Esc), &mut app);
    assert!(matches!(action, OverlayAction::Close));
    assert_eq!(palette(), Palette::Dark);
}

#[test]
fn choosing_no_color_syncs_the_app_theme_the_strip_gates_on() {
    let _guard = crate::tui::theme::palette_test_guard();
    let (mut overlay, mut app) = open(Palette::Dark);
    let path = std::env::temp_dir().join(format!(
        "memnoth-theme-picker-nocolor-{}.toml",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    app.config_path = path.clone();

    overlay.selected_id = Palette::NoColor.id();
    overlay.sync_list_state();
    overlay.preview();
    assert_eq!(palette(), Palette::NoColor);
    // Previewing NoColor already arms the strip through the palette arm
    // of the resolver, before Enter syncs the app theme.
    assert!(crate::tui::theme::strip_armed(app.theme, palette()));

    let action = overlay.handle_key(key(KeyCode::Enter), &mut app);
    assert!(matches!(action, OverlayAction::Close));
    assert_eq!(
        app.theme,
        Palette::NoColor.theme(),
        "the committed palette derives the app theme the strip gates on"
    );
    assert!(crate::tui::theme::strip_armed(app.theme, palette()));
    assert!(
        std::fs::read_to_string(&path)
            .expect("config was saved")
            .contains(Palette::NoColor.id())
    );

    overlay.hide();
    assert_eq!(palette(), Palette::NoColor, "a commit survives hide");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_failed_save_stays_open_and_renders_the_failure_note() {
    let _guard = crate::tui::theme::palette_test_guard();
    let (mut overlay, mut app) = open(Palette::Dark);
    // A directory as the config path: the write cannot succeed.
    app.config_path = std::env::temp_dir();
    overlay.selected_id = Palette::NoColor.id();
    overlay.sync_list_state();
    overlay.preview();

    let action = overlay.handle_key(key(KeyCode::Enter), &mut app);
    assert!(
        matches!(action, OverlayAction::None),
        "a failed save must not close over its own note"
    );
    assert_eq!(palette(), Palette::NoColor, "the theme is session-only");
    assert_eq!(app.theme, Palette::NoColor.theme());
    assert!(
        overlay
            .note
            .as_deref()
            .is_some_and(|n| n.contains("config not saved")),
        "the failure is recorded for the footer"
    );

    // The note is reachable: it renders in the still-open picker.
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("test terminal");
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .expect("draw must not fail");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(
        text.contains("no-color set for this session; config not saved"),
        "the footer must show the failure while open:\n{text}"
    );

    // Esc still cancels the whole choice, theme state included.
    let action = overlay.handle_key(key(KeyCode::Esc), &mut app);
    assert!(matches!(action, OverlayAction::Close));
    assert_eq!(palette(), Palette::Dark);
    assert_eq!(app.theme, Palette::Dark.theme());
}
