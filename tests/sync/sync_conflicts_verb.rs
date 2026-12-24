//! F145 receipt tests for the offline team-sync merge verb.
//!
//! Wiring-free, following `tests/sync_conflicts.rs`: the parent task owns the
//! `pub mod sync_conflicts;` and `pub mod sync_conflicts_verb;` lines in
//! `src/lib.rs`, so this test includes both sources directly. Once the module
//! is declared, replace the two `#[path]` includes with `use memnoth::...`.
//!
//! Every case is local and deterministic: two in-memory replicas, no network,
//! no filesystem and no clock reads other than explicit `at_ms` values.

#[path = "../../src/sync/sync_conflicts.rs"]
pub mod sync_conflicts;
#[path = "../../src/sync/sync_conflicts_verb.rs"]
pub mod sync_conflicts_verb;

use serde_json::{Value, json};
use sync_conflicts::{
    Change, ConflictLog, Replica, ReviewDecision, Validity, render_sync_conflicts,
};
use sync_conflicts_verb::{SCHEMA, STRATEGY, SyncConflictArgs, run};

fn correction(key: &str, text: &str, from: i64, provenance: &str) -> Change {
    Change::Correct {
        key: key.to_string(),
        text: text.to_string(),
        validity: Validity::new(from, None),
        provenance: provenance.to_string(),
    }
}

/// Two concurrent edits to one belief. The phone's wall clock is deliberately
/// far later; it must not become a winner merely for being later.
fn divergent() -> (ConflictLog, ConflictLog, [String; 2]) {
    let mut laptop = Replica::new("laptop");
    let mut phone = Replica::new("phone");
    let early = laptop.emit(100, correction("budget", "cap is 50", 10, "laptop:mail"));
    let late = phone.emit(
        999_999,
        correction("budget", "cap is 80", 10, "phone:meeting"),
    );
    let ids = [early.id.clone(), late.id.clone()];

    let mut offline = ConflictLog::new();
    offline.append(early).expect("clean append");
    let mut incoming = ConflictLog::new();
    incoming.append(late).expect("clean append");
    (offline, incoming, ids)
}

