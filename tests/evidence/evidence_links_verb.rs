//! F29 receipt tests for the wired provenance-chain verb.
//!
//! Self-contained: the module under test is included by path so these tests
//! run before `lib.rs` gains its `pub mod evidence_links_verb;` line. The two
//! crate-root shims below only re-export types that already exist; once the
//! module is wired they can be deleted and the tests still compile unchanged.
//!
//! Three receipts are required by the feature gate:
//! 1. a chain builds from named source identities and seals every link;
//! 2. truncation is detected against the checkpoint and never reads verified;
//! 3. verification is offline — no network, no store, no clock is consulted.

use serde_json::json;

pub mod cli {
    pub use memnoth::cli::EvidenceArgs;
}

pub mod evidence_links {
    pub use memnoth::evidence_links::{EVIDENCE_FOR, SourceIdentity, render_evidence_links};
}

#[path = "../../src/evidence/evidence_links_verb.rs"]
mod evidence_links_verb;

use crate::cli::EvidenceArgs;
use evidence_links_verb::{
    CLAIM_FENCE, GENESIS_HASH, ProvenanceChain, SCHEMA, build_chain, chain_to_value, hash_value,
    identity_source, link_body, run, verify_chain,
};
use memnoth::evidence_links::{EVIDENCE_FOR, SourceIdentity};

fn source(revision: &str) -> SourceIdentity {
    SourceIdentity {
        symbol: "rate_limit".to_string(),
        file: "src/rate_limit.rs".to_string(),
        revision: revision.to_string(),
    }
}

#[test]
fn chain_builds_for_a_named_artefact() {
    let sources = vec![source("rev-1"), source("rev-2"), source("rev-3")];
    let chain = build_chain("src/rate_limit.rs", &sources, true);

    assert_eq!(chain.artefact, "src/rate_limit.rs");
    assert_eq!(chain.links.len(), 3);
    assert_eq!(
        chain.links.iter().map(|link| link.seq).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(chain.links[0].prev_hash, GENESIS_HASH);
    assert_eq!(chain.links[1].prev_hash, chain.links[0].link_hash);
    assert_eq!(chain.links[2].prev_hash, chain.links[1].link_hash);

    for link in &chain.links {
        assert_eq!(link.relation, EVIDENCE_FOR);
        assert_eq!(hash_value(&link_body(link)), link.link_hash);
    }

    let checkpoint = chain.checkpoint.as_ref().expect("checkpoint");
    assert_eq!(checkpoint.head_seq, 3);
    assert_eq!(checkpoint.head_hash, chain.links[2].link_hash);

    let rendered = chain_to_value(&chain);
    assert_eq!(rendered["links"].as_array().map(Vec::len), Some(3));
    let verdict = verify_chain(&chain);
    assert_eq!(verdict["state"], json!("verified"));
    assert_eq!(verdict["ok"], json!(true));
    assert_eq!(verdict["count"], json!(3));
}

#[test]
fn truncation_is_detected_and_never_reads_verified() {
    let sources = vec![source("rev-1"), source("rev-2"), source("rev-3")];
    let full = build_chain("src/rate_limit.rs", &sources, true);

    // Drop the tail but keep the anchor: the head is now behind the checkpoint.
    let truncated = ProvenanceChain {
        artefact: full.artefact.clone(),
        links: full.links[..2].to_vec(),
        checkpoint: full.checkpoint.clone(),
    };
    let verdict = verify_chain(&truncated);
    assert_eq!(verdict["state"], json!("truncated"));
    assert_eq!(verdict["ok"], json!(false));
    let detail = verdict["detail"].as_str().expect("detail");
    assert!(detail.contains("head seq 3"), "{detail}");
    assert!(detail.contains("2 link(s)"), "{detail}");

    // With no anchor at all, a missing tail cannot be named as a gap: the
    // honest result is verified-for-what-is-present, not a claimed completeness.
    let unanchored = build_chain("src/rate_limit.rs", &sources, false);
    assert!(unanchored.checkpoint.is_none());
    assert_eq!(verify_chain(&unanchored)["state"], json!("verified"));
}

#[test]
fn offline_verify_needs_no_network_or_store() {
    let sources = vec![source("rev-1"), source("rev-2")];
    let chain = build_chain("offline-artefact", &sources, true);
    let verdict = verify_chain(&chain);
    assert_eq!(verdict["state"], json!("verified"));
    assert_eq!(verdict["offline"], json!(true));
    assert!(
        verdict["detail"]
            .as_str()
            .expect("detail")
            .contains("verified offline")
    );

    // The named-artefact entry point composes and verifies the same way, and
    // carries the pure core's rendered link lines in its envelope.
    let envelope = run(&EvidenceArgs {
        subject: "offline-artefact".to_string(),
    })
    .expect("run");
    assert_eq!(envelope["schema"], json!(SCHEMA));
    assert_eq!(envelope["verification"]["state"], json!("verified"));
    assert_eq!(
        envelope["claim_fence"].as_array().map(Vec::len),
        Some(CLAIM_FENCE.len())
    );
    assert!(
        envelope["links_text"]
            .as_str()
            .expect("links_text")
            .starts_with("link sha256:")
    );

    // An empty subject is refused before any chain work is attempted.
    assert!(
        run(&EvidenceArgs {
            subject: "  ".to_string(),
        })
        .is_err()
    );
    assert_eq!(
        identity_source("offline-artefact").revision,
        hash_value(&json!({
            "artefact": "offline-artefact",
            "relation": EVIDENCE_FOR,
        }))
    );
}
