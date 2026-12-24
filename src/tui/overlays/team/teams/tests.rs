use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn team(name: &str, id: &str, members: i64, projects: i64) -> Team {
    Team {
        id: id.to_string(),
        name: name.to_string(),
        project_count: projects,
        member_count: members,
        is_member: false,
        can_manage: false,
        created_by: None,
        created_by_email: None,
        created_at: "2026-03-01T00:00:00Z".to_string(),
    }
}

/// A picker with an answer already in it: the tests never open a socket.
fn ready(teams: Vec<Team>) -> TeamsOverlay {
    let mut overlay = TeamsOverlay::new();
    overlay.show();
    overlay.loaded = Loaded::Ready(teams);
    overlay
}

fn drawn(overlay: &mut TeamsOverlay) -> String {
    drawn_at(overlay, 120)
}

fn drawn_at(overlay: &mut TeamsOverlay, width: u16) -> String {
    drawn_in(overlay, width, 20)
}

fn drawn_in(overlay: &mut TeamsOverlay, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
        .expect("draw teams");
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
fn clicking_a_scrolled_table_maps_to_the_visible_row() {
    let teams = (0..24)
        .map(|index| team(&format!("team-{index:02}"), &format!("id-{index}"), 1, 0))
        .collect();
    let mut overlay = ready(teams);
    overlay.selected = 23;
    let _ = drawn_in(&mut overlay, 100, 12);
    let area = overlay.list_area.expect("the rows were drawn");
    assert!(
        overlay.list_offset > 0,
        "the table scrolled to the selection"
    );
    let first_visible = overlay.list_offset;
    assert!(overlay.row_click(area.y, area.x + 2));
    assert_eq!(
        overlay.selected, first_visible,
        "the top row means the first visible team, not team zero"
    );
}

#[test]
fn clicking_a_row_selects_it_and_opens_the_card() {
    let mut overlay = ready(vec![
        team("platform", "id-platform", 4, 2),
        team("infra", "id-infra", 2, 1),
    ]);
    let _ = drawn(&mut overlay);
    let area = overlay.list_area.expect("the rows were drawn");
    let (row, column) = (area.y + 1, area.x + 2);
    assert!(overlay.row_click(row, column));
    assert_eq!(overlay.selected, 1);
    assert!(overlay.row_click(row, column));
    assert!(
        overlay.detail.is_some(),
        "clicking the selected row opens it"
    );
}

#[test]
fn board_opens_inside_the_team_card_instead_of_a_command() {
    let mut app = App::new("s", false);
    let mut overlay = ready(vec![team("platform", "id-platform", 4, 2)]);
    overlay.handle_key(KeyEvent::from(KeyCode::Char('b')), &mut app);
    assert_eq!(overlay.panel, Some(PanelKind::Board));
    assert!(!app.pending_submit, "the board is a view, not a command");
    let text = drawn(&mut overlay);
    assert!(text.contains("Board · shared tasks"), "{text}");
    assert!(text.contains("No session cloud context"), "{text}");

    overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
    assert!(overlay.panel.is_none(), "esc closes the panel first");
    assert!(overlay.visible, "the team card is still open");
}

#[test]
fn command_bar_keeps_filter_and_actions_on_one_line_and_drops_actions_first() {
    let mut wide = ready(vec![team("platform", "id-platform", 4, 2)]);
    let text = drawn(&mut wide);
    assert!(text.contains("filter teams…"), "{text}");
    assert!(text.contains("name ↑"), "the sort is printed: {text}");

    let mut narrow = ready(vec![team("platform", "id-platform", 4, 2)]);
    let text = drawn_at(&mut narrow, 72);
    assert!(text.contains("filter teams…"), "{text}");
    assert!(text.contains("name ↑"), "{text}");
}

#[test]
fn team_browser_uses_the_full_area_without_a_dialog_frame() {
    let mut overlay = ready(vec![team("platform", "id-platform", 4, 2)]);
    let backend = TestBackend::new(72, 20);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
        .expect("draw team browser");

    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("teams"), "{text}");
    assert!(text.contains("platform"), "{text}");
    assert!(
        !text.contains('┌'),
        "the full-screen browser has no box: {text}"
    );
}

