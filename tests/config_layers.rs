//! HA-04 receipt tests: the environment wins, an untrusted project layer
//! is skipped to the user layer and named as skipped, and with nothing
//! set the default fallback applies.
//!
//! The module is included by path so these tests run without any change
//! to the library's module list. Integrating it into the binary only adds
//! a `pub mod` line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../src/config_layers.rs"]
mod config_layers;

use config_layers::{DEFAULT_VALUE, SCHEMA, atomic_save, explain, resolve, run};
use serde_json::json;

#[test]
fn env_wins_over_project_and_user() {
    assert_eq!(
        resolve(
            Some("env-prof"),
            Some("project-prof"),
            true,
            Some("user-prof")
        ),
        "env-prof"
    );
    // Trust does not matter when the environment already won.
    assert_eq!(
        resolve(
            Some("env-prof"),
            Some("project-prof"),
            false,
            Some("user-prof")
        ),
        "env-prof"
    );
    assert_eq!(
        explain(
            Some("env-prof"),
            Some("project-prof"),
            true,
            Some("user-prof")
        ),
        "layer=env value=env-prof"
    );

    let receipt = run(&json!({
        "env": "env-prof",
        "project": "project-prof",
        "project_trusted": true,
        "user": "user-prof",
        "save_next": "saved-prof",
    }))
    .expect("all layers set");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["value"], "env-prof");
    assert_eq!(receipt["winning_layer"], "env");
    assert_eq!(receipt["skipped_layers"], json!([]));
    // Atomic save: the new value replaces the resolved one whole.
    assert_eq!(receipt["saved_value"], "saved-prof");
    assert_eq!(receipt["save_applied"], true);
    assert_eq!(atomic_save("env-prof", Some(" saved-prof ")), "saved-prof");
}

#[test]
fn untrusted_project_is_skipped_to_user() {
    assert_eq!(
        resolve(None, Some("project-prof"), false, Some("user-prof")),
        "user-prof"
    );
    // The same project value wins once the folder is trusted: the gate
    // is trust, not the project layer itself.
    assert_eq!(
        resolve(None, Some("project-prof"), true, Some("user-prof")),
        "project-prof"
    );
    assert_eq!(
        explain(None, Some("project-prof"), false, Some("user-prof")),
        "layer=user value=user-prof skipped=project (untrusted)"
    );

    let receipt = run(&json!({
        "project": "project-prof",
        "project_trusted": false,
        "user": "user-prof",
    }))
    .expect("untrusted project layer");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["value"], "user-prof");
    assert_eq!(receipt["winning_layer"], "user");
    assert_eq!(receipt["skipped_layers"], json!(["project"]));
    // The refused value is still echoed: seen, and refused by name.
    assert_eq!(receipt["project"], "project-prof");
    assert_eq!(
        receipt["explanation"],
        "layer=user value=user-prof skipped=project (untrusted)"
    );
}

#[test]
fn default_fallback_when_no_layer_names_a_value() {
    assert_eq!(resolve(None, None, false, None), DEFAULT_VALUE);
    // A blank environment value counts as unset; an untrusted project
    // layer cannot rescue the miss either.
    assert_eq!(
        resolve(Some("  "), Some("project-prof"), false, None),
        DEFAULT_VALUE
    );
    assert_eq!(
        explain(None, None, false, None),
        "layer=default value=default"
    );

    let bare = run(&json!({})).expect("no layers set");
    assert_eq!(bare["schema"], SCHEMA);
    assert_eq!(bare["value"], DEFAULT_VALUE);
    assert_eq!(bare["winning_layer"], "default");
    assert_eq!(bare["skipped_layers"], json!([]));
    assert_eq!(bare["saved_value"], DEFAULT_VALUE);
    assert_eq!(bare["save_applied"], false);

    // Atomic save with nothing valid to save retains the value whole.
    let blank_save = run(&json!({ "save_next": "  " })).expect("blank save");
    assert_eq!(blank_save["saved_value"], DEFAULT_VALUE);
    assert_eq!(blank_save["save_applied"], false);
    assert_eq!(atomic_save("keep-prof", None), "keep-prof");
    assert_eq!(atomic_save("keep-prof", Some("  ")), "keep-prof");
}
