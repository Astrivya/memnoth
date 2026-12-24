//! F13 — receipt tests for the one retrieval-experiment verb.
//!
//! The verb is included by source path so these tests exercise exactly the
//! file the dispatcher will call. No `lib.rs` wiring, model, network, vault or
//! subprocess is involved. Each test grades one honesty contract of the
//! receipt: real denominators, named missing arms, and no invented score.

#[path = "../../src/features/retrieval_experiments.rs"]
pub mod retrieval_experiments;

#[path = "../../src/features/retrieval_experiments_verb.rs"]
mod verb;

use serde_json::Value;
use verb::{RetrievalArgs, SCHEMA, run};

#[test]
fn arm_receipt_reports_real_scores_with_their_denominators() {
    let receipt = run(&RetrievalArgs {
        arm: "graph".to_string(),
        ..RetrievalArgs::default()
    })
    .expect("a declared arm must replay");

    assert_eq!(receipt["schema"], Value::from(SCHEMA));
    assert_eq!(receipt["requested_arm"], "graph");
    assert_eq!(receipt["resolved_arms"], serde_json::json!(["graph"]));
    assert_eq!(receipt["coverage"]["present"], 1);
    assert_eq!(receipt["coverage"]["declared"], 4);
    assert_eq!(receipt["coverage"]["percent"], 25);

    let precision = &receipt["precision"];
    assert!(
        !precision.is_null(),
        "a declared arm with queries has a score"
    );
    assert_eq!(precision["metric"], "recall_at_k");
    assert_eq!(
        precision["queries"], 6,
        "the committed fixture has six queries"
    );
    assert_eq!(
        precision["runs"], 6,
        "one stored run per query for this arm"
    );
    assert_eq!(precision["scored_queries"], 6);

    let hits = precision["hits"].as_u64().expect("hits");
    let relevant = precision["relevant"]
        .as_u64()
        .expect("relevant denominator");
    assert!(relevant > 0, "a denominator must be present");
    assert!(hits <= relevant, "hits cannot exceed ground truth");
    let mean = precision["mean_recall_at_k"]
        .as_f64()
        .expect("a measured mean, not null");
    assert!((0.0..=1.0).contains(&mean));

    // Every per-query score is exactly hits / relevant: the denominator is
    // carried through, not a rounded or invented number.
    let rows = precision["per_query"].as_array().expect("per_query");
    assert_eq!(rows.len(), 6);
    for row in rows {
        let row_hits = row["hits"].as_u64().expect("row hits");
        let row_relevant = row["relevant"].as_u64().expect("row relevant");
        assert!(row_relevant > 0);
        let expected = row_hits as f64 / row_relevant as f64;
        let recall = row["recall_at_k"].as_f64().expect("row recall");
        assert!(
            (recall - expected).abs() < 1e-9,
            "{}: recall {} must equal {}/{}",
            row["query_id"],
            recall,
            row_hits,
            row_relevant
        );
    }
}

#[test]
fn missing_arms_are_labelled_and_carry_no_score() {
    let receipt = run(&RetrievalArgs {
        arm: "bm25".to_string(),
        ..RetrievalArgs::default()
    })
    .expect("a declared arm must replay");

    let coverage = &receipt["coverage"];
    assert_eq!(coverage["present"], 1);
    assert_eq!(coverage["declared"], 4);
    assert_eq!(coverage["state"], "partial");
    assert_eq!(coverage["line"], "present=1/4 missing=3 state=partial");
    let missing: Vec<&str> = coverage["missing"]
        .as_array()
        .expect("missing labels")
        .iter()
        .map(|value| value.as_str().expect("label"))
        .collect();
    assert_eq!(
        missing,
        ["rrf", "weighted-calibrated-fusion", "graph"],
        "missing arms are named from the core's declaration order"
    );

    // Only the arm that ran has a score row. A missing arm is absent rather
    // than present with a plausible-looking zero.
    let arms = receipt["arms"].as_object().expect("arms object");
    assert_eq!(arms.len(), 1);
    assert!(arms.contains_key("bm25"));
    for label in missing {
        assert!(!arms.contains_key(label), "{label} did not run");
    }

    let serialized = receipt.to_string();
    for label in ["rrf", "weighted-calibrated-fusion", "graph"] {
        assert!(
            !serialized.contains(&format!("\"{label}\":{{")),
            "{label} must not appear as a score row"
        );
    }
}

#[test]
fn unknown_arm_reports_null_score_instead_of_inventing_one() {
    let receipt = run(&RetrievalArgs {
        arm: "not-an-arm".to_string(),
        ..RetrievalArgs::default()
    })
    .expect("an unknown arm is an honest receipt, not an error");

    assert!(receipt["precision"].is_null());
    assert_eq!(receipt["resolved_arms"], serde_json::json!([]));
    assert_eq!(receipt["coverage"]["present"], 0);
    assert_eq!(receipt["coverage"]["declared"], 4);
    assert_eq!(receipt["coverage"]["percent"], 0);
    assert_eq!(receipt["coverage"]["state"], "none");
    assert_eq!(
        receipt["coverage"]["missing"].as_array().map(Vec::len),
        Some(4)
    );
    assert!(
        receipt["arms"]
            .as_object()
            .is_some_and(|arms| arms.is_empty())
    );

    let reason = receipt["unknowns"]["precision"]
        .as_str()
        .expect("a reason for the null score");
    assert!(reason.contains("not one of the declared arms"));

    let serialized = receipt.to_string();
    assert!(
        !serialized.contains("mean_recall_at_k"),
        "no score field may be manufactured for an arm that did not run"
    );
}
