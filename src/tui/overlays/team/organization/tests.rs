use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn org() -> OrgInfo {
    OrgInfo {
        slug: "astrivya".into(),
        name: "Astrivya".into(),
        plan: "team".into(),
        role: "owner".into(),
        member_count: 4,
        seats_used: 4,
        seats: 10,
        team_count: 2,
        project_count: 3,
        unassigned_sessions: 0,
        created_at: "2026-01-01T00:00:00Z".into(),
    }
}

fn draw(state: OrgState) -> String {
    let mut overlay = OrganizationOverlay::new();
    overlay.show();
    overlay.state = state;
    // 24 rows is the height at which the operation strip exists; the
    // production gate is `MIN_HEIGHT_WITH_CONTROLS`.
    let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
        .unwrap();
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
fn overview_uses_only_returned_facts_and_is_unframed() {
    let text = draw(OrgState::Ready(org()));
    for fact in [
        "Astrivya",
        "astrivya",
        "owner",
        "team",
        "4 of 10 used",
        "members",
        "projects",
    ] {
        assert!(text.contains(fact), "missing {fact:?} in {text}");
    }
    assert!(
        !text.contains('┌'),
        "the page should not be a dialog: {text}"
    );
    assert!(text.contains("4 of 10 seats"), "{text}");
}

#[test]
fn zero_counts_are_presented_as_an_empty_organization() {
    let mut empty = org();
    empty.member_count = 0;
    empty.team_count = 0;
    empty.project_count = 0;
    empty.seats_used = 0;
    let text = draw(OrgState::Ready(empty));
    assert!(
        text.contains("no members, teams, or projects reported"),
        "{text}"
    );
    assert!(text.contains("members"));
    assert!(text.contains("teams"));
    assert!(text.contains("projects"));
}

#[test]
fn loading_offline_and_denied_states_are_truthful_and_retryable() {
    assert!(draw(OrgState::Loading).contains("Loading organization details"));
    let offline = OrgFailure::from_cloud(CloudError::NetworkError("connection refused".into()));
    let text = draw(OrgState::Failed(offline));
    assert!(text.contains("Offline"), "{text}");
    assert!(text.contains("Ctrl+R retries"), "{text}");

    let denied = OrgFailure::from_cloud(CloudError::ClientError {
        status: 403,
        message: "membership required".into(),
    });
    assert_eq!(denied.title, "Access denied");
}

#[test]
fn escape_closes_without_touching_chat_draft_or_transcript() {
    let mut overlay = OrganizationOverlay::new();
    overlay.show();
    overlay.state = OrgState::Ready(org());
    let mut app = App::new("session-1", false);
    app.input = "unfinished question".into();
    app.cursor = app.input.chars().count();
    let entries = app.entries.clone();
    app.name = "session-1".into();
    let action = overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
    assert_eq!(action, OverlayAction::Close);
    assert_eq!(app.input, "unfinished question");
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
    assert_eq!(app.name, "session-1");
}

fn chat_app() -> App {
    let mut app = App::new("session-1", false);
    app.input = "unfinished question".into();
    app.cursor = app.input.chars().count();
    app.name = "session-1".into();
    app
}

fn assert_chat_intact(app: &App, before: &[crate::tui::app::Entry]) {
    assert_eq!(app.input, "unfinished question");
    assert_eq!(app.name, "session-1");
    assert_eq!(
        app.entries
            .iter()
            .map(|entry| (entry.role, entry.text.as_str()))
            .collect::<Vec<_>>(),
        before
            .iter()
            .map(|entry| (entry.role, entry.text.as_str()))
            .collect::<Vec<_>>()
    );
    assert!(!app.pending_submit);
}

#[test]
fn t_is_not_a_second_stack_entry() {
    let mut overlay = OrganizationOverlay::new();
    overlay.show();
    overlay.state = OrgState::Ready(org());
    let mut app = chat_app();
    let entries = app.entries.clone();

    // Teams is a tab now. A bare letter must not push a second overlay on
    // top of the directory, which would make Esc unwind two screens.
    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Char('t')), &mut app),
        OverlayAction::None
    );
    assert_chat_intact(&app, &entries);
}

