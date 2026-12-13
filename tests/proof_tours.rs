//! F79 receipt tests for the community proof-tour evaluator.
//!
//! Wiring-free: the parent task owns the `pub mod proof_tours;` line in
//! `src/lib.rs`, so this suite includes the source directly. Once the module is
//! declared, replace the `#[path]` include with `use memnoth::proof_tours::…`
//! without changing any test body.
//!
//! Every case reads a receipt, because the receipt is what a caller sees.

#[path = "../src/proof_tours.rs"]
mod proof_tours;

use proof_tours::{SCHEMA, Tour, evaluate, run};
use serde_json::{Value, json};

fn tour(steps: &[&str], aide: bool) -> Value {
    json!({ "steps": steps, "aide": aide })
}

fn tours(items: Vec<Value>) -> Value {
    json!({ "tours": items })
}

/// Unaided reruns are counted; ordinary narration is not a proof step.
#[test]
fn unaided_steps_are_counted() {
    let t = Tour {
        steps: vec![
            "open the docs".to_string(),
            "rerun: build from a clean checkout".to_string(),
            "rerun: run the tests offline".to_string(),
        ],
        aide: false,
    };
    let receipt = evaluate(&t);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["aide"], json!(false));
    assert_eq!(receipt["steps"], json!(3));
    assert_eq!(receipt["reruns"], json!(2));
    assert_eq!(receipt["unaided_reruns"], json!(2));
    assert_eq!(receipt["aided_reruns"], json!(0));

    let aggregate = run(&tours(vec![tour(
        &[
            "open the docs",
            "rerun: build from a clean checkout",
            "rerun: run the tests offline",
        ],
        false,
    )]))
    .expect("a valid tour must produce a receipt");
    assert_eq!(aggregate["tours"], json!(1));
    assert_eq!(aggregate["unaided_reruns"], json!(2));
    assert_eq!(aggregate["aided_reruns"], json!(0));
}

/// Aided reruns are reported in their own field and excluded from the unaided
/// count — both when a single step names the aide and when the whole tour was
/// guided.
#[test]
fn aided_steps_are_excluded() {
    let mixed = Tour {
        steps: vec![
            "rerun: solo reproduction".to_string(),
            "aided rerun: guided walkthrough".to_string(),
            "rerun: repeated with (aided) help".to_string(),
            "a note that is not a rerun".to_string(),
        ],
        aide: false,
    };
    let receipt = evaluate(&mixed);
    assert_eq!(receipt["reruns"], json!(3));
    assert_eq!(receipt["unaided_reruns"], json!(1));
    assert_eq!(receipt["aided_reruns"], json!(2));

    let guided = Tour {
        steps: vec!["rerun: looks solo but was guided".to_string()],
        aide: true,
    };
    let guided_receipt = evaluate(&guided);
    assert_eq!(guided_receipt["unaided_reruns"], json!(0));
    assert_eq!(guided_receipt["aided_reruns"], json!(1));

    let aggregate = run(&tours(vec![
        tour(
            &[
                "rerun: solo reproduction",
                "aided rerun: guided walkthrough",
            ],
            false,
        ),
        tour(&["rerun: looks solo but was guided"], true),
    ]))
    .expect("a valid set of tours must produce a receipt");
    assert_eq!(aggregate["unaided_reruns"], json!(1));
    assert_eq!(aggregate["aided_reruns"], json!(2));
    assert_eq!(aggregate["denominator"], json!(3));
}

/// The denominator is always present, including for a tour with no reruns, so
/// "no reruns recorded" is distinguishable from "no unaided reruns".
#[test]
fn denominator_is_present() {
    let empty = evaluate(&Tour {
        steps: vec!["open the docs".to_string()],
        aide: false,
    });
    assert!(
        empty.get("denominator").is_some(),
        "denominator is reported"
    );
    assert_eq!(empty["denominator"], json!(0));
    assert_eq!(empty["unaided_reruns"], json!(0));
    assert!(empty["unaided_share"].is_null(), "no reruns means no share");

    let aggregate = run(&tours(vec![
        tour(&["open the docs"], false),
        tour(&["rerun: build from a clean checkout"], false),
    ]))
    .expect("a valid set of tours must produce a receipt");
    assert!(
        aggregate.get("denominator").is_some(),
        "aggregate denominator is reported"
    );
    assert_eq!(aggregate["denominator"], json!(1));
    assert_eq!(aggregate["per_tour"][0]["denominator"], json!(0));
    assert_eq!(aggregate["per_tour"][1]["denominator"], json!(1));
    assert_eq!(aggregate["unaided_share"], json!(1.0));
}
