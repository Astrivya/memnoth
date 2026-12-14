//! HA-11 receipt tests: the environment beats the config, the config beats
//! the default, and `NO_COLOR` forces monochrome over both.
//!
//! The module is included by path so these tests run without any change to
//! the library's module list. Integrating it into the binary only adds a
//! `pub mod` line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../src/theme_resolver.rs"]
mod theme_resolver;

use serde_json::json;
use theme_resolver::{DEFAULT_THEME, MONO_THEME, SCHEMA, apply, resolve, run};

#[test]
fn env_wins_over_config() {
    assert_eq!(resolve(Some("nord"), Some("cream"), false), "nord");
    assert_eq!(apply("nord", false), "nord");

    let receipt = run(&json!({ "env_theme": "nord", "config_theme": "cream" }))
        .expect("env and config both set");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["theme"], "nord");
    assert_eq!(receipt["source"], "env");
    assert_eq!(receipt["no_color"], false);
    assert_eq!(receipt["stripped"], false);
}

#[test]
fn config_wins_over_default() {
    assert_eq!(resolve(None, Some("cream"), false), "cream");
    // A blank environment value counts as unset and falls through to config.
    assert_eq!(resolve(Some("  "), Some("cream"), false), "cream");
    assert_eq!(resolve(None, None, false), DEFAULT_THEME);

    let receipt = run(&json!({ "config_theme": "cream" })).expect("config only");
    assert_eq!(receipt["theme"], "cream");
    assert_eq!(receipt["source"], "config");
    assert_eq!(receipt["env_theme"], serde_json::Value::Null);

    let bare = run(&json!({})).expect("neither source set");
    assert_eq!(bare["theme"], DEFAULT_THEME);
    assert_eq!(bare["source"], "default");
}

#[test]
fn no_color_forces_mono() {
    assert_eq!(resolve(Some("nord"), Some("cream"), true), MONO_THEME);
    assert_eq!(resolve(None, None, true), MONO_THEME);
    assert_eq!(apply("nord", true), MONO_THEME);

    let receipt = run(&json!({ "env_theme": "nord", "config_theme": "cream", "no_color": true }))
        .expect("no_color set");
    assert_eq!(receipt["theme"], MONO_THEME);
    assert_eq!(receipt["source"], "no_color");
    assert_eq!(receipt["no_color"], true);
    assert_eq!(receipt["stripped"], true);
}
