use super::*;
use crate::tui::overlays::popover::PopoverAction;
use serde_json::json;

fn lines(command: &str, data: Value) -> PopoverSpec {
    spec(command, &data).expect("a window for this answer")
}

/// Inspecting a project does not change the active filing scope.
#[test]
fn a_project_row_files_this_machine_under_it() {
    let spec = lines(
        "projects.list",
        json!({ "projects": [
                { "id": "3f2a", "name": "acme-api", "visibility": "org",
                  "access_level": "admin", "member_count": 4, "repos": 2 }
            ] }),
    );
    assert_eq!(spec.title, "Projects (1)");
    let row = &spec.rows[0];
    assert_eq!(row.title, "acme-api");
    assert!(row.detail.contains("id 3f2a"), "{}", row.detail);
    assert!(row.detail.contains("4 member(s)"), "{}", row.detail);
    assert_eq!(row.action, None);
    assert_eq!(
        row.shortcut.as_ref().map(|button| button.action.clone()),
        Some(PopoverAction::Run("/projects use 3f2a".into()))
    );
}

/// The queue is walkable, and Enter files the selected session instead of
/// asking the person to retype its id.
#[test]
fn an_unassigned_row_files_the_session_it_names() {
    let spec = lines(
        "projects.unassigned",
        json!({ "count": 1, "sessions": [
                { "id": "sess-1234567890", "status": "finished", "model": "kilo-auto/free",
                  "tokens": 465, "started_at": "2026-11-01T09:20:00Z" }
            ] }),
    );
    assert_eq!(spec.title, "Awaiting a project (1)");
    let row = &spec.rows[0];
    assert_eq!(row.title, "sess-123…");
    assert!(row.detail.contains("465 tok"), "{}", row.detail);
    assert_eq!(
        row.action,
        Some(PopoverAction::Run("/projects file sess-1234567890".into()))
    );
}

/// An empty queue is a sentence, not a box that has to be dismissed.
#[test]
fn an_empty_queue_has_no_window() {
    assert!(
        spec(
            "projects.unassigned",
            &json!({ "count": 0, "sessions": [] })
        )
        .is_none()
    );
    assert!(spec("projects.list", &json!({ "projects": [] })).is_none());
}
