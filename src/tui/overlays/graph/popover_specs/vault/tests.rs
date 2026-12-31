use super::*;
use serde_json::json;

#[test]
fn recall_rows_are_entities_and_enter_asks_for_history() {
    let data = json!({
        "query": "auth",
        "hits": [
            { "id": 3, "name": "auth", "kind": "decision", "score": 0.91, "summary": "uses httpOnly cookies" },
            { "id": 4, "name": "session", "kind": "concept", "score": 0.5 }
        ],
        "count": 2
    });
    let spec = spec("vault.recall", &data).expect("a window");
    assert_eq!(spec.title, "Recall (2)");
    assert_eq!(spec.rows[0].title, "auth");
    assert_eq!(
        spec.rows[0].detail,
        "decision · 0.91 · uses httpOnly cookies"
    );
    assert_eq!(
        spec.rows[0].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/vault history auth".into()
        ))
    );
    // A hit with no summary says less instead of inventing one.
    assert_eq!(spec.rows[1].detail, "concept · 0.50");
}

#[test]
fn a_version_row_names_the_instant_it_began() {
    let data = json!({
        "name": "auth",
        "versions": [
            { "entity_id": 7, "valid_from": 1_700_000_000_000i64,
              "valid_from_iso": "2023-11-14T22:13:20Z", "via": "name",
              "change_reason": "contradicted by the RFC" }
        ]
    });
    let spec = spec("vault.history", &data).expect("a window");
    assert_eq!(spec.title, "History of auth (1)");
    assert_eq!(spec.rows[0].title, "#7 name");
    assert!(spec.rows[0].detail.contains("2023-11-14T22:13:20Z → now"));
    assert!(spec.rows[0].detail.contains("contradicted by the RFC"));
    assert_eq!(
        spec.rows[0].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/vault asof --at 2023-11-14T22:13:20Z --name auth".into()
        ))
    );
}

#[test]
fn a_closed_version_uses_its_end_time_and_formatted_dates() {
    let data = json!({
        "name": "Port",
        "versions": [
            { "entity_id": 2, "valid_from": 1_700_000_000_000i64,
              "valid_to": 1_700_000_100_000i64, "via": "name" },
            { "entity_id": 3, "valid_from": 1_700_000_200_000i64,
              "valid_to": null, "via": "name" }
        ]
    });
    let spec = spec("vault.history", &data).expect("a window");
    let closed = &spec.rows[0].detail;
    assert!(
        !closed.contains("now"),
        "closed version must show its end time: {closed}"
    );
    assert!(
        !closed.contains("1700000000000"),
        "raw millis must be formatted: {closed}"
    );
    assert!(
        spec.rows[1].detail.contains("now"),
        "{}",
        spec.rows[1].detail
    );
    assert!(
        !spec.rows[1].detail.contains("1700000002000"),
        "raw millis must be formatted: {}",
        spec.rows[1].detail
    );
}

#[test]
fn a_duplicate_group_offers_the_merge_line_the_verb_prints() {
    let data = json!({
        "groups": [{
            "folded": "auth",
            "entities": [{ "name": "auth" }, { "name": "Auth" }]
        }],
        "count": 1,
        "at_iso": "2026-01-01T00:00:00Z"
    });
    let spec = spec("vault.duplicates", &data).expect("a window");
    assert_eq!(spec.title, "Duplicate candidates (1)");
    assert_eq!(spec.rows[0].detail, "auth | Auth");
    assert_eq!(
        spec.rows[0].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/vault merge auth --into Auth --reason duplicate".into()
        ))
    );
}

#[test]
fn a_graph_names_its_counts_and_says_when_it_was_cut() {
    let data = json!({
        "root": "auth",
        "edges": [{ "source": "auth", "kind": "uses", "target": "session" }],
        "node_count": 12,
        "edge_count": 11,
        "truncated": true
    });
    let spec = spec("vault.graph", &data).expect("a window");
    assert_eq!(spec.rows[0].title, "auth → session");
    let note = spec.note.expect("a note");
    assert!(note.contains("12 node(s)"));
    assert!(note.contains("truncated"));
}

/// A command this module does not own must fall through to the generic
/// window, not get a near-empty one from here.
#[test]
fn an_unknown_id_is_not_claimed() {
    assert!(spec("kg.refs", &json!({ "references": [] })).is_none());
    assert!(spec("vault.remember", &json!({ "name": "auth" })).is_none());
}
