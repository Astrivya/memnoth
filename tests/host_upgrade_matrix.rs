//! MC-60 — receipt checks for the sync host upgrade matrix.
//!
//! The module is included by path so these tests grade the same pure core
//! the CLI will dispatch to once `src/host_upgrade_matrix.rs` is declared
//! in `lib.rs`. No I/O, no network — only cells, and the matrix receipt
//! they produce. Every test reads the receipt, because the receipt is the
//! contract a caller sees. Host and feature names below are input data
//! supplied by the test, not names the module itself knows.

#[path = "../src/host_upgrade_matrix.rs"]
mod host_upgrade_matrix;

use host_upgrade_matrix::{Cell, SCHEMA, matrix, run};
use serde_json::json;

/// When every cell works, the receipt is clean: no feature has a break,
/// and every host present counts as fully ok.
#[test]
fn all_ok_matrix_is_clean() {
    let receipt = run(&json!({
        "cells": [
            { "host": "host-alpha", "version": "2.0", "feature": "sync-push", "works": true },
            { "host": "host-alpha", "version": "2.0", "feature": "sync-pull", "works": true },
            { "host": "host-beta", "version": "1.9", "feature": "sync-push", "works": true },
            { "host": "host-beta", "version": "2.0", "feature": "sync-pull", "works": true }
        ]
    }))
    .expect("working cells must produce a receipt");

    assert_eq!(receipt["kind"], "host_upgrade_matrix");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], "clean");
    assert_eq!(receipt["clean"], true);
    assert_eq!(receipt["total"], 4);
    assert_eq!(receipt["working"], 4);
    assert_eq!(receipt["broken"], 0);
    assert_eq!(receipt["host_count"], 2);
    assert_eq!(receipt["feature_count"], 2);
    assert_eq!(receipt["hosts_fully_ok"], 2);
    assert_eq!(
        receipt["hosts_fully_ok_names"],
        json!(["host-alpha", "host-beta"])
    );
    assert_eq!(receipt["features_with_any_break"], json!([]));
    assert_eq!(receipt["broken_cells"], json!([]));
    assert_eq!(receipt["breakage"], json!([]));

    for feature in receipt["features"].as_array().expect("feature entries") {
        assert_eq!(feature["broken"], 0);
        assert_eq!(feature["broken_cells"], json!([]));
    }
}

/// A broken cell is named `host@version/feature` in the receipt, its
/// feature is named under `features_with_any_break`, and only the host
/// with no break counts as fully ok — a working older version of the same
/// host does not hide the break.
#[test]
fn broken_cell_is_named_in_the_receipt() {
    let cells = [
        Cell::new("host-alpha", "2.0", "sync-push", true),
        Cell::new("host-beta", "2.0", "sync-push", false),
        Cell::new("host-beta", "1.9", "sync-push", true),
        Cell::new("host-beta", "2.0", "sync-pull", false),
    ];

    let receipt = matrix(&cells);

    assert_eq!(receipt["status"], "broken");
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["total"], 4);
    assert_eq!(receipt["working"], 2);
    assert_eq!(receipt["broken"], 2);
    assert_eq!(
        receipt["broken_cells"],
        json!(["host-beta@2.0/sync-push", "host-beta@2.0/sync-pull"])
    );
    assert_eq!(
        receipt["features_with_any_break"],
        json!(["sync-pull", "sync-push"])
    );
    assert_eq!(receipt["hosts_fully_ok"], 1);
    assert_eq!(receipt["hosts_fully_ok_names"], json!(["host-alpha"]));
    assert_eq!(receipt["hosts_with_any_break"], json!(["host-beta"]));

    let named = receipt["breakage"]
        .as_array()
        .expect("breakage entries")
        .iter()
        .find(|entry| entry["cell"] == "host-beta@2.0/sync-push")
        .expect("the broken 2.0 cell must be named");
    assert_eq!(named["host"], "host-beta");
    assert_eq!(named["version"], "2.0");
    assert_eq!(named["feature"], "sync-push");
    assert_eq!(named["works"], false);

    let push = receipt["features"]
        .as_array()
        .expect("feature entries")
        .iter()
        .find(|entry| entry["feature"] == "sync-push")
        .expect("per-feature entry for sync-push");
    assert_eq!(push["total"], 3);
    assert_eq!(push["broken"], 1);
    assert_eq!(push["broken_cells"], json!(["host-beta@2.0/sync-push"]));
}

/// No cells at all is reported honestly as empty — never as a clean,
/// all-working matrix that was never checked.
#[test]
fn empty_matrix_is_honest_not_clean() {
    for receipt in [
        matrix(&[]),
        run(&json!({ "cells": [] })).expect("empty cells must produce a receipt"),
        run(&json!({})).expect("absent cells must produce a receipt"),
    ] {
        assert_eq!(receipt["status"], "empty");
        assert_eq!(receipt["clean"], false);
        assert_eq!(receipt["total"], 0);
        assert_eq!(receipt["working"], 0);
        assert_eq!(receipt["broken"], 0);
        assert_eq!(receipt["host_count"], 0);
        assert_eq!(receipt["feature_count"], 0);
        assert_eq!(receipt["hosts_fully_ok"], 0);
        assert_eq!(receipt["hosts_fully_ok_names"], json!([]));
        assert_eq!(receipt["features_with_any_break"], json!([]));
        assert_eq!(receipt["broken_cells"], json!([]));
        assert_eq!(receipt["features"], json!([]));
    }
}
