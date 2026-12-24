use super::*;
use serde_json::json;

#[test]
fn a_batch_row_is_the_workers_own_exit_code() {
    let data = json!([
        { "worker_id": "w1", "exit_code": 0, "stdout": "tests passed\n", "stderr": "",
          "duration_ms": 1200, "error": null },
        { "worker_id": "w2", "exit_code": 2, "stdout": "", "stderr": "boom",
          "duration_ms": 40, "error": null }
    ]);

    let spec = spec("batch", &data).expect("a window");
    assert_eq!(spec.title, "Batch (2)");
    assert_eq!(spec.rows[0].title, "w1");
    assert_eq!(spec.rows[0].tag.as_deref(), Some("ok"));
    assert!(
        spec.rows[0].detail.contains("tests passed"),
        "{:?}",
        spec.rows[0]
    );
    assert_eq!(spec.rows[1].tag.as_deref(), Some("failed"));
    assert!(spec.rows[1].detail.contains("exit 2"), "{:?}", spec.rows[1]);
    assert!(spec.note.as_deref().unwrap_or_default().contains("1 of 2"));
}

#[test]
fn a_parallel_row_opens_the_worktree_it_ran_in() {
    let data = json!([
        { "target": "feature/a", "exit_code": 0, "stdout": "ok", "stderr": "",
          "duration_ms": 10, "error": null }
    ]);

    let spec = spec("parallel", &data).expect("a window");
    assert_eq!(spec.rows[0].title, "feature/a");
    assert_eq!(
        spec.rows[0].action.as_ref().map(|action| action.describe()),
        Some("/worktree diff feature/a".to_string())
    );
}

#[test]
fn a_target_with_a_space_gets_no_action_rather_than_a_broken_line() {
    let data = json!([
        { "target": "feature a", "exit_code": 0, "stdout": "", "stderr": "",
          "duration_ms": 1, "error": null }
    ]);

    let spec = spec("parallel", &data).expect("a window");
    assert!(spec.rows[0].action.is_none());
}

#[test]
fn a_team_audit_walks_workers_and_counts_the_rest() {
    let data = json!({
        "workers": [
            { "id": "wr-1", "name": "indexer", "session_id": "s1", "task": "reindex",
              "status": "done", "started_at": 1, "completed_at": 2, "result": null,
              "error": null }
        ],
        "sessions": [{ "session_id": "s1", "name": "one" }],
        "tasks": [{ "id": "t1", "title": "reindex", "status": "done", "claimed_by": "s1" }],
        "claims": [],
        "messages": []
    });

    let spec = spec("team.audit", &data).expect("a window");
    assert_eq!(spec.title, "Team audit (1)");
    assert_eq!(spec.rows[0].title, "indexer");
    assert_eq!(spec.rows[0].tag.as_deref(), Some("done"));
    assert!(
        spec.rows[0].detail.contains("reindex"),
        "{:?}",
        spec.rows[0]
    );
    assert!(
        spec.note
            .as_deref()
            .unwrap_or_default()
            .contains("1 session(s)"),
        "{:?}",
        spec.note
    );
    assert!(spec.buttons.iter().any(|button| button.key == 'p'));
}

#[test]
fn presence_does_not_show_cloud_members_from_an_identity_probe() {
    let data = json!({
        "local_sessions": [
            { "session_id": "s1", "name": "payments", "pid": 12,
              "project_root": "/repo", "heartbeat_age_ms": 4000, "stale": false,
              "active_claims": 2 }
        ],
        "cloud_synced": false,
        "cloud_identity_status": "reachable",
        "cloud_members": [
            { "name": "Dana", "user_id": "u1", "online": true }
        ]
    });

    let spec = spec("team.presence", &data).expect("a window");
    assert_eq!(spec.title, "Presence (1)");
    assert_eq!(spec.rows[0].tag.as_deref(), Some("here"));
    assert!(spec.rows[0].detail.contains("4s ago"), "{:?}", spec.rows[0]);
    assert!(
        spec.rows[0].detail.contains("2 claim(s)"),
        "{:?}",
        spec.rows[0]
    );
    assert!(
        spec.note
            .as_deref()
            .unwrap_or_default()
            .contains("not uploaded")
    );
    assert!(!spec.rows.iter().any(|row| row.title == "Dana"));
}

#[test]
fn an_unchanged_hook_names_the_file_it_left_alone() {
    let data = json!({
        "installed": false,
        "reason": "already_exists",
        "path": ".git/hooks/pre-commit"
    });

    let spec = spec("hooks.install", &data).expect("a window");
    assert_eq!(spec.rows[0].title, "pre-commit");
    assert_eq!(spec.rows[0].tag.as_deref(), Some("already present"));
    assert_eq!(
        spec.rows[0].action.as_ref().map(|action| action.describe()),
        Some("/hooks install --force".to_string())
    );
}

#[test]
fn a_ci_run_that_indexed_nothing_is_not_a_window() {
    let data = json!({ "indexed": false, "reason": "not_in_ci",
                           "ci_info": { "is_ci": false } });
    assert!(spec("ci.index", &data).is_none());
}

#[test]
fn a_ci_run_shows_the_language_breakdown_the_index_reported() {
    let data = json!({
        "indexed": true,
        "ci_info": { "is_ci": true, "ci_name": "GitHub Actions", "detected": ["GITHUB_ACTIONS"] },
        "kg_result": {
            "languages": [{ "language": "rust", "files": 12, "symbols": 340 }],
            "files": 12,
            "symbols": 340,
            "references": 900
        }
    });

    let spec = spec("ci.index", &data).expect("a window");
    assert_eq!(spec.rows[0].title, "rust");
    assert!(
        spec.rows[0].detail.contains("12 file(s)"),
        "{:?}",
        spec.rows[0]
    );
    assert!(
        spec.note
            .as_deref()
            .unwrap_or_default()
            .contains("GitHub Actions"),
        "{:?}",
        spec.note
    );
}

#[test]
fn the_doctor_puts_the_server_verdict_first() {
    let data = json!({
        "url": "https://memnoth.astrivya.ai/mcp",
        "profile": "full",
        "profile_tools": 12,
        "server": "/usr/local/bin/memnoth-mcp",
        "server_ok": false,
        "server_detail": "initialize timed out",
        "token_present": true,
        "clients": [
            { "client": "claude", "path": "~/.claude.json", "present": true,
              "registered": true, "found": true, "ok": true, "detail": "registered" }
        ],
        "tool_counts": []
    });

    let spec = spec("mcp.doctor", &data).expect("a window");
    assert_eq!(spec.rows[0].title, "server");
    assert_eq!(spec.rows[0].tag.as_deref(), Some("failed"));
    assert!(spec.rows[0].detail.contains("initialize timed out"));
    assert_eq!(spec.rows[1].title, "claude");
    assert_eq!(spec.rows[1].tag.as_deref(), Some("registered"));
    assert!(
        spec.note
            .as_deref()
            .unwrap_or_default()
            .contains("12 tools"),
        "{:?}",
        spec.note
    );
}

#[test]
fn a_command_this_module_does_not_own_is_left_to_the_next_spec() {
    assert!(spec("team.review", &json!({ "task_id": "t1" })).is_none());
    assert!(spec("kg.refs", &json!({ "references": [] })).is_none());
}
