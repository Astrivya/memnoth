//! Focused receipt tests for Windows command-line quoting (MC-40).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `windows_quoting` is exported from the library,
//! this file can switch to `use memnoth::windows_quoting::…` without
//! changing a test body. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/windows_quoting.rs"]
mod windows_quoting;

use serde_json::{Value, json};
use windows_quoting::{SCHEMA, quote_arg, run, unquote_roundtrip};

fn as_strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("array of strings")
        .iter()
        .map(|entry| entry.as_str().expect("string").to_string())
        .collect()
}

/// A plain argument needs no quoting and passes through unchanged.
#[test]
fn plain_arg_is_unquoted() {
    let args = vec![
        "plain".to_string(),
        "--help".to_string(),
        r"C:\memnoth\mn.exe".to_string(),
    ];
    assert_eq!(quote_arg("plain"), "plain");
    assert_eq!(quote_arg(r"C:\memnoth\mn.exe"), r"C:\memnoth\mn.exe");

    let receipt = run(&json!({ "action": "quote", "args": args.clone() }))
        .expect("quote must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("quote"));
    assert_eq!(receipt["quoted"], json!(args));
    assert_eq!(
        receipt["command_line"],
        json!(r"plain --help C:\memnoth\mn.exe")
    );
    assert_eq!(receipt["parsed"], json!(args));
    assert_eq!(receipt["count"], json!(3));
    assert_eq!(receipt["roundtrips"], json!(true));
    assert!(unquote_roundtrip(&args));
}

/// A path with spaces is wrapped in double quotes, exactly, and the
/// positional split hands the original path back.
#[test]
fn spaced_path_is_quoted_exactly() {
    let args = vec![
        r"C:\Program Files\memnoth\mn.exe".to_string(),
        "plain".to_string(),
    ];
    assert_eq!(quote_arg(&args[0]), r#""C:\Program Files\memnoth\mn.exe""#);

    let receipt = run(&json!({ "action": "quote", "args": args.clone() }))
        .expect("quote must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("quote"));
    assert_eq!(
        as_strings(&receipt["quoted"]),
        vec![
            r#""C:\Program Files\memnoth\mn.exe""#.to_string(),
            "plain".to_string()
        ]
    );
    assert_eq!(
        receipt["command_line"],
        json!(r#""C:\Program Files\memnoth\mn.exe" plain"#)
    );
    assert_eq!(as_strings(&receipt["parsed"]), args);
    assert_eq!(receipt["roundtrips"], json!(true));
    assert!(unquote_roundtrip(&args));
}

/// Quotes and backslashes at the edges -- an embedded quote, a backslash
/// before a quote, trailing backslashes, and the empty argument -- all
/// survive a quote then positional-split round trip.
#[test]
fn quote_and_backslash_edges_roundtrip() {
    let args = vec![
        r#"say "hi""#.to_string(),
        r"C:\Program Files\memnoth\".to_string(),
        r#"a\"b"#.to_string(),
        String::new(),
    ];
    // Trailing backslashes double so they cannot escape the closing quote.
    assert_eq!(quote_arg(&args[1]), r#""C:\Program Files\memnoth\\""#);
    // A backslash before an internal quote doubles, then the quote escapes.
    assert_eq!(quote_arg(&args[2]), "\"a\\\\\\\"b\"");
    assert_eq!(quote_arg(""), "\"\"");

    let receipt = run(&json!({ "action": "roundtrip", "args": args.clone() }))
        .expect("roundtrip must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("roundtrip"));
    assert_eq!(receipt["count"], json!(4));
    assert_eq!(as_strings(&receipt["parsed"]), args);
    assert_eq!(receipt["roundtrips"], json!(true));
    assert!(unquote_roundtrip(&args));
}
