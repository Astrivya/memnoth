use super::*;
use crossterm::event::KeyModifiers;
use ratatui::style::Color;

/// Foreground of the first cell drawn with `symbol`, or `None`.
fn first_cell_fg(buffer: &ratatui::buffer::Buffer, symbol: &str) -> Option<Color> {
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            if buffer[(x, y)].symbol() == symbol {
                return Some(buffer[(x, y)].fg);
            }
        }
    }
    None
}

fn buffer_text(buffer: &ratatui::buffer::Buffer) -> String {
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
fn refresh_keeps_the_selected_run_when_a_child_is_added() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let root = delegator.root(None, "main", "parent run").unwrap();
    let sibling_root = delegator.root(None, "review", "another root").unwrap();
    let selected = delegator
        .spawn(Some(&root.agent_id), None, "scout", "selected child")
        .unwrap();

    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.tree_view = true;
    deck.refresh(&app);
    deck.selected = deck
        .ordered()
        .iter()
        .position(|child| child.agent_id == selected.agent_id)
        .unwrap();

    // Add a descendant to another branch while the selected run stays put.
    app.delegator
        .as_mut()
        .unwrap()
        .spawn(Some(&sibling_root.agent_id), None, "test", "new descendant")
        .unwrap();
    deck.refresh(&app);

    assert_eq!(
        deck.selected_child().map(|child| child.agent_id.as_str()),
        Some(selected.agent_id.as_str())
    );
}

#[test]
fn selected_run_inspector_names_the_persisted_state() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    delegator
        .root(None, "review", "inspect the change")
        .expect("run");
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);

    let details = deck.inspector_lines(&app).join("\n");
    assert!(details.contains("waiting"), "{details}");
    assert!(details.contains("depth 0"), "{details}");
    assert!(details.contains("Recent activity"), "{details}");
    assert!(details.contains("Usage"), "{details}");

    deck.peeked = Some("{\"summary\": \"receipt visible\"}".to_string());
    let peek = deck.inspector_lines(&app).join("\n");
    assert!(peek.contains("receipt visible"), "{peek}");
    assert!(peek.contains("Inspect"), "{peek}");
}

#[test]
fn default_activity_shows_event_names_without_event_payloads() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let run = delegator
        .root(None, "review", "inspect the change")
        .unwrap();
    delegator
        .queue_attention(&run.agent_id, "question", "private prompt payload")
        .expect("attention event");
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);

    let run = deck.selected_child().unwrap();
    let events = app
        .delegator
        .as_ref()
        .unwrap()
        .read_log(&run.agent_id)
        .unwrap();
    let activity = AgentDeck::activity_lines(&events).join("\n");
    assert!(activity.contains("attention.queued"), "{activity}");
    assert!(!activity.contains("private prompt payload"), "{activity}");
}

#[test]
fn explicit_refresh_updates_roster_and_keeps_selected_identity() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let first = delegator.root(None, "first", "first task").unwrap();
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);
    app.delegator
        .as_mut()
        .unwrap()
        .root(None, "second", "second task")
        .unwrap();

    deck.handle_key(KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE), &mut app);

    assert_eq!(deck.children.len(), 2);
    assert_eq!(deck.selected_child().unwrap().agent_id, first.agent_id);
}

#[test]
fn stop_and_revive_keys_only_change_the_selected_run() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let selected = delegator.root(None, "selected", "selected task").unwrap();
    let sibling = delegator.root(None, "sibling", "sibling task").unwrap();
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);
    deck.selected = deck
        .visible()
        .iter()
        .position(|child| child.agent_id == selected.agent_id)
        .unwrap();

    deck.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &mut app,
    );
    assert_eq!(
        app.delegator
            .as_ref()
            .unwrap()
            .registry()
            .get(&selected.agent_id)
            .unwrap()
            .status,
        memnoth_agent::RunStatus::Cancelled
    );
    assert_eq!(
        app.delegator
            .as_ref()
            .unwrap()
            .registry()
            .get(&sibling.agent_id)
            .unwrap()
            .status,
        memnoth_agent::RunStatus::Pending
    );

    deck.handle_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &mut app,
    );
    assert_eq!(
        app.delegator
            .as_ref()
            .unwrap()
            .registry()
            .get(&selected.agent_id)
            .unwrap()
            .status,
        memnoth_agent::RunStatus::Pending
    );
}

