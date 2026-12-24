//! F57 receipt tests for the toll-free inference router policy plane.
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `toll_free_router` is exported from the
//! library, this file can switch to `use memnoth::toll_free_router::…`
//! without changing a test body. Every test reads the receipt returned by
//! `decide`/`run`, because the receipt is the contract a caller sees.

#[path = "../../src/features/toll_free_router.rs"]
mod toll_free_router;

use serde_json::{Value, json};
use toll_free_router::{HOSTED_MICROS, Lane, SCHEMA, decide, run};

fn args(lane: &str, toll_refused_in_writing: bool) -> Value {
    json!({ "lane": lane, "toll_refused_in_writing": toll_refused_in_writing })
}

/// A toll refused in writing forces the local lane at zero toll, even when
/// the hosted lane was requested.
#[test]
fn refused_toll_forces_local_at_zero_toll() {
    assert_eq!(Lane::Local.as_str(), "local");
    assert_eq!(Lane::Hosted.as_str(), "hosted");

    let receipt = decide("hosted", true);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["requested_lane"], json!("hosted"));
    assert_eq!(receipt["lane"], json!(Lane::Local.as_str()));
    assert_eq!(receipt["decision"], json!("local"));
    assert_eq!(receipt["admitted"], json!(true));
    assert_eq!(receipt["forced_local"], json!(true));
    assert_eq!(receipt["toll_refused_in_writing"], json!(true));
    assert_eq!(receipt["micros"], json!(0));
    assert_eq!(receipt["charged"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("toll refused in writing")),
        "a forced-local receipt must name the written refusal: {receipt}"
    );

    // The CLI-shaped entry point forces the same route.
    let receipt = run(&args("hosted", true)).expect("known lane must produce a receipt");
    assert_eq!(receipt["lane"], json!("local"));
    assert_eq!(receipt["micros"], json!(0));
    assert_eq!(receipt["charged"], json!(false));
}

/// Without a written refusal, the hosted lane is admitted only at its
/// named charge: 200 micros per call, stated on the receipt.
#[test]
fn admitted_hosted_names_its_micros_charge() {
    let receipt = decide("hosted", false);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["requested_lane"], json!("hosted"));
    assert_eq!(receipt["lane"], json!(Lane::Hosted.as_str()));
    assert_eq!(receipt["decision"], json!("hosted"));
    assert_eq!(receipt["admitted"], json!(true));
    assert_eq!(receipt["forced_local"], json!(false));
    assert_eq!(receipt["toll_refused_in_writing"], json!(false));
    assert_eq!(receipt["micros"], json!(HOSTED_MICROS));
    assert_eq!(receipt["micros"], json!(200));
    assert_eq!(receipt["charged"], json!(true));
    assert!(
        receipt["charge"]
            .as_str()
            .is_some_and(|text| text.contains("200 micros")),
        "a hosted receipt must name its charge: {receipt}"
    );
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("200 micros")),
        "a hosted receipt must say why it charged 200 micros: {receipt}"
    );

    // The CLI-shaped entry point admits the same charge.
    let receipt = run(&args("hosted", false)).expect("known lane must produce a receipt");
    assert_eq!(receipt["lane"], json!("hosted"));
    assert_eq!(receipt["micros"], json!(200));
    assert_eq!(receipt["charged"], json!(true));
}

/// An unknown lane is refused: `decide` admits and charges nothing, and
/// `run` rejects it rather than returning a receipt to route on.
#[test]
fn unknown_lane_is_refused() {
    let receipt = decide("carrier-pigeon", false);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["decision"], json!("refused"));
    assert_eq!(receipt["admitted"], json!(false));
    assert_eq!(receipt["forced_local"], json!(false));
    assert_eq!(receipt["micros"], json!(0));
    assert_eq!(receipt["charged"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("unknown lane 'carrier-pigeon'")),
        "a refused receipt must name the unknown lane: {receipt}"
    );

    let err = run(&args("carrier-pigeon", false)).expect_err("unknown lane must be refused");
    let text = err.to_string();
    assert!(text.contains("unknown lane 'carrier-pigeon'"), "{text}");
}
