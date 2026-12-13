//! F100 receipt tests: `offered` partitions into served/blocked/skipped, a
//! mismatch is refused, and the accounting charges zero tokens.
//!
//! The module is included by path so these tests run without any change to the
//! library's module list. Integrating it into the binary only adds a `pub mod`
//! line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../src/no_token_tax.rs"]
mod no_token_tax;

use no_token_tax::{Offer, SCHEMA, TAX, reconcile, run, run_json};
use serde_json::json;

fn balanced() -> Offer {
    Offer {
        offered: 8,
        served: 3,
        blocked: 2,
        skipped: 3,
    }
}

#[test]
fn reconcile_accepts_a_partitioned_offer() {
    let receipt = reconcile(&balanced()).expect("a partitioned offer reconciles");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["offered"], 8);
    assert_eq!(receipt["served"], 3);
    assert_eq!(receipt["blocked"], 2);
    assert_eq!(receipt["skipped"], 3);
    assert_eq!(receipt["accounted"], 8);
    assert_eq!(
        receipt["offered"],
        receipt["served"].as_u64().unwrap()
            + receipt["blocked"].as_u64().unwrap()
            + receipt["skipped"].as_u64().unwrap()
    );
}

#[test]
fn reconcile_refuses_a_mismatched_offer() {
    let bad = Offer {
        offered: 8,
        served: 3,
        blocked: 2,
        skipped: 2,
    };
    let err = reconcile(&bad).expect_err("offered 8 != 3 + 2 + 2");
    let text = err.to_string();
    assert!(text.contains("does not reconcile"), "{text}");
    assert!(text.contains("offered 8"), "{text}");

    // The CLI-shaped entry point refuses the same batch rather than quietly
    // filling the missing token with a plausible count.
    let args = json!({ "offer": { "offered": 8, "served": 3, "blocked": 2, "skipped": 2 } });
    assert!(run(&args).is_err());
}

#[test]
fn the_receipt_tax_is_zero() {
    let receipt = reconcile(&balanced()).expect("partitioned offer");
    assert_eq!(receipt["tax"], TAX);
    assert_eq!(receipt["tax"], 0);
    assert_eq!(
        run(&json!({ "offered": 4, "served": 4, "blocked": 0, "skipped": 0 }))
            .expect("flat args are accepted")["tax"],
        0
    );
    assert_eq!(
        run_json(r#"{"offer":{"offered":2,"served":0,"blocked":1,"skipped":1}}"#)
            .expect("JSON string args are accepted")["tax"],
        0
    );
}