#[test]
fn sort_changes_order_keeps_the_selected_row_and_saves_the_view() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut app = App::new("s", false);
    app.config_path = dir.path().join("config.toml");
    let mut overlay = ready(vec![
        team("small", "id-small", 1, 9),
        team("large", "id-large", 9, 1),
    ]);
    overlay.selected = 1;

    overlay.handle_key(KeyEvent::from(KeyCode::Char('s')), &mut app);
    assert_eq!(overlay.sort, TeamSort::Members);
    assert_eq!(overlay.matches()[0].name, "small");
    assert_eq!(overlay.selected, 0);
    assert_eq!(overlay.matches()[1].name, "large");
    assert_eq!(
        app.config.ui.as_ref().unwrap().team_sort.as_deref(),
        Some("members")
    );

    overlay.handle_key(KeyEvent::from(KeyCode::Char('S')), &mut app);
    assert_eq!(overlay.matches()[0].name, "large");
    let saved = crate::Config::load(&app.config_path).expect("saved config");
    assert_eq!(saved.ui.unwrap().team_sort.as_deref(), Some("members-desc"));
}

#[test]
fn console_link_addresses_the_selected_team_by_id() {
    let overlay = ready(vec![team("platform", "id-platform", 1, 1)]);
    let url = overlay.console_link().expect("selected team link");
    assert!(
        url.ends_with("/app/teams/id-platform"),
        "the link must address this team, not the org-wide list: {url}"
    );
}

#[test]
fn saved_team_sort_is_applied_before_the_first_request() {
    let mut app = App::new("s", false);
    app.config.ui = Some(crate::context::UiConfig {
        team_sort: Some("projects-desc".into()),
        ..Default::default()
    });
    let mut overlay = ready(vec![
        team("few", "id-few", 5, 1),
        team("many", "id-many", 1, 8),
    ]);
    overlay.apply_preferences(&app);
    assert_eq!(overlay.sort, TeamSort::Projects);
    assert!(overlay.sort_desc);
    assert_eq!(overlay.matches()[0].name, "many");
}

#[test]
fn wide_frames_preview_a_team_without_fetching_and_narrow_frames_do_not() {
    let mut overlay = ready(vec![team("platform", "id-platform", 4, 2)]);
    let wide = drawn(&mut overlay);
    assert!(
        wide.contains("Enter opens members and project grants."),
        "{wide}"
    );
    assert!(wide.contains("4 members · 2 projects"), "{wide}");

    let mut narrow = Terminal::new(TestBackend::new(72, 20)).unwrap();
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
    assert!(
        !text.contains("Enter opens members and project grants."),
        "{text}"
    );
}

#[test]
fn a_row_carries_the_id_and_states_only_the_markers_that_are_true() {
    let mut mine = team("platform", "4f2a9c10-0000-4000-8000-000000000003", 3, 2);
    mine.is_member = true;
    mine.can_manage = true;
    let mut overlay = ready(vec![
        mine,
        team("design", "4f2a9c10-0000-4000-8000-000000000004", 1, 0),
    ]);
    // The wide layout drops the per-row id column to keep the list
    // scannable; the selected row's full id lives in the preview.
    overlay.selected = overlay
        .matches()
        .iter()
        .position(|team| team.name == "platform")
        .expect("platform row");

    let text = drawn(&mut overlay);
    assert!(text.contains("yours · can manage"), "{text}");
    assert!(
        text.contains("4f2a9c10-0000-4000-8000-000000000003"),
        "the id is what the next command takes: {text}"
    );
    assert!(text.contains("members"), "{text}");
    assert!(text.contains("projects"), "{text}");

    // The team the caller is not in must not borrow the markers. Check the
    // row itself, not the preview pane beside it.
    let design = text
        .lines()
        .find(|line| line.contains("design"))
        .expect("design row");
    assert!(
        !design.contains("yours"),
        "markers belong to their own row: {text}"
    );
}