#[test]
fn enter_opens_the_selected_run_as_a_conversation_without_touching_the_draft() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let _first = delegator.root(None, "first", "first task").unwrap();
    let second = delegator.root(None, "second", "second task").unwrap();
    let mut app = App::new("s", false);
    app.input = "preserve this parent draft".to_string();
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);
    deck.selected = deck
        .visible()
        .iter()
        .position(|child| child.agent_id == second.agent_id)
        .unwrap();

    let action = deck.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);

    assert_eq!(action, OverlayAction::Push(OverlayKind::Focus));
    assert_eq!(app.focus_agent.as_deref(), Some(second.agent_id.as_str()));
    assert_eq!(app.input, "preserve this parent draft");

    // `d` remains the read-only audit page for the same run.
    deck.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &mut app,
    );
    assert!(deck.detail_open);
    assert_eq!(
        deck.detail_run_id.as_deref(),
        Some(second.agent_id.as_str())
    );
    deck.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(!deck.detail_open);
    deck.handle_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &mut app,
    );
    assert!(deck.steer_open);
    assert_eq!(deck.steer.target.as_deref(), Some(second.agent_id.as_str()));
}

#[test]
fn roster_navigation_supports_home_end_and_page_keys() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    for index in 0..12 {
        delegator
            .root(None, &format!("agent-{index}"), "task")
            .unwrap();
    }
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);

    deck.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &mut app);
    assert_eq!(deck.selected, 11);
    deck.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE), &mut app);
    assert_eq!(deck.selected, 3);
    deck.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE), &mut app);
    assert_eq!(deck.selected, 0);
    deck.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &mut app,
    );
    assert_eq!(deck.selected, 8);
}

#[test]
fn narrow_roster_uses_two_lines_per_run_without_clipping_the_task_row() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    delegator
        .root(None, "scout", "inspect the narrow terminal layout")
        .unwrap();
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);

    let backend = ratatui::backend::TestBackend::new(60, 24);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw narrow agent deck");
    let buffer = terminal.backend().buffer();
    let text = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("scout"), "{text}");
    assert!(
        text.contains("inspect the narrow terminal layout"),
        "{text}"
    );
    assert!(text.contains("Task"), "{text}");
}

#[test]
fn inspector_scrolls_a_long_dossier_with_keys_and_wheel() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let long_task = format!("mapping task {}", "detail ".repeat(500));
    delegator
        .root(None, "explore", &long_task)
        .expect("long run");
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);
    let backend = ratatui::backend::TestBackend::new(100, 24);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw long inspector");
    assert!(
        deck.inspector_max_scroll > 0,
        "long task must overflow the inspector"
    );
    let ctrl = KeyModifiers::CONTROL;
    deck.handle_key(KeyEvent::new(KeyCode::PageDown, ctrl), &mut app);
    assert!(deck.inspector_scroll > 0);
    let scrolled = deck.inspector_scroll;
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw scrolled inspector");
    assert_eq!(deck.inspector_scroll, scrolled);
    deck.handle_key(KeyEvent::new(KeyCode::Home, ctrl), &mut app);
    assert_eq!(deck.inspector_scroll, 0);
    deck.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 80,
            row: 10,
            modifiers: KeyModifiers::NONE,
        },
        &mut app,
    );
    assert!(deck.inspector_scroll > 0, "wheel scrolls the inspector");
}

#[test]
fn wide_deck_uses_a_borderless_roster_and_selected_run_rail() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    delegator
        .root(None, "review", "inspect the selected run")
        .unwrap();
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);

    let backend = ratatui::backend::TestBackend::new(120, 32);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw wide agent deck");
    let buffer = terminal.backend().buffer();
    let text = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert!(text.contains("Agent Deck"), "{text}");
    assert!(text.contains("INSPECTOR"), "{text}");
    assert!(text.contains("Recent activity"), "{text}");
    assert!(!text.contains('┌') && !text.contains('┐'), "{text}");
    assert!(
        text.contains("1 run · active 0 · waiting 1 · done 0 · tokens —"),
        "{text}"
    );
}

#[test]
fn high_fanout_roster_window_is_bounded_and_keeps_selection_visible() {
    let middle = AgentDeck::row_window(10_000, 5_000, 12);
    assert_eq!(middle.len(), 12);
    assert!(middle.contains(&5_000));

    let end = AgentDeck::row_window(10_000, 9_999, 12);
    assert_eq!(end, 9_988..10_000);

    assert_eq!(AgentDeck::row_window(10, 0, 0), 0..0);

    let window = AgentDeck::row_window(100, 48, 12);
    assert_eq!(window.len(), 12);
    assert!(window.contains(&48));
    assert_eq!(window, 42..54);
}

