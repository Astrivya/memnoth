//! Receipt tests for the HA-10 plain-mode sweep.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once the module is exported from the library, this file
//! can switch to `use memnoth::plain_mode::…` without changing a test body.
//! Every test reads the receipt returned by `run`, because the receipt is
//! the contract a caller actually sees.

#[path = "../src/plain_mode.rs"]
mod plain_mode;

use plain_mode::{SCHEMA, is_decorative, render_line, run, sweep};
use serde_json::{Value, json};

/// A framed, ruled surface: corners, a rule, and a block fill.
fn decorated_lines() -> Vec<String> {
    vec![
        "┌─────────┐".to_string(),
        "│ ready   │".to_string(),
        "───────────".to_string(),
        " plain text ".to_string(),
    ]
}

fn args(lines: &[String], plain: bool) -> Value {
    json!({ "lines": lines, "plain": plain })
}

/// Plain mode strips every decorative glyph to a space — one per glyph, so
/// columns hold — and the receipt's fresh re-sweep of the rendered lines
/// finds nothing left.
#[test]
fn plain_mode_strips_decoration() {
    assert_eq!(render_line("┌─a─┐", true), "  a  ");
    assert_eq!(render_line("───", true), "   ");
    assert_eq!(render_line("plain", true), "plain");

    let lines = decorated_lines();
    let receipt = run(&args(&lines, true)).expect("plain render produces a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["mode"], json!("plain"));
    assert_eq!(receipt["plain"], json!(true));
    assert_eq!(
        receipt["rendered_lines"],
        json!(vec![
            "           ",
            "  ready    ",
            "           ",
            " plain text "
        ])
    );
    for line in receipt["rendered_lines"]
        .as_array()
        .expect("rendered lines")
    {
        assert!(
            !line
                .as_str()
                .expect("string line")
                .chars()
                .any(is_decorative),
            "no decorative glyph survives plain mode: {line}"
        );
    }
    assert_eq!(receipt["remaining_decorative_glyphs"], json!(0));
    assert_eq!(receipt["zero_decorative_glyphs"], json!(true));
}

/// Outside plain mode the surface is returned untouched — byte for byte —
/// and the receipt says the decoration is still there, in full.
#[test]
fn non_plain_preserves_decoration() {
    let lines = decorated_lines();
    for line in &lines {
        assert_eq!(render_line(line, false), *line);
    }

    let receipt = run(&args(&lines, false)).expect("decorated render produces a receipt");
    assert_eq!(receipt["mode"], json!("decorated"));
    assert_eq!(receipt["plain"], json!(false));
    assert_eq!(receipt["rendered_lines"], json!(lines));
    assert_eq!(receipt["remaining_decorative_glyphs"], json!(24));
    assert_eq!(receipt["zero_decorative_glyphs"], json!(false));
    assert_eq!(receipt["sweep"]["total_decorative_glyphs"], json!(24));
}

/// The sweep counts honestly: per line, in order, with the ends of the
/// range included and neighbours outside it excluded — and malformed input
/// is an error, not an empty surface.
#[test]
fn sweep_counts_glyphs_honestly() {
    // U+2500 and U+25FF are inside the range; U+2600 (★) and braille
    // (U+2800..) are outside it and must not be counted.
    let lines = vec![
        "──▶".to_string(),
        "◿★⠋".to_string(),
        "nothing here".to_string(),
    ];
    let result = sweep(&lines);
    assert_eq!(result["schema"], json!(SCHEMA));
    assert_eq!(result["line_count"], json!(3));
    assert_eq!(result["per_line_counts"], json!(vec![3, 1, 0]));
    assert_eq!(result["total_decorative_glyphs"], json!(4));
    assert_eq!(result["lines_with_decoration"], json!(2));
    assert_eq!(result["zero_decorative_glyphs"], json!(false));

    // An empty surface is zero lines and zero glyphs, stated plainly.
    let empty = sweep(&[]);
    assert_eq!(empty["line_count"], json!(0));
    assert_eq!(empty["per_line_counts"], json!(Vec::<usize>::new()));
    assert_eq!(empty["total_decorative_glyphs"], json!(0));
    assert_eq!(empty["zero_decorative_glyphs"], json!(true));

    // The receipt embeds the same sweep; bad input fails loudly.
    let receipt = run(&args(&lines, true)).expect("sweep receipt");
    assert_eq!(receipt["sweep"], result);
    assert!(
        run(&json!({ "plain": true })).is_err(),
        "missing lines errors"
    );
    assert!(
        run(&json!({ "lines": ["ok", 7], "plain": true })).is_err(),
        "a non-string line errors"
    );
    assert!(
        run(&json!({ "lines": [], "plain": "yes" })).is_err(),
        "a non-boolean plain errors"
    );
}
