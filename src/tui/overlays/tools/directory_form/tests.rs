use super::*;

fn app() -> App {
    App::new("s", false)
}

fn context() -> MenuContext {
    MenuContext {
        project: Some("p-1".to_string()),
        team: Some("t-1".to_string()),
        member: Some("u-1".to_string()),
        invite: Some("i-1".to_string()),
    }
}

#[test]
fn a_plain_verb_runs_without_a_field() {
    let mut app = app();
    let mut form = ActionForm::default();
    let action = table(DirectoryTab::Projects)
        .iter()
        .find(|action| matches!(action.input, Input::None) && action.risk == Risk::Normal)
        .expect("a plain verb");
    let result = form.begin(
        DirectoryTab::Projects,
        action.command,
        action.usage,
        &context(),
        &mut app,
    );
    assert_eq!(result, OverlayAction::Close);
    assert!(app.pending_submit);
    assert!(app.input.starts_with('/'));
}

#[test]
fn an_argument_field_prefills_the_selected_project() {
    let mut app = app();
    let mut form = ActionForm::default();
    form.begin(
        DirectoryTab::Projects,
        "projects rename",
        "rename <id> <name>",
        &context(),
        &mut app,
    );
    assert!(form.is_open());
    assert!(form.text.starts_with("p-1 "));
    form.handle_key(KeyEvent::from(KeyCode::Char('N')), &mut app);
    assert_eq!(form.text, "p-1 N");
}

#[test]
fn a_required_argument_is_not_sent_empty() {
    let mut app = app();
    let mut form = ActionForm::default();
    form.begin(
        DirectoryTab::Projects,
        "projects create",
        "create <name> [--visibility org|restricted]",
        &MenuContext::default(),
        &mut app,
    );
    let result = form.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
    assert_eq!(result, Some(OverlayAction::None));
    assert!(form.is_open());
    assert!(!app.pending_submit);
    assert!(form.notice.is_some());
}

#[test]
fn a_destructive_verb_asks_before_it_runs() {
    let mut app = app();
    let mut form = ActionForm::default();
    let destructive = table(DirectoryTab::Projects)
        .iter()
        .find(|action| action.risk == Risk::Destructive)
        .expect("a destructive verb");
    form.begin(
        DirectoryTab::Projects,
        destructive.command,
        destructive.usage,
        &context(),
        &mut app,
    );
    assert!(form.confirm);
    assert!(!app.pending_submit);
    form.handle_key(KeyEvent::from(KeyCode::Char('y')), &mut app);
    assert!(app.pending_submit);
    assert!(
        app.input
            .starts_with(&format!("/{} p-1", destructive.command))
    );
}

#[test]
fn esc_cancels_without_touching_the_composer() {
    let mut app = app();
    app.input = "draft".into();
    let mut form = ActionForm::default();
    form.begin(
        DirectoryTab::Teams,
        "teams create",
        "create <name>",
        &context(),
        &mut app,
    );
    form.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
    assert!(!form.is_open());
    assert_eq!(app.input, "draft");
}

#[test]
fn every_table_row_is_a_verb_of_its_tab() {
    for tab in DirectoryTab::ALL {
        let roots: &[&str] = match tab {
            DirectoryTab::Projects => &["projects"],
            DirectoryTab::Teams => &["teams", "team"],
            DirectoryTab::Organization => &["org"],
        };
        for action in table(tab) {
            assert!(
                roots.iter().any(|root| {
                    action.command == *root || action.command.starts_with(&format!("{root} "))
                }),
                "{:?} row {:?} names another tab's verb",
                tab,
                action.command
            );
        }
    }
}