#[test]
fn high_fanout_window_resolves_only_the_requested_filtered_rows() {
    let mut deck = AgentDeck::new();
    deck.children = (0..1_000)
        .map(|index| ChildInfo {
            agent_id: format!("run-{index}"),
            parent_id: None,
            root_id: None,
            session_id: None,
            role: "scout".to_string(),
            task: if index == 999 {
                "needle at the end".to_string()
            } else {
                format!("task {index}")
            },
            status: AgentStatus::Running,
            spawn_seq: index,
            depth: 0,
            model: None,
            worktree: None,
            unread: false,
            remote: false,
            activity: Vec::new(),
            usage: None,
            started_ms: None,
            finished_ms: None,
            current: None,
        })
        .collect();
    deck.rebuild_order();
    deck.rebuild_filter();

    let rows: Vec<(usize, String)> = deck
        .visible_window(490..502)
        .map(|(index, child)| (index, child.agent_id.clone()))
        .collect();
    assert_eq!(rows.len(), 12);
    assert_eq!(rows.first().unwrap(), &(490, "run-490".to_string()));
    assert_eq!(rows.last().unwrap(), &(501, "run-501".to_string()));
    assert!(deck.visible_window(usize::MAX..usize::MAX).next().is_none());

    deck.query = "needle".to_string();
    deck.rebuild_filter();
    let filtered: Vec<(usize, String)> = deck
        .visible_window(0..12)
        .map(|(index, child)| (index, child.agent_id.clone()))
        .collect();
    assert_eq!(filtered, vec![(0, "run-999".to_string())]);
}

#[test]
fn changing_flat_tree_order_keeps_the_same_run_selected() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let root = delegator.root(None, "main", "parent run").unwrap();
    delegator.root(None, "review", "another root").unwrap();
    let child = delegator
        .spawn(Some(&root.agent_id), None, "scout", "nested run")
        .unwrap();
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);
    deck.selected = deck
        .ordered()
        .iter()
        .position(|run| run.agent_id == child.agent_id)
        .unwrap();

    deck.handle_key(
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
        &mut app,
    );

    assert!(deck.tree_view);
    assert_eq!(deck.selected, 1, "child moves ahead of the later root");
    assert_eq!(
        deck.selected_child().map(|run| run.agent_id.as_str()),
        Some(child.agent_id.as_str())
    );
}

#[test]
fn tree_order_keeps_each_child_inside_its_actual_parent_group() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let first = delegator.root(None, "first", "first root").unwrap();
    let second = delegator.root(None, "second", "second root").unwrap();
    let first_child = delegator
        .spawn(Some(&first.agent_id), None, "child", "belongs to first")
        .unwrap();
    let second_child = delegator
        .spawn(Some(&second.agent_id), None, "child", "belongs to second")
        .unwrap();
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.tree_view = true;
    deck.refresh(&app);

    let order: Vec<&str> = deck
        .ordered()
        .iter()
        .map(|run| run.agent_id.as_str())
        .collect();
    assert_eq!(
        order,
        vec![
            first.agent_id.as_str(),
            first_child.agent_id.as_str(),
            second.agent_id.as_str(),
            second_child.agent_id.as_str(),
        ]
    );
}

#[test]
fn search_filters_roster_and_preserves_the_selected_run_on_refresh() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let first = delegator
        .root(None, "review", "inspect the API")
        .expect("first run");
    delegator
        .root(None, "builder", "update the docs")
        .expect("second run");
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);

    deck.handle_key(
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        &mut app,
    );
    for ch in "api".chars() {
        deck.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &mut app,
        );
    }

    assert_eq!(deck.visible().len(), 1);
    assert_eq!(
        deck.selected_child().map(|run| run.agent_id.as_str()),
        Some(first.agent_id.as_str())
    );
    deck.refresh(&app);
    assert_eq!(deck.selected, 0);
    assert_eq!(deck.visible().len(), 1);

    deck.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(!deck.searching);
    assert!(deck.query.is_empty());
    assert_eq!(deck.visible().len(), 2);
    assert!(matches!(
        deck.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app),
        OverlayAction::Close
    ));
}

