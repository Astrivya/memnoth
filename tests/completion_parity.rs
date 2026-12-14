//! HA-06 — receipt checks for generated-to-expected completion parity.
//!
//! The module is included by path so these tests grade the same pure core the
//! CLI will dispatch to once `src/completion_parity.rs` is declared in
//! `lib.rs`. No I/O, no network — only shell identifiers and the parity
//! receipt they produce. Every test reads the receipt, because the receipt is
//! the contract a caller sees.

#[path = "../src/completion_parity.rs"]
mod completion_parity;

use completion_parity::{EXPECTED_SHELLS, SCHEMA, check, run};
use serde_json::json;

fn names(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

/// When a completion is generated for every expected shell and no extra
/// shell, the receipt is clean: no missing shell and no phantom shell,
/// regardless of input order.
#[test]
fn all_expected_shells_generated_is_clean() {
    assert_eq!(EXPECTED_SHELLS, ["bash", "fish", "powershell", "zsh"]);
    let generated = names(&["bash", "zsh", "fish", "powershell"]);
    let expected = names(&["fish", "powershell", "zsh", "bash"]);

    let receipt = run(&json!({
        "generated": ["bash", "zsh", "fish", "powershell"],
        "expected": ["fish", "powershell", "zsh", "bash"]
    }))
    .expect("matching generated and expected shells must produce a receipt");

    assert_eq!(receipt, check(&generated, &expected));
    assert_eq!(receipt["kind"], "completion_parity");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], "clean");
    assert_eq!(receipt["clean"], true);
    assert_eq!(receipt["ok"], true);
    assert_eq!(receipt["total_generated"], 4);
    assert_eq!(receipt["total_expected"], 4);
    assert_eq!(receipt["generated_count"], 4);
    assert_eq!(receipt["expected_count"], 4);
    assert_eq!(receipt["matched"], 4);
    assert_eq!(receipt["missing_shell"], json!([]));
    assert_eq!(receipt["phantom_shell"], json!([]));
    assert_eq!(receipt["missing_shells"], json!([]));
    assert_eq!(receipt["phantom_shells"], json!([]));
}

/// An expected shell with no generated completion is named in
/// `missing_shell`, sorted, so a shell dropped from generation cannot ship
/// undetected.
#[test]
fn missing_shell_is_named() {
    let generated = names(&["bash", "fish"]);
    let expected = names(&["bash", "zsh", "fish", "powershell"]);

    let receipt = check(&generated, &expected);

    assert_eq!(receipt["status"], "mismatch");
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["ok"], false);
    assert_eq!(receipt["total_generated"], 2);
    assert_eq!(receipt["total_expected"], 4);
    assert_eq!(receipt["matched"], 2);
    assert_eq!(receipt["missing_shell"], json!(["powershell", "zsh"]));
    assert_eq!(receipt["missing_shells"], json!(["powershell", "zsh"]));
    assert_eq!(receipt["missing_count"], 2);
    assert_eq!(receipt["phantom_shell"], json!([]));
    assert_eq!(receipt["phantom_count"], 0);
}

/// A generated shell that was not expected is named in `phantom_shell`,
/// sorted, so a completion for a shell nobody asked for cannot describe a
/// surface that is not promised.
#[test]
fn phantom_shell_is_named() {
    let receipt = run(&json!({
        "generated": ["bash", "zsh", "fish", "powershell", "elvish"],
        "expected": ["bash", "zsh", "fish", "powershell"]
    }))
    .expect("a phantom shell must still produce a receipt");

    assert_eq!(receipt["status"], "mismatch");
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["ok"], false);
    assert_eq!(receipt["total_generated"], 5);
    assert_eq!(receipt["total_expected"], 4);
    assert_eq!(receipt["matched"], 4);
    assert_eq!(receipt["missing_shell"], json!([]));
    assert_eq!(receipt["missing_count"], 0);
    assert_eq!(receipt["phantom_shell"], json!(["elvish"]));
    assert_eq!(receipt["phantom_shells"], json!(["elvish"]));
    assert_eq!(receipt["phantom_count"], 1);
}
