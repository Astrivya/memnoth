//! MC-48 receipt tests: a pinned manifest plans with its tools listed
//! sorted, an unpinned digest is refused, and an empty tools list is
//! reported honestly rather than planned as a success.
//!
//! The module is included by path so these tests run without any change
//! to the library's module list. Integrating it into the binary only
//! adds a `pub mod` line in `src/lib.rs`; the tests keep compiling
//! either way.

#[path = "../src/docker_import_plan.rs"]
mod docker_import_plan;

use docker_import_plan::{Manifest, SCHEMA, is_pinned_digest, plan, run};
use serde_json::json;

/// A pinned digest: exactly 64 hex characters.
const PINNED_DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn manifest(image: &str, digest: &str, tools: &[&str]) -> Manifest {
    Manifest {
        image: image.to_string(),
        digest: digest.to_string(),
        tools: tools.iter().map(|tool| tool.to_string()).collect(),
    }
}

#[test]
fn pinned_manifest_plans_with_tools_sorted() {
    let receipt = plan(&manifest(
        "tools-image",
        PINNED_DIGEST,
        &["write_file", "read_file", "search_code"],
    ));

    assert!(is_pinned_digest(PINNED_DIGEST));
    assert!(is_pinned_digest(&format!("sha256:{PINNED_DIGEST}")));
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "planned");
    assert_eq!(receipt["plan_ok"], true);
    assert_eq!(receipt["pinned"], true);
    assert_eq!(receipt["digest_pinned"], true);
    assert_eq!(receipt["pinned_digest"], PINNED_DIGEST);
    assert_eq!(receipt["refused"], false);
    assert_eq!(receipt["empty"], false);
    assert_eq!(receipt["has_tools"], true);
    assert_eq!(receipt["image"], "tools-image");
    assert_eq!(receipt["digest"], PINNED_DIGEST);
    assert_eq!(
        receipt["tools"],
        json!(["read_file", "search_code", "write_file"])
    );
    assert_eq!(receipt["tool_count"], 3);
    assert!(
        receipt["steps"]
            .as_array()
            .is_some_and(|steps| !steps.is_empty()),
        "a planned import names its steps: {receipt}"
    );

    // A `sha256:`-prefixed 64-hex digest is pinned too, normalized to
    // the bare hex in the receipt.
    let prefixed = plan(&manifest(
        "tools-image",
        &format!("sha256:{PINNED_DIGEST}"),
        &["read_file"],
    ));
    assert_eq!(prefixed["plan_ok"], true);
    assert_eq!(prefixed["pinned_digest"], PINNED_DIGEST);

    // The JSON entry point reaches the same plan.
    let via_run = run(&json!({
        "image": "tools-image",
        "digest": PINNED_DIGEST,
        "tools": ["write_file", "read_file", "search_code"],
    }))
    .expect("pinned manifest must produce a receipt");
    assert_eq!(via_run["plan_ok"], true);
    assert_eq!(via_run["tools"], receipt["tools"]);
    assert_eq!(via_run["tool_count"], 3);
}

#[test]
fn unpinned_digest_refused() {
    let unpinned = [
        "latest".to_string(),
        "tools-image:latest".to_string(),
        String::new(),
        "abc123".to_string(),
        "g".repeat(64),
        "a".repeat(63),
        "a".repeat(65),
    ];
    for digest in &unpinned {
        assert!(!is_pinned_digest(digest), "digest {digest:?}");
        let receipt = plan(&manifest(
            "tools-image",
            digest,
            &["search_code", "read_file"],
        ));

        assert_eq!(receipt["schema"], SCHEMA);
        assert_eq!(receipt["status"], "refused", "digest {digest:?}");
        assert_eq!(receipt["plan_ok"], false, "digest {digest:?}");
        assert_eq!(receipt["pinned"], false, "digest {digest:?}");
        assert_eq!(receipt["digest_pinned"], false, "digest {digest:?}");
        assert_eq!(receipt["pinned_digest"], serde_json::Value::Null);
        assert_eq!(receipt["refused"], true, "digest {digest:?}");
        // Refusal withholds the plan, not the evidence: the offered
        // tools are still listed, sorted.
        assert_eq!(
            receipt["tools"],
            json!(["read_file", "search_code"]),
            "digest {digest:?}"
        );
        assert_eq!(receipt["tool_count"], 2, "digest {digest:?}");
        assert!(
            receipt["reason"]
                .as_str()
                .is_some_and(|text| text.contains("unpinned")),
            "an unpinned digest must say why it was refused: {receipt}"
        );
    }

    // Via `run`, an unpinned digest is a refused receipt, not an error.
    let via_run = run(&json!({
        "image": "tools-image",
        "digest": "latest",
        "tools": ["read_file"],
    }))
    .expect("unpinned digest must produce a refused receipt");
    assert_eq!(via_run["plan_ok"], false);
    assert_eq!(via_run["status"], "refused");
}

#[test]
fn empty_tools_honest() {
    let receipt = plan(&manifest("tools-image", PINNED_DIGEST, &[]));

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "empty");
    // The pin holds, but with no tools there is nothing to import, so
    // the plan is not ok and no step is claimed.
    assert_eq!(receipt["pinned"], true);
    assert_eq!(receipt["digest_pinned"], true);
    assert_eq!(receipt["plan_ok"], false);
    assert_eq!(receipt["refused"], false);
    assert_eq!(receipt["empty"], true);
    assert_eq!(receipt["has_tools"], false);
    assert_eq!(receipt["tools"], json!([]));
    assert_eq!(receipt["tool_count"], 0);
    assert_eq!(receipt["steps"], json!([]));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("no tools")),
        "an empty manifest must say why nothing is planned: {receipt}"
    );

    // The JSON entry point is honest the same way, whether `tools` is
    // an empty array or absent entirely.
    for args in [
        json!({"image": "tools-image", "digest": PINNED_DIGEST, "tools": []}),
        json!({"image": "tools-image", "digest": PINNED_DIGEST}),
    ] {
        let via_run = run(&args).expect("empty tools must produce a receipt");
        assert_eq!(via_run["status"], "empty", "{args}");
        assert_eq!(via_run["plan_ok"], false, "{args}");
        assert_eq!(via_run["tools"], json!([]), "{args}");
        assert_eq!(via_run["tool_count"], 0, "{args}");
    }
}