/// Search Esc restores the pre-search selection (by run), instead of
/// dropping the cursor on row 0 of the unfiltered roster.
#[test]
fn search_esc_restores_the_pre_search_selection() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    delegator
        .root(None, "review", "inspect the API")
        .expect("first run");
    let second = delegator
        .root(None, "builder", "update the docs")
        .expect("second run");
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);
    deck.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &mut app);
    assert_eq!(
        deck.selected_child().map(|run| run.agent_id.as_str()),
        Some(second.agent_id.as_str())
    );

    deck.handle_key(
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        &mut app,
    );
    for ch in "api".chars() {
        deck.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &mut app,
        );
    }
    assert_eq!(deck.visible().len(), 1);

    deck.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(!deck.searching);
    assert!(deck.query.is_empty());
    assert_eq!(
        deck.selected_child().map(|run| run.agent_id.as_str()),
        Some(second.agent_id.as_str()),
        "esc returns to the run search found selected"
    );
}

#[test]
fn opening_attention_keeps_it_pending_until_focus_sends_a_response() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let child = delegator
        .root(None, "review", "inspect the change")
        .expect("child run");
    let request = delegator
        .queue_attention(&child.agent_id, "question", "Which API should I check?")
        .expect("attention request");

    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.mode = Mode::Inbox;

    let action = deck.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);

    assert!(matches!(action, OverlayAction::Push(OverlayKind::Focus)));
    assert_eq!(app.focus_agent.as_deref(), Some(child.agent_id.as_str()));
    assert_eq!(app.focus_attention.as_deref(), Some(request.id.as_str()));
    assert_eq!(app.delegator.as_ref().unwrap().attention(), &[request]);
}

#[test]
fn inbox_search_filters_source_requests_and_enter_opens_the_matching_request() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let billing = delegator
        .root(None, "review", "check billing")
        .expect("billing run");
    let first = delegator
        .queue_attention(&billing.agent_id, "permission", "Allow database migration?")
        .expect("permission request");
    let api = delegator
        .root(None, "scout", "inspect API")
        .expect("API run");
    let second = delegator
        .queue_attention(
            &api.agent_id,
            "question",
            "Which endpoint should I inspect?",
        )
        .expect("question request");

    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.mode = Mode::Inbox;
    deck.handle_key(
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        &mut app,
    );
    for ch in "ENDPOINT".chars() {
        deck.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &mut app,
        );
    }

    deck.refresh_attention_filter(&app);
    assert_eq!(deck.attention_filter.source_indexes, vec![1]);
    deck.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
    assert!(!deck.searching, "first Enter commits the filter");
    let action = deck.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
    assert!(matches!(action, OverlayAction::Push(OverlayKind::Focus)));
    assert_eq!(app.focus_agent.as_deref(), Some(api.agent_id.as_str()));
    assert_eq!(app.focus_attention.as_deref(), Some(second.id.as_str()));
    let requests = app.delegator.as_ref().unwrap().attention();
    assert_eq!(requests, &[first, second]);
}

#[test]
fn inbox_search_backspace_clear_and_refresh_never_invent_or_resolve_requests() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let run = delegator.root(None, "reviewer", "check API").expect("run");
    let request = delegator
        .queue_attention(&run.agent_id, "question", "Which API?")
        .expect("request");
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.mode = Mode::Inbox;
    deck.handle_key(
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        &mut app,
    );
    for ch in "missing".chars() {
        deck.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &mut app,
        );
    }
    deck.refresh_attention_filter(&app);
    assert!(deck.attention_filter.source_indexes.is_empty());

    deck.handle_key(
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
        &mut app,
    );
    deck.refresh_attention_filter(&app);
    assert_eq!(deck.attention_filter.source_indexes, vec![0]);
    deck.on_tick(&mut app);
    assert_eq!(deck.inbox_selected, 0);
    assert_eq!(app.delegator.as_ref().unwrap().attention(), &[request]);

    deck.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(!deck.searching);
    assert!(deck.inbox_query.is_empty());
    deck.refresh_attention_filter(&app);
    assert_eq!(deck.attention_filter.source_indexes, vec![0]);
}

