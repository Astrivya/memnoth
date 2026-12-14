//! Focused receipt tests for the open-core boundary grep (F169).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `oss_boundary` is exported from the library,
//! this file can switch to `use memnoth::oss_boundary::…` without changing
//! a test body. Every test reads the receipt returned by `run`, because
//! the receipt is the contract a caller actually sees.
//!
//! Forbidden tokens here are generic placeholders (`private-crate`,
//! `private/path`). The real boundary list lives in CI configuration,
//! never in this public tree — naming it here would be the leak.

#[path = "../src/oss_boundary.rs"]
mod oss_boundary;

use oss_boundary::{SCHEMA, report, run, scan_line};
use serde_json::{Value, json};

const FORBIDDEN: &[&str] = &["private-crate", "private/path"];

fn args(lines: &[&str], forbidden: &[&str]) -> Value {
    json!({
        "lines": lines,
        "forbidden": forbidden,
    })
}

/// A clean line passes: no token, no violation, and the receipt says so.
#[test]
fn clean_line_passes() {
    assert!(!scan_line("pub fn hello() {}", FORBIDDEN));
    let receipt = run(&args(&["pub fn hello() {}", "fn world() {}"], FORBIDDEN))
        .expect("clean scan must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("clean"));
    assert_eq!(receipt["passed"], json!(true));
    assert_eq!(receipt["lines_scanned"], json!(2));
    assert_eq!(receipt["violations"], json!(0));
    assert_eq!(receipt["leakage_incidents"], json!(0));
    assert_eq!(receipt["violation_lines"], json!([]));
    let direct = report(&["pub fn hello() {}".to_string()], FORBIDDEN);
    assert_eq!(direct["passed"], json!(true));
    assert_eq!(direct["status"], json!("clean"));
}

/// A violation is counted by 1-based line number, and the receipt never
/// echoes the offending line or the matched token.
#[test]
fn violation_counted_by_line_without_echo() {
    let lines = [
        "clean one",
        "see private-crate docs",
        "also private/path here",
        "clean two",
    ];
    assert!(scan_line(lines[1], FORBIDDEN));
    assert!(scan_line(lines[2], FORBIDDEN));
    assert!(!scan_line(lines[0], FORBIDDEN));
    let receipt = run(&args(&lines, FORBIDDEN)).expect("violating scan must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("violations-found"));
    assert_eq!(receipt["passed"], json!(false));
    assert_eq!(receipt["lines_scanned"], json!(4));
    assert_eq!(receipt["violations"], json!(2));
    assert_eq!(receipt["leakage_incidents"], json!(2));
    assert_eq!(receipt["violation_lines"], json!([2, 3]));
    let rendered = receipt.to_string();
    assert!(
        !rendered.contains("private-crate"),
        "receipt must not echo the matched token"
    );
    assert!(
        !rendered.contains("private/path"),
        "receipt must not echo the matched token"
    );
    assert!(
        !rendered.contains("see private"),
        "receipt must not echo an offending line"
    );
    assert!(
        !rendered.contains("clean one"),
        "receipt must not echo scanned lines"
    );
}

/// Empty input is honest: nothing scanned is not a pass, and a tokenless
/// scan is not a pass either.
#[test]
fn empty_input_is_honest() {
    let receipt = run(&args(&[], FORBIDDEN)).expect("empty scan must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("no-input"));
    assert_eq!(receipt["passed"], json!(false));
    assert_eq!(receipt["lines_scanned"], json!(0));
    assert_eq!(receipt["violations"], json!(0));
    assert_eq!(receipt["leakage_incidents"], json!(0));
    assert_eq!(receipt["violation_lines"], json!([]));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "an empty scan must say why it did not pass"
    );
    // A scan with lines but no usable tokens checked nothing.
    let no_tokens =
        run(&args(&["anything at all"], &[])).expect("tokenless scan must produce a receipt");
    assert_eq!(no_tokens["status"], json!("no-tokens"));
    assert_eq!(no_tokens["passed"], json!(false));
    assert_eq!(report(&[], FORBIDDEN)["status"], json!("no-input"));
    assert_eq!(report(&[], FORBIDDEN)["passed"], json!(false));
}
