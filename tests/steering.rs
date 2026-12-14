//! HA-18: three guarantees of the steering receipt.
//!
//! A steer raised while busy is queued, not lost and not delivered
//! early; at a tool boundary steers arrive oldest-first; and a mode
//! raised while busy is staged only, taking effect at the boundary.

use memnoth::steering::{Queue, SCHEMA, run};
use serde_json::json;

#[test]
fn busy_steer_is_not_lost_before_boundary() {
    let mut queue = Queue {
        current_mode: Some("build".to_string()),
        ..Queue::default()
    };

    // Work is running and no boundary has been reached: the steer is
    // queued, and nothing about the running work changes.
    queue.enqueue_steer("use the second file instead");
    assert_eq!(queue.pending, vec!["use the second file instead"]);
    assert_eq!(queue.applied_mode(), Some("build"));
    assert!(queue.staged.is_empty());

    let receipt = run(&json!({
        "current_mode": "build",
        "pending": ["use the second file instead"],
        "boundary": false,
    }))
    .expect("busy steering receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["discarded"], false);
    assert!(receipt["delivered"].is_null(), "no boundary, no delivery");
    assert_eq!(receipt["pending"], json!(["use the second file instead"]));
    assert_eq!(receipt["current_mode"], "build");

    // The queued steer survives until the boundary delivers it.
    assert_eq!(
        queue.at_boundary().as_deref(),
        Some("use the second file instead")
    );
    assert!(queue.pending.is_empty());
}

#[test]
fn boundary_delivers_oldest_steer_first() {
    let mut queue = Queue::new();
    queue.enqueue_steer("first correction");
    queue.enqueue_steer("second correction");
    assert_eq!(queue.pending, vec!["first correction", "second correction"]);

    assert_eq!(queue.at_boundary().as_deref(), Some("first correction"));
    assert_eq!(queue.pending, vec!["second correction"]);
    assert_eq!(queue.at_boundary().as_deref(), Some("second correction"));
    assert_eq!(queue.at_boundary(), None);

    let receipt = run(&json!({
        "pending": ["first correction", "second correction"],
        "boundary": true,
    }))
    .expect("boundary steering receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["delivered"], "first correction");
    assert_eq!(receipt["pending"], json!(["second correction"]));
    assert_eq!(receipt["pending_count"], 1);
    assert_eq!(receipt["discarded"], false);
}

#[test]
fn staged_mode_is_not_applied_until_boundary() {
    let mut queue = Queue {
        current_mode: Some("build".to_string()),
        ..Queue::default()
    };

    // A mode raised while busy is staged inline: visible in `staged`,
    // but the running turn keeps the mode it started under.
    queue.stage_mode("plan");
    assert_eq!(queue.staged, vec!["plan"]);
    assert_eq!(queue.applied_mode(), Some("build"));
    assert!(queue.pending.is_empty());

    let before = run(&json!({
        "current_mode": "build",
        "staged": ["plan"],
        "boundary": false,
    }))
    .expect("staged-mode receipt before a boundary");
    assert_eq!(before["current_mode"], "build");
    assert_eq!(before["applied_mode"], "build");
    assert_eq!(before["staged"], json!(["plan"]));

    // At the boundary the staged mode applies and the staging clears,
    // even when no steer is delivered.
    assert_eq!(queue.at_boundary(), None);
    assert_eq!(queue.applied_mode(), Some("plan"));
    assert!(queue.staged.is_empty());

    let after = run(&json!({
        "current_mode": "build",
        "staged": ["plan"],
        "boundary": true,
    }))
    .expect("staged-mode receipt at a boundary");
    assert_eq!(after["applied_mode"], "plan");
    assert_eq!(after["staged"], json!([]));
    assert_eq!(after["staged_count"], 0);
}
