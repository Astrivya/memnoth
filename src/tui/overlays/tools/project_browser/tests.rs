use super::*;
use crossterm::event::KeyEvent;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;

fn overlay() -> ProjectBrowserOverlay {
    ProjectBrowserOverlay::from_answer(&json!({"projects": [
            {"id":"p-1", "name":"Alpha", "visibility":"org", "access_level":"read", "repos":2, "member_count":5},
            {"id":"p-2", "name":"Beta"}
        ]})).expect("project list")
}

#[test]
fn an_empty_project_list_still_opens_the_directory() {
    let overlay = ProjectBrowserOverlay::from_answer(&json!({ "projects": [] }))
        .expect("an empty list is still the projects directory");
    assert!(overlay.projects.is_empty());

    let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
    terminal
        .draw(|frame| {
            let mut overlay = ProjectBrowserOverlay::from_answer(&json!({ "projects": [] }))
                .expect("empty directory");
            overlay.render(frame, frame.area(), &App::new("s", false));
        })
        .unwrap();
    let text = (0..20)
        .map(|y| {
            (0..90)
                .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("[ Projects ]"), "{text}");
    assert!(text.contains("No project rows were returned"), "{text}");
}

#[test]
fn enter_inspects_without_changing_chat_assignment_or_draft() {
    let mut app = App::new("s", false);
    app.input = "keep this draft".into();
    app.cursor = 5;
    let mut overlay = overlay();
    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app),
        OverlayAction::None
    );
    assert!(overlay.detail);
    assert_eq!(app.input, "keep this draft");
    assert_eq!(app.cursor, 5);
    assert!(!app.pending_submit);
}

#[test]
fn detail_only_shows_returned_facts_and_explicit_use_stays_on_the_page() {
    let mut app = App::new("s", false);
    let mut overlay = overlay();
    overlay.handle_key(KeyEvent::from(KeyCode::Down), &mut app);
    overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
    let detail = ProjectBrowserOverlay::detail_lines(overlay.selected_project().unwrap())
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(detail.contains("Beta"), "{detail}");
    assert!(detail.contains("id  p-2"), "{detail}");
    assert!(
        !detail.contains("visibility"),
        "absent fields stay absent: {detail}"
    );
    assert!(
        !detail.contains("repositories"),
        "absent fields stay absent: {detail}"
    );
    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Char('u')), &mut app),
        OverlayAction::None
    );
    assert!(app.input.is_empty(), "assignment stays on the page");
    assert!(!app.pending_submit);
    assert!(overlay.notice.is_some(), "the page says what happened");
}

#[test]
fn a_long_row_cannot_shift_the_next_click_target() {
    let app = App::new("s", false);
    let mut overlay = ProjectBrowserOverlay::from_answer(&json!({"projects": [
            {"id":"p-1", "name":"A project name long enough to wrap on a narrow terminal", "visibility":"org", "access_level":"read", "repos":2, "member_count":5},
            {"id":"p-2", "name":"Beta"}
        ]}))
        .expect("project list");
    let backend = TestBackend::new(40, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .unwrap();
    let area = overlay.list_area.expect("the rows were drawn");
    let second = (0..40)
        .map(|x| terminal.backend().buffer()[(x, area.y + 1)].symbol())
        .collect::<String>();
    assert!(second.contains("Beta"), "one line is one project: {second}");
    assert!(overlay.row_click(area.y + 1, area.x + 1));
    assert_eq!(overlay.selected, 1);
}

#[test]
fn clicking_a_row_selects_it_and_opens_it() {
    let app = App::new("s", false);
    let mut overlay = overlay();
    let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .unwrap();
    let area = overlay.list_area.expect("the rows were drawn");
    let (row, column) = (area.y + 1, area.x + 2);
    assert!(
        overlay.row_click(row, column),
        "a click on a row is handled"
    );
    assert_eq!(overlay.selected, 1);
    assert!(!overlay.detail, "the first click only selects");
    assert!(overlay.row_click(row, column));
    assert!(overlay.detail, "clicking the selected row opens it");
}

#[test]
fn filing_the_open_chat_stays_on_the_page() {
    let mut app = App::new("s", false);
    app.name = "chat-1".into();
    app.input = "keep this draft".into();
    let mut overlay = overlay();
    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Char('f')), &mut app),
        OverlayAction::None
    );
    assert_eq!(app.input, "keep this draft");
    assert!(!app.pending_submit, "filing is not a command echo");
    let notice = overlay.notice.as_deref().unwrap_or_default();
    assert!(notice.contains("cloud context"), "{notice}");
}

