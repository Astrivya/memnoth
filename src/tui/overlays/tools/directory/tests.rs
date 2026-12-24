use super::*;
use crossterm::event::{KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use memnoth_cloud_client::ProjectInfo;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;
use std::sync::mpsc;

fn directory() -> DirectoryOverlay {
    let browser = ProjectBrowserOverlay::from_answer(&json!({"projects": [
            {"id": "p-1", "name": "Alpha", "visibility": "org", "access_level": "read", "repos": 2, "member_count": 5}
        ]}))
        .expect("project list");
    DirectoryOverlay::with_projects(browser)
}

fn drawn(directory: &mut DirectoryOverlay) -> String {
    let mut terminal = Terminal::new(TestBackend::new(100, 26)).expect("terminal");
    terminal
        .draw(|frame| directory.render(frame, frame.area(), &App::new("s", false)))
        .expect("draw directory");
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
fn tab_and_shift_tab_cycle_the_three_tabs_and_wrap() {
    let mut app = App::new("s", false);
    let mut directory = directory();

    assert_eq!(directory.tab, DirectoryTab::Projects);
    assert_eq!(
        directory.handle_key(KeyEvent::from(KeyCode::Tab), &mut app),
        OverlayAction::None
    );
    assert_eq!(directory.tab, DirectoryTab::Teams);
    directory.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
    assert_eq!(directory.tab, DirectoryTab::Organization);
    directory.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
    assert_eq!(directory.tab, DirectoryTab::Projects);
    directory.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
    assert_eq!(directory.tab, DirectoryTab::Organization);

    // The old Ctrl chords are aliases for the same tabs, not stack pushes.
    directory.handle_key(
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
        &mut app,
    );
    assert_eq!(directory.tab, DirectoryTab::Teams);
    directory.handle_key(
        KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
        &mut app,
    );
    assert_eq!(directory.tab, DirectoryTab::Projects);
}

#[test]
fn letters_are_verbs_and_slash_opens_the_filter() {
    let mut app = App::new("s", false);
    let mut directory = directory();

    // Alt digits are gone; a bare letter outside filter mode is a verb or
    // nothing, never filter text.
    directory.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT),
        &mut app,
    );
    assert_eq!(directory.tab, DirectoryTab::Projects);

    directory.handle_key(KeyEvent::from(KeyCode::Char('/')), &mut app);
    for ch in "Al".chars() {
        directory.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
    }
    let text = drawn(&mut directory);
    assert!(
        text.contains("/ Al"),
        "the filter shows what was typed: {text}"
    );
    assert_eq!(directory.tab, DirectoryTab::Projects);
}

#[test]
fn hidden_projects_reply_keeps_the_visible_tab_and_is_cached() {
    let mut app = App::new("s", false);
    let mut directory = directory();
    directory.projects = None;
    let (tx, rx) = mpsc::channel();
    directory.projects_rx = Some(rx);
    directory.tab = DirectoryTab::Teams;

    tx.send(Ok(ProjectsResponse {
        projects: vec![ProjectInfo {
            id: "p-2".into(),
            name: "Beta".into(),
            visibility: "org".into(),
            access_level: "read".into(),
            member_count: 3,
            repos: 1,
            created_at: "2026-01-01T00:00:00Z".into(),
        }],
    }))
    .expect("send the hidden reply");
    directory.on_tick(&mut app);

    assert_eq!(
        directory.tab,
        DirectoryTab::Teams,
        "the reply belongs to Projects, not the visible tab"
    );
    assert!(directory.projects.is_some());
    assert!(
        directory.projects_rx.is_none(),
        "the hidden reply was drained exactly once"
    );

    // Visiting Projects later uses the cached rows instead of fetching again.
    directory.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
    assert_eq!(directory.tab, DirectoryTab::Projects);
    assert!(directory.projects_rx.is_none(), "no second request");
    assert!(drawn(&mut directory).contains("Beta"));
}

#[test]
fn hidden_projects_failure_does_not_switch_the_visible_tab() {
    let mut app = App::new("s", false);
    let mut directory = directory();
    directory.projects = None;
    let (tx, rx) = mpsc::channel();
    directory.projects_rx = Some(rx);
    directory.tab = DirectoryTab::Teams;

    tx.send(Err("offline while reading projects".to_string()))
        .expect("send the hidden failure");
    directory.on_tick(&mut app);

    assert_eq!(directory.tab, DirectoryTab::Teams);
    assert!(directory.projects.is_none());
    assert_eq!(
        directory.projects_error.as_deref(),
        Some("offline while reading projects")
    );
}

#[test]
fn switching_tabs_keeps_each_tabs_filter_and_cursor() {
    let mut app = App::new("s", false);
    let mut directory = directory();
    directory.handle_key(KeyEvent::from(KeyCode::Char('/')), &mut app);
    for ch in "Al".chars() {
        directory.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
    }
    directory.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
    let before = drawn(&mut directory);

    directory.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
    directory.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
    let after = drawn(&mut directory);

    assert_eq!(before, after, "the projects tab kept its filter and rows");
}