#[test]
fn inbox_filter_caches_large_source_indexes_and_bounds_the_viewport() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let run = delegator.root(None, "scout", "inbox fixture").expect("run");
    for index in 0..1_000 {
        let summary = if matches!(index, 0 | 500 | 999) {
            format!("match request {index}")
        } else {
            format!("request {index}")
        };
        delegator
            .queue_attention(&run.agent_id, "question", &summary)
            .expect("queue request");
    }
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.mode = Mode::Inbox;

    deck.refresh_attention_filter(&app);
    assert_eq!(deck.attention_filter.source_indexes.len(), 1_000);
    let window = AgentDeck::row_window(1_000, 500, 16);
    assert_eq!(window, 492..508);
    assert_eq!(
        &deck.attention_filter.source_indexes[window.clone()],
        &(492..508).collect::<Vec<_>>()
    );
    let allocation = deck.attention_filter.source_indexes.as_ptr();
    let rebuilds = deck.attention_filter.rebuilds;
    deck.refresh_attention_filter(&app);
    assert_eq!(
        deck.attention_filter.source_indexes.as_ptr(),
        allocation,
        "unchanged inbox and query reuse the cached index allocation"
    );
    assert_eq!(deck.attention_filter.rebuilds, rebuilds);

    let backend = ratatui::backend::TestBackend::new(100, 30);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("first cached render");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("second cached render");
    assert_eq!(
        deck.attention_filter.rebuilds, rebuilds,
        "rendering with a stable revision and query does not rebuild the filter"
    );

    app.delegator
        .as_mut()
        .unwrap()
        .queue_attention(&run.agent_id, "question", "request after cache")
        .expect("mutate inbox");
    deck.refresh_attention_filter(&app);
    assert_eq!(deck.attention_filter.rebuilds, rebuilds + 1);
    assert_eq!(deck.attention_filter.source_indexes.len(), 1_001);

    deck.inbox_query = "match".to_string();
    deck.refresh_attention_filter(&app);
    assert_eq!(deck.attention_filter.source_indexes, vec![0, 500, 999]);
    let filtered_window = AgentDeck::row_window(3, 2, 2);
    assert_eq!(filtered_window, 1..3);
    assert_eq!(
        &deck.attention_filter.source_indexes[filtered_window],
        &[500, 999]
    );
}

#[test]
fn inbox_refresh_keeps_selection_by_request_identity_when_source_indexes_shift() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let run = delegator
        .root(None, "scout", "inbox selection")
        .expect("run");
    let first = delegator
        .queue_attention(&run.agent_id, "question", "first")
        .expect("first request");
    let second = delegator
        .queue_attention(&run.agent_id, "question", "second")
        .expect("second request");
    let third = delegator
        .queue_attention(&run.agent_id, "question", "third")
        .expect("third request");
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.mode = Mode::Inbox;
    deck.refresh_attention_filter(&app);
    deck.inbox_selected = 2;
    deck.refresh_attention_filter(&app);

    app.delegator
        .as_mut()
        .unwrap()
        .take_attention(&first.id)
        .expect("remove the earlier request");
    app.delegator
        .as_mut()
        .unwrap()
        .queue_attention(&run.agent_id, "question", "fourth")
        .expect("append a request while preserving inbox length");
    deck.on_tick(&mut app);

    assert_eq!(deck.attention_filter.source_indexes.len(), 3);
    assert_eq!(deck.inbox_selected, 1);
    let selected_source = deck.attention_filter.source_indexes[deck.inbox_selected];
    assert_eq!(
        app.delegator.as_ref().unwrap().attention()[selected_source],
        third,
        "the selected request remains the same even when source indexes shift"
    );
    assert_ne!(
        app.delegator.as_ref().unwrap().attention()[selected_source],
        second,
        "selection must not silently stick to the old numeric index"
    );
}

#[test]
fn empty_attention_view_does_not_fall_back_to_the_roster() {
    let app = App::new("s", false);
    let mut deck = AgentDeck::new();
    deck.mode = Mode::Inbox;
    deck.refresh(&app);

    let backend = ratatui::backend::TestBackend::new(100, 30);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw agent deck");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("No requests waiting for you"), "{text}");
    assert!(!text.contains("No delegated runs yet"), "{text}");
}

#[test]
fn inbox_search_renders_an_explicit_empty_filter_result() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let run = delegator.root(None, "reviewer", "check API").expect("run");
    delegator
        .queue_attention(&run.agent_id, "question", "Which API?")
        .expect("request");
    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.mode = Mode::Inbox;
    deck.inbox_query = "absent".to_string();

    let backend = ratatui::backend::TestBackend::new(100, 30);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw agent deck");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("No requests match this search"), "{text}");
    assert!(text.contains("0 of 1"), "{text}");
}

