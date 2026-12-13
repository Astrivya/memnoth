//! F29 receipt tests for the alternate provenance-chain surface.
//!
//! The module is included by path, so these tests compile with plain `rustc`
//! before — and independently of — the `pub mod provenance_chain;` line in
//! `lib.rs`. Three receipts are required:
//! 1. the chain walks genesis to terminal and returns hashes end-to-end;
//! 2. truncation is refused by the walk and by the per-step seal check;
//! 3. verification is offline: only the steps, an id and a secret are read.

#[path = "../src/provenance_chain.rs"]
mod provenance_chain;

use provenance_chain::{Step, chain, seal, verify_at};

const SECRET: &str = "local-only-secret";

fn receipt_steps(secret: &str) -> Vec<Step> {
    let ingest = seal("ingest", "", "extract", secret);
    let extract = seal("extract", &ingest.hash, "verify", secret);
    let verify = seal("verify", &extract.hash, "", secret);
    vec![ingest, extract, verify]
}

#[test]
fn chain_walks_id_to_hash_end_to_end() {
    let steps = receipt_steps(SECRET);
    let walked = chain(&steps).expect("contiguous chain");
    assert_eq!(
        walked,
        vec![
            steps[0].hash.clone(),
            steps[1].hash.clone(),
            steps[2].hash.clone()
        ]
    );
    assert!(walked.iter().all(|hash| hash.starts_with("h1:")));
    assert!(chain(&[]).is_err(), "no steps is not a chain");
    assert!(chain(&steps[1..]).is_err(), "no genesis is not a chain");
}

#[test]
fn truncation_is_detected_by_the_walk_and_by_verification() {
    let steps = receipt_steps(SECRET);
    assert!(
        chain(&steps[..2]).is_err(),
        "dropping the tail leaves a link pointing at a missing step"
    );

    // Hiding the cut by making the kept tail look terminal changes the sealed
    // body, so the offline check refuses it even though the walk now succeeds.
    let mut hidden = steps[..2].to_vec();
    hidden[1].to.clear();
    assert!(
        chain(&hidden).is_ok(),
        "structurally complete, but not sealed"
    );
    assert!(
        !verify_at(&hidden, "extract", SECRET),
        "the rewritten body no longer matches its hash"
    );
    assert!(
        !verify_at(&hidden, "verify", SECRET),
        "the dropped step is gone"
    );
}

#[test]
fn offline_verify_uses_only_steps_id_and_secret() {
    let steps = receipt_steps(SECRET);
    for id in ["ingest", "extract", "verify"] {
        assert!(
            verify_at(&steps, id, SECRET),
            "{id} seals with the right secret"
        );
    }
    assert!(!verify_at(&steps, "ingest", "wrong-secret"));
    assert!(!verify_at(&steps, "missing", SECRET));

    let mut tampered = steps.clone();
    tampered[1].id = "mutated".to_string();
    assert!(!verify_at(&tampered, "mutated", SECRET));

    // Pure: the same inputs give the same answer on every call, with no clock,
    // network, store or model work on this path.
    assert_eq!(
        verify_at(&steps, "verify", SECRET),
        verify_at(&steps, "verify", SECRET)
    );
}
