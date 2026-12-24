//! F116 receipt tests: an exact match returns its profile's caps, an unknown
//! model is refused loudly with no substitution, and an offer is bounded by
//! both caps.
//!
//! The module is included by path so these tests run without any change to the
//! library's module list. Integrating it into the binary only adds a `pub mod`
//! line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../../src/agent/model_profiles.rs"]
mod model_profiles;

use model_profiles::{Profile, caps_intersect, check, run};
use serde_json::json;

fn profiles() -> Vec<Profile> {
    vec![
        Profile {
            model: "model-one".to_owned(),
            context_window: 128_000,
            output_cap: 8_192,
        },
        Profile {
            model: "model-two".to_owned(),
            context_window: 32_000,
            output_cap: 2_048,
        },
    ]
}

fn profiles_json() -> serde_json::Value {
    json!([
        { "model": "model-one", "context_window": 128_000, "output_cap": 8_192 },
        { "model": "model-two", "context_window": 32_000, "output_cap": 2_048 },
    ])
}

#[test]
fn exact_match_returns_its_caps() {
    let got = check("model-one", &profiles()).expect("exact match resolves");
    assert_eq!(got.model, "model-one");
    assert_eq!(got.context_window, 128_000);
    assert_eq!(got.output_cap, 8_192);

    let receipt = run(&json!({
        "model": "model-one",
        "profiles": profiles_json(),
        "offered": 100_000,
    }))
    .expect("exact match receipts");
    assert_eq!(receipt["schema"], "mn-model-profiles/1");
    assert_eq!(receipt["model"], "model-one");
    assert_eq!(receipt["requested"], "model-one");
    assert_eq!(receipt["context_window"], 128_000);
    assert_eq!(receipt["output_cap"], 8_192);
    assert_eq!(receipt["substituted"], false);
}

#[test]
fn unknown_model_refuses_loudly_without_substitution() {
    let err = check("model-three", &profiles()).expect_err("unknown model must refuse");
    let text = err.to_string();
    assert!(text.contains("unknown model 'model-three'"), "{text}");
    assert!(text.contains("refusing to substitute"), "{text}");
    assert!(text.contains("model-one"), "{text}");
    assert!(text.contains("model-two"), "{text}");

    let err = run(&json!({ "model": "model-three", "profiles": profiles_json() }))
        .expect_err("the CLI entry point refuses the same request");
    assert!(err.to_string().contains("unknown model 'model-three'"));

    assert!(check("", &profiles()).is_err());
    assert!(check("model-one", &[]).is_err());
}

#[test]
fn caps_intersect_bounds_offered_by_both_caps() {
    let profile = profiles()[0].clone();
    assert_eq!(caps_intersect(&profile, 4_096), 4_096);
    assert_eq!(caps_intersect(&profile, 50_000), 8_192);
    assert_eq!(caps_intersect(&profile, 200_000), 8_192);

    let wide_output = Profile {
        model: "model-wide".to_owned(),
        context_window: 16_384,
        output_cap: 1_000_000,
    };
    assert_eq!(caps_intersect(&wide_output, 100_000), 16_384);

    let receipt = run(&json!({
        "model": "model-one",
        "profiles": profiles_json(),
        "offered": 50_000,
    }))
    .expect("offer above the output cap receipts at the cap");
    assert_eq!(receipt["offered"], 50_000);
    assert_eq!(receipt["effective"], 8_192);
}
