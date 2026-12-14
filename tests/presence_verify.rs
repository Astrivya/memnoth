//! MC-49 — receipt tests for registry presence verification.
//!
//! The module is included by path so this test needs no `lib.rs` wiring; the
//! exact one-line wiring diff is reported separately for the parent session.
//! Each test inspects the receipt JSON returned by `verify`, never an
//! internal counter, so the receipt itself is what is under test.

#[path = "../src/presence_verify.rs"]
mod presence_verify;

use presence_verify as pv;
use serde_json::{Value, json};

fn listing(name: &str, detail_live: bool) -> pv::Listing {
    pv::Listing::new(name, detail_live)
}

#[test]
fn live_detail_is_verified() {
    let receipt = pv::verify(&[
        listing("ai.astrivya/memnoth", true),
        listing("ai.astrivya/other", true),
    ]);

    assert_eq!(receipt["schema"], pv::SCHEMA);
    assert_eq!(receipt["target"], pv::TARGET);
    assert_eq!(receipt["verified"], true);
    assert_eq!(receipt["status"], pv::STATUS_VERIFIED);
    assert_eq!(receipt["reason_code"], pv::STATUS_VERIFIED);
    assert_eq!(receipt["detail_live"], true);
    assert_eq!(receipt["matched_name"], "ai.astrivya/memnoth");
    assert_eq!(receipt["name"], "ai.astrivya/memnoth");
    assert_eq!(receipt["slash_form"], true);
    assert_eq!(
        receipt["flagged"].as_array().expect("flagged array").len(),
        0
    );
    assert_eq!(receipt["total"], 2);
    assert_eq!(receipt["listings"][0]["name"], "ai.astrivya/memnoth");
    assert_eq!(receipt["listings"][0]["detail_live"], true);
    assert_eq!(receipt["listings"][0]["slash_form"], true);
    assert_eq!(receipt["listings"][0]["matched"], true);
    assert_eq!(receipt["listings"][1]["matched"], false);
    assert!(
        receipt["reason"]
            .as_str()
            .expect("reason string")
            .contains("ai.astrivya/memnoth")
    );

    // A bare `memnoth` listing with a live detail is also the target; it is
    // verified on presence while its (missing) slash form is still flagged
    // as a separate axis.
    let bare = pv::verify(&[listing("memnoth", true)]);
    assert_eq!(bare["verified"], true);
    assert_eq!(bare["matched_name"], "memnoth");
    assert_eq!(bare["slash_form"], false);
    assert_eq!(bare["flagged"][0], "memnoth");

    // The CLI-facing entry point returns the identical receipt.
    let from_run = pv::run(&json!({
        "listings": [
            { "name": "ai.astrivya/memnoth", "detail_live": true },
            { "name": "ai.astrivya/other", "detail_live": true },
        ]
    }))
    .expect("a well-formed batch must be accepted");
    assert_eq!(from_run, receipt);

    // The receipt is a plain JSON value, not a crate-internal type.
    let _: &Value = &receipt;
}

#[test]
fn dead_detail_is_named() {
    let receipt = pv::verify(&[
        listing("ai.astrivya/memnoth", false),
        listing("ai.astrivya/other", true),
    ]);

    assert_eq!(receipt["verified"], false);
    assert_eq!(receipt["status"], pv::STATUS_DEAD_DETAIL);
    assert_eq!(receipt["reason_code"], pv::STATUS_DEAD_DETAIL);
    assert_eq!(receipt["detail_live"], false);
    assert_eq!(receipt["matched_name"], "ai.astrivya/memnoth");
    assert_eq!(receipt["listings"][0]["detail_live"], false);
    assert_eq!(receipt["listings"][0]["matched"], true);
    let reason = receipt["reason"].as_str().expect("reason string");
    assert!(
        reason.contains("memnoth"),
        "reason must name the server: {reason}"
    );
    assert!(
        reason.contains("detail"),
        "reason must name the dead detail: {reason}"
    );

    // No target listing at all is missing, and is named as such — an empty
    // search is not a dead detail, and neither is silently verified.
    for empty in [
        pv::verify(&[listing("ai.astrivya/other", true)]),
        pv::verify(&[]),
    ] {
        assert_eq!(empty["verified"], false);
        assert_eq!(empty["status"], pv::STATUS_MISSING);
        assert_eq!(empty["reason_code"], pv::STATUS_MISSING);
        assert_eq!(empty["detail_live"], false);
        assert_eq!(empty["matched_name"], Value::Null);
        assert!(
            empty["reason"]
                .as_str()
                .expect("reason string")
                .contains("memnoth"),
            "missing reason must name the server: {empty}"
        );
    }
}

#[test]
fn dot_form_name_is_flagged() {
    // Positive control: the slash form, dots and all in the namespace.
    assert!(pv::slash_form("ai.astrivya/memnoth"));
    // Dot-joined, `.mcp` dot-prefix, and trailing `.mcp` forms are not.
    assert!(!pv::slash_form(".mcp/memnoth"));
    assert!(!pv::slash_form("memnoth.mcp"));
    assert!(!pv::slash_form("ai.astrivya.memnoth"));

    let receipt = pv::verify(&[
        listing(".mcp/memnoth", true),
        listing("memnoth.mcp", true),
        listing("ai.astrivya.memnoth", true),
    ]);

    // A live detail on a dot-form name does not count as presence: no
    // slash-form (or bare) target was matched, and every name is flagged.
    assert_eq!(receipt["verified"], false);
    assert_eq!(receipt["status"], pv::STATUS_MISSING);
    assert_eq!(receipt["matched_name"], Value::Null);
    assert_eq!(receipt["slash_form"], false);
    let flagged = receipt["flagged"].as_array().expect("flagged array");
    assert_eq!(flagged.len(), 3);
    for want in [".mcp/memnoth", "memnoth.mcp", "ai.astrivya.memnoth"] {
        assert!(
            flagged.iter().any(|name| name == want),
            "flagged must name {want}: {receipt}"
        );
    }
    for row in receipt["listings"].as_array().expect("listings array") {
        assert_eq!(
            row["slash_form"], false,
            "dot form must fail slash check: {row}"
        );
        assert_eq!(row["flagged"], true, "dot form must be flagged: {row}");
        assert_eq!(row["matched"], false, "dot form must not match: {row}");
        assert_eq!(row["detail_live"], true, "row stays honest: {row}");
    }
}
