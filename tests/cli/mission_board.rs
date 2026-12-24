//! HA-49: mission board — needs-you lane first, counts always reconcile.
//!
//! The three receipts pinned here are: a needs-human item sits in
//! `needs_you` even when its state says `running`; the lane counts sum to
//! the total over a mixed board; and an empty board is honestly empty —
//! zero counts and present, empty lanes.

#[path = "../../src/agent/mission_board.rs"]
mod mission_board;

use mission_board::{WorkItem, board, run};
use serde_json::{Value, json};

fn item(id: &str, state: &str, needs_human: bool) -> WorkItem {
    WorkItem {
        id: id.to_string(),
        state: state.to_string(),
        needs_human,
    }
}

fn lane_ids(board: &Value, lane: &str) -> Vec<String> {
    board[lane]
        .as_array()
        .expect("every lane is present as an array")
        .iter()
        .map(|row| {
            row["id"]
                .as_str()
                .expect("each item carries its id")
                .to_string()
        })
        .collect()
}

#[test]
fn needs_human_item_is_in_needs_you_even_if_running() {
    let items = vec![
        item("w-human", "running", true),
        item("w-running", "running", false),
    ];
    let board = board(&items);

    assert_eq!(
        lane_ids(&board, "needs_you"),
        vec!["w-human".to_string()],
        "needs_human wins over the running state"
    );
    assert_eq!(lane_ids(&board, "running"), vec!["w-running".to_string()]);
    assert_eq!(board["needs_you"][0]["needs_human"], true);
    assert_eq!(board["needs_you"][0]["state"], "running");

    let receipt = run(&json!({
        "items": [
            { "id": "w-human", "state": "running", "needs_human": true },
            { "id": "w-running", "state": "running", "needs_human": false },
        ]
    }))
    .expect("a valid items array builds a board");
    assert_eq!(lane_ids(&receipt, "needs_you"), vec!["w-human".to_string()]);
    assert_eq!(lane_ids(&receipt, "running"), vec!["w-running".to_string()]);
}

#[test]
fn partition_counts_reconcile() {
    let items = vec![
        item("r1", "running", false),
        item("r2", "in_progress", false),
        item("q1", "queued", false),
        item("q2", "pending", false),
        item("q3", "blocked", false),
        item("n1", "queued", true),
        item("n2", "running", true),
    ];
    let board = board(&items);

    assert_eq!(lane_ids(&board, "running"), vec!["r1", "r2"]);
    assert_eq!(lane_ids(&board, "queued"), vec!["q1", "q2", "q3"]);
    assert_eq!(lane_ids(&board, "needs_you"), vec!["n1", "n2"]);

    let counts = &board["counts"];
    assert_eq!(counts["running"], 2);
    assert_eq!(counts["queued"], 3);
    assert_eq!(counts["needs_you"], 2);
    assert_eq!(counts["total"], items.len());
    assert_eq!(board["total"], items.len());
    assert_eq!(
        counts["running"].as_u64().unwrap()
            + counts["queued"].as_u64().unwrap()
            + counts["needs_you"].as_u64().unwrap(),
        counts["total"].as_u64().unwrap(),
        "total == running + queued + needs_you"
    );
    // An unrecognised state is queued visibly, never dropped.
    assert_eq!(board["queued"][2]["state"], "blocked");
}

#[test]
fn empty_board_is_honest() {
    let board = board(&[]);
    assert_eq!(board["total"], 0);
    assert_eq!(board["counts"]["total"], 0);
    assert_eq!(board["counts"]["running"], 0);
    assert_eq!(board["counts"]["queued"], 0);
    assert_eq!(board["counts"]["needs_you"], 0);
    for lane in ["running", "queued", "needs_you"] {
        assert_eq!(
            board[lane]
                .as_array()
                .expect("lane present even when empty"),
            &Vec::<Value>::new(),
            "{lane} lane is present and empty"
        );
    }

    let receipt = run(&json!({ "items": [] })).expect("an empty items array builds a board");
    assert_eq!(receipt["counts"], board["counts"]);
    assert_eq!(receipt["needs_you"].as_array().unwrap().len(), 0);
}