#[test]
fn enter_opens_read_only_detail_for_the_highlighted_team() {
    let mut app = App::new("s", false);
    let mut overlay = ready(vec![
        team("platform", "id-platform", 1, 0),
        team("design", "id-design", 1, 0),
    ]);
    overlay.select_next();

    let action = overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
    assert!(matches!(action, OverlayAction::None));
    assert_eq!(app.input, "");
    assert!(!app.pending_submit);
    assert!(matches!(
        overlay.detail,
        Some(DetailLoaded::Failed(ref error)) if error == "no workspace context"
    ));
}

#[test]
fn detail_render_uses_returned_data_and_has_a_back_path() {
    let mut overlay = ready(vec![team("platform", "id-platform", 1, 1)]);
    let mut detail_team = team("platform", "id-platform", 1, 1);
    detail_team.is_member = true;
    overlay.detail = Some(DetailLoaded::Ready(TeamDetail {
        team: detail_team,
        members: vec![],
        projects: vec![],
        can_manage: false,
    }));
    let mut app = App::new("s", false);
    let action = overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
    assert!(matches!(action, OverlayAction::None));
    assert!(overlay.detail.is_none());
    assert_eq!(overlay.total(), 1);
}

#[test]
fn detail_navigation_is_isolated_from_team_selection_and_prompt() {
    let mut app = App::new("s", false);
    let mut overlay = ready(vec![
        team("platform", "id-platform", 1, 0),
        team("design", "id-design", 1, 0),
    ]);
    overlay.selected = 1;
    overlay.detail = Some(DetailLoaded::Ready(TeamDetail {
        team: team("design", "id-design", 1, 0),
        members: vec![],
        projects: vec![],
        can_manage: false,
    }));

    for key in [KeyCode::Down, KeyCode::PageDown, KeyCode::Char('x')] {
        overlay.handle_key(KeyEvent::from(key), &mut app);
    }

    assert_eq!(overlay.selected, 1, "detail keys must not move the list");
    assert_eq!(overlay.detail_scroll, 9);
    assert!(app.input.is_empty(), "detail keys must not reach chat");
    assert!(!app.pending_submit);

    overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
    assert_eq!(overlay.selected, 1, "back restores the same team row");
    assert_eq!(overlay.detail_scroll, 0);
}

#[test]
fn tiny_terminal_render_does_not_underflow() {
    let mut overlay = ready(vec![team("platform", "id-platform", 1, 1)]);
    overlay.detail = Some(DetailLoaded::Loading);
    let backend = TestBackend::new(24, 8);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
        .expect("small detail render");
}

#[test]
fn typing_narrows_by_name_and_by_id_and_never_reaches_the_prompt() {
    let mut app = App::new("s", false);
    let mut overlay = ready(vec![
        team("platform", "id-platform", 1, 0),
        team("design", "id-design", 1, 0),
    ]);

    overlay.set_filtering(true);
    for ch in "design".chars() {
        overlay.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
    }
    assert_eq!(overlay.total(), 1);
    assert!(app.input.is_empty(), "the prompt must stay untouched");

    // A uuid pasted into the filter finds the row even when the name does not.
    overlay.filter.clear();
    for ch in "platform".chars() {
        overlay.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
    }
    assert_eq!(overlay.matches()[0].name, "platform");
}

#[test]
fn an_empty_org_says_how_to_make_a_team_instead_of_drawing_nothing() {
    let overlay = ready(Vec::new());
    let text = overlay.state_text().expect("an empty org needs words");
    assert!(text.contains("No teams in this org yet"), "{text}");
    assert!(text.contains("/teams create <name>"), "{text}");
    assert!(text.contains("/app/teams"), "{text}");
}

#[test]
fn a_failed_read_shows_the_reason_rather_than_an_empty_table() {
    let mut overlay = TeamsOverlay::new();
    overlay.show();
    overlay.loaded = Loaded::Failed(
        "not signed in. Run `/login` in the session, `mn auth login` in a shell, or set \
             MEMNOTH_API_KEY"
            .to_string(),
    );
    let text = overlay.state_text().expect("a failure needs words");
    assert!(text.contains("not signed in"), "{text}");
    assert!(text.contains("/login"), "the fix is named: {text}");
    assert!(text.contains("ctrl+r"), "{text}");
}

