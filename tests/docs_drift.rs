//! F162 — receipt checks for docs-vs-code drift.
//!
//! The module is included by path so these tests grade the same pure core
//! the CLI will dispatch to once `src/docs_drift.rs` is declared in `lib.rs`.
//! No I/O, no network — only claims and code texts. Every test reads the
//! receipt returned by `check` (and its `run` twin), because the receipt is
//! the contract a CI gate sees.

#[path = "../src/docs_drift.rs"]
mod docs_drift;

use docs_drift::{DocClaim, check, run};
use serde_json::json;

fn claim(path: &str, claim: &str, code_ref: &str) -> DocClaim {
    DocClaim {
        path: path.to_string(),
        claim: claim.to_string(),
        code_ref: code_ref.to_string(),
    }
}

/// Claims whose text still matches the code are clean — at the single
/// source and at every mirror of it.
#[test]
fn matching_claims_are_clean() {
    let claims = vec![
        claim(
            "docs/cli/README.md",
            "docs session pages=3",
            "render_docs_surface",
        ),
        claim(
            "contract/command-surface.md",
            "docs session pages=3",
            "render_docs_surface",
        ),
    ];
    let code = vec![(
        "render_docs_surface".to_string(),
        "docs session pages=3".to_string(),
    )];

    let receipt = check(&claims, &code);
    assert_eq!(receipt["kind"], "docs_drift");
    assert_eq!(receipt["schema"], json!(docs_drift::SCHEMA));
    assert_eq!(receipt["checked"], 2);
    assert_eq!(receipt["drifted"], 0);
    assert_eq!(receipt["clean"], true);
    assert_eq!(receipt["drifted_claims"], json!([]));
    assert_eq!(receipt["drift"], json!([]));

    let via_run = run(&json!({
        "claims": [
            { "path": "docs/cli/README.md", "claim": "docs session pages=3", "code_ref": "render_docs_surface" },
            { "path": "contract/command-surface.md", "claim": "docs session pages=3", "code_ref": "render_docs_surface" }
        ],
        "code": [["render_docs_surface", "docs session pages=3"]]
    }))
    .expect("matching claims must produce a receipt");
    assert_eq!(via_run, receipt);
}

/// A claim whose code text differs is drift, named in the receipt with the
/// path, reference and both texts.
#[test]
fn drifted_claim_is_named() {
    let claims = vec![
        claim(
            "docs/cli/README.md",
            "docs session pages=3",
            "render_docs_surface",
        ),
        claim(
            "docs/cli/README.md",
            "docs vault pages=1",
            "render_vault_surface",
        ),
    ];
    let code = vec![
        (
            "render_docs_surface".to_string(),
            "docs session pages=4".to_string(),
        ),
        (
            "render_vault_surface".to_string(),
            "docs vault pages=1".to_string(),
        ),
    ];

    let receipt = check(&claims, &code);
    assert_eq!(receipt["checked"], 2);
    assert_eq!(receipt["drifted"], 1);
    assert_eq!(receipt["clean"], false);
    assert_eq!(
        receipt["drifted_claims"],
        json!(["docs session pages=3"]),
        "the drifted claim is named, the clean one is not"
    );

    let drift = &receipt["drift"][0];
    assert_eq!(drift["path"], "docs/cli/README.md");
    assert_eq!(drift["claim"], "docs session pages=3");
    assert_eq!(drift["code_ref"], "render_docs_surface");
    assert_eq!(drift["reason"], "text_differs");
    assert_eq!(drift["documented"], "docs session pages=3");
    assert_eq!(drift["actual"], "docs session pages=4");

    let via_run = run(&json!({
        "claims": [
            { "path": "docs/cli/README.md", "claim": "docs session pages=3", "code_ref": "render_docs_surface" },
            { "path": "docs/cli/README.md", "claim": "docs vault pages=1", "code_ref": "render_vault_surface" }
        ],
        "code": {
            "render_docs_surface": "docs session pages=4",
            "render_vault_surface": "docs vault pages=1"
        }
    }))
    .expect("a drifted claim must still produce a receipt");
    assert_eq!(via_run, receipt);
}

/// A claim naming a code reference with no current text is drift too —
/// missing is not clean.
#[test]
fn missing_code_ref_is_drift() {
    let claims = vec![claim(
        "docs/cli/README.md",
        "docs session pages=3",
        "removed_surface",
    )];
    let code = vec![(
        "render_docs_surface".to_string(),
        "docs session pages=3".to_string(),
    )];

    let receipt = check(&claims, &code);
    assert_eq!(receipt["checked"], 1);
    assert_eq!(receipt["drifted"], 1);
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["drifted_claims"], json!(["docs session pages=3"]));

    let drift = &receipt["drift"][0];
    assert_eq!(drift["path"], "docs/cli/README.md");
    assert_eq!(drift["claim"], "docs session pages=3");
    assert_eq!(drift["code_ref"], "removed_surface");
    assert_eq!(drift["reason"], "missing_code_ref");
    assert_eq!(drift["documented"], "docs session pages=3");
    assert_eq!(drift["actual"], json!(null));

    let via_run = run(&json!({
        "claims": [
            { "path": "docs/cli/README.md", "claim": "docs session pages=3", "code_ref": "removed_surface" }
        ],
        "code": [["render_docs_surface", "docs session pages=3"]]
    }))
    .expect("a missing code ref must still produce a receipt");
    assert_eq!(via_run, receipt);
}