#[test]
fn detail_renders_from_events_and_a_missing_result_is_not_recorded() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let run = delegator.root(None, "scout", "map the endpoints").unwrap();
    delegator.begin(&run.agent_id).unwrap();
    delegator
        .tool_boundary(&run.agent_id, "read_file src/auth.rs")
        .unwrap();

    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.refresh(&app);
    deck.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &mut app,
    );

    let overview = deck.detail_lines(&app).join("\n");
    assert!(overview.contains("map the endpoints"), "{overview}");
    assert!(overview.contains("[tool_use]"), "{overview}");
    assert!(!overview.to_lowercase().contains("reasoning"), "{overview}");
    assert!(!overview.to_lowercase().contains("thinking"), "{overview}");

    // The Activity page is the ordered event list, with typed states and
    // the tool name — never a fabricated thought.
    deck.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &mut app,
    );
    let activity = deck.detail_lines(&app).join("\n");
    assert!(activity.contains("[started"), "{activity}");
    assert!(activity.contains("[tool_use"), "{activity}");
    assert!(activity.contains("read_file — src/auth.rs"), "{activity}");
    assert!(!activity.to_lowercase().contains("reasoning"), "{activity}");
    assert!(!activity.to_lowercase().contains("thinking"), "{activity}");

    // No `run.done` was written, so the Result page says so honestly.
    deck.handle_key(
        KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE),
        &mut app,
    );
    assert_eq!(deck.detail_page, DetailPage::Result);
    assert_eq!(deck.detail_lines(&app), vec!["not recorded".to_string()]);

    let backend = ratatui::backend::TestBackend::new(100, 30);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw run detail");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("Overview"), "{text}");
    assert!(text.contains("Result"), "{text}");
    assert!(text.contains("not recorded"), "{text}");
    assert!(!text.to_lowercase().contains("reasoning"), "{text}");
}

#[test]
fn deny_is_recorded_in_the_child_log_instead_of_being_dropped() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let run = delegator.root(None, "review", "check the change").unwrap();
    let request = delegator
        .queue_attention(&run.agent_id, "permission", "Read private fixtures?")
        .unwrap();

    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.mode = Mode::Inbox;
    deck.refresh_attention_filter(&app);
    assert_eq!(deck.selected_attention(&app).unwrap().id, request.id);

    let action = deck.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &mut app,
    );

    assert_eq!(action, OverlayAction::None);
    assert!(
        app.delegator.as_ref().unwrap().attention().is_empty(),
        "the request is removed only after the decision is recorded"
    );
    let events = app
        .delegator
        .as_ref()
        .unwrap()
        .read_log(&run.agent_id)
        .unwrap();
    let decision = events
        .iter()
        .find(|event| event.event == "steer")
        .expect("a deny writes a steer decision to the child log");
    assert!(decision.detail.contains("deny"), "{}", decision.detail);
    assert!(decision.detail.contains(&request.id), "{}", decision.detail);
    assert_eq!(
        decision.state,
        memnoth_agent::delegate::event_schema::EventState::Steered
    );
    assert!(
        deck.review_notice
            .as_deref()
            .is_some_and(|n| n.contains("deny"))
    );
    assert!(
        app.focus_agent.is_none(),
        "a decision never silently opens focus"
    );
    assert!(
        app.entries
            .iter()
            .any(|entry| entry.role == EntryRole::Info && entry.text.contains("deny request"))
    );
}

#[test]
fn allow_once_records_only_the_selected_request() {
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
    let run = delegator.root(None, "review", "check the change").unwrap();
    let first = delegator
        .queue_attention(&run.agent_id, "permission", "Read fixtures?")
        .unwrap();
    let second = delegator
        .queue_attention(&run.agent_id, "question", "Which endpoint?")
        .unwrap();

    let mut app = App::new("s", false);
    app.delegator = Some(delegator);
    let mut deck = AgentDeck::new();
    deck.mode = Mode::Inbox;
    deck.refresh_attention_filter(&app);

    deck.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &mut app,
    );

    let remaining = app.delegator.as_ref().unwrap().attention();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, second.id);
    assert_ne!(remaining[0].id, first.id);
    let events = app
        .delegator
        .as_ref()
        .unwrap()
        .read_log(&run.agent_id)
        .unwrap();
    let decision = events.iter().find(|event| event.event == "steer").unwrap();
    assert!(
        decision.detail.contains("allow once"),
        "{}",
        decision.detail
    );
    assert!(decision.detail.contains(&first.id), "{}", decision.detail);
}