#[test]
fn detail_reports_effective_access_with_an_honest_source_fallback() {
    let overlay = overlay();
    let detail = ProjectBrowserOverlay::detail_lines(overlay.selected_project().unwrap())
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(detail.contains("effective access"), "{detail}");
    assert!(detail.contains("read"), "{detail}");
    assert!(
        detail.contains("grant source"),
        "a read-only access line is required: {detail}"
    );
    assert!(
        detail.contains("not reported by the API"),
        "the typed API has no direct/inherited field: {detail}"
    );
    assert!(
        !detail.contains("direct grant") && !detail.contains("inherited grant"),
        "never invent provenance: {detail}"
    );
}

#[test]
fn detail_reports_direct_inherited_and_unexplainable_sources_when_present() {
    for (source, via, expected) in [
        (Some("direct"), None, "direct grant"),
        (
            Some("inherited"),
            Some("Engineering"),
            "inherited grant via Engineering",
        ),
        (Some("via a badge"), None, "grant could not be explained"),
        (None, None, "not reported by the API"),
    ] {
        let mut browser = overlay();
        let mut project = browser.projects.remove(0);
        project.grant_source = source.map(str::to_owned);
        project.grant_via = via.map(str::to_owned);
        let detail = ProjectBrowserOverlay::detail_lines(&project)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            detail.contains(expected),
            "expected {expected:?} in {detail}"
        );
    }
}

#[test]
fn ctrl_t_and_o_no_longer_stack_surfaces() {
    let mut app = App::new("s", false);
    app.input = "unfinished question".into();
    app.cursor = 4;
    let entries = app.entries.clone();
    let mut overlay = overlay();

    for key in [
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
    ] {
        assert_eq!(overlay.handle_key(key, &mut app), OverlayAction::None);
        assert_eq!(app.input, "unfinished question");
        assert_eq!(app.cursor, 4);
        assert_eq!(
            app.entries
                .iter()
                .map(|entry| (entry.role, entry.text.as_str()))
                .collect::<Vec<_>>(),
            entries
                .iter()
                .map(|entry| (entry.role, entry.text.as_str()))
                .collect::<Vec<_>>()
        );
        assert!(!app.pending_submit);
    }
}

#[test]
fn sort_changes_order_keeps_the_selected_row_and_saves_the_view() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut app = App::new("s", false);
    app.config_path = dir.path().join("config.toml");
    let mut overlay = overlay();

    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Char('s')), &mut app),
        OverlayAction::None
    );
    assert_eq!(overlay.sort, ProjectSort::Members);
    assert_eq!(
        overlay
            .selected_project()
            .map(|project| project.name.as_str()),
        Some("Alpha"),
        "the highlighted project stays highlighted across a reorder"
    );
    assert_eq!(
        overlay.projects[overlay.matches()[0]].name,
        "Beta",
        "a project with no reported members sorts below one with members"
    );
    assert_eq!(
        app.config.ui.as_ref().unwrap().project_sort.as_deref(),
        Some("members")
    );

    overlay.handle_key(KeyEvent::from(KeyCode::Char('S')), &mut app);
    assert_eq!(overlay.projects[overlay.matches()[0]].name, "Alpha");
    let saved = crate::Config::load(&app.config_path).expect("saved config");
    assert_eq!(
        saved.ui.unwrap().project_sort.as_deref(),
        Some("members-desc")
    );
}

