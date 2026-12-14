//! F41 — receipt tests for org brain cited answers.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands (another agent owns `lib.rs`, `cli.rs` and `commands.rs`).
//! Once the module is exported from the library, this file can switch to
//! `use memnoth::org_brain_answers::…` without changing any test body.
//!
//! Three receipts are checked: only cited sources become claims, an uncited
//! match is refused without its text leaking, and the trim counts reconcile.

#[path = "../src/org_brain_answers.rs"]
mod org_brain_answers;

use org_brain_answers::{Source, answer, run};
use serde_json::json;

fn source(id: &str, text: &str) -> Source {
    Source {
        id: id.to_string(),
        text: text.to_string(),
    }
}

fn claim_list(value: &serde_json::Value) -> &Vec<serde_json::Value> {
    value["claims"].as_array().expect("claims is an array")
}

fn count(value: &serde_json::Value, key: &str) -> u64 {
    value["trim"][key].as_u64().expect("trim count is a number")
}

/// Only sources whose text contains a question term become claims, each
/// copied verbatim from its source and citing that source's id. The
/// unmatched source contributes a receipt but no claim and no text.
#[test]
fn cited_answer_only_cites_matching_sources() {
    let sources = vec![
        source("policy-1", "rotation policy uses exponential backoff"),
        source("vault-1", "the vault stores bi-temporal facts"),
        source("policy-2", "backoff resets after the rotation window"),
    ];

    let value = answer("rotation backoff", &sources);
    assert_eq!(value["schema"], "mn-org-brain-answers/1");
    assert_eq!(value["question"], "rotation backoff");

    let claims = claim_list(&value);
    assert_eq!(claims.len(), 2, "two sources contain a question term");
    assert_eq!(
        claims[0]["text"],
        "rotation policy uses exponential backoff"
    );
    assert_eq!(claims[0]["citations"], json!(["policy-1"]));
    assert_eq!(claims[0]["matched_terms"], json!(["backoff", "rotation"]));
    assert_eq!(
        claims[1]["text"],
        "backoff resets after the rotation window"
    );
    assert_eq!(claims[1]["citations"], json!(["policy-2"]));
    assert_eq!(claims[1]["matched_terms"], json!(["backoff", "rotation"]));
    for claim in claims.iter() {
        let citations = claim["citations"].as_array().expect("citations array");
        assert!(
            !citations.is_empty(),
            "a claim without citations is refused"
        );
        let text = claim["text"].as_str().expect("claim text");
        assert!(
            sources
                .iter()
                .any(|s| s.text == text && s.id == citations[0].as_str().unwrap_or("")),
            "every claim is copied from the source it cites"
        );
    }
    assert!(
        !value.to_string().contains("bi-temporal"),
        "the unmatched source text never reaches the answer"
    );

    let via_run = run(&json!({
        "question": "rotation backoff",
        "sources": sources.iter().map(|s| json!({"id": s.id, "text": s.text})).collect::<Vec<_>>(),
    }))
    .expect("a non-empty question answers");
    assert_eq!(claim_list(&via_run).len(), 2);
    assert_eq!(via_run["claims"][0]["citations"], json!(["policy-1"]));
}

/// A matching source with a blank citation id is refused: no claim cites it,
/// its text appears nowhere in the answer, and the trim receipt says why.
/// A claim injected directly into the `run` input is likewise ignored,
/// because only `sources` can produce claims.
#[test]
fn uncited_claim_refused() {
    let sources = vec![
        source("", "rotation zebraquartz withheld phrase"),
        source("policy-1", "rotation policy uses exponential backoff"),
    ];

    let value = answer("rotation", &sources);
    let claims = claim_list(&value);
    assert_eq!(claims.len(), 1, "only the cited source becomes a claim");
    assert_eq!(claims[0]["citations"], json!(["policy-1"]));
    assert_eq!(count(&value, "refused_uncited_count"), 1);
    assert_eq!(count(&value, "cited_count"), 1);
    assert!(
        !value.to_string().contains("zebraquartz"),
        "refused text must not leak into the answer"
    );
    let refused = &value["trim"]["receipts"][0];
    assert_eq!(refused["id"], "");
    assert_eq!(refused["disposition"], "refused_uncited");
    assert_eq!(refused["reason"], "missing_citation_id");

    let injected = run(&json!({
        "question": "rotation",
        "claims": [{"text": "rotation injectedphrase claim", "citations": []}],
        "sources": [
            {"id": "policy-1", "text": "rotation policy uses exponential backoff"},
        ],
    }))
    .expect("a non-empty question answers");
    assert_eq!(claim_list(&injected).len(), 1);
    assert_eq!(injected["claims"][0]["citations"], json!(["policy-1"]));
    assert!(
        !injected.to_string().contains("injectedphrase"),
        "a caller-supplied claim without a source is refused"
    );
}

/// The trim receipts partition the offer exactly: offered equals cited plus
/// trimmed, trimmed equals refused-uncited plus empty-text plus unmatched,
/// one receipt per offered source, and the cited receipts are precisely the
/// claims, in order.
#[test]
fn trim_counts_reconcile() {
    let sources = vec![
        source("s1", "rotation policy uses exponential backoff"),
        source("", "rotation phrase without a citation"),
        source("s3", "   "),
        source("s4", "the vault stores bi-temporal facts"),
        source("s5", "rotation window resets the backoff timer"),
    ];

    let value = answer("rotation backoff", &sources);
    assert_eq!(count(&value, "offered_count"), 5);
    assert_eq!(count(&value, "cited_count"), 2);
    assert_eq!(count(&value, "trimmed_count"), 3);
    assert_eq!(count(&value, "refused_uncited_count"), 1);
    assert_eq!(count(&value, "empty_text_count"), 1);
    assert_eq!(count(&value, "unmatched_count"), 1);
    assert_eq!(
        count(&value, "offered_count"),
        count(&value, "cited_count") + count(&value, "trimmed_count")
    );
    assert_eq!(
        count(&value, "trimmed_count"),
        count(&value, "refused_uncited_count")
            + count(&value, "empty_text_count")
            + count(&value, "unmatched_count")
    );

    let claims = claim_list(&value);
    assert_eq!(claims.len() as u64, count(&value, "cited_count"));
    let receipts = value["trim"]["receipts"]
        .as_array()
        .expect("receipts array");
    assert_eq!(
        receipts.len(),
        sources.len(),
        "one receipt per offered source"
    );
    let cited_ids: Vec<&str> = receipts
        .iter()
        .filter(|receipt| receipt["disposition"] == "cited")
        .map(|receipt| receipt["id"].as_str().expect("receipt id"))
        .collect();
    let claim_ids: Vec<&str> = claims
        .iter()
        .map(|claim| claim["citations"][0].as_str().expect("claim citation id"))
        .collect();
    assert_eq!(
        cited_ids, claim_ids,
        "cited receipts are exactly the claims"
    );
    assert_eq!(cited_ids, vec!["s1", "s5"]);
    assert_eq!(receipts[1]["disposition"], "refused_uncited");
    assert_eq!(receipts[2]["disposition"], "empty_text");
    assert_eq!(receipts[3]["disposition"], "unmatched");
    for receipt in receipts.iter() {
        assert!(
            matches!(
                receipt["disposition"].as_str(),
                Some("cited" | "refused_uncited" | "empty_text" | "unmatched")
            ),
            "every receipt states a known disposition"
        );
    }
}