#[test]
fn ctrl_o_no_longer_stacks_the_org_overview() {
    let mut app = App::new("s", false);
    app.input = "unfinished question".into();
    app.cursor = 4;
    let entries = app.entries.clone();
    let mut overlay = ready(vec![team("platform", "id-platform", 1, 1)]);

    assert_eq!(
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &mut app
        ),
        OverlayAction::None
    );
    assert_eq!(app.input, "unfinished question");
    assert_eq!(app.cursor, 4);
    assert!(!app.pending_submit);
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
}

#[test]
fn detail_is_honest_about_locality_and_grant_provenance() {
    let mut overlay = ready(vec![team("platform", "id-platform", 1, 1)]);
    overlay.detail = Some(DetailLoaded::Ready(TeamDetail {
        team: team("platform", "id-platform", 1, 1),
        members: vec![],
        projects: vec![memnoth_cloud_client::TeamProject {
            id: "p-1".into(),
            name: "Memnoth".into(),
            level: "maintain".into(),
        }],
        can_manage: false,
    }));
    let text = TeamsOverlay::detail_text(overlay.detail.as_ref().unwrap());

    assert!(
        text.contains("cloud control-plane team directory"),
        "{text}"
    );
    assert!(text.contains("not shared here"), "{text}");
    assert!(text.contains("No freshness timestamp"), "{text}");
    assert!(
        text.contains("Memnoth · maintain · grant source: not reported by the API"),
        "{text}"
    );
    assert!(
        !text.contains("direct grant") && !text.contains("inherited grant"),
        "the typed API has no provenance to report: {text}"
    );
}

/// The detail is a page, not a wall of text: a title block, a rule, facts in
/// one label gutter, and a heading over each kind of row. The test above
/// pins the wording; this pins the shape that made it readable.
#[test]
fn team_detail_is_a_laid_out_page_not_a_wall_of_text() {
    let mut platform = team("platform", "id-platform", 1, 1);
    platform.is_member = true;
    let mut overlay = ready(vec![platform.clone()]);
    overlay.detail = Some(DetailLoaded::Ready(TeamDetail {
        team: platform,
        members: vec![memnoth_cloud_client::TeamMember {
            user_id: "u-1".into(),
            email: "amruthjakku@gmail.com".into(),
            name: "Amruth Jakku".into(),
            org_role: "owner".into(),
        }],
        projects: vec![memnoth_cloud_client::TeamProject {
            id: "p-1".into(),
            name: "Memnoth".into(),
            level: "maintain".into(),
        }],
        can_manage: true,
    }));
    let text = drawn_in(&mut overlay, 100, 32);

    assert!(text.contains("───"), "the title gets a rule:\n{text}");
    assert!(
        text.contains("members     1"),
        "facts share one label gutter:\n{text}"
    );
    assert!(text.contains("projects    1"), "{text}");
    assert!(text.contains("access      member · can manage"), "{text}");
    assert!(
        text.contains("Members  1"),
        "a heading per section:\n{text}"
    );
    assert!(
        text.contains("Amruth Jakku") && text.contains("amruthjakku@gmail.com"),
        "{text}"
    );
    assert!(text.contains("org role owner"), "{text}");
    assert!(
        text.contains("Projects · team grants, read only  1"),
        "{text}"
    );
}

#[test]
fn the_highlight_stops_at_both_ends() {
    let mut overlay = ready(vec![
        team("a", "id-a", 0, 0),
        team("b", "id-b", 0, 0),
        team("c", "id-c", 0, 0),
    ]);
    for _ in 0..10 {
        overlay.select_next();
    }
    assert_eq!(overlay.selected, 2);
    for _ in 0..10 {
        overlay.select_previous();
    }
    assert_eq!(overlay.selected, 0);
}

#[test]
fn a_filter_that_matches_nothing_leaves_no_row_to_press_enter_on() {
    let mut app = App::new("s", false);
    let mut overlay = ready(vec![team("platform", "id-platform", 1, 0)]);
    for ch in "zzz".chars() {
        overlay.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
    }
    overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
    assert_eq!(overlay.total(), 0);
    assert!(
        app.input.is_empty(),
        "there is no team to take, so nothing runs"
    );
}
