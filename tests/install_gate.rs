//! Wave-6 HA-05 — receipt tests for the install-gate core.
//!
//! Compiles with a plain `rustc --test` as well as under `cargo test`; the
//! module is included by path so no existing crate file is modified. Each
//! test exercises the `run` receipt API.

#[allow(dead_code)]
#[path = "../src/install_gate.rs"]
mod install_gate;

use install_gate::{Value, run};

fn input(artifacts: &[(&str, bool)]) -> Value {
    Value::Obj(vec![(
        "artifacts".to_owned(),
        Value::Arr(
            artifacts
                .iter()
                .map(|(name, signed)| {
                    Value::Obj(vec![
                        ("name".to_owned(), Value::Str((*name).to_owned())),
                        ("signed".to_owned(), Value::Bool(*signed)),
                    ])
                })
                .collect(),
        ),
    )])
}

/// Pass: every supplied artifact is signed, so the receipt accepts them all
/// with an empty refusal list.
#[test]
fn signed_artifacts_are_accepted() {
    let receipt =
        run(&input(&[("alpha", true), ("beta", true)])).expect("signed artifacts are accepted");
    let json = receipt.to_json_string();
    assert!(json.contains("\"count\":2"), "{json}");
    assert!(json.contains("\"accepted\":[\"alpha\",\"beta\"]"), "{json}");
    assert!(json.contains("\"refused\":[]"), "{json}");
    assert!(json.contains("\"empty\":false"), "{json}");
}

/// Named refusal: one unsigned artifact refuses the set and names that
/// artifact, so an untrusted binary cannot pass behind a signed one.
#[test]
fn unsigned_artifact_refused_by_name() {
    let error = run(&input(&[("alpha", true), ("ghost-binary", false)]))
        .expect_err("an unsigned artifact must refuse the set");
    assert!(
        error.contains("ghost-binary"),
        "the refusal must name the unsigned artifact, got: {error}"
    );
    assert!(
        error.contains("unsigned install refused"),
        "the refusal must state the invariant, got: {error}"
    );
}

/// Honest empty: no artifacts supplied means an explicit empty receipt, not
/// an acceptance with invented counts.
#[test]
fn empty_artifact_set_receipt_is_honest() {
    let receipt = run(&input(&[])).expect("an empty set must produce a receipt");
    let json = receipt.to_json_string();
    for field in [
        "\"count\":0",
        "\"accepted\":[]",
        "\"refused\":[]",
        "\"empty\":true",
    ] {
        assert!(
            json.contains(field),
            "empty receipt must report {field}: {json}"
        );
    }
    let reason = receipt.get("reason").and_then(Value::as_str).unwrap_or("");
    assert!(reason.contains("nothing to install"), "{reason}");
}