#[test]
fn steer_without_a_runtime_shows_not_wired_instead_of_a_dead_text_box() {
    let mut app = App::new("s", false);
    let mut deck = AgentDeck::new();
    deck.children = vec![ChildInfo {
        agent_id: "run-1".to_string(),
        parent_id: None,
        root_id: Some("run-1".to_string()),
        session_id: None,
        role: "scout".to_string(),
        task: "inspect the API".to_string(),
        status: AgentStatus::Running,
        spawn_seq: 1,
        depth: 0,
        model: None,
        worktree: None,
        unread: true,
        remote: false,
        activity: Vec::new(),
        usage: None,
        started_ms: None,
        finished_ms: None,
        current: None,
    }];
    deck.rebuild_order();
    deck.rebuild_filter();

    deck.handle_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &mut app,
    );

    assert!(deck.steer_open);
    assert!(!deck.steer.is_wired());
    assert!(deck.steer.not_wired.is_some());
    deck.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &mut app,
    );
    assert!(
        deck.steer.draft.is_empty(),
        "no text is accepted when not wired"
    );

    let backend = ratatui::backend::TestBackend::new(100, 30);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw not wired steer");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("status: not wired"), "{text}");
    assert!(text.contains("needs:"), "{text}");
    assert!(text.contains("meanwhile:"), "{text}");
}

#[test]
fn roster_and_inspector_show_usage_and_current_activity() {
    use crate::provider::SubagentUsage;
    let mut row = ChildInfo {
        agent_id: "run-usage".to_string(),
        parent_id: None,
        root_id: None,
        session_id: None,
        role: "scout".to_string(),
        task: "map the session endpoints".to_string(),
        status: AgentStatus::Done,
        spawn_seq: 1,
        depth: 1,
        model: Some("test-model".to_string()),
        worktree: None,
        unread: true,
        remote: true,
        activity: vec!["returned: mapped 4 endpoints".to_string()],
        usage: Some(SubagentUsage {
            tokens: 2_140,
            usd: 0.0,
            turns: 2,
            tool_calls: 2,
            estimated: true,
        }),
        started_ms: Some(1_000),
        finished_ms: Some(2_800),
        current: None,
    };
    row.status = AgentStatus::Running;
    row.current = Some("reading src/tui/app.rs".to_string());
    let mut deck = AgentDeck::new();
    deck.children = vec![row];
    deck.rebuild_order();
    deck.rebuild_filter();

    let app = App::new("s", false);
    let backend = ratatui::backend::TestBackend::new(120, 32);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw usage deck");
    let text = buffer_text(terminal.backend().buffer());
    assert!(text.contains("~2.1k tok"), "{text}");
    assert!(text.contains("reading src/tui/app.rs"), "{text}");
    assert!(text.contains("Usage"), "{text}");
    assert!(text.contains("test-model"), "{text}");
    assert!(!text.contains("▒"), "the meter uses the documented blocks");
}

#[test]
fn roster_status_glyphs_and_selected_role_use_semantic_tokens() {
    let t = tokens();
    let child = |id: &str, status: AgentStatus| ChildInfo {
        agent_id: id.to_string(),
        parent_id: None,
        root_id: None,
        session_id: None,
        role: "zulu".to_string(),
        task: "task".to_string(),
        status,
        spawn_seq: 0,
        depth: 0,
        model: None,
        worktree: None,
        unread: false,
        remote: false,
        activity: Vec::new(),
        usage: None,
        started_ms: None,
        finished_ms: None,
        current: None,
    };
    let mut deck = AgentDeck::new();
    deck.children = vec![
        child("running", AgentStatus::Running),
        child("done", AgentStatus::Done),
        child("failed", AgentStatus::Failed),
        child("waiting", AgentStatus::Waiting),
    ];
    deck.rebuild_order();
    deck.rebuild_filter();
    deck.selected = 0;

    let app = App::new("s", false);
    let backend = ratatui::backend::TestBackend::new(120, 24);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw tokenised roster");
    let buffer = terminal.backend().buffer();

    // Colour is decoration: the glyphs still name the phase, and only the
    // selected row's role reaches for the accent role. Selection is ink +
    // bold, never a separate marker glyph.
    assert_eq!(first_cell_fg(buffer, "z"), Some(t.accent));
    assert_eq!(first_cell_fg(buffer, "✓"), Some(t.success));
    assert_eq!(first_cell_fg(buffer, "✗"), Some(t.error));
    assert_eq!(first_cell_fg(buffer, "?"), Some(t.warning));
    assert_eq!(first_cell_fg(buffer, "│"), Some(t.border));
    let text = buffer_text(buffer);
    assert!(text.contains("running"), "{text}");
    assert!(text.contains("INSPECTOR"), "{text}");
}

