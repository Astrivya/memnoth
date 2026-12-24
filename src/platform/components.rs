//! What is actually installed, named component by component.
//!
//! A release is one archive but not one binary: `mn` carries the code graph and
//! the vault in the CLI, and ships a separate `memnoth-mcp` server beside it.
//! Saying "memnoth 1.2.3" after an update does not tell a person whether the
//! server moved with it. These rows are the answer, shared by `mn version
//! --components` and the update receipt so the two cannot disagree.

use crate::context::AppContext;
use serde::Serialize;
use std::collections::BTreeMap;

/// One installed component and where its version came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Component {
    /// The name people see in `mn version --components` and update receipts.
    pub name: &'static str,
    /// `None` means no version could be read, never "the same version".
    pub version: Option<String>,
    /// Where the component lives: a platform target, the CLI binary, or the
    /// resolution source of the MCP server.
    pub source: String,
}

/// The components an installed release owns.
///
/// `kg` and `vault` are not separate binaries. They are compiled into the CLI,
/// so they move with it; naming them here is what makes that explicit instead
/// of leaving people to guess whether a `vault` update exists.
pub fn installed(ctx: &AppContext) -> Vec<Component> {
    let cli = env!("CARGO_PKG_VERSION").to_string();
    let bundled = "bundled in the CLI binary".to_string();
    let server = ctx.mcp_server();
    let mcp_version = server
        .as_ref()
        .and_then(|server| server.version().map(str::to_string));
    let mcp_source = server
        .as_ref()
        .map(|server| server.source.name().to_string())
        .unwrap_or_else(|| "not installed".to_string());

    vec![
        Component {
            name: "cli",
            version: Some(cli.clone()),
            source: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        },
        Component {
            name: "kg",
            version: Some(cli.clone()),
            source: bundled.clone(),
        },
        Component {
            name: "vault",
            version: Some(cli.clone()),
            source: bundled,
        },
        Component {
            name: "mcp",
            version: mcp_version,
            source: mcp_source,
        },
    ]
}

