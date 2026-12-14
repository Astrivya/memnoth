//! HA-59 -- receipt tests for i18n text geometry.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified. Non-ASCII fixtures are written as escapes so the exact code
//! points under test are unambiguous.

#[allow(dead_code)]
#[path = "../src/text_geometry.rs"]
mod text_geometry;

use text_geometry::{Value, ellipsize, fits, run, width};

const ELLIPSIS: char = '\u{2026}';
// U+6F22 U+5B57 (CJK ideographs), U+3042 (hiragana), U+AC00 (Hangul syllable),
// U+FF21 (fullwidth A).
const WIDE: &str = "\u{6f22}\u{5b57}";
const WIDE_MIXED: &str = "a\u{6f22}b\u{3042}\u{ac00}\u{ff21}";
// "e" + U+0301 COMBINING ACUTE ACCENT, and a base with two combining marks.
const COMBINING: &str = "e\u{0301}";
const COMBINING_DOUBLE: &str = "a\u{0301}\u{0302}";

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
}

fn as_str(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("expected string, got {value:?}"))
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected boolean, got {value:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        _ => panic!("expected number, got {value:?}"),
    }
}

fn receipt(text: &str, max_width: u64) -> Value {
    let input = Value::Obj(vec![
        ("text".to_owned(), Value::Str(text.to_owned())),
        ("max_width".to_owned(), Value::Num(max_width)),
    ]);
    run(&input).expect("well-formed geometry request")
}

#[test]
fn wide_char_width_is_two() {
    assert_eq!(width("\u{6f22}"), 2, "one CJK ideograph is two cells");
    assert_eq!(width(WIDE), 4);
    assert_eq!(width("\u{3042}"), 2, "hiragana is wide");
    assert_eq!(width("\u{ac00}"), 2, "a Hangul syllable is wide");
    assert_eq!(width("\u{ff21}"), 2, "a fullwidth form is wide");
    assert_eq!(width(WIDE_MIXED), 1 + 2 + 1 + 2 + 2 + 2);
    assert_eq!(width("abc"), 3, "plain ASCII stays one cell per char");
    assert!(fits(WIDE, 4));
    assert!(!fits(WIDE, 3));

    let report = receipt(WIDE, 4);
    assert_eq!(as_str(field(&report, "schema")), text_geometry::SCHEMA);
    assert_eq!(as_num(field(&report, "width")), 4);
    assert_eq!(as_str(field(&report, "text")), WIDE);
    assert!(as_bool(field(&report, "fits")));
    assert!(!as_bool(field(&report, "truncated")));
    assert_eq!(as_num(field(&report, "ellipsized_width")), 4);
}

#[test]
fn combining_mark_width_is_zero() {
    assert_eq!(width(COMBINING), 1, "base plus combining acute is one cell");
    assert_eq!(width(COMBINING_DOUBLE), 1, "two marks add no cells");
    assert_eq!(width("\u{0301}"), 0, "a lone combining mark is zero cells");
    assert_eq!(width("a\tb"), 2, "control characters are zero cells");
    assert!(fits(COMBINING, 1));
    assert!(!fits(COMBINING, 0));

    // The mark stays with its base when the base fits the budget.
    let shortened = ellipsize("e\u{0301}xyz", 3);
    assert_eq!(shortened, format!("{COMBINING}x{ELLIPSIS}"));
    assert_eq!(width(&shortened), 3);

    let report = receipt(COMBINING, 1);
    assert_eq!(as_num(field(&report, "width")), 1);
    assert_eq!(as_str(field(&report, "text")), COMBINING);
    assert!(as_bool(field(&report, "fits")));
    assert!(!as_bool(field(&report, "truncated")));
}

#[test]
fn ellipsize_never_exceeds_and_never_splits_wide_char() {
    // Exact truncations: stop before a wide char that would exceed, never
    // emit half of it, and always leave room for the single ellipsis.
    assert_eq!(ellipsize("abcd", 3), format!("ab{ELLIPSIS}"));
    assert_eq!(ellipsize("abc", 5), "abc", "a fitting string is unchanged");
    assert_eq!(ellipsize("abc", 3), "abc");
    assert_eq!(ellipsize(WIDE, 3), format!("\u{6f22}{ELLIPSIS}"));
    assert_eq!(ellipsize(WIDE, 2), format!("{ELLIPSIS}"));
    assert_eq!(ellipsize(WIDE, 1), format!("{ELLIPSIS}"));
    assert_eq!(ellipsize(WIDE, 0), "");
    assert_eq!(
        ellipsize(&format!("ab{WIDE}cd"), 4),
        format!("ab{ELLIPSIS}"),
        "the wide char that would exceed the budget is left out whole"
    );

    // For every fixture and every limit: never over the limit, and when
    // truncated the body before the ellipsis is a true prefix of the input
    // (chars are never split and never invented).
    let fixtures = [
        WIDE,
        &format!("a{WIDE}b\u{5b57}c"),
        &format!("{COMBINING}{WIDE}xyz"),
        "hello world",
        COMBINING_DOUBLE,
    ];
    for fixture in &fixtures {
        for max_width in 0..=10usize {
            let out = ellipsize(fixture, max_width);
            assert!(
                width(&out) <= max_width,
                "ellipsize({fixture:?}, {max_width}) = {out:?} exceeds its limit"
            );
            if fits(fixture, max_width) {
                assert_eq!(out, *fixture, "a fitting fixture is unchanged");
            } else if max_width > 0 {
                assert!(
                    out.ends_with(ELLIPSIS),
                    "a truncated result carries the ellipsis: {out:?}"
                );
                let body = out.strip_suffix(ELLIPSIS).expect("ellipsis suffix");
                assert!(
                    fixture.starts_with(body),
                    "ellipsized body {body:?} must be a prefix of {fixture:?}"
                );
            } else {
                assert!(out.is_empty(), "a zero limit yields an empty result");
            }
        }
    }

    let report = receipt(&format!("ab{WIDE}cd"), 4);
    assert_eq!(as_str(field(&report, "text")), format!("ab{ELLIPSIS}"));
    assert_eq!(as_num(field(&report, "width")), 8);
    assert!(!as_bool(field(&report, "fits")));
    assert!(as_bool(field(&report, "truncated")));
    assert!(as_num(field(&report, "ellipsized_width")) <= 4);
    assert_eq!(
        as_num(field(&report, "ellipsized_width")) as usize,
        width(as_str(field(&report, "text")))
    );
    assert!(as_bool(field(
        field(&report, "invariant"),
        "ellipsized_within_limit"
    )));
    assert!(as_bool(field(
        field(&report, "invariant"),
        "ellipsize_never_exceeds"
    )));

    // Malformed documents fail closed instead of guessing at a measurement.
    assert!(run(&Value::Obj(vec![])).is_err(), "missing text fails");
    assert!(
        run(&Value::Obj(vec![(
            "text".to_owned(),
            Value::Str("x".to_owned())
        )]))
        .is_err(),
        "missing max_width fails"
    );
}
