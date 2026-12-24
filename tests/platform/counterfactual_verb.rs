//! F04 — integration tests for the counterfactual verb over the pure core.
//!
//! The module is included by source path so this suite exercises the same code
//! the CLI will dispatch to once the wiring lands (another agent owns `lib.rs`,
//! `cli.rs` and the registry). The `counterfactual` shim re-exports the real
//! pure core from the library; when the verb is exported from `lib.rs`, only
//! that shim needs to go away — no test body changes.

#[path = "../../src/features/counterfactual_verb.rs"]
mod counterfactual_verb;

mod counterfactual {
    pub use memnoth::counterfactual::*;
}

use std::path::{Path, PathBuf};

use counterfactual_verb::{CounterfactualArgs, CounterfactualReceipt, RECEIPT_SCHEMA};
use serde_json::Value;

/// A scenario with one named trunk state and one named branch that forks from
/// it. Every declaration hash is SHA-256 of its content, so the expected diff
/// below is a fixed vector rather than a value the implementation supplies.
const SCENARIO: &str = r#"{
  "schema": "mn-counterfactual/1",
  "trunks": [
    {
      "name": "main@7",
      "ledger_seq": 7,
      "declarations": [
        {"id": "svc.host",   "content_hash": "f9811b73ac5d1a8db842634fc0f871e03207ae44105fc9c2b7f1985e70f90d5a"},
        {"id": "svc.port",   "content_hash": "6c237681e70921603a306be9a1a5d9833fce5c1e268f52b1650970eaad0dce21"},
        {"id": "svc.region", "content_hash": "9c5e52a271b5b3d58de036c8362ab7b82dd4b23aaada40605eb2a2ace218d8e2"}
      ]
    }
  ],
  "branches": [
    {
      "name": "port-fix",
      "fork": "main@7",
      "assumptions": ["port change known at deploy time"],
      "entries": [
        {"branch_seq": 1,
         "op": {"correct": {"target_id": "svc.port",
                            "replacement": {"id": "svc.port",
                                            "content_hash": "c4876de490dcf38b74d6c0d4f120cf01126c3d6a3a49b93ec81caae38ea1497e"},
                            "valid_from": "2026-09-10"}},
         "reason": "raise the port"},
        {"branch_seq": 2,
         "op": {"assert": {"fact": {"id": "svc.region",
                                    "content_hash": "50121d0943b9ac9b30075c43f0daf046c67062007cd9a68cc553fffb804f1e4c"}}},
         "reason": "move region"},
        {"branch_seq": 3,
         "op": {"world_close": {"target_id": "svc.host"}},
         "reason": "retire host"},
        {"branch_seq": 4,
         "op": {"assert": {"fact": {"id": "svc.tls",
                                    "content_hash": "b8d31e852725afb1e26d53bab6095b2bff1749c9275be13ed1c05a56ed31ec09"}}},
         "reason": "enable tls"}
      ]
    }
  ]
}"#;

/// The trunk-vs-branch declaration diff, committed beside the scenario as the
/// expected output: one add, one removal, two changes, nothing unchanged.
const EXPECTED_DIFF: &str = r#"{
  "added_in_branch": [
    {"id": "svc.tls", "content_hash": "b8d31e852725afb1e26d53bab6095b2bff1749c9275be13ed1c05a56ed31ec09"}
  ],
  "removed_in_branch": [
    {"id": "svc.host", "content_hash": "f9811b73ac5d1a8db842634fc0f871e03207ae44105fc9c2b7f1985e70f90d5a"}
  ],
  "changed": [
    {"id": "svc.port",   "trunk_hash": "6c237681e70921603a306be9a1a5d9833fce5c1e268f52b1650970eaad0dce21", "branch_hash": "c4876de490dcf38b74d6c0d4f120cf01126c3d6a3a49b93ec81caae38ea1497e"},
    {"id": "svc.region", "trunk_hash": "9c5e52a271b5b3d58de036c8362ab7b82dd4b23aaada40605eb2a2ace218d8e2", "branch_hash": "50121d0943b9ac9b30075c43f0daf046c67062007cd9a68cc553fffb804f1e4c"}
  ],
  "unchanged": [],
  "skipped": [],
  "total": 6,
  "offered": 6
}"#;

fn write_fixture(dir: &Path) -> PathBuf {
    let path = dir.join("scenario.json");
    std::fs::write(&path, SCENARIO).expect("write scenario fixture");
    path
}

