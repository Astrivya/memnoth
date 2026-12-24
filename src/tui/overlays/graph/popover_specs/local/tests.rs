use super::*;
use serde_json::json;

#[test]
fn a_session_row_carries_its_turns_and_its_stamp() {
    let data = json!({
        "sessions": [
            {
                "name": "payments",
                "model": "claude-sonnet-4-5",
                "created_ms": 1_700_000_000_000i64,
                "messages": 12,
                "path": "sessions/payments.json"
            }
        ],
        "count": 1
    });

    let spec = spec("session.list", &data).expect("a window");
    assert_eq!(spec.title, "Sessions (1)");
    assert_eq!(spec.rows[0].title, "payments");
    assert!(
        spec.rows[0].detail.contains("12 messages"),
        "{:?}",
        spec.rows[0]
    );
    assert!(
        spec.rows[0].detail.contains("2023-11-14"),
        "{:?}",
        spec.rows[0]
    );
    // Nothing in the TUI can resume a session in place, so the row says so
    // instead of offering a line the parser would reject.
    assert!(spec.rows[0].action.is_none());
    assert!(spec.buttons.iter().any(|button| button.key == 'w'));
}

#[test]
fn an_empty_list_is_no_window_at_all() {
    assert!(spec("session.list", &json!({ "sessions": [], "count": 0 })).is_none());
    assert!(spec("worktree.list", &json!([])).is_none());
}

#[test]
fn a_worktree_row_diffs_its_branch() {
    let data = json!([
        { "path": "/repo/.memnoth/worktrees/payments", "branch": "worktree/payments", "commit": "abc1234", "is_main": false },
        { "path": "/repo", "branch": "main", "commit": "def5678", "is_main": true }
    ]);

    let spec = spec("worktree.list", &data).expect("a window");
    assert_eq!(spec.title, "Worktrees (2)");
    assert_eq!(spec.rows[0].title, "payments");
    assert_eq!(
        spec.rows[0].action.as_ref().map(|action| action.describe()),
        Some("/worktree diff worktree/payments".to_string())
    );
    assert!(spec.rows[1].detail.contains("main"), "{:?}", spec.rows[1]);
}

#[test]
fn an_mcp_client_is_tagged_by_what_was_found() {
    let data = json!({
        "url": "http://127.0.0.1:8787/mcp",
        "token_present": true,
        "clients": [
            { "client": "zed", "path": "settings.json", "present": true, "registered": true, "found": true, "ok": true, "detail": "registered" }
        ]
    });

    let spec = spec("mcp.list", &data).expect("a window");
    assert_eq!(spec.rows[0].tag.as_deref(), Some("registered"));
    assert_eq!(
        spec.note.as_deref(),
        Some("server: http://127.0.0.1:8787/mcp")
    );
    let keys: Vec<char> = spec.buttons.iter().map(|button| button.key).collect();
    assert!(keys.contains(&'t') && keys.contains(&'d'), "{keys:?}");
}

#[test]
fn a_command_this_module_does_not_own_is_left_to_the_next_spec() {
    assert!(spec("kg.refs", &json!({ "references": [] })).is_none());
    assert!(spec("cloud.credits", &json!({ "balance_micros": 1 })).is_none());
}