#[test]
fn p_key_opens_the_in_place_project_browser_and_es_returns_here() {
    let mut overlay = OrganizationOverlay::new();
    overlay.show();
    overlay.state = OrgState::Ready(org());
    let mut app = chat_app();
    let entries = app.entries.clone();

    // Simulate the worker reply landing: the real `on_tick` builds this
    // from the projects.list value; the construction is what this checks.
    overlay.projects = Some(
        ProjectBrowserOverlay::from_answer(&serde_json::json!({"projects": [
            {"id":"p-1", "name":"Alpha", "access_level":"read"}
        ]}))
        .expect("project list")
        .returning_to("org"),
    );
    assert!(overlay.projects.is_some());

    let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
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
    assert!(text.contains("Alpha"), "{text}");

    // Enter inspects, Esc leaves the detail, Esc again leaves the embedded
    // browser and returns to the still-open organization overview.
    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app),
        OverlayAction::None
    );
    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app),
        OverlayAction::None
    );
    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app),
        OverlayAction::None
    );
    assert!(overlay.projects.is_none(), "the overview is back");
    assert!(overlay.is_visible(), "the overview itself stayed open");
    assert_chat_intact(&app, &entries);
}

#[test]
fn no_role_grant_source_line_is_printed() {
    let text = draw(OrgState::Ready(org()));
    assert!(!text.contains("role grant source"), "{text}");
    assert!(!text.contains("not reported by the API"), "{text}");
}

#[test]
fn a_failed_projects_read_says_so_without_claiming_any_rows() {
    let mut overlay = OrganizationOverlay::new();
    overlay.show();
    overlay.state = OrgState::Ready(org());
    overlay.projects_error = Some("Offline: connection refused".into());
    let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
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
    assert!(text.contains("Projects unavailable"), "{text}");
    assert!(text.contains("Offline: connection refused"), "{text}");
    assert!(text.contains("Ctrl+R retries this read"), "{text}");
}

#[test]
fn a_long_person_row_cannot_shift_the_next_click_target() {
    let mut overlay = OrganizationOverlay::new();
    overlay.show();
    overlay.state = OrgState::Ready(org());
    overlay.members = Some(MembersResponse {
        members: vec![
            memnoth_cloud_client::Member {
                user_id: "u-1".into(),
                email: "a-very-long-address@somewhere.example.com".into(),
                name: "Amruth with a long display name".into(),
                role: "owner".into(),
                joined_at: String::new(),
                primary: true,
            },
            memnoth_cloud_client::Member {
                user_id: "u-2".into(),
                email: "priya@example.com".into(),
                name: "Priya".into(),
                role: "admin".into(),
                joined_at: String::new(),
                primary: false,
            },
        ],
        demo: false,
    });

    let backend = TestBackend::new(48, 28);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
        .unwrap();
    let area = overlay.list_area.expect("the people rows were drawn");
    let second = (0..48)
        .map(|x| terminal.backend().buffer()[(x, area.y + 1)].symbol())
        .collect::<String>();
    assert!(second.contains("Priya"), "one line is one person: {second}");
    assert!(overlay.row_click(area.y + 1, area.x + 1));
    assert_eq!(overlay.selected, 1);
}

#[test]
fn the_people_list_names_a_user_and_the_selection_moves() {
    let mut overlay = OrganizationOverlay::new();
    overlay.show();
    overlay.state = OrgState::Ready(org());
    overlay.members = Some(MembersResponse {
        members: vec![
            memnoth_cloud_client::Member {
                user_id: "u-1".into(),
                email: "amruth@example.com".into(),
                name: "Amruth".into(),
                role: "owner".into(),
                joined_at: String::new(),
                primary: true,
            },
            memnoth_cloud_client::Member {
                user_id: "u-2".into(),
                email: "priya@example.com".into(),
                name: "Priya".into(),
                role: "admin".into(),
                joined_at: String::new(),
                primary: false,
            },
        ],
        demo: false,
    });

    let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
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
    assert!(text.contains("PEOPLE"), "{text}");
    assert!(text.contains("amruth@example.com"), "{text}");
    assert!(text.contains("priya@example.com"), "{text}");
    assert_eq!(overlay.selected_member_id(), Some("u-1"));

    let mut app = App::new("s", false);
    overlay.handle_key(KeyEvent::from(KeyCode::Down), &mut app);
    assert_eq!(overlay.selected_member_id(), Some("u-2"));
}
