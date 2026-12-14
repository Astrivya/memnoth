//! MC-24: three guarantees of the prompt/resource profile gate.
//!
//! A surface whose profile matches is exposed; a surface for any other
//! profile is withheld and counted, and its body never reaches the
//! receipt; an empty set is reported as empty rather than dressed up.
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `prompt_gating` is exported from the
//! library, this file can switch to `use memnoth::prompt_gating::…`
//! without changing a test body.

#[path = "../src/prompt_gating.rs"]
mod prompt_gating;

use prompt_gating::{SCHEMA, Surface, exposed, run, withheld_count};
use serde_json::{Value, json};

fn surface(kind: &str, profile: &str, body: &str) -> Surface {
    Surface {
        kind: kind.to_string(),
        profile: profile.to_string(),
        body: body.to_string(),
    }
}

/// Render a surface in the wire shape [`run`] reads. Kept local so the
/// tests exercise the documented input contract rather than an internal
/// type.
fn wire(surface: &Surface) -> Value {
    json!({
        "kind": surface.kind,
        "profile": surface.profile,
        "body": surface.body,
    })
}

/// A surface for the requested profile is exposed, in order, and the
/// receipt says so.
#[test]
fn matching_profile_is_exposed() {
    let surfaces = vec![
        surface("prompt", "code", "review this diff"),
        surface("resource", "code", "repo://readme"),
        surface("prompt", "full", "unrelated instructions"),
    ];

    assert_eq!(
        exposed(&surfaces, "code"),
        vec!["review this diff".to_string(), "repo://readme".to_string()]
    );

    let receipt = run(&json!({
        "profile": "code",
        "surfaces": surfaces.iter().map(wire).collect::<Vec<_>>(),
    }))
    .expect("matching surfaces must produce a receipt");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["profile"], "code");
    assert_eq!(receipt["total_count"], 3);
    assert_eq!(receipt["exposed_count"], 2);
    assert_eq!(
        receipt["exposed"],
        json!(["review this diff", "repo://readme"])
    );
    assert_eq!(receipt["exposed_kinds"], json!(["prompt", "resource"]));
}

/// A surface for any other profile is withheld and counted. Its body
/// never appears in the receipt.
#[test]
fn other_profile_is_withheld_and_counted() {
    let surfaces = vec![
        surface("prompt", "full", "FULL-PROFILE-SECRET"),
        surface("resource", "memory", "MEMORY-PROFILE-SECRET"),
        surface("prompt", "code", "visible instructions"),
    ];

    assert_eq!(exposed(&surfaces, "code"), vec!["visible instructions"]);
    assert_eq!(withheld_count(&surfaces, "code"), 2);
    assert!(
        exposed(&surfaces, " ").is_empty(),
        "a blank requested profile exposes nothing"
    );

    let receipt = run(&json!({
        "profile": "code",
        "surfaces": surfaces.iter().map(wire).collect::<Vec<_>>(),
    }))
    .expect("withheld surfaces must still produce a receipt");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["total_count"], 3);
    assert_eq!(receipt["exposed_count"], 1);
    assert_eq!(receipt["withheld_count"], 2);
    assert_eq!(receipt["exposed"], json!(["visible instructions"]));

    let rendered = receipt.to_string();
    for secret in ["FULL-PROFILE-SECRET", "MEMORY-PROFILE-SECRET"] {
        assert!(
            !rendered.contains(secret),
            "a withheld body must never reach the receipt"
        );
    }
}

/// No surfaces in means an honestly empty receipt out: zero exposed,
/// zero withheld, and a reason that says so.
#[test]
fn empty_is_honest() {
    let surfaces: Vec<Surface> = Vec::new();
    assert!(exposed(&surfaces, "code").is_empty());
    assert_eq!(withheld_count(&surfaces, "code"), 0);

    for input in [
        json!({ "profile": "code", "surfaces": [] }),
        json!({ "profile": "code" }),
    ] {
        let receipt = run(&input).expect("an empty call must produce a receipt");
        assert_eq!(receipt["schema"], SCHEMA);
        assert_eq!(receipt["profile"], "code");
        assert_eq!(receipt["total_count"], 0);
        assert_eq!(receipt["exposed_count"], 0);
        assert_eq!(receipt["withheld_count"], 0);
        assert_eq!(receipt["exposed"], json!([]));
        assert!(
            receipt["reason"]
                .as_str()
                .is_some_and(|text| text.contains("no surfaces supplied")),
            "an empty receipt must say it is empty"
        );
    }
}