#[test]
fn divergence_is_detected_in_the_merge_receipt() {
    let (offline, incoming, _) = divergent();
    let receipt = run(&SyncConflictArgs {
        offline,
        incoming,
        ..Default::default()
    })
    .expect("merge receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["strategy"], json!(STRATEGY));
    assert_eq!(receipt["last_write_wins"], json!(false));
    assert_eq!(receipt["divergence_detected"], json!(true));
    assert_eq!(receipt["basis"]["offline"], json!(1));
    assert_eq!(receipt["basis"]["incoming"], json!(1));
    assert_eq!(receipt["basis"]["merged"], json!(2));
    assert_eq!(receipt["basis"]["added"], json!(1));

    let conflicts = receipt["conflicts"].as_array().expect("conflicts array");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["key"], json!("budget"));
    let reasons: Vec<&str> = conflicts[0]["reasons"]
        .as_array()
        .expect("reasons array")
        .iter()
        .map(|reason| reason.as_str().unwrap_or(""))
        .collect();
    assert!(reasons.contains(&"DivergentText"), "{reasons:?}");
    assert!(reasons.contains(&"Concurrent"), "{reasons:?}");
    assert!(reasons.contains(&"OverlappingValidity"), "{reasons:?}");

    assert_eq!(receipt["summary"], json!(render_sync_conflicts(1, 0)));
    assert_eq!(receipt["decision"]["status"], json!("pending"));
    assert_eq!(conflicts[0]["status"], json!("pending_review"));
    assert!(
        receipt["receipt_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("sync-conflicts/")),
        "the receipt carries a deterministic id"
    );
}

#[test]
fn both_sides_are_preserved_in_the_merge_receipt() {
    let (offline, incoming, ids) = divergent();
    let receipt = run(&SyncConflictArgs {
        offline,
        incoming,
        ..Default::default()
    })
    .expect("merge receipt");

    let sides = receipt["conflicts"][0]["sides"]
        .as_array()
        .expect("sides array");
    assert_eq!(sides.len(), 2, "both corrections are presented");
    let side_ids: Vec<&str> = sides
        .iter()
        .map(|side| side["id"].as_str().unwrap_or(""))
        .collect();
    assert!(side_ids.contains(&ids[0].as_str()), "{side_ids:?}");
    assert!(side_ids.contains(&ids[1].as_str()), "{side_ids:?}");

    let texts: Vec<&str> = sides
        .iter()
        .map(|side| side["text"].as_str().unwrap_or(""))
        .collect();
    assert!(texts.contains(&"cap is 50"), "{texts:?}");
    assert!(texts.contains(&"cap is 80"), "{texts:?}");
    for side in sides {
        assert!(side["provenance"].as_str().is_some(), "{side}");
        assert!(side["validity"]["from"].as_i64().is_some(), "{side}");
        assert!(side["origin"].as_str().is_some(), "{side}");
        assert!(side["seq"].as_u64().is_some(), "{side}");
        assert!(side["clock"]["ticks"].is_object(), "{side}");
    }

    assert_eq!(
        receipt["conflicts"][0]["current"],
        Value::Null,
        "no side is promoted while review is pending"
    );

    // Arrival order is not a resolution input: swapping the two logs yields
    // the same union and the same receipt.
    let (offline, incoming, _) = divergent();
    let reversed = run(&SyncConflictArgs {
        offline: incoming,
        incoming: offline,
        ..Default::default()
    })
    .expect("merge receipt");
    assert_eq!(
        reversed["receipt_id"], receipt["receipt_id"],
        "the same event set must produce the same decision receipt"
    );
}

#[test]
fn a_later_timestamp_never_silently_overwrites_a_side() {
    let (offline, incoming, ids) = divergent();
    let args = SyncConflictArgs {
        offline,
        incoming,
        ..Default::default()
    };
    let first = run(&args).expect("merge receipt");
    assert_eq!(first["silent_overwrites"], json!(0));
    assert_eq!(first["conflicts"][0]["current"], Value::Null);
    assert_eq!(first["basis"]["merged"], json!(2));

    let sides = first["conflicts"][0]["sides"]
        .as_array()
        .expect("sides array");
    assert!(
        sides.iter().any(|side| {
            side["id"].as_str() == Some(ids[1].as_str())
                && side["text"].as_str() == Some("cap is 80")
        }),
        "the far-later edit is kept as a side, not promoted to a winner"
    );
    assert!(sides.iter().any(|side| {
        side["id"].as_str() == Some(ids[0].as_str()) && side["text"].as_str() == Some("cap is 50")
    }));

    // A current value exists only after an explicit, named decision. The
    // Resolve event is appended: it does not delete the side it covers.
    let keep = ids[0].clone();
    let decided = run(&SyncConflictArgs {
        offline: args.offline,
        incoming: args.incoming,
        decision: Some(ReviewDecision::new(
            "budget",
            keep.clone(),
            "human:priya",
            "chosen in review",
            1_000_000,
        )),
        ..Default::default()
    })
    .expect("merge receipt with decision");

    assert_eq!(decided["decision"]["status"], json!("accepted"));
    assert_eq!(decided["decision"]["keep"], json!(keep));
    assert_eq!(decided["decision"]["reviewer"], json!("human:priya"));
    assert_eq!(decided["decision"]["reason"], json!("chosen in review"));
    assert_eq!(
        decided["decision"]["covered"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(decided["conflicts"][0]["status"], json!("resolved"));
    assert_eq!(decided["conflicts"][0]["current"], json!("cap is 50"));
    assert_eq!(decided["basis"]["merged"], json!(3));
    assert_eq!(decided["silent_overwrites"], json!(0));
    assert_eq!(decided["last_write_wins"], json!(false));

    let kept_sides = decided["conflicts"][0]["sides"]
        .as_array()
        .expect("sides array");
    assert_eq!(
        kept_sides.len(),
        2,
        "the reviewed-out side is still present"
    );
    assert!(
        kept_sides
            .iter()
            .any(|side| side["text"].as_str() == Some("cap is 80"))
    );
}
