use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn screen(help: &mut HelpOverlay) -> String {
    screen_at(help, 100, 30)
}

fn screen_at(help: &mut HelpOverlay, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let app = App::new("s", false);
    terminal
        .draw(|frame| help.render(frame, frame.area(), &app))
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
fn every_tab_draws_its_bindings_and_not_just_its_title() {
    let mut help = HelpOverlay::new();
    help.show();

    // The list used to be drawn into the collapsed search-bar chunk, so the
    // overlay showed its tabs over an empty panel.
    let text = screen(&mut help);
    assert!(text.contains("previous/next input"), "{text}");

    help.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &mut App::new("s", false),
    );
    let text = screen(&mut help);
    assert!(text.contains("Search Overlay"), "{text}");

    help.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &mut App::new("s", false),
    );
    let text = screen(&mut help);
    assert!(text.contains("/vault remember"), "{text}");

    help.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &mut App::new("s", false),
    );
    let text = screen(&mut help);
    assert!(text.contains("Ctrl+L"), "{text}");
    assert!(text.contains("Shift+Tab"), "{text}");
    assert!(text.contains("Shift+Tab"), "{text}");
    assert!(text.contains("Model / effort"), "{text}");
    assert!(text.contains("Shift+Enter"), "{text}");
    assert!(text.contains("Alt+A"), "{text}");
    assert!(text.contains("Alt+T"), "{text}");
}

#[test]
fn escape_closes_the_overlay() {
    let mut help = HelpOverlay::new();
    help.show();
    let action = help.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &mut App::new("s", false),
    );
    assert!(matches!(action, OverlayAction::Close));
}

/// Keycaps take surface/muted, the active row's key takes accent, and the
/// legend itself is plain text so it survives NO_COLOR.
#[test]
fn keycaps_use_surface_and_muted_with_accent_for_the_active_row() {
    let t = tokens();
    let idle = keycap("Enter", false, t);
    assert_eq!(idle.content, "Enter  ");
    assert_eq!(idle.style.bg, Some(t.surface));
    assert_eq!(idle.style.fg, Some(t.muted));

    let active = keycap("Enter", true, t);
    assert_eq!(active.content, "Enter  ");
    assert_eq!(active.style.bg, Some(t.surface));
    assert_eq!(active.style.fg, Some(t.accent));

    let selected = binding_style(true, t);
    assert_eq!(selected.bg, None, "a selected row must not paint a fill");
    assert_eq!(selected.fg, Some(t.accent));
    assert!(selected.add_modifier.contains(Modifier::BOLD));
    let idle_row = binding_style(false, t);
    assert_eq!(idle_row.bg, None);
    assert_eq!(idle_row.fg, Some(t.text));
}

/// D6: the Overlays tab is built from each overlay's own `help_text()`,
/// so a key an overlay stops answering disappears from Help with it.
#[test]
fn overlay_help_is_built_from_each_overlays_help_text() {
    let help = HelpOverlay::build_overlay_help();
    let search_group = help
        .groups
        .iter()
        .find(|group| group.name == "Search Overlay")
        .expect("the search overlay reports its keys");
    let expected = crate::tui::overlays::create_overlay(OverlayKind::Search).help_text();
    assert_eq!(search_group.bindings.len(), expected.len());
    for (binding, (key, description)) in search_group.bindings.iter().zip(expected.iter()) {
        assert_eq!(binding.key, *key);
        assert_eq!(binding.description, *description);
    }
    // The hand table's invented search keys are gone with it.
    let all: Vec<String> = help
        .groups
        .iter()
        .flat_map(|group| group.bindings.iter().map(|b| b.description.clone()))
        .collect();
    assert!(
        !all.iter().any(|d| d.contains("Pin selected result")),
        "{all:?}"
    );
}

/// The Commands tab is a projection of the one command registry, not a
/// second hand-maintained list of verbs.
#[test]
fn command_legends_are_the_registry_rows() {
    let rows = crate::tui::overlays::command_rows::rows();
    let help = HelpOverlay::build_command_help();
    assert_eq!(help.groups.len(), 1);
    let group = &help.groups[0];
    assert_eq!(group.bindings.len(), rows.len());
    for (binding, row) in group.bindings.iter().zip(rows.iter()) {
        assert_eq!(binding.key, row.command);
    }
}

/// Index of the first `/vault remember` row in the Commands tab, derived
/// from the projection so a registry reorder does not break the test.
fn vault_remember_index() -> usize {
    crate::tui::overlays::command_rows::rows()
        .iter()
        .position(|row| row.command.contains("vault remember"))
        .expect("the registry carries a vault remember row")
}

