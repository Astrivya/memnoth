use super::*;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::backend::TestBackend;
use ratatui::style::Color;

fn cell_colors(buffer: &ratatui::buffer::Buffer, symbol: &str) -> Option<(Color, Color)> {
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            if buffer[(x, y)].symbol() == symbol {
                return Some((buffer[(x, y)].fg, buffer[(x, y)].bg));
            }
        }
    }
    None
}

fn app() -> App {
    App::new("s", false)
}

/// The teams list as `mn teams list --json` emits it.
fn teams_answer() -> Value {
    serde_json::json!({
        "teams": [
            { "id": "tm-1", "name": "platform", "member_count": 3, "project_count": 2,
              "is_member": true, "can_manage": false },
            { "id": "tm-2", "name": "design", "member_count": 1, "project_count": 0,
              "is_member": false, "can_manage": false }
        ]
    })
}

#[test]
fn the_teams_list_opens_a_window_whose_rows_run_the_real_verb() {
    let spec = PopoverOverlay::for_answer("teams.list", &teams_answer()).expect("a spec");
    assert_eq!(spec.title, "Teams (2)");
    assert!(spec.rows[0].detail.contains("3 members"));
    assert_eq!(
        spec.rows[0].action,
        Some(PopoverAction::Run("/teams members tm-1".into()))
    );
    assert_eq!(spec.transcript_line(), "teams (2) · 2 rows");
}

#[test]
fn an_empty_list_is_a_sentence_not_a_modal() {
    assert!(
        PopoverOverlay::for_answer("teams.list", &serde_json::json!({ "teams": [] })).is_none()
    );
    assert!(PopoverOverlay::for_answer("kg.status", &serde_json::json!({})).is_none());
}

#[test]
fn enter_on_a_row_handed_the_line_to_the_prompt_and_closed() {
    let mut app = app();
    let mut overlay =
        PopoverOverlay::new(PopoverOverlay::for_answer("teams.list", &teams_answer()).unwrap());
    overlay.show();

    let action = overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
    assert_eq!(action, OverlayAction::Close);
    assert_eq!(app.input, "/teams members tm-1");
    assert!(
        app.pending_submit,
        "the row runs the verb, not just fills it"
    );
}

#[test]
fn project_enter_inspects_and_u_is_the_explicit_scope_change() {
    let data = serde_json::json!({
        "projects": [{ "id": "p-1", "name": "payments", "visibility": "restricted" }]
    });
    let mut app = app();
    let mut overlay = PopoverOverlay::new(
        PopoverOverlay::for_answer("projects.list", &data).expect("project list"),
    );
    overlay.show();

    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app),
        OverlayAction::None
    );
    assert!(
        app.input.is_empty(),
        "inspection must not change filing scope"
    );
    assert!(
        overlay
            .status
            .as_deref()
            .unwrap()
            .contains("press u to use")
    );

    assert_eq!(
        overlay.handle_key(KeyEvent::from(KeyCode::Char('u')), &mut app),
        OverlayAction::Close
    );
    assert_eq!(app.input, "/projects use p-1");
    assert!(app.pending_submit);
}

#[test]
fn a_section_divider_is_drawn_and_never_selected() {
    let data = serde_json::json!({
        "team": { "name": "platform" },
        "members": [{ "email": "a@example.com", "name": "A", "org_role": "owner" }],
        "projects": [{ "name": "site", "level": "write" }],
        "can_manage": true
    });
    let mut app = app();
    let mut overlay =
        PopoverOverlay::new(PopoverOverlay::for_answer("teams.members", &data).unwrap());
    overlay.show();
    assert!(overlay.spec.rows[0].header);

    overlay.handle_key(KeyEvent::from(KeyCode::Down), &mut app);
    assert!(
        !overlay.spec.rows[overlay.selected].header,
        "down skips the divider"
    );
    overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
    // A member row has nothing to run, and says so instead of doing nothing.
    assert!(
        overlay
            .status
            .as_deref()
            .unwrap()
            .contains("nothing to run")
    );
}

#[test]
fn refs_separate_a_call_site_from_a_mention() {
    let data = serde_json::json!({
        "symbol": "sync",
        "resolved": true,
        "truncated": false,
        "references": [
            { "path": "src/a.rs", "line": 4, "kind": "call", "call_shaped": true,
              "context": "sync(ctx)?" },
            { "path": "src/b.rs", "line": 9, "kind": "reference", "call_shaped": false,
              "context": "let f: fn() = sync;" }
        ]
    });
    let spec = PopoverOverlay::for_answer("kg.refs", &data).unwrap();
    assert_eq!(spec.rows[0].tag.as_deref(), Some("call"));
    assert_eq!(spec.rows[1].tag.as_deref(), Some("mention"));
    assert_eq!(spec.note.as_deref(), Some("1 call-shaped of 2"));
}

#[test]
fn a_key_that_is_not_bound_says_which_ones_are() {
    let mut app = app();
    let mut overlay =
        PopoverOverlay::new(PopoverOverlay::for_answer("teams.list", &teams_answer()).unwrap());
    overlay.show();
    overlay.handle_key(KeyEvent::from(KeyCode::Char('z')), &mut app);
    let status = overlay.status.as_deref().unwrap();
    assert!(status.contains('u'), "{status}");
    assert!(status.contains("esc"), "{status}");
}

