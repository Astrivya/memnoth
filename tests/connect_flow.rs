//! Receipt tests for MC-15 mcps connect-flow state machine core.
//!
//! The module is included by source path, so these tests grade the same code
//! the CLI will dispatch to once `src/connect_flow.rs` is declared in
//! `lib.rs`. No model, no network, no process spawn — only the pure stage
//! predicates and the JSON receipts they emit.

#[path = "../src/connect_flow.rs"]
mod connect_flow;

use connect_flow::{RECEIPT_SCHEMA, Step, green, rollback, run};
use serde_json::json;

fn step(host: &str, previewed: bool, written: bool, probed_ok: bool) -> Step {
    Step {
        host: host.to_string(),
        previewed,
        written,
        probed_ok,
    }
}

#[test]
fn unprobed_never_green() {
    // Previewed and written, but the probe has not run (or did not pass):
    // the write is real, yet nothing has verified it, so it is not green.
    let unprobed = step("alpha", true, true, false);
    assert!(!green(&unprobed), "unprobed step shown green");

    // Every other incomplete combination is likewise not green: no single
    // stage, and no pair of stages, stands in for the full path.
    for incomplete in [
        step("bravo", true, false, true),
        step("charlie", false, true, true),
        step("delta", true, false, false),
        step("echo", false, false, false),
    ] {
        assert!(!green(&incomplete), "{incomplete:?} shown green");
    }

    // The receipt agrees: no row is green and the green count is zero,
    // however far each host got.
    let receipt = run(&json!({
        "steps": [
            { "host": "alpha", "previewed": true, "written": true, "probed_ok": false },
            { "host": "bravo", "previewed": true, "written": false, "probed_ok": true },
            { "host": "charlie", "previewed": false, "written": true, "probed_ok": true },
        ],
    }))
    .expect("connect-flow receipt");
    assert_eq!(receipt["schema"], RECEIPT_SCHEMA);
    assert_eq!(receipt["status"], "partial");
    assert_eq!(receipt["row_count"], 3);
    assert_eq!(receipt["green_count"], 0, "unverified host counted green");
    for row in receipt["rows"].as_array().expect("per-host rows") {
        assert_eq!(row["green"], false, "unverified row shown green: {row}");
    }

    // A missing flag is an uncompleted stage, never a completed one: this
    // step omits probed_ok entirely and still is not green.
    let receipt = run(&json!({
        "steps": [{ "host": "alpha", "previewed": true, "written": true }],
    }))
    .expect("connect-flow receipt");
    assert_eq!(
        receipt["green_count"], 0,
        "missing probed_ok read as probed"
    );
    assert_eq!(receipt["rows"][0]["probed_ok"], false);
    assert_eq!(receipt["rows"][0]["green"], false);

    // Non-object args are a named error, never an empty-looking receipt.
    assert!(run(&json!([])).is_err());
}

#[test]
fn full_path_green() {
    // The whole path — previewed, written, probed ok — is the one green
    // state.
    let done = step("alpha", true, true, true);
    assert!(green(&done), "full-path step not green");

    let receipt = run(&json!({
        "steps": [
            { "host": "alpha", "previewed": true, "written": true, "probed_ok": true },
        ],
    }))
    .expect("connect-flow receipt");
    assert_eq!(receipt["schema"], RECEIPT_SCHEMA);
    assert_eq!(receipt["status"], "complete");
    assert_eq!(receipt["empty"], false);
    assert_eq!(receipt["row_count"], 1);
    assert_eq!(receipt["green_count"], 1);
    let row = &receipt["rows"][0];
    assert_eq!(row["host"], "alpha");
    assert_eq!(row["previewed"], true);
    assert_eq!(row["written"], true);
    assert_eq!(row["probed_ok"], true);
    assert_eq!(row["green"], true);

    // In a mixed receipt only the full-path host is green, and the green
    // count says exactly that.
    let receipt = run(&json!({
        "steps": [
            { "host": "alpha", "previewed": true, "written": true, "probed_ok": true },
            { "host": "bravo", "previewed": true, "written": true, "probed_ok": false },
        ],
    }))
    .expect("connect-flow receipt");
    assert_eq!(receipt["status"], "partial");
    assert_eq!(receipt["green_count"], 1);
    assert_eq!(receipt["rows"][0]["green"], true);
    assert_eq!(receipt["rows"][1]["green"], false);
}

#[test]
fn rollback_only_after_write() {
    // Only a written step overwrote a prior entry, so only it can roll
    // back to one.
    assert!(rollback(&step("alpha", true, true, true)));
    assert!(rollback(&step("alpha", true, true, false)));
    assert!(rollback(&step("alpha", false, true, false)));

    // Previewed or probed but never written: nothing changed on the host,
    // so there is nothing to restore.
    for unwritten in [
        step("bravo", true, false, true),
        step("bravo", true, false, false),
        step("bravo", false, false, true),
        step("bravo", false, false, false),
    ] {
        assert!(!rollback(&unwritten), "{unwritten:?} offers rollback");
    }

    // The receipt carries the same verdict per row: rollback offered
    // exactly to the written hosts, counted exactly.
    let receipt = run(&json!({
        "steps": [
            { "host": "alpha", "previewed": true, "written": true, "probed_ok": true },
            { "host": "bravo", "previewed": true, "written": false, "probed_ok": false },
            { "host": "charlie", "previewed": false, "written": true, "probed_ok": false },
        ],
    }))
    .expect("connect-flow receipt");
    assert_eq!(receipt["schema"], RECEIPT_SCHEMA);
    assert_eq!(receipt["rollback_count"], 2);
    let rows = receipt["rows"].as_array().expect("per-host rows");
    assert_eq!(rows[0]["rollback"], true, "written host cannot roll back");
    assert_eq!(rows[1]["rollback"], false, "unwritten host offers rollback");
    assert_eq!(rows[2]["rollback"], true, "written host cannot roll back");

    // An empty flow writes nothing, so it offers no rollback and no green.
    let receipt = run(&json!({})).expect("empty connect-flow receipt");
    assert_eq!(receipt["schema"], RECEIPT_SCHEMA);
    assert_eq!(receipt["status"], "empty");
    assert_eq!(receipt["empty"], true);
    assert_eq!(receipt["row_count"], 0);
    assert_eq!(receipt["green_count"], 0);
    assert_eq!(receipt["rollback_count"], 0);
    assert_eq!(receipt["rows"], json!([]));
}