/// `/help <command>` must not discard its argument: the overlay opens on
/// the Commands tab with the matching row selected and drawn.
#[test]
fn help_with_a_query_preselects_the_matching_command_row() {
    let mut help = HelpOverlay::new();
    help.show_with_query("vault remember");
    assert!(help.is_visible());
    assert_eq!(help.tab(), HelpTab::Commands);
    assert_eq!(help.selected, vault_remember_index());
    assert_eq!(help.list_state.selected(), Some(help.selected));

    let text = screen(&mut help);
    let marked = text
        .lines()
        .find(|line| line.contains('›'))
        .expect("the selected row carries the marker");
    assert!(marked.contains("/vault remember"), "{text}");
}

/// The deep-link match is the `/commands` contains match: a leading
/// slash and letter case do not change where it lands.
#[test]
fn help_query_matching_is_slash_and_case_insensitive() {
    for query in ["vault remember", "/vault remember", "VAULT REMEMBER"] {
        let mut help = HelpOverlay::new();
        help.show_with_query(query);
        assert_eq!(help.tab(), HelpTab::Commands, "{query}");
        assert_eq!(help.selected, vault_remember_index(), "{query}");
    }
}

/// A constructor-supplied query survives `present`'s `show` call.
#[test]
fn new_with_query_lands_on_the_match_when_shown() {
    let mut help = HelpOverlay::new_with_query("vault remember");
    help.show();
    assert_eq!(help.tab(), HelpTab::Commands);
    assert_eq!(help.selected, vault_remember_index());
}

/// The query is consumed by opening: the next plain `/help` starts at
/// the top of the Global tab again, and an empty query never moves.
#[test]
fn plain_show_after_a_deep_link_starts_at_the_top() {
    let mut help = HelpOverlay::new();
    help.show_with_query("vault remember");
    help.show();
    assert_eq!(help.tab(), HelpTab::Global);
    assert_eq!(help.selected, 0);

    help.show_with_query("   ");
    assert_eq!(help.tab(), HelpTab::Global);
    assert_eq!(help.selected, 0);
}

/// A query nothing matches still opens the Commands tab (at its first
/// row) instead of vanishing.
#[test]
fn help_with_an_unknown_query_opens_commands_at_the_top() {
    let mut help = HelpOverlay::new();
    help.show_with_query("zzz-no-such-command-zzz");
    assert_eq!(help.tab(), HelpTab::Commands);
    assert_eq!(help.selected, 0);
    assert_eq!(help.list_state.selected(), Some(0));
}

/// Ctrl+C copies the selected row through the real clipboard helper, so
/// the transcript may claim a copy only together with the copied text —
/// and a clipboard failure is reported as one, never as a copy. Which
/// branch fires depends on the test machine's clipboard tool.
#[test]
fn ctrl_c_reports_only_the_copy_that_happened() {
    let mut help = HelpOverlay::new();
    help.show();
    let first = help
        .global_help
        .groups
        .iter()
        .flat_map(|group| group.bindings.iter())
        .next()
        .expect("the Global tab has bindings")
        .clone();
    let expected = binding_copy_text(&first);

    let mut app = App::new("s", false);
    help.handle_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &mut app,
    );
    let text = app
        .entries
        .last()
        .map(|entry| entry.text.clone())
        .expect("copying writes a transcript entry");
    if let Some(copied) = text.strip_prefix("Copied binding to the clipboard: ") {
        assert_eq!(copied, expected);
    } else {
        assert!(
            text.starts_with("Clipboard unavailable:"),
            "an uncopied binding must not be reported as copied: {text}"
        );
    }
}

/// The footer used to advertise a bare `c`, which copies nothing: only
/// the Ctrl chord the handler checks may be named, as a copy promise.
#[test]
fn plain_c_does_not_copy_and_the_help_names_ctrl_c() {
    let mut help = HelpOverlay::new();
    help.show();
    let mut app = App::new("s", false);
    let before = app.entries.len();
    help.handle_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &mut app,
    );
    assert_eq!(app.entries.len(), before, "plain c must not copy");

    let text = screen_at(&mut help, 160, 30);
    assert!(text.contains("ctrl+c: copy selected"), "{text}");
    assert!(
        help.help_text()
            .iter()
            .any(|(key, description)| *key == "Ctrl+C" && description.contains("clipboard")),
        "{:?}",
        help.help_text()
    );
}

/// The label lists the screens in the order their keys open them.
#[test]
fn the_screen_keys_are_labelled_with_the_screens_they_open() {
    use crate::tui::surface::Surface;

    let screens: Vec<String> = (1..)
        .map_while(Surface::from_ctrl_key)
        .map(|screen| screen.title().to_lowercase())
        .collect();
    let key = format!("Ctrl+1..{}", screens.len());
    let help = HelpOverlay::new().global_help;
    let binding = help
        .groups
        .iter()
        .flat_map(|group| &group.bindings)
        .find(|binding| binding.key.starts_with("Ctrl+1"))
        .expect("help lists the screen keys");
    assert_eq!(binding.key, key);
    assert_eq!(binding.description, screens.join(", "));
}