fn args(scenario: PathBuf, trunk: &str, branch: &str) -> CounterfactualArgs {
    CounterfactualArgs {
        scenario,
        trunk: trunk.to_string(),
        branch: branch.to_string(),
    }
}

/// The replay's declaration diff is exactly the committed fixture: the branch
/// was folded from the named trunk state, not from an arbitrary fact list.
#[test]
fn trunk_vs_branch_diff_matches_fixture() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = write_fixture(dir.path());

    let value = counterfactual_verb::run(&args(path, "main@7", "port-fix"))
        .expect("replay a named branch over a named trunk");
    let expected: Value = serde_json::from_str(EXPECTED_DIFF).expect("expected diff fixture");

    assert_eq!(value["schema"], RECEIPT_SCHEMA);
    assert_eq!(value["trunk_rev"], "main@7");
    assert_eq!(value["branch"], "port-fix");
    assert_eq!(value["fork_seq"], serde_json::json!(7));
    assert_eq!(value["declarations"], serde_json::json!(3));
    assert_eq!(value["applied"], serde_json::json!(4));
    assert_eq!(value["skipped"], serde_json::json!(0));
    assert_eq!(
        value["assumptions"],
        serde_json::json!(["port change known at deploy time"])
    );
    assert_eq!(value["diff"], expected, "whole diff must match the fixture");

    // Spot checks so a fixture that was edited in lockstep with the code cannot
    // hide a category swap.
    assert_eq!(value["diff"]["added_in_branch"][0]["id"], "svc.tls");
    assert_eq!(value["diff"]["removed_in_branch"][0]["id"], "svc.host");
    let changed = value["diff"]["changed"].as_array().expect("changed array");
    assert_eq!(changed.len(), 2);
    assert_eq!(changed[0]["id"], "svc.port");
    assert_eq!(changed[1]["id"], "svc.region");
    assert!(
        value["diff"]["unchanged"]
            .as_array()
            .expect("unchanged array")
            .is_empty()
    );
    // Four entries applied, but the world-close removes a trunk declaration:
    // three branch facts remain, so 3 trunk + 3 branch rows are accounted for.
    assert_eq!(value["diff"]["total"], serde_json::json!(6));
    assert_eq!(value["diff"]["offered"], serde_json::json!(6));
}

/// A name that is not in the scenario fails with that exact name in the error;
/// no first-in-file fallback and no guessed revision.
#[test]
fn unknown_revision_errors_by_name() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = write_fixture(dir.path());

    let error = counterfactual_verb::run(&args(path.clone(), "main@99", "port-fix"))
        .expect_err("an unknown trunk revision must fail");
    let message = error.to_string();
    assert!(
        message.contains("main@99"),
        "error must name the revision: {message}"
    );
    assert!(
        message.contains("unknown trunk revision"),
        "error must say what was unknown: {message}"
    );

    let error = counterfactual_verb::run(&args(path, "main@7", "port-fix@missing"))
        .expect_err("an unknown branch name must fail");
    let message = error.to_string();
    assert!(
        message.contains("port-fix@missing"),
        "error must name the branch: {message}"
    );
    assert!(
        message.contains("unknown branch"),
        "error must say what was unknown: {message}"
    );
}

/// The receipt hash is a pure function of the recorded fields: it recomputes
/// after the scenario file is deleted, and changing any recorded field moves it.
#[test]
fn receipt_recomputable_offline() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = write_fixture(dir.path());
    let value = counterfactual_verb::run(&args(path.clone(), "main@7", "port-fix"))
        .expect("replay a named branch over a named trunk");

    let receipt: CounterfactualReceipt =
        serde_json::from_value(value).expect("receipt deserialises from its own JSON");
    let recorded = receipt.receipt_hash.clone();
    assert_eq!(recorded.len(), 64, "a lowercase hex SHA-256 digest");
    assert!(
        recorded
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    assert_eq!(
        counterfactual_verb::receipt_hash(&receipt),
        recorded,
        "the recorded hash must recompute from the receipt alone"
    );
    assert_eq!(
        counterfactual_verb::receipt_payload(&receipt),
        counterfactual_verb::receipt_payload(&receipt),
        "the payload must be deterministic"
    );

    let mut altered = receipt.clone();
    altered.branch = "another-name".to_string();
    assert_ne!(
        counterfactual_verb::receipt_hash(&altered),
        recorded,
        "the hash must be bound to the branch it names"
    );

    // Offline: the only input file is gone, yet the hash still recomputes.
    std::fs::remove_file(&path).expect("remove scenario fixture");
    assert_eq!(counterfactual_verb::receipt_hash(&receipt), recorded);
}