/// The same rows as aligned text, for a terminal that is not asking for JSON.
pub fn text(rows: &[Component]) -> String {
    rows.iter()
        .map(|row| {
            format!(
                "{:<5} {} · {}",
                row.name,
                row.version.as_deref().unwrap_or("not installed"),
                row.source
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Count names by exact match, returned in ascending name order.
///
/// Pure: it only reads `names`. Repeated names are folded into a single row,
/// so the result is deduped; an empty input yields an empty vector.
pub fn component_inventory(names: &[String]) -> Vec<(String, usize)> {
    let mut counts = BTreeMap::new();
    for name in names {
        *counts.entry(name.clone()).or_insert(0) += 1;
    }
    counts.into_iter().collect()
}

/// Number of distinct names reported by [`component_inventory`].
///
/// Pure composition: the count is the inventory's length, so it inherits exact
/// matching and deduplication from that helper with no second counting rule to
/// drift. No I/O and no clock. An empty input is zero; because the inventory
/// matches names exactly, a blank string is one distinct name like any other
/// (real component names from [`installed`] are non-blank labels).
pub fn component_name_count(names: &[String]) -> usize {
    component_inventory(names).len()
}

/// A safe display label for a raw component name.
///
/// Pure: it only reads `name`. Leading and trailing Unicode whitespace is
/// trimmed; a name that is blank after trimming has no label, so the fixed
/// sentinel `"none"` is returned instead. The returned slice borrows from
/// `name` (and so shares its lifetime), except for the sentinel, which is a
/// `'static` literal coerced to that lifetime. No I/O, no clock, and no new
/// component names are invented — the only literal returned is `"none"`.
pub fn component_label(name: &str) -> &str {
    let trimmed = name.trim();
    if trimmed.is_empty() { "none" } else { trimmed }
}

/// Number of distinct normalized component labels, ignoring unlabeled names.
///
/// Pure composition: every name is normalized through [`component_label`], the
/// `"none"` sentinel is dropped, and the surviving labels are counted through
/// [`component_inventory`], so trimming and deduplication keep a single owner.
/// No I/O and no clock. Only the count is read, so ordering is irrelevant: an
/// empty input, or one made only of blank names, yields zero, and a name that
/// is literally `"none"` is excluded just like a blank one.
pub fn normalized_component_count(names: &[String]) -> usize {
    let labels: Vec<String> = names
        .iter()
        .map(|name| component_label(name).to_string())
        .filter(|label| label != "none")
        .collect();
    component_inventory(&labels).len()
}

/// Number of distinct normalized component labels in `names`.
///
/// Pure composition: this forwards `names` unchanged to
/// [`normalized_component_count`], so trimming through [`component_label`],
/// dropping the `"none"` sentinel, deduplication and counting keep a single
/// owner with no second label-count rule to drift. No I/O and no clock. An
/// empty input, or one made only of blank / `"none"` names, yields zero; padded
/// names collapse to their trimmed label and duplicates count once.
pub fn component_label_count(names: &[String]) -> usize {
    normalized_component_count(names)
}

/// Distinct, non-blank component labels in ascending order, as owned strings.
///
/// Pure: it only reads `names`. Each name is normalized through [`component_label`]
/// and the `"none"` sentinel is dropped — the same source logic as
/// [`normalized_component_count`] — then [`component_inventory`] deduplicates and
/// orders the survivors ascending, and the counts are discarded. The result owns
/// fresh strings that do not borrow from `names`. No I/O and no clock; an empty
/// input (or one made only of blank / `"none"` names) yields an empty vector.
pub fn sorted_component_names(names: &[String]) -> Vec<String> {
    let labels: Vec<String> = names
        .iter()
        .map(|name| component_label(name).to_string())
        .filter(|label| label != "none")
        .collect();
    component_inventory(&labels)
        .into_iter()
        .map(|(name, _count)| name)
        .collect()
}

/// Distinct, non-blank component labels in ascending order, as a fresh owned vec.
///
/// Pure composition: this forwards `names` unchanged to
/// [`sorted_component_names`] and returns its result verbatim, so normalization
/// through [`component_label`], dropping the `"none"` sentinel, deduplication and
/// ascending ordering all keep a single owner with no second rule to drift. The
/// returned vector owns fresh strings that do not borrow from `names`. No I/O
/// and no clock. An empty input (or one made only of blank / `"none"` names)
/// yields an empty vector.
pub fn distinct_component_names(names: &[String]) -> Vec<String> {
    sorted_component_names(names)
}

/// Number of distinct, non-blank component labels in `names`.
///
/// Pure composition: the count is the length of [`distinct_component_names`],
/// so normalization through [`component_label`], dropping the `"none"` sentinel,
/// deduplication and counting keep a single owner with no second counting rule
/// to drift. No I/O and no clock. An empty input, or one made only of blank /
/// `"none"` names, yields zero; padded names collapse to their trimmed label and
/// duplicates count once. Matching is case-sensitive on the normalized label.
pub fn distinct_component_count(names: &[String]) -> usize {
    distinct_component_names(names).len()
}

/// Whether `name` is a real, labeled component name.
///
/// Pure: it only reads `name`. The answer is exact membership in
/// [`sorted_component_names`] for the single-element input `[name]` — that is,
/// whether normalizing `name` through [`component_label`] and dropping the
/// `"none"` sentinel leaves a surviving label. No trim beyond
/// [`component_label`] is applied: real names match as-is, padded names match
/// after that trim, and blank names or a literal `"none"` do not match. Because
/// this composes [`sorted_component_names`], there is no second membership rule
/// to drift. No I/O and no clock.
pub fn has_component(name: &str) -> bool {
    !sorted_component_names(&[name.to_string()]).is_empty()
}

/// Whether two raw component names denote the same normalized label.
///
/// Pure composition: the answer is exactly `component_label(a) == component_label(b)`,
/// one label comparison with no second normalization rule, no filtering, and no
/// lookup. No I/O and no clock. Because [`component_label`] trims Unicode
/// whitespace and gives a blank name the fixed `"none"` sentinel, padding is
/// ignored and two blank names (or a blank name and a literal `"none"`) compare
/// equal; surviving labels are compared byte-for-byte, so the comparison is
/// case-sensitive. Unlike [`has_component`], nothing is excluded: this is
/// equality of labels, not membership.
pub fn component_eq(a: &str, b: &str) -> bool {
    component_label(a) == component_label(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_component_is_named_even_when_a_version_is_unknown() {
        let rows = vec![
            Component {
                name: "cli",
                version: Some("1.2.3".into()),
                source: "x86_64-windows".into(),
            },
            Component {
                name: "mcp",
                version: None,
                source: "not installed".into(),
            },
        ];
        let rendered = text(&rows);
        assert!(
            rendered.lines().next().is_some_and(|line| {
                line.starts_with("cli") && line.contains("1.2.3") && line.contains("x86_64")
            }),
            "{rendered}"
        );
        assert!(
            rendered
                .lines()
                .nth(1)
                .is_some_and(|line| { line.starts_with("mcp") && line.contains("not installed") }),
            "{rendered}"
        );
        assert_eq!(rendered.lines().count(), 2);
    }

    #[test]
    fn inventory_counts_mixed_names_by_exact_name() {
        let names = vec![
            "cli".to_string(),
            "mcp".to_string(),
            "cli".to_string(),
            "vault".to_string(),
            "mcp".to_string(),
            "cli".to_string(),
        ];
        assert_eq!(
            component_inventory(&names),
            vec![
                ("cli".to_string(), 3),
                ("mcp".to_string(), 2),
                ("vault".to_string(), 1),
            ]
        );
    }

    #[test]
    fn inventory_is_sorted_ascending_and_deduped() {
        let names = vec![
            "vault".to_string(),
            "cli".to_string(),
            "mcp".to_string(),
            "cli".to_string(),
        ];
        assert_eq!(
            component_inventory(&names),
            vec![
                ("cli".to_string(), 2),
                ("mcp".to_string(), 1),
                ("vault".to_string(), 1),
            ]
        );
    }

    #[test]
    fn inventory_of_empty_names_is_empty() {
        let names: Vec<String> = Vec::new();
        assert!(component_inventory(&names).is_empty());
    }

    #[test]
    fn component_name_count_matches_inventory_length_table_driven() {
        let cases: &[(&str, Vec<String>, usize)] = &[
            ("empty", vec![], 0),
            ("mixed", vec!["cli".into(), "mcp".into(), "kg".into()], 3),
            (
                "duplicates",
                vec!["cli".into(), "mcp".into(), "cli".into(), "cli".into()],
                2,
            ),
            (
                "blanks",
                vec!["".into(), "   ".into(), "".into(), "cli".into()],
                3,
            ),
            (
                "unicode",
                vec![
                    "cli".into(),
                    "clï".into(),
                    "cli".into(),
                    "МСП".into(),
                    "mcp".into(),
                ],
                4,
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(component_name_count(names), *expected, "case: {label}");
            assert_eq!(
                component_name_count(names),
                component_inventory(names).len(),
                "case: {label}"
            );
        }
    }

    #[test]
    fn component_label_returns_trimmed_name_or_none_table_driven() {
        let cases: &[(&str, &str, &str)] = &[
            ("normal", "cli", "cli"),
            ("normal other", "vault", "vault"),
            ("normal unicode name", "cl\u{ef}", "cl\u{ef}"),
            ("padded spaces", "  cli  ", "cli"),
            ("padded tabs", "\tkg\t", "kg"),
            ("empty", "", "none"),
            ("whitespace spaces", "   ", "none"),
            ("whitespace mixed", " \t\n\r ", "none"),
            ("unicode whitespace padding", "\u{3000}cli\u{3000}", "cli"),
            ("unicode whitespace only", "\u{3000}\u{a0}", "none"),
        ];
        for (label, input, expected) in cases {
            assert_eq!(component_label(input), *expected, "case: {label}");
        }
    }

    #[test]
    fn normalized_component_count_ignores_blanks_table_driven() {
        let cases: &[(&str, Vec<String>, usize)] = &[
            ("empty", vec![], 0),
            ("mixed", vec!["cli".into(), "mcp".into(), "kg".into()], 3),
            (
                "padded duplicates",
                vec![
                    "cli".into(),
                    "  cli  ".into(),
                    "\tcli\t".into(),
                    "mcp".into(),
                    "mcp ".into(),
                ],
                2,
            ),
            (
                "blanks",
                vec![
                    "".into(),
                    "   ".into(),
                    "\u{3000}".into(),
                    "cli".into(),
                    " \t\n ".into(),
                ],
                1,
            ),
            (
                "unicode",
                vec![
                    "cli".into(),
                    "cl\u{ef}".into(),
                    "cli".into(),
                    "МСП".into(),
                    "mcp".into(),
                    "mcp".into(),
                ],
                4,
            ),
            (
                "unicode whitespace padding",
                vec!["\u{3000}cli\u{3000}".into(), "cli".into(), "\u{a0}".into()],
                1,
            ),
            (
                "literal none excluded",
                vec!["none".into(), " none ".into(), "cli".into()],
                1,
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(
                normalized_component_count(names),
                *expected,
                "case: {label}"
            );
            let normalized: Vec<String> = names
                .iter()
                .map(|name| component_label(name).to_string())
                .filter(|value| value != "none")
                .collect();
            assert_eq!(
                normalized_component_count(names),
                component_inventory(&normalized).len(),
                "case: {label}"
            );
        }
    }

    #[test]
    fn component_label_count_is_normalized_component_count_table_driven() {
        let cases: &[(&str, Vec<String>, usize)] = &[
            ("empty", vec![], 0),
            ("mixed", vec!["cli".into(), "mcp".into(), "kg".into()], 3),
            (
                "duplicates",
                vec![
                    "cli".into(),
                    "  cli  ".into(),
                    "\tcli\t".into(),
                    "mcp".into(),
                    "mcp ".into(),
                ],
                2,
            ),
            (
                "blanks",
                vec![
                    "".into(),
                    "   ".into(),
                    "\u{3000}".into(),
                    "none".into(),
                    "cli".into(),
                    " \t\n ".into(),
                ],
                1,
            ),
            (
                "unicode",
                vec![
                    "cli".into(),
                    "cl\u{ef}".into(),
                    "cli".into(),
                    "МСП".into(),
                    "mcp".into(),
                    "mcp".into(),
                ],
                4,
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(component_label_count(names), *expected, "case: {label}");
            assert_eq!(
                component_label_count(names),
                normalized_component_count(names),
                "case: {label}"
            );
        }
    }

    #[test]
    fn sorted_component_names_are_distinct_blank_free_and_ascending_table_driven() {
        let cases: &[(&str, Vec<String>, Vec<String>)] = &[
            ("empty", vec![], vec![]),
            (
                "mixed",
                vec!["cli".into(), "mcp".into(), "kg".into()],
                vec!["cli".into(), "kg".into(), "mcp".into()],
            ),
            (
                "duplicates",
                vec!["cli".into(), "mcp".into(), "cli".into(), "cli".into()],
                vec!["cli".into(), "mcp".into()],
            ),
            (
                "blanks",
                vec![
                    "".into(),
                    "   ".into(),
                    "\u{3000}".into(),
                    "none".into(),
                    "  cli  ".into(),
                    "\tkg\t".into(),
                ],
                vec!["cli".into(), "kg".into()],
            ),
            (
                "unicode",
                vec![
                    "cli".into(),
                    "cl\u{ef}".into(),
                    "cli".into(),
                    "МСП".into(),
                    "mcp".into(),
                    "mcp".into(),
                ],
                vec!["cli".into(), "cl\u{ef}".into(), "mcp".into(), "МСП".into()],
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(sorted_component_names(names), *expected, "case: {label}");
        }

        // Fresh owned strings: the output does not borrow from or track the input.
        let mut names = vec!["  cli  ".to_string(), "mcp".to_string()];
        let extracted = sorted_component_names(&names);
        names[0].push_str("-changed");
        names[1].clear();
        assert_eq!(extracted, vec!["cli".to_string(), "mcp".to_string()]);
    }

    #[test]
    fn distinct_component_names_matches_sorted_names_table_driven() {
        let cases: &[(&str, Vec<String>, Vec<String>)] = &[
            ("empty", vec![], vec![]),
            (
                "mixed",
                vec!["cli".into(), "mcp".into(), "kg".into()],
                vec!["cli".into(), "kg".into(), "mcp".into()],
            ),
            (
                "duplicates",
                vec!["cli".into(), "mcp".into(), "cli".into(), "cli".into()],
                vec!["cli".into(), "mcp".into()],
            ),
            (
                "blanks",
                vec![
                    "".into(),
                    "   ".into(),
                    "\u{3000}".into(),
                    "none".into(),
                    "  cli  ".into(),
                    "\tkg\t".into(),
                ],
                vec!["cli".into(), "kg".into()],
            ),
            (
                "unicode",
                vec![
                    "cli".into(),
                    "cl\u{ef}".into(),
                    "cli".into(),
                    "МСП".into(),
                    "mcp".into(),
                    "mcp".into(),
                ],
                vec!["cli".into(), "cl\u{ef}".into(), "mcp".into(), "МСП".into()],
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(distinct_component_names(names), *expected, "case: {label}");
            assert_eq!(
                distinct_component_names(names),
                sorted_component_names(names),
                "case: {label}"
            );
        }

        // Fresh owned strings: mutating the input cannot change the output.
        let mut names = vec!["  cli  ".to_string(), "mcp".to_string()];
        let extracted = distinct_component_names(&names);
        names[0].push_str("-changed");
        names[1].clear();
        assert_eq!(extracted, vec!["cli".to_string(), "mcp".to_string()]);
    }

    #[test]
    fn distinct_component_count_is_distinct_names_length_table_driven() {
        let cases: &[(&str, Vec<String>, usize)] = &[
            ("empty", vec![], 0),
            ("mixed", vec!["cli".into(), "mcp".into(), "kg".into()], 3),
            (
                "duplicates",
                vec!["cli".into(), "mcp".into(), "cli".into(), "cli".into()],
                2,
            ),
            (
                "blanks",
                vec![
                    "".into(),
                    "   ".into(),
                    "\u{3000}".into(),
                    "none".into(),
                    "  cli  ".into(),
                    "\tkg\t".into(),
                ],
                2,
            ),
            (
                "unicode",
                vec![
                    "cli".into(),
                    "cl\u{ef}".into(),
                    "cli".into(),
                    "\u{041c}\u{0421}\u{041f}".into(),
                    "mcp".into(),
                    "mcp".into(),
                ],
                4,
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(distinct_component_count(names), *expected, "case: {label}");
            assert_eq!(
                distinct_component_count(names),
                distinct_component_names(names).len(),
                "case: {label}"
            );
        }
    }

    #[test]
    fn has_component_is_exact_label_membership_table_driven() {
        let cases: &[(&str, &str, bool)] = &[
            ("real cli", "cli", true),
            ("real mcp", "mcp", true),
            ("real kg", "kg", true),
            ("real vault", "vault", true),
            ("padded spaces", "  cli  ", true),
            ("padded tabs", "\tmcp\t", true),
            ("unicode whitespace padding", "\u{3000}vault\u{3000}", true),
            ("blank empty", "", false),
            ("blank spaces", "   ", false),
            ("blank mixed whitespace", " \t\n\r ", false),
            ("literal none", "none", false),
            ("literal none padded", "  none  ", false),
            ("unicode name", "cl\u{ef}", true),
            ("unicode name cyrillic", "\u{041c}\u{0421}\u{041f}", true),
            ("unknown real-looking name", "nope", true),
            ("case sensitive", "CLI", true),
        ];
        for (label, input, expected) in cases {
            assert_eq!(has_component(input), *expected, "case: {label}");
            assert_eq!(
                has_component(input),
                !sorted_component_names(&[input.to_string()]).is_empty(),
                "case: {label}"
            );
            assert_eq!(
                has_component(input),
                component_label(input) != "none",
                "case: {label}"
            );
        }
    }

    #[test]
    fn component_eq_is_exact_label_equality_table_driven() {
        let cases: &[(&str, &str, &str, bool)] = &[
            ("real equal", "cli", "cli", true),
            ("real different", "cli", "mcp", false),
            ("real different names", "kg", "vault", false),
            ("padded both", "  cli  ", "\tcli\t", true),
            ("padded left", "  mcp ", "mcp", true),
            ("padded right", "vault", "\u{3000}vault\u{3000}", true),
            ("padded different", "  cli  ", "mcp", false),
            ("blank both empty", "", "", true),
            ("blank different whitespace", "   ", " \t\n\r ", true),
            ("blank vs real", "   ", "cli", false),
            ("literal none equal", "none", "none", true),
            ("literal none padded", "  none  ", "none", true),
            ("blank equals literal none", "", "none", true),
            ("literal none vs real", "none", "cli", false),
            ("unicode equal", "cl\u{ef}", "cl\u{ef}", true),
            (
                "unicode padded equal",
                "\u{3000}\u{41c}\u{421}\u{41f}\u{3000}",
                "\u{41c}\u{421}\u{41f}",
                true,
            ),
            ("unicode different", "cli", "cl\u{ef}", false),
            (
                "unicode vs literal none",
                "\u{41c}\u{421}\u{41f}",
                "none",
                false,
            ),
            ("case sensitive", "CLI", "cli", false),
        ];
        for (label, a, b, expected) in cases {
            assert_eq!(component_eq(a, b), *expected, "case: {label}");
            assert_eq!(
                component_eq(a, b),
                component_label(a) == component_label(b),
                "case: {label}"
            );
            assert_eq!(component_eq(a, b), component_eq(b, a), "case: {label}");
        }
    }
}