#[test]
fn scrolling_keeps_the_selection_inside_the_window() {
    let teams: Vec<Value> = (0..40)
        .map(
            |index| serde_json::json!({ "id": format!("tm-{index}"), "name": format!("t{index}") }),
        )
        .collect();
    let data = serde_json::json!({ "teams": teams });
    let mut overlay = PopoverOverlay::new(PopoverOverlay::for_answer("teams.list", &data).unwrap());
    overlay.show();
    // A window that shows ten rows: the count `handle_key` works from.
    overlay.viewport = 10;
    let mut app = app();
    for _ in 0..30 {
        overlay.handle_key(KeyEvent::from(KeyCode::Down), &mut app);
    }
    assert!(overlay.scroll > 0, "the window followed the selection");
}

#[test]
fn keys_are_split_into_live_and_revoked_with_the_secret_absent() {
    let data = serde_json::json!({
        "keys": [
            { "id": "k1", "name": "deploy", "prefix": "mn_live_abc", "scope": "write",
              "revoked_at": null, "last_used_at": "2026-11-02T18:30:00Z" },
            { "id": "k2", "name": "old", "prefix": "mn_live_def", "scope": "read",
              "revoked_at": "2026-10-01T00:00:00Z", "last_used_at": null }
        ]
    });
    let spec = PopoverOverlay::for_answer("keys.list", &data).unwrap();
    // Stored as written; the window upper-cases a divider when it draws it.
    assert_eq!(spec.rows[0].title, "live (1)");
    assert!(spec.rows[0].header, "the divider is not a key");
    // live divider, the live key, revoked divider, the revoked key.
    assert_eq!(spec.rows[2].title, "revoked (1)");
    assert_eq!(spec.rows[3].tag.as_deref(), Some("revoked"));
    let drawn = spec
        .rows
        .iter()
        .map(|row| format!("{} {}", row.title, row.detail))
        .collect::<String>();
    assert!(!drawn.contains("token"), "{drawn}");
}

#[test]
fn window_border_marker_and_selected_row_use_semantic_tokens() {
    let _guard = crate::tui::theme::palette_test_guard();
    let t = tokens();
    let app = app();
    let mut overlay =
        PopoverOverlay::new(PopoverOverlay::for_answer("teams.list", &teams_answer()).unwrap());
    overlay.show();
    let backend = TestBackend::new(100, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .unwrap();
    let buffer = terminal.backend().buffer();

    assert_eq!(cell_colors(buffer, "│").map(|(fg, _)| fg), Some(t.border));
    let (marker_fg, marker_bg) = cell_colors(buffer, "›").expect("focused row marker");
    assert_eq!(marker_fg, t.accent);
    assert_eq!(
        marker_bg, t.surface,
        "the marker sits on the panel surface, not a selection fill"
    );

    // No orange band anywhere in the frame, and the glyph's modifiers are
    // the cue that still reads when colour is stripped (NO_COLOR).
    let mut marker_modifier = Modifier::empty();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            assert_ne!(cell.bg, t.selected_bg, "no fill at ({x},{y})");
            if cell.symbol() == "›" {
                marker_modifier = cell.modifier;
            }
        }
    }
    assert!(
        marker_modifier.contains(Modifier::BOLD | Modifier::UNDERLINED),
        "bold + underlined marker survives NO_COLOR"
    );
}

#[test]
fn footer_chips_use_accent_ink_or_muted_when_disabled() {
    let t = tokens();
    let mut overlay =
        PopoverOverlay::new(PopoverOverlay::for_answer("teams.list", &teams_answer()).unwrap());
    overlay.show();
    let footer = overlay.footer();
    let run = &footer.spans[0];
    assert_eq!(run.style.fg, Some(t.accent));
    assert_eq!(run.style.bg, None, "an enabled chip carries no fill");
    assert!(
        run.style
            .add_modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED),
        "the chip reads when colour is stripped"
    );
    assert!(run.content.contains("enter run"), "{}", run.content);

    // A row with no action draws a disabled, muted chip instead.
    let spec = PopoverSpec::new("t", "s").rows(vec![PopoverRow::new("row", "detail")]);
    let mut no_action = PopoverOverlay::new(spec);
    no_action.show();
    let disabled = &no_action.footer().spans[0];
    assert_eq!(disabled.style.fg, Some(t.muted));
    assert_eq!(disabled.style.bg, None);
}

#[test]
fn tag_chips_use_success_for_call_and_muted_for_mentions() {
    let t = tokens();
    let data = serde_json::json!({
        "symbol": "sync",
        "references": [
            { "path": "src/a.rs", "line": 4, "kind": "call", "call_shaped": true },
            { "path": "src/b.rs", "line": 9, "kind": "reference", "call_shaped": false }
        ]
    });
    let mut overlay = PopoverOverlay::new(PopoverOverlay::for_answer("kg.refs", &data).unwrap());
    overlay.show();
    let app = app();
    let backend = TestBackend::new(100, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .unwrap();
    let buffer = terminal.backend().buffer();

    let mut call_fg = None;
    let mut mention_fg = None;
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            if cell.bg == t.success {
                call_fg = Some(cell.fg);
            }
            if cell.bg == t.muted {
                mention_fg = Some(cell.fg);
            }
        }
    }
    assert_eq!(call_fg, Some(t.selected_fg));
    assert_eq!(mention_fg, Some(t.selected_fg));
}