#[test]
fn console_link_addresses_the_selected_project_by_id() {
    let overlay = overlay();
    let url = overlay.console_link().expect("selected project link");
    assert!(
        url.ends_with("/app/projects/p-1"),
        "the link must address this project, not the sidebar scope: {url}"
    );
}

#[test]
fn saved_project_sort_is_applied_before_the_first_frame() {
    let mut app = App::new("s", false);
    app.config.ui = Some(crate::context::UiConfig {
        project_sort: Some("members-desc".into()),
        ..Default::default()
    });
    let mut overlay = overlay();
    overlay.apply_preferences(&app);
    assert_eq!(overlay.sort, ProjectSort::Members);
    assert!(overlay.sort_desc);
    assert_eq!(overlay.projects[overlay.matches()[0]].name, "Alpha");
}

#[test]
fn wide_frames_preview_the_selected_project_and_narrow_frames_do_not() {
    let mut overlay = overlay();
    let mut wide = Terminal::new(TestBackend::new(120, 24)).unwrap();
    wide.draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
        .unwrap();
    let buffer = wide.backend().buffer();
    let text = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("effective access"), "{text}");
    assert!(text.contains("filter projects…"), "{text}");
    assert!(text.contains("name ↑"), "the sort is printed: {text}");

    let mut narrow = Terminal::new(TestBackend::new(70, 20)).unwrap();
    narrow
        .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
        .unwrap();
    let buffer = narrow.backend().buffer();
    let text = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!text.contains("effective access"), "{text}");
    assert!(text.contains("filter projects…"), "{text}");
    assert!(
        text.contains("name ↑"),
        "the sort survives the narrow frame: {text}"
    );
}

#[test]
fn returning_to_changes_only_the_escaped_to_hint() {
    let embedded = overlay().returning_to("org");
    assert_eq!(embedded.esc_label, "org");
    assert_eq!(overlay().esc_label, "chat");
}

#[test]
fn full_screen_browser_has_no_dialog_border_and_preserves_row_facts() {
    let mut overlay = overlay();
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("projects"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("org · read · 2 repos"), "{text}");
    assert!(
        text.contains("› Alpha"),
        "selection is a glyph as well as a colour: {text}"
    );
    assert!(!text.contains('┌'), "no mini-window border: {text}");
}

#[test]
fn selection_roles_use_tokens_and_keep_the_pointer_glyph() {
    use crate::tui::theme::{Palette, Tokens};
    use ratatui::style::Color;

    let colored = Tokens::for_palette(Palette::Dark);
    let plain = Tokens::for_palette(Palette::NoColor);

    assert_eq!(pointer_glyph(true), "› ");
    assert_eq!(pointer_glyph(false), "  ");
    assert_eq!(pointer_style(true, colored).fg, Some(colored.accent));
    assert_eq!(pointer_style(false, colored).fg, Some(colored.muted));
    let selected = name_style(true, colored);
    assert_eq!(selected.bg, None, "selection is ink, not a fill");
    assert_ne!(
        selected.bg,
        Some(colored.selected_bg),
        "the orange band came back"
    );
    assert_eq!(selected.fg, Some(colored.accent));
    assert_ne!(
        selected.fg,
        Some(colored.selected_fg),
        "near-black ink would vanish"
    );
    assert!(
        selected.add_modifier.contains(Modifier::BOLD),
        "BOLD survives NO_COLOR"
    );
    assert_eq!(name_style(false, colored).fg, Some(colored.muted));

    // Under NO_COLOR the colour disappears but the glyph does not.
    assert_eq!(pointer_style(true, plain).fg, Some(Color::Reset));
    assert_eq!(name_style(true, plain).fg, Some(Color::Reset));
    assert_eq!(pointer_glyph(true), "› ");
}
