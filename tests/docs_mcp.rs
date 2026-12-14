//! F75 — receipt tests for the docs-as-MCP surface.
//!
//! Hidden is not leaked: a public page (the `pricing.md` surface) is served,
//! a private page answers exactly like a missing one, and a listing names
//! only public paths. The module is included by path so this suite compiles
//! and runs before the CLI wiring lands; every test reads the receipt
//! returned by `run`, because the receipt is the contract a caller sees.

#[path = "../src/docs_mcp.rs"]
mod docs_mcp;

use docs_mcp::{DocPage, SCHEMA, list, run, serve};
use serde_json::{Value, json};

const PRIVATE_BODY: &str = "private-door-body-never-served";

fn pages() -> Vec<DocPage> {
    vec![
        DocPage {
            path: "pricing.md".to_string(),
            public: true,
            body: "# Pricing\n\nPublic pricing surface.\n".to_string(),
        },
        DocPage {
            path: "internal/roadmap.md".to_string(),
            public: false,
            body: PRIVATE_BODY.to_string(),
        },
        DocPage {
            path: "help.md".to_string(),
            public: true,
            body: "# Help\n".to_string(),
        },
    ]
}

fn pages_json() -> Value {
    json!([
        {"path": "pricing.md", "public": true, "body": "# Pricing\n\nPublic pricing surface.\n"},
        {"path": "internal/roadmap.md", "public": false, "body": PRIVATE_BODY},
        {"path": "help.md", "public": true, "body": "# Help\n"},
    ])
}

/// A public page is served: `serve` returns its body and the receipt
/// reports it found, with the path and body the caller asked for.
#[test]
fn receipt_public_page_is_served() {
    let pages = pages();
    assert_eq!(
        serve(&pages, "pricing.md").as_deref(),
        Some("# Pricing\n\nPublic pricing surface.\n")
    );

    let receipt = run(&json!({
        "action": "serve",
        "pages": pages_json(),
        "path": "pricing.md",
    }))
    .expect("public page must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("serve"));
    assert_eq!(receipt["status"], json!("ok"));
    assert_eq!(receipt["found"], json!(true));
    assert_eq!(receipt["path"], json!("pricing.md"));
    assert_eq!(
        receipt["body"],
        json!("# Pricing\n\nPublic pricing surface.\n")
    );

    // Omitting `action` infers serve from the presence of a path.
    let inferred = run(&json!({"pages": pages_json(), "path": "pricing.md"}))
        .expect("inferred serve must produce a receipt");
    assert_eq!(inferred, receipt);
}

/// A private page is indistinguishable from a missing one: `serve` answers
/// `None` for both, and the receipts are identical apart from echoing back
/// the path the caller itself supplied — no body, no visibility flag, and
/// no trace of the private body in either.
#[test]
fn receipt_private_is_indistinguishable_from_missing() {
    let pages = pages();
    let private = serve(&pages, "internal/roadmap.md");
    let missing = serve(&pages, "no-such-page.md");
    assert_eq!(private, None);
    assert_eq!(private, missing);

    let serve_receipt = |path: &str| {
        run(&json!({"pages": pages_json(), "path": path})).expect("serve must produce a receipt")
    };
    let private_receipt = serve_receipt("internal/roadmap.md");
    let missing_receipt = serve_receipt("no-such-page.md");
    for receipt in [&private_receipt, &missing_receipt] {
        assert_eq!(receipt["schema"], json!(SCHEMA));
        assert_eq!(receipt["status"], json!("not_found"));
        assert_eq!(receipt["found"], json!(false));
        assert_eq!(receipt["body"], Value::Null);
        assert_eq!(receipt["reason"], json!("not_found"));
        assert!(
            !receipt.to_string().contains(PRIVATE_BODY),
            "no receipt may leak the private body: {receipt}"
        );
    }

    // Apart from the caller-supplied path echo, the receipts are equal:
    // probing a private path reveals nothing a missing path would not.
    let mut normalized_private = private_receipt
        .as_object()
        .expect("receipt is an object")
        .clone();
    let mut normalized_missing = missing_receipt
        .as_object()
        .expect("receipt is an object")
        .clone();
    normalized_private.remove("path");
    normalized_missing.remove("path");
    assert_eq!(normalized_private, normalized_missing);
}

/// A listing names only public paths: the private path is omitted entirely
/// (not redacted, not counted), so discovery cannot reveal it exists.
#[test]
fn receipt_list_excludes_private_pages() {
    let pages = pages();
    assert_eq!(list(&pages), ["pricing.md", "help.md"]);

    let receipt = run(&json!({"action": "list", "pages": pages_json()}))
        .expect("list must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("list"));
    assert_eq!(receipt["status"], json!("ok"));
    assert_eq!(receipt["paths"], json!(["pricing.md", "help.md"]));
    assert_eq!(receipt["count"], json!(2));

    let rendered = receipt.to_string();
    assert!(
        !rendered.contains("internal/roadmap.md"),
        "list must not name a private path: {receipt}"
    );
    assert!(
        !rendered.contains(PRIVATE_BODY),
        "list must not leak a private body: {receipt}"
    );
}