#[test]
fn a_seeded_team_list_opens_on_teams_without_a_second_request() {
    let teams = TeamsOverlay::from_answer(&json!({
        "teams": [
            { "id": "t-1", "name": "Platform", "member_count": 2, "project_count": 1 }
        ]
    }))
    .expect("team list");
    let mut directory = DirectoryOverlay::with_teams(teams);
    assert_eq!(directory.tab, DirectoryTab::Teams);
    assert!(directory.teams.is_some());
    let text = drawn(&mut directory);
    assert!(text.contains("[ Teams ]"), "{text}");
    assert!(text.contains("Platform"), "{text}");
}

#[test]
fn clicking_a_tab_switches_the_directory() {
    let mut app = App::new("s", false);
    let mut directory = directory();
    // Rendering records where the strip was drawn; the click below lands on
    // the Teams label in the same row.
    let _ = drawn(&mut directory);
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 17,
        row: 1,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(directory.handle_mouse(click, &mut app), OverlayAction::None);
    assert_eq!(directory.tab, DirectoryTab::Teams);
}

#[test]
fn every_tab_names_itself_in_the_strip_without_colour() {
    let mut directory = directory();
    let text = drawn(&mut directory);
    assert!(text.contains("memnoth / directory"), "{text}");
    assert!(text.contains("[ Projects ]"), "{text}");
    assert!(text.contains("Teams"), "{text}");
    assert!(text.contains("Organization"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
}

#[test]
fn the_teams_page_prints_its_controls_and_create_opens_from_them() {
    let teams = TeamsOverlay::from_answer(&json!({
        "teams": [
            { "id": "t-1", "name": "Platform", "member_count": 2, "project_count": 1 }
        ]
    }))
    .expect("team list");
    let mut app = App::new("s", false);
    let mut directory = DirectoryOverlay::with_teams(teams);

    let text = drawn(&mut directory);
    assert!(text.contains("[n] new team"), "{text}");
    assert!(text.contains("[j] join code"), "{text}");
    assert!(!text.contains("CONTROLS"), "{text}");
    assert!(!text.contains("Alt+"), "{text}");

    assert_eq!(
        directory.handle_key(KeyEvent::from(KeyCode::Char('n')), &mut app),
        OverlayAction::None
    );
    assert!(directory.form.is_open());
    for ch in "Platform Team".chars() {
        directory.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
    }
    assert_eq!(
        directory.handle_key(KeyEvent::from(KeyCode::Enter), &mut app),
        OverlayAction::Close
    );
    assert_eq!(app.input, "/teams create Platform Team");
    assert!(app.pending_submit);
}

#[test]
fn clicking_a_printed_control_opens_it() {
    let teams = TeamsOverlay::from_answer(&json!({
        "teams": [
            { "id": "t-1", "name": "Platform", "member_count": 2, "project_count": 1 }
        ]
    }))
    .expect("team list");
    let mut app = App::new("s", false);
    let mut directory = DirectoryOverlay::with_teams(teams);
    let _ = drawn(&mut directory);
    // Chips occupy the two rows above the status line. The first chip
    // starts one cell in on row 23 of the 100x26 test terminal.
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 2,
        row: 23,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(directory.handle_mouse(click, &mut app), OverlayAction::None);
    assert!(directory.form.is_open());
    let text = drawn(&mut directory);
    assert!(text.contains("Create a team"), "{text}");
}

#[test]
fn the_org_controls_and_footer_fit_eighty_columns() {
    let mut directory = DirectoryOverlay::organization();
    directory.show();
    // Production opens through `on_open`, which builds the organization
    // overlay on first visit. `show` alone leaves the tab's fallback footer.
    directory.on_open(&mut App::new("s", false));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
    terminal
        .draw(|frame| directory.render(frame, frame.area(), &App::new("s", false)))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let text = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    // At 80 columns the chips wrap over two rows and the status line is
    // still one line; no verb is dropped for width.
    assert!(text.contains("[i] invite"), "{text}");
    assert!(text.contains("[p] projects"), "{text}");
    assert!(text.contains("/ filter"), "{text}");
    assert!(!text.contains("Alt+"), "{text}");
}

#[test]
fn the_org_page_prints_every_configuration_control() {
    let mut directory = DirectoryOverlay::organization();
    directory.show();
    let text = drawn(&mut directory);
    for control in [
        "[i] invite",
        "[a] add member",
        "[s] role",
        "[x] remove",
        "[w] withdraw",
        "[r] rename org",
        "[n] namespace",
        "[u] seats",
        "[y] sso",
    ] {
        assert!(text.contains(control), "missing {control}: {text}");
    }
}

#[test]
fn escape_closes_the_directory_without_touching_the_chat_draft() {
    let mut app = App::new("s", false);
    app.input = "keep me".into();
    let mut directory = directory();
    assert_eq!(
        directory.handle_key(KeyEvent::from(KeyCode::Esc), &mut app),
        OverlayAction::Close
    );
    assert_eq!(app.input, "keep me");
}