#[test]
fn deck_title_band_and_inspector_use_quiet_labels_and_blank_lines() {
    let mut deck = AgentDeck::new();
    let child = |id: &str, status: AgentStatus| ChildInfo {
        agent_id: id.to_string(),
        parent_id: None,
        root_id: None,
        session_id: None,
        role: "scout".to_string(),
        task: "map the session endpoints".to_string(),
        status,
        spawn_seq: 0,
        depth: 0,
        model: None,
        worktree: None,
        unread: false,
        remote: false,
        activity: Vec::new(),
        usage: None,
        started_ms: None,
        finished_ms: None,
        current: None,
    };
    deck.children = vec![
        child("active-run", AgentStatus::Running),
        child("done-run", AgentStatus::Done),
    ];
    deck.rebuild_order();
    deck.rebuild_filter();

    let app = App::new("s", false);
    let backend = ratatui::backend::TestBackend::new(120, 32);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw structured deck");
    let buffer = terminal.backend().buffer();
    let text = buffer_text(buffer);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        text.contains("2 runs · active 1 · waiting 0 · done 1 · tokens —"),
        "{text}"
    );
    assert!(text.contains("Active"), "{text}");
    assert!(text.contains("Finished"), "{text}");
    assert!(text.contains("Runs 2"), "{text}");
    assert!(text.contains("Needs you 0"), "{text}");
    let inspector = lines
        .iter()
        .position(|line| line.contains("INSPECTOR"))
        .expect("inspector title");
    // The rail still draws on the same screen row, so check the inspector
    // half of the row rather than the whole line.
    let detail_row = (inspector + 1) as u16;
    let divider = lines[inspector]
        .chars()
        .position(|ch| ch == '│')
        .map(|index| index as u16 + 1)
        .unwrap_or(60)
        .min(buffer.area.width);
    let start = divider;
    let detail_blank =
        (start..buffer.area.width).all(|x| matches!(buffer[(x, detail_row)].symbol(), " " | "│"));
    assert!(
        detail_blank,
        "a blank row follows the inspector title: {text}"
    );
    // Only the right-hand dossier belongs to the inspector; the left rail
    // legitimately has rows on the same screen lines.
    fn dossier(line: &str) -> &str {
        line.split_once('│')
            .map(|(_, right)| right)
            .unwrap_or(line)
            .trim()
    }
    let task = lines
        .iter()
        .position(|line| dossier(line).starts_with("Task"))
        .expect("Task label");
    assert!(
        task > 0 && dossier(lines[task - 1]).is_empty(),
        "one blank row precedes Task: {text}"
    );
    assert!(
        !dossier(lines[task]).contains('─'),
        "quiet labels carry no rule: {text}"
    );
    assert!(
        !buffer
            .content()
            .iter()
            .any(|cell| cell.bg == tokens().selected_bg),
        "selection never paints a filled band"
    );
}

#[test]
fn screen_reader_plain_mode_writes_selection_and_status_as_words() {
    let mut deck = AgentDeck::new();
    deck.children = vec![ChildInfo {
        agent_id: "run-1".to_string(),
        parent_id: None,
        root_id: None,
        session_id: None,
        role: "scout".to_string(),
        task: "inspect the API".to_string(),
        status: AgentStatus::Running,
        spawn_seq: 1,
        depth: 0,
        model: None,
        worktree: None,
        unread: false,
        remote: false,
        activity: Vec::new(),
        usage: None,
        started_ms: None,
        finished_ms: None,
        current: None,
    }];
    deck.rebuild_order();
    deck.rebuild_filter();
    let mut app = App::new("s", false);
    app.screen_reader = crate::tui::app::ScreenReaderMode::Plain;

    let backend = ratatui::backend::TestBackend::new(100, 20);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| deck.render(frame, frame.area(), &app))
        .expect("draw plain deck");
    let text = buffer_text(terminal.backend().buffer());
    assert!(
        text.contains("sel"),
        "selection is a word, not a glyph: {text}"
    );
    assert!(text.contains("running"), "status is a word: {text}");
    assert!(!text.contains('›'), "no glyph-only selection cue: {text}");
}

#[test]
fn clipped_rows_back_up_to_a_word_boundary() {
    assert_eq!(
        truncate_row("map the session endpoints", 12),
        "map the…".to_string()
    );
    assert_eq!(
        truncate_row("E:\\GLS_Marketing", 8),
        "E:\\GLS_…".to_string()
    );
    assert_eq!(truncate_row("scout", 8), "scout".to_string());
}
