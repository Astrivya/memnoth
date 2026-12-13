//! M3 compat aliases — the zero-reconfig migration wedge.
//!
//! A host already configured for a rival memory server calls `retain`/`recall`
//! (Hindsight) or `create_entities`/`search_nodes` (the official memory server).
//! Point that host at memnoth and every call fails with "unknown tool", which is
//! the moment adoption dies. These aliases resolve those names to the native
//! tool before the profile gate, so the host keeps working without a config
//! rewrite.
//!
//! Two deliberate restrictions:
//!
//! * Aliases are resolved **only in the full profile** (see the call site), so a
//!   narrow profile's `tools/list` is never polluted with rival vocabulary —
//!   the surface stays ours, the wedge stays available.
//! * Only names whose native target is unambiguous are mapped. An unmapped rival
//!   name fails loudly with the ordinary profile error, which is better than
//!   silently routing `forget_everything` to `mem_search`.
#![allow(dead_code)] // M3 surface: the alias table is consumed through resolve().

use serde_json::{Value, json};

/// Native tools this module is allowed to route to. `alias_targets_exist`
/// fences the table below against a rename: a target that leaves this list must
/// fail a test, not a host.
pub const NATIVE_TARGETS: &[&str] = &["mem_ingest", "mem_search", "mem_add_fact"];

/// `(rival name, native name)`. Sorted by rival name for a stable dump.
const ALIASES: &[(&str, &str)] = &[
    ("add_memory", "mem_add_fact"),      // mem0: add
    ("create_entities", "mem_add_fact"), // official memory server
    ("recall", "mem_search"),            // Hindsight
    ("retain", "mem_ingest"),            // Hindsight
    ("search_memory", "mem_search"),     // mem0: search
    ("search_nodes", "mem_search"),      // official memory server
];

/// The alias table, for the manifest and docs. Deterministic order.
pub fn aliases() -> &'static [(&'static str, &'static str)] {
    ALIASES
}

/// Resolve one rival tool name to the native tool that serves it.
pub fn resolve(name: &str) -> Option<&'static str> {
    ALIASES
        .iter()
        .find(|(rival, _)| *rival == name)
        .map(|(_, native)| *native)
}

/// The alias table as JSON — the shape the manifest publishes so a host can
/// discover the wedge instead of reading source.
pub fn alias_table_json() -> Value {
    json!({
        "aliases": ALIASES
            .iter()
            .map(|(rival, native)| json!({ "rival": rival, "native": native }))
            .collect::<Vec<_>>(),
        "resolvedInProfile": "full",
    })
}

/// Render the alias surface as one deterministic line: `compat targets=<n> aliases=<k>`.
///
/// Both counts come from the real data in this module — `NATIVE_TARGETS` and
/// `aliases()` — with no I/O, no clock, and no verdict of any kind. Field order
/// is fixed so repeated calls produce the identical line.
pub fn render_alias_summary() -> String {
    format!(
        "compat targets={} aliases={}",
        NATIVE_TARGETS.len(),
        aliases().len()
    )
}

/// The alias table as an owned vector, in declaration order. Every call builds
/// a fresh vector from the real table in `aliases()` — no I/O, no clock, and no
/// pairs that are not already in the table. For callers that need to iterate or
/// hand out the pairs without borrowing the static table.
pub fn alias_pairs() -> Vec<(&'static str, &'static str)> {
    aliases().to_vec()
}

/// The alias keys as a sorted, deduplicated owned vector, composed from
/// `alias_pairs()` — built fresh on every call from that live vector, so there
/// is no second table to drift. Order is ascending by alias key; duplicates
/// are removed. No I/O, no clock, and no key that is not already in the table.
pub fn alias_set() -> Vec<&'static str> {
    let mut keys: Vec<&'static str> = alias_pairs().into_iter().map(|(rival, _)| rival).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// The first segments of the alias keys — the text before the first `_`, or the
/// whole key when it contains no `_` — as a sorted, deduplicated owned vector,
/// composed from `alias_set()` so every prefix comes from a live alias key and
/// there is no second table to drift. Built fresh on every call: no I/O, no
/// clock, and no prefix that is not the leading segment of a real alias key.
pub fn alias_prefixes() -> Vec<&'static str> {
    let mut prefixes: Vec<&'static str> = alias_set()
        .into_iter()
        .map(|key| key.split_once('_').map_or(key, |(prefix, _)| prefix))
        .collect();
    prefixes.sort_unstable();
    prefixes.dedup();
    prefixes
}

/// The alias prefixes as an owned vector, in the same sorted, deduplicated
/// order as `alias_prefixes()` — a pure composition of that live vector, built
/// fresh on every call, so there is no second prefix list to drift. No I/O, no
/// clock, and no prefix that is not already a leading segment of a real alias
/// key. For callers that need the prefixes without re-deriving them.
pub fn alias_prefix_list() -> Vec<&'static str> {
    alias_prefixes()
}

/// The native target labels as an owned vector, in declaration order. Every call
/// builds a fresh vector from the real `NATIVE_TARGETS` table — no I/O, no clock,
/// and no targets that are not already declared above. For callers that need to
/// iterate or hand out the labels without borrowing the static slice.
pub fn native_targets() -> Vec<&'static str> {
    NATIVE_TARGETS.to_vec()
}

/// The number of compat aliases, derived from the real table in `aliases()` —
/// no I/O, no clock, and no count that is not already implied by the table.
pub fn alias_count() -> usize {
    aliases().len()
}

/// The real canonical target for an exact alias key — the `resolve` answer,
/// composed rather than re-derived from the table, so there is no second alias
/// map to drift. Unknown keys and blank input yield `None`; matching is exact
/// and case-sensitive (the same rule `resolve` applies). No I/O, no clock.
pub fn canonical_for_alias(alias: &str) -> Option<&'static str> {
    resolve(alias)
}

/// Whether `alias` is an exact, case-sensitive compat alias key — the boolean
/// view of `canonical_for_alias`, composed from it rather than re-derived from
/// the table, so there is no second alias map to drift. Unknown keys and blank
/// input are `false`; matching follows the same exact rule `resolve` applies.
/// No I/O, no clock.
pub fn is_alias(alias: &str) -> bool {
    canonical_for_alias(alias).is_some()
}

/// The number of canonical native targets, composed from `native_targets()` —
/// no I/O, no clock, and no count that is not already implied by the live
/// vector. Composed rather than re-derived from the table, so there is no
/// second count to drift.
pub fn canonical_count() -> usize {
    native_targets().len()
}

/// The declaration index of an exact native target label in `native_targets()` —
/// `Some(index)` for a declared label, `None` otherwise. Matching is exact and
/// case-sensitive, and the index is the position in the live `native_targets()`
/// vector (composed from it, not re-derived from `NATIVE_TARGETS`), so it cannot
/// drift from the order that vector declares. No I/O, no clock.
pub fn native_index(target: &str) -> Option<usize> {
    native_targets().iter().position(|label| *label == target)
}

/// The native target label at `index`, composed from `native_targets()` —
/// `Some(label)` for an in-range index, `None` for a past-the-end index. This is
/// the positional view of the same live vector `native_index` searches by
/// label, so there is no second table to drift. No I/O, no clock.
pub fn native_label(index: usize) -> Option<&'static str> {
    native_targets().get(index).copied()
}

/// The native target labels for a sequence of declaration indices, composed
/// from `native_label` — one label per in-range index, out-of-range indices
/// skipped, input order and duplicates preserved. This is the sequence view of
/// the same live vector `native_index` and `native_label` read, so there is no
/// second table to drift. No I/O, no clock.
pub fn native_sequence(indices: &[usize]) -> Vec<&'static str> {
    indices
        .iter()
        .filter_map(|index| native_label(*index))
        .collect()
}

/// The `(index, label)` pairs for a sequence of declaration indices, composed
/// from `native_label` — one pair per in-range index, out-of-range indices
/// skipped, input order and duplicates preserved. This is the indexed view of
/// the same live vector `native_index`, `native_label` and `native_sequence`
/// read, so there is no second table to drift. No I/O, no clock.
pub fn native_pairs(indices: &[usize]) -> Vec<(usize, &'static str)> {
    indices
        .iter()
        .filter_map(|index| native_label(*index).map(|label| (*index, label)))
        .collect()
}

/// The native target labels as a sorted, deduplicated owned vector, composed
/// from `native_targets()` — built fresh on every call from that live vector, so
/// there is no second table to drift. Order is ascending by label; duplicates
/// are removed. No I/O, no clock, and no label that is not already declared.
pub fn native_label_set() -> Vec<&'static str> {
    let mut labels = native_targets();
    labels.sort_unstable();
    labels.dedup();
    labels
}

/// Whether `target` is an exact, case-sensitive member of `native_targets()` —
/// the boolean view of `native_index`, composed from the live `native_targets()`
/// vector rather than re-derived from `NATIVE_TARGETS`, so there is no second
/// table to drift. Unknown names, blank input, case variants and compat alias
/// names are all `false`. No I/O, no clock.
pub fn is_native_target(target: &str) -> bool {
    native_targets().iter().any(|label| *label == target)
}

/// Whether `prefix` is an exact, case-sensitive member of `alias_prefixes()` —
/// the boolean view of the leading segments derived from the live alias keys,
/// composed from `alias_prefixes()` rather than re-derived from the table, so
/// there is no second list to drift. Unknown strings, blank input, case
/// variants and full alias keys (which contain `_`) are all `false`. No I/O,
/// no clock.
pub fn has_alias_prefix(prefix: &str) -> bool {
    alias_prefixes()
        .iter()
        .any(|candidate| *candidate == prefix)
}

/// The number of distinct leading-segment prefixes of the alias keys, composed
/// from `alias_prefixes()` — no I/O, no clock, and no count that is not already
/// implied by that live vector. Composed rather than re-derived from the table,
/// so there is no second prefix list or count to drift.
pub fn alias_prefix_count() -> usize {
    alias_prefixes().len()
}

/// The alias prefixes as a set-shaped owned vector: the sorted, deduplicated
/// leading segments from `alias_prefixes()`, returned as a fresh vector on every
/// call. A pure composition of that live vector — no I/O, no clock, and no
/// prefix that is not already a leading segment of a real alias key. For
/// callers that need a stable set view of the prefixes without re-deriving them.
pub fn alias_prefix_set() -> Vec<&'static str> {
    alias_prefixes()
}

/// The declaration index of an exact prefix in `alias_prefixes()` —
/// `Some(index)` for a declared leading segment, `None` otherwise. Matching is
/// exact and case-sensitive, and the index is the position in the live
/// `alias_prefixes()` vector (composed from it, not re-derived from the alias
/// table), so it cannot drift from the order that vector declares. Blank input,
/// case variants and full alias keys (which contain `_`) are all `None`.
/// No I/O, no clock.
pub fn alias_prefix_index(prefix: &str) -> Option<usize> {
    alias_prefixes()
        .iter()
        .position(|candidate| *candidate == prefix)
}

/// The presence label for an exact prefix in `alias_prefixes()` — `"present"`
/// when `alias_prefix_index` finds it, `"absent"` otherwise. Pure composition
/// of that index: no I/O, no clock, and no label beyond these two literals.
pub fn alias_prefix_label(prefix: &str) -> &'static str {
    alias_prefix_index(prefix)
        .map(|_| "present")
        .unwrap_or("absent")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rival_names_resolve_to_native_tools() {
        assert_eq!(resolve("retain"), Some("mem_ingest"));
        assert_eq!(resolve("recall"), Some("mem_search"));
        assert_eq!(resolve("create_entities"), Some("mem_add_fact"));
        assert_eq!(resolve("search_nodes"), Some("mem_search"));
    }

    #[test]
    fn native_names_and_junk_are_not_aliased() {
        // a native name must pass through untouched, never be rewritten
        for native in ["mem_search", "mem_ingest", "mem_add_fact", "kg_index"] {
            assert_eq!(resolve(native), None, "{native} must not be aliased");
        }
        assert_eq!(resolve("forget_everything"), None);
        assert_eq!(resolve(""), None);
    }

    #[test]
    fn alias_targets_exist_in_the_native_surface() {
        for (rival, native) in aliases() {
            assert!(
                NATIVE_TARGETS.contains(native),
                "alias {rival} → {native} does not target a known native tool"
            );
        }
    }

    #[test]
    fn table_is_sorted_and_has_no_duplicate_rivals() {
        let mut rivals: Vec<&str> = aliases().iter().map(|(r, _)| *r).collect();
        let sorted = {
            let mut s = rivals.clone();
            s.sort_unstable();
            s
        };
        assert_eq!(
            rivals, sorted,
            "alias table must be sorted for a stable dump"
        );
        rivals.dedup();
        assert_eq!(
            rivals.len(),
            aliases().len(),
            "duplicate rival name in table"
        );
    }

    #[test]
    fn alias_table_json_is_stable() {
        let a = alias_table_json();
        let b = alias_table_json();
        assert_eq!(a, b);
        assert_eq!(a["resolvedInProfile"], "full");
        assert_eq!(a["aliases"].as_array().unwrap().len(), aliases().len());
    }

    #[test]
    fn alias_summary_pins_the_current_counts() {
        assert_eq!(render_alias_summary(), "compat targets=3 aliases=6");
        // The same line must be derivable from the live fields alone.
        assert_eq!(
            render_alias_summary(),
            format!(
                "compat targets={} aliases={}",
                NATIVE_TARGETS.len(),
                aliases().len()
            )
        );
    }

    #[test]
    fn alias_summary_is_one_line() {
        let line = render_alias_summary();
        assert!(!line.contains('\n'), "summary must not contain a newline");
        assert!(
            !line.contains('\r'),
            "summary must not contain a carriage return"
        );
        assert_eq!(line.lines().count(), 1);
    }

    #[test]
    fn resolve_agrees_with_the_alias_table() {
        for (rival, native) in aliases() {
            assert_eq!(
                resolve(rival),
                Some(*native),
                "resolve({rival}) disagrees with the table"
            );
        }
        // A known entry, read from the table rather than named twice.
        let (rival, native) = aliases()[0];
        assert_eq!(resolve(rival), Some(native));
    }

    #[test]
    fn alias_pairs_pins_all_current_pairs_in_declaration_order() {
        assert_eq!(
            alias_pairs(),
            vec![
                ("add_memory", "mem_add_fact"),
                ("create_entities", "mem_add_fact"),
                ("recall", "mem_search"),
                ("retain", "mem_ingest"),
                ("search_memory", "mem_search"),
                ("search_nodes", "mem_search"),
            ]
        );
    }

    #[test]
    fn alias_pairs_matches_the_live_table_with_no_invented_entries() {
        assert_eq!(alias_pairs(), aliases().to_vec());
        assert_eq!(alias_pairs().len(), aliases().len());
    }

    #[test]
    fn alias_pairs_is_a_fresh_vector_each_call() {
        let mut first = alias_pairs();
        let second = alias_pairs();
        assert_eq!(first, second);
        // Two live non-empty vectors cannot share backing storage.
        assert_ne!(first.as_ptr(), second.as_ptr());
        // Mutating one leaves the other and a fresh call untouched.
        first[0] = ("mutated", "mutated");
        assert_ne!(first, second);
        assert_eq!(second, alias_pairs());
        first.clear();
        assert!(first.is_empty());
        assert_eq!(second.len(), aliases().len());
    }

    #[test]
    fn alias_pairs_agrees_with_resolve() {
        for (rival, native) in alias_pairs() {
            assert_eq!(
                resolve(rival),
                Some(native),
                "resolve({rival}) disagrees with alias_pairs"
            );
        }
    }

    #[test]
    fn alias_set_pins_the_sorted_distinct_list() {
        // (sorted position, exact alias key) — one row per distinct alias key.
        let cases: [(usize, &str); 6] = [
            (0, "add_memory"),
            (1, "create_entities"),
            (2, "recall"),
            (3, "retain"),
            (4, "search_memory"),
            (5, "search_nodes"),
        ];
        let set = alias_set();
        assert_eq!(set.len(), cases.len(), "set size changed silently");
        for (position, key) in cases {
            assert_eq!(set[position], key, "alias_set[{position}] is wrong");
        }
        // The whole list is pinned too, not just its individual rows.
        let expected: Vec<&str> = cases.iter().map(|(_, key)| *key).collect();
        assert_eq!(set, expected);
    }

    #[test]
    fn alias_set_is_a_fresh_vector_each_call() {
        let expected = alias_set();
        let mut first = alias_set();
        let second = alias_set();
        assert_eq!(first, second);
        assert_eq!(first, expected);
        // Two live non-empty vectors cannot share backing storage.
        assert_ne!(first.as_ptr(), second.as_ptr());
        // Mutating one leaves the other and a fresh call untouched.
        first[0] = "mutated";
        assert_ne!(first, second);
        assert_eq!(second, expected);
        assert_eq!(second, alias_set());
        first.clear();
        assert!(first.is_empty());
        assert_eq!(second.len(), expected.len());
    }

    #[test]
    fn alias_set_agrees_with_alias_count_and_is_alias() {
        let set = alias_set();
        // Derive the expected set independently from the live alias pairs.
        let mut expected: Vec<&str> = alias_pairs().into_iter().map(|(rival, _)| rival).collect();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(set, expected);

        // The set is sorted ascending with no duplicates.
        let mut sorted = set.clone();
        sorted.sort_unstable();
        assert_eq!(set, sorted, "set must be sorted ascending");
        sorted.dedup();
        assert_eq!(set.len(), sorted.len(), "set must be distinct");

        // One distinct key per alias, so the set size equals the alias count.
        assert_eq!(set.len(), alias_count());

        // Every set member is an exact alias; no invented key.
        for key in &set {
            assert!(is_alias(key), "{key} in set is not an alias");
        }
        // Every real alias key appears in the set.
        for (rival, _) in alias_pairs() {
            assert!(set.contains(&rival), "alias {rival} missing from set");
        }
    }

    #[test]
    fn alias_prefixes_pins_the_sorted_distinct_list() {
        // (sorted position, exact leading segment) — one row per distinct prefix.
        let cases: [(usize, &str); 5] = [
            (0, "add"),
            (1, "create"),
            (2, "recall"),
            (3, "retain"),
            (4, "search"),
        ];
        let prefixes = alias_prefixes();
        assert_eq!(
            prefixes.len(),
            cases.len(),
            "prefix list size changed silently"
        );
        for (position, prefix) in cases {
            assert_eq!(
                prefixes[position], prefix,
                "alias_prefixes[{position}] is wrong"
            );
        }
        // The whole list is pinned too, not just its individual rows.
        let expected: Vec<&str> = cases.iter().map(|(_, prefix)| *prefix).collect();
        assert_eq!(prefixes, expected);
    }

    #[test]
    fn alias_prefixes_is_a_fresh_vector_each_call() {
        let expected = alias_prefixes();
        let mut first = alias_prefixes();
        let second = alias_prefixes();
        assert_eq!(first, second);
        assert_eq!(first, expected);
        // Two live non-empty vectors cannot share backing storage.
        assert_ne!(first.as_ptr(), second.as_ptr());
        // Mutating one leaves the other and a fresh call untouched.
        first[0] = "mutated";
        assert_ne!(first, second);
        assert_eq!(second, expected);
        assert_eq!(second, alias_prefixes());
        first.clear();
        assert!(first.is_empty());
        assert_eq!(second.len(), expected.len());
    }

    #[test]
    fn alias_prefixes_agrees_with_alias_set() {
        let prefixes = alias_prefixes();
        // Derive the expected prefixes independently from the live alias keys.
        let mut expected: Vec<&str> = alias_set()
            .into_iter()
            .map(|key| key.split_once('_').map_or(key, |(prefix, _)| prefix))
            .collect();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(prefixes, expected);

        // The prefixes are sorted ascending with no duplicates.
        let mut sorted = prefixes.clone();
        sorted.sort_unstable();
        assert_eq!(prefixes, sorted, "prefixes must be sorted ascending");
        sorted.dedup();
        assert_eq!(prefixes.len(), sorted.len(), "prefixes must be distinct");

        // No invented prefix: every row is the leading segment of a real key,
        // and every alias key contributes its leading segment to the list.
        for key in alias_set() {
            let prefix = key.split_once('_').map_or(key, |(head, _)| head);
            assert!(
                prefixes.contains(&prefix),
                "prefix {prefix} of alias {key} is missing"
            );
        }
        for prefix in &prefixes {
            assert!(
                alias_set()
                    .into_iter()
                    .any(|key| key.split_once('_').map_or(key, |(head, _)| head) == *prefix),
                "prefix {prefix} is not the leading segment of any alias key"
            );
        }
    }

    #[test]
    fn alias_prefix_list_pins_the_exact_list() {
        // (sorted position, exact leading segment) — one row per distinct prefix.
        let cases: [(usize, &str); 5] = [
            (0, "add"),
            (1, "create"),
            (2, "recall"),
            (3, "retain"),
            (4, "search"),
        ];
        let list = alias_prefix_list();
        assert_eq!(list.len(), cases.len(), "list size changed silently");
        for (position, prefix) in cases {
            assert_eq!(
                list[position], prefix,
                "alias_prefix_list[{position}] is wrong"
            );
        }
        // The whole list is pinned too, not just its individual rows.
        let expected: Vec<&str> = cases.iter().map(|(_, prefix)| *prefix).collect();
        assert_eq!(list, expected);
    }

    #[test]
    fn alias_prefix_list_is_a_fresh_vector_each_call() {
        let expected = alias_prefix_list();
        let mut first = alias_prefix_list();
        let second = alias_prefix_list();
        assert_eq!(first, second);
        assert_eq!(first, expected);
        // Two live non-empty vectors cannot share backing storage.
        assert_ne!(first.as_ptr(), second.as_ptr());
        // Mutating one leaves the other and a fresh call untouched.
        first[0] = "mutated";
        assert_ne!(first, second);
        assert_eq!(second, expected);
        assert_eq!(second, alias_prefix_list());
        first.clear();
        assert!(first.is_empty());
        assert_eq!(second.len(), expected.len());
    }

    #[test]
    fn alias_prefix_list_is_pure_composition_of_alias_prefixes() {
        // Built only from the live prefix vector: no second table to drift.
        let source = alias_prefixes();
        assert_eq!(alias_prefix_list(), source);
        assert_eq!(alias_prefix_list().len(), source.len());
        for prefix in &source {
            assert!(
                alias_prefix_list().contains(prefix),
                "prefix {prefix} from alias_prefixes is missing from the list"
            );
        }
        // Sorted ascending with no duplicates, just like its source.
        let mut sorted = alias_prefix_list();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(alias_prefix_list(), sorted);
    }

    #[test]
    fn native_targets_pins_all_current_labels_in_declaration_order() {
        assert_eq!(
            native_targets(),
            vec!["mem_ingest", "mem_search", "mem_add_fact"]
        );
    }

    #[test]
    fn native_targets_matches_the_live_table_with_no_invented_entries() {
        assert_eq!(native_targets(), NATIVE_TARGETS.to_vec());
        assert_eq!(native_targets().len(), NATIVE_TARGETS.len());
        for target in native_targets() {
            assert!(
                NATIVE_TARGETS.contains(&target),
                "{target} is not a declared native target"
            );
        }
    }

    #[test]
    fn native_targets_is_a_fresh_vector_each_call() {
        let mut first = native_targets();
        let second = native_targets();
        assert_eq!(first, second);
        // Two live non-empty vectors cannot share backing storage.
        assert_ne!(first.as_ptr(), second.as_ptr());
        // Mutating one leaves the other and a fresh call untouched.
        first[0] = "mutated";
        assert_ne!(first, second);
        assert_eq!(second, native_targets());
        first.clear();
        assert!(first.is_empty());
        assert_eq!(second.len(), NATIVE_TARGETS.len());
    }

    #[test]
    fn native_targets_agrees_with_render_alias_summary() {
        // The summary's target count must be derivable from the live vector.
        let summary = render_alias_summary();
        assert_eq!(
            summary,
            format!(
                "compat targets={} aliases={}",
                native_targets().len(),
                alias_pairs().len()
            )
        );
        assert_eq!(native_targets().len(), 3);
        assert!(summary.contains("targets=3"));
    }

    #[test]
    fn alias_count_pins_the_current_count() {
        // Exact pin: a silent edit to the alias table fails here.
        assert_eq!(alias_count(), 6);
    }

    #[test]
    fn alias_count_agrees_with_every_live_count_source() {
        // (source label, count derived independently from that source)
        let cases: [(&str, usize); 3] = [
            ("aliases()", aliases().len()),
            ("alias_pairs()", alias_pairs().len()),
            (
                "render_alias_summary()",
                render_alias_summary()
                    .split_whitespace()
                    .find_map(|field| field.strip_prefix("aliases="))
                    .and_then(|value| value.parse::<usize>().ok())
                    .expect("summary must carry an aliases=<n> field"),
            ),
        ];
        for (label, count) in cases {
            assert_eq!(alias_count(), count, "alias_count disagrees with {label}");
        }
        // The summary must also report the exact pinned number.
        assert!(render_alias_summary().contains("aliases=6"));
    }

    #[test]
    fn canonical_for_alias_pins_all_six_aliases_exactly() {
        // (exact alias key, canonical target) — one row per table entry.
        let cases: [(&str, &str); 6] = [
            ("add_memory", "mem_add_fact"),
            ("create_entities", "mem_add_fact"),
            ("recall", "mem_search"),
            ("retain", "mem_ingest"),
            ("search_memory", "mem_search"),
            ("search_nodes", "mem_search"),
        ];
        for (alias, expected) in cases {
            assert_eq!(
                canonical_for_alias(alias),
                Some(expected),
                "canonical_for_alias({alias}) is wrong"
            );
        }
    }

    #[test]
    fn canonical_for_alias_rejects_unknown_blank_and_case_variants() {
        // Every one of these must be None: no invented target, no fuzzy match.
        let cases: [&str; 9] = [
            "",                  // blank
            "   ",               // whitespace-only is not a key
            "forget_everything", // unmapped rival name
            "mem_search",        // native names pass through, never canonical targets
            "mem_ingest",
            "mem_add_fact",
            "Retain", // case variants are not exact keys
            "RECALL",
            "Add_Memory",
        ];
        for alias in cases {
            assert_eq!(
                canonical_for_alias(alias),
                None,
                "canonical_for_alias({alias:?}) must be None"
            );
        }
    }

    #[test]
    fn canonical_for_alias_agrees_with_alias_pairs_and_resolve() {
        for (rival, native) in alias_pairs() {
            assert_eq!(
                canonical_for_alias(rival),
                Some(native),
                "canonical_for_alias({rival}) disagrees with alias_pairs"
            );
            assert_eq!(
                canonical_for_alias(rival),
                resolve(rival),
                "canonical_for_alias({rival}) disagrees with resolve"
            );
            let target = canonical_for_alias(rival).expect("known alias must resolve");
            assert!(
                NATIVE_TARGETS.contains(&target),
                "canonical_for_alias({rival}) left the native surface"
            );
        }
    }

    #[test]
    fn is_alias_accepts_every_real_alias_exactly() {
        // (exact alias key, canonical target) — one row per table entry.
        let cases: [(&str, &str); 6] = [
            ("add_memory", "mem_add_fact"),
            ("create_entities", "mem_add_fact"),
            ("recall", "mem_search"),
            ("retain", "mem_ingest"),
            ("search_memory", "mem_search"),
            ("search_nodes", "mem_search"),
        ];
        for (alias, target) in cases {
            assert!(is_alias(alias), "is_alias({alias}) must be true");
            assert_eq!(canonical_for_alias(alias), Some(target));
            assert_eq!(
                is_alias(alias),
                canonical_for_alias(alias).is_some(),
                "is_alias({alias}) disagrees with canonical_for_alias"
            );
        }
    }

    #[test]
    fn is_alias_rejects_unknown_blank_and_case_variants() {
        // Every one of these must be false: no invented key, no fuzzy match.
        let cases: [&str; 9] = [
            "",                  // blank
            "   ",               // whitespace-only is not a key
            "forget_everything", // unmapped rival name
            "mem_search",        // native names pass through, never aliases
            "mem_ingest",
            "mem_add_fact",
            "Retain", // case variants are not exact keys
            "RECALL",
            "Add_Memory",
        ];
        for alias in cases {
            assert!(!is_alias(alias), "is_alias({alias:?}) must be false");
            assert_eq!(
                is_alias(alias),
                canonical_for_alias(alias).is_some(),
                "is_alias({alias:?}) disagrees with canonical_for_alias"
            );
        }
    }

    #[test]
    fn is_alias_agrees_with_alias_pairs() {
        for (rival, native) in alias_pairs() {
            assert!(
                is_alias(rival),
                "is_alias({rival}) disagrees with alias_pairs"
            );
            assert_eq!(canonical_for_alias(rival), Some(native));
            assert_eq!(is_alias(rival), canonical_for_alias(rival).is_some());
        }
        // Every pair alias_pairs reports is an alias, with no invented `true`.
        assert_eq!(
            alias_pairs()
                .iter()
                .filter(|(rival, _)| is_alias(rival))
                .count(),
            alias_pairs().len()
        );
    }

    #[test]
    fn canonical_count_pins_the_current_count() {
        // Exact pin: a silent edit to the native target table fails here.
        assert_eq!(canonical_count(), 3);
    }

    #[test]
    fn canonical_count_agrees_with_native_targets_and_summary() {
        // (source label, count derived independently from that source)
        let cases: [(&str, usize); 3] = [
            ("native_targets()", native_targets().len()),
            ("NATIVE_TARGETS", NATIVE_TARGETS.len()),
            (
                "render_alias_summary()",
                render_alias_summary()
                    .split_whitespace()
                    .find_map(|field| field.strip_prefix("targets="))
                    .and_then(|value| value.parse::<usize>().ok())
                    .expect("summary must carry a targets=<n> field"),
            ),
        ];
        for (label, count) in cases {
            assert_eq!(
                canonical_count(),
                count,
                "canonical_count disagrees with {label}"
            );
        }
        // The summary must also report the exact pinned number.
        assert!(render_alias_summary().contains("targets=3"));
    }

    #[test]
    fn native_index_pins_all_current_labels_in_declaration_order() {
        // (exact native label, declaration index) — one row per declared target.
        let cases: [(&str, usize); 3] = [("mem_ingest", 0), ("mem_search", 1), ("mem_add_fact", 2)];
        for (label, index) in cases {
            assert_eq!(
                native_index(label),
                Some(index),
                "native_index({label}) is wrong"
            );
        }
    }

    #[test]
    fn native_index_rejects_unknown_blank_and_case_variants() {
        // Every one of these must be None: no invented label, no fuzzy match.
        let cases: [&str; 10] = [
            "",                  // blank
            "   ",               // whitespace-only is not a label
            "forget_everything", // unknown rival name
            "kg_index",          // unknown tool name
            "retain",            // a compat alias, not a native target
            "recall",            // a compat alias, not a native target
            "MEM_INGEST",        // case variant
            "Mem_Search",        // case variant
            "MEM_ADD_FACT",      // case variant
            "mem_Ingest",        // case variant
        ];
        for label in cases {
            assert_eq!(
                native_index(label),
                None,
                "native_index({label:?}) must be None"
            );
        }
    }

    #[test]
    fn native_index_agrees_with_native_targets_and_canonical_count() {
        let targets = native_targets();
        // Every declared label maps to its own enumeration index, and that index
        // points back to the same label — no gaps, duplicates or drift.
        for (index, label) in targets.iter().enumerate() {
            assert_eq!(
                native_index(label),
                Some(index),
                "native_index({label}) disagrees with native_targets order"
            );
            assert_eq!(
                native_index(label).map(|i| targets[i]),
                Some(*label),
                "index for {label} does not point back to it"
            );
        }
        // The count of labels that resolve must equal the canonical count, and
        // every returned index stays inside 0..canonical_count().
        let resolved: Vec<usize> = targets
            .iter()
            .filter_map(|label| native_index(label))
            .collect();
        assert_eq!(resolved.len(), canonical_count());
        for index in resolved {
            assert!(index < canonical_count(), "index {index} is out of range");
        }
    }

    #[test]
    fn native_label_pins_all_current_labels_by_index() {
        // (declaration index, exact native label) — one row per declared target.
        let cases: [(usize, &str); 3] = [(0, "mem_ingest"), (1, "mem_search"), (2, "mem_add_fact")];
        for (index, label) in cases {
            assert_eq!(
                native_label(index),
                Some(label),
                "native_label({index}) is wrong"
            );
        }
    }

    #[test]
    fn native_label_returns_none_for_out_of_range_indices() {
        // No invented label for a past-the-end index, including usize::MAX.
        let cases: [usize; 5] = [3, 4, 9, 100, usize::MAX];
        for index in cases {
            assert_eq!(
                native_label(index),
                None,
                "native_label({index}) must be None"
            );
        }
    }

    #[test]
    fn native_label_agrees_with_native_index_and_native_targets() {
        // Forward walk: index -> label -> the same index. Reverse walk: label
        // -> index -> the same label. Both read the one live vector.
        let targets = native_targets();
        for (index, label) in targets.iter().enumerate() {
            assert_eq!(
                native_label(index),
                Some(*label),
                "native_label({index}) disagrees with native_targets"
            );
            let got = native_label(index).expect("in-range index must have a label");
            assert_eq!(
                native_index(got),
                Some(index),
                "label at {index} does not map back to {index}"
            );
            assert_eq!(
                native_index(label),
                Some(index),
                "native_index({label}) disagrees with native_targets"
            );
        }
        for label in targets {
            let index = native_index(label).expect("declared label must have an index");
            assert_eq!(
                native_label(index),
                Some(label),
                "native_label disagrees with native_index for {label}"
            );
        }
        // The two views agree at the extremes too.
        assert_eq!(native_label(usize::MAX), None);
        assert_eq!(native_label(canonical_count()), None);
        assert_eq!(native_index(native_label(0).unwrap()), Some(0));
    }

    #[test]
    fn native_sequence_maps_indices_exactly() {
        // (description, indices, expected labels) — one row per behavior.
        let cases: [(&str, &[usize], Vec<&str>); 5] = [
            ("empty", &[], vec![]),
            (
                "valid",
                &[0, 1, 2],
                vec!["mem_ingest", "mem_search", "mem_add_fact"],
            ),
            ("mixed", &[1, 99, 0], vec!["mem_search", "mem_ingest"]),
            ("all-invalid", &[3, 4, 9, usize::MAX], vec![]),
            (
                "duplicates",
                &[0, 0, 2, 2, 0],
                vec![
                    "mem_ingest",
                    "mem_ingest",
                    "mem_add_fact",
                    "mem_add_fact",
                    "mem_ingest",
                ],
            ),
        ];
        for (description, indices, expected) in cases {
            assert_eq!(
                native_sequence(indices),
                expected,
                "native_sequence failed for {description}"
            );
        }
    }

    #[test]
    fn native_sequence_agrees_with_native_label() {
        // The composed helper must report exactly the labels native_label gives,
        // in order, with no invented label and no skipped in-range index.
        let indices = [2, 0, usize::MAX, 1, 2, 7, 0];
        let expected: Vec<&str> = indices
            .iter()
            .filter_map(|index| native_label(*index))
            .collect();
        assert_eq!(native_sequence(&indices), expected);
        assert_eq!(native_sequence(&indices).len(), 5);
        // Every reported label is a declared native target.
        for label in native_sequence(&indices) {
            assert!(NATIVE_TARGETS.contains(&label));
        }
    }

    #[test]
    fn native_pairs_maps_indices_exactly() {
        // (description, indices, expected (index, label) pairs) — one row per
        // behavior. Every pair carries the exact input index that produced it.
        let cases: [(&str, &[usize], Vec<(usize, &str)>); 5] = [
            ("empty", &[], vec![]),
            (
                "valid",
                &[0, 1, 2],
                vec![(0, "mem_ingest"), (1, "mem_search"), (2, "mem_add_fact")],
            ),
            (
                "mixed",
                &[1, 99, 0],
                vec![(1, "mem_search"), (0, "mem_ingest")],
            ),
            ("all-invalid", &[3, 4, 9, usize::MAX], vec![]),
            (
                "duplicates",
                &[0, 0, 2, 2, 0],
                vec![
                    (0, "mem_ingest"),
                    (0, "mem_ingest"),
                    (2, "mem_add_fact"),
                    (2, "mem_add_fact"),
                    (0, "mem_ingest"),
                ],
            ),
        ];
        for (description, indices, expected) in cases {
            assert_eq!(
                native_pairs(indices),
                expected,
                "native_pairs failed for {description}"
            );
        }
    }

    #[test]
    fn native_pairs_agrees_with_native_label_and_native_sequence() {
        // The composed helper must report exactly `(index, label)` for each
        // in-range index native_label accepts, in order, with duplicates kept.
        let indices = [2, 0, usize::MAX, 1, 2, 7, 0];
        let expected: Vec<(usize, &str)> = indices
            .iter()
            .filter_map(|index| native_label(*index).map(|label| (*index, label)))
            .collect();
        assert_eq!(native_pairs(&indices), expected);
        assert_eq!(native_pairs(&indices).len(), 5);
        // Dropping the index from each pair reproduces native_sequence exactly.
        let labels: Vec<&str> = native_pairs(&indices)
            .into_iter()
            .map(|(_, label)| label)
            .collect();
        assert_eq!(labels, native_sequence(&indices));
        // Every reported index is in range and points back through native_label.
        for (index, label) in native_pairs(&indices) {
            assert!(index < canonical_count(), "index {index} is out of range");
            assert_eq!(native_label(index), Some(label));
            assert!(NATIVE_TARGETS.contains(&label));
        }
        // The extremes stay consistent with the single-index view.
        assert_eq!(native_pairs(&[usize::MAX]), vec![]);
        assert_eq!(
            native_pairs(&[canonical_count()]),
            vec![],
            "past-the-end index must be skipped"
        );
    }

    #[test]
    fn native_label_set_pins_the_sorted_distinct_list() {
        // (sorted position, exact label) — one row per distinct native label.
        let cases: [(usize, &str); 3] = [(0, "mem_add_fact"), (1, "mem_ingest"), (2, "mem_search")];
        let set = native_label_set();
        assert_eq!(set.len(), cases.len(), "set size changed silently");
        for (position, label) in cases {
            assert_eq!(
                set[position], label,
                "native_label_set[{position}] is wrong"
            );
        }
    }

    #[test]
    fn native_label_set_is_a_fresh_vector_each_call() {
        let expected = native_label_set();
        let mut first = native_label_set();
        let second = native_label_set();
        assert_eq!(first, second);
        assert_eq!(first, expected);
        // Two live non-empty vectors cannot share backing storage.
        assert_ne!(first.as_ptr(), second.as_ptr());
        // Mutating one leaves the other and a fresh call untouched.
        first[0] = "mutated";
        assert_ne!(first, second);
        assert_eq!(second, expected);
        assert_eq!(second, native_label_set());
        first.clear();
        assert!(first.is_empty());
        assert_eq!(second.len(), expected.len());
    }

    #[test]
    fn native_label_set_agrees_with_native_targets() {
        let targets = native_targets();
        // Derive the expected set independently from the live targets vector.
        let mut expected = targets.clone();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(native_label_set(), expected);

        let set = native_label_set();
        // The set is sorted ascending and has no duplicates.
        let mut sorted = set.clone();
        sorted.sort_unstable();
        assert_eq!(set, sorted, "set must be sorted ascending");
        sorted.dedup();
        assert_eq!(set.len(), sorted.len(), "set must be distinct");
        // Every set label is declared, and every declared label is in the set.
        for label in &set {
            assert!(
                targets.contains(label),
                "{label} is not a declared native target"
            );
        }
        for target in targets {
            assert!(
                set.contains(&target),
                "declared target {target} is missing from the set"
            );
        }
        assert_eq!(set.len(), expected.len());
    }

    #[test]
    fn is_native_target_matches_exact_membership_table() {
        // (candidate, expected) — exact, case-sensitive membership in
        // native_targets(). All three real targets are true; unknown names,
        // blank input, case variants and compat alias names are all false.
        let cases: [(&str, bool); 16] = [
            ("mem_ingest", true),
            ("mem_search", true),
            ("mem_add_fact", true),
            ("", false),
            ("   ", false),
            ("forget_everything", false),
            ("kg_index", false),
            ("mem_search_extra", false),
            ("MEM_INGEST", false),
            ("Mem_Search", false),
            ("MEM_ADD_FACT", false),
            ("mem_Ingest", false),
            ("MeM_SeArCh", false),
            ("retain", false),
            ("recall", false),
            ("add_memory", false),
        ];
        for (candidate, expected) in cases {
            assert_eq!(
                is_native_target(candidate),
                expected,
                "is_native_target({candidate:?}) is wrong"
            );
        }
    }

    #[test]
    fn is_native_target_agrees_with_native_targets_and_native_index() {
        let targets = native_targets();
        for label in &targets {
            assert!(
                is_native_target(label),
                "declared target {label} must be accepted"
            );
            assert_eq!(is_native_target(label), targets.contains(label));
            assert_eq!(is_native_target(label), native_index(label).is_some());
        }
        let accepted = targets
            .iter()
            .filter(|label| is_native_target(label))
            .count();
        assert_eq!(accepted, canonical_count());
        assert_eq!(accepted, targets.len());
    }

    #[test]
    fn is_native_target_rejects_every_compat_alias() {
        // An alias resolves to a native target but is never itself one — the
        // boolean view must not follow resolve().
        for (rival, _native) in alias_pairs() {
            assert!(
                !is_native_target(rival),
                "alias {rival} must not be a native target"
            );
            let target = canonical_for_alias(rival).expect("known alias must resolve");
            assert!(
                is_native_target(target),
                "resolved target {target} must be a native target"
            );
        }
    }

    #[test]
    fn has_alias_prefix_matches_exact_membership_table() {
        // (candidate, expected) — exact, case-sensitive membership in
        // alias_prefixes(). All five real prefixes are true; unknown names,
        // blank input, case variants and full alias keys are all false.
        let cases: [(&str, bool); 16] = [
            ("add", true),
            ("create", true),
            ("recall", true),
            ("retain", true),
            ("search", true),
            ("", false),
            ("   ", false),
            ("forget", false),
            ("mem", false),
            ("kg", false),
            ("ADD", false),
            ("Create", false),
            ("RECALL", false),
            ("ReTaIn", false),
            ("SEARCH", false),
            ("add_memory", false), // a full alias key, not a leading segment
        ];
        for (candidate, expected) in cases {
            assert_eq!(
                has_alias_prefix(candidate),
                expected,
                "has_alias_prefix({candidate:?}) is wrong"
            );
        }
    }

    #[test]
    fn has_alias_prefix_agrees_with_alias_prefixes() {
        let prefixes = alias_prefixes();
        for prefix in &prefixes {
            assert!(
                has_alias_prefix(prefix),
                "declared prefix {prefix} must be accepted"
            );
            assert_eq!(has_alias_prefix(prefix), prefixes.contains(prefix));
        }
        let accepted = prefixes
            .iter()
            .filter(|prefix| has_alias_prefix(prefix))
            .count();
        assert_eq!(accepted, prefixes.len());
        assert_eq!(accepted, 5);
        // Every alias key's leading segment is accepted. A key with no `_` is
        // its own leading segment; a key with `_` is not itself a prefix.
        for key in alias_set() {
            let head = key.split_once('_').map_or(key, |(prefix, _)| prefix);
            assert!(
                has_alias_prefix(head),
                "leading segment {head} of alias {key} must be accepted"
            );
            if key.contains('_') {
                assert!(
                    !has_alias_prefix(key),
                    "full alias key {key} is not a prefix"
                );
            }
        }
    }

    #[test]
    fn alias_prefix_count_pins_the_current_count() {
        // (sorted position, exact leading segment) — one row per distinct
        // prefix, pinned so a silent edit to the derivation fails here.
        let cases: [(usize, &str); 5] = [
            (0, "add"),
            (1, "create"),
            (2, "recall"),
            (3, "retain"),
            (4, "search"),
        ];
        assert_eq!(cases.len(), 5, "the pin table itself drifted");
        assert_eq!(alias_prefix_count(), 5, "prefix count changed silently");
        let prefixes = alias_prefixes();
        for (position, prefix) in cases {
            assert_eq!(
                prefixes[position], prefix,
                "alias_prefixes[{position}] is wrong"
            );
        }
    }

    #[test]
    fn alias_prefix_count_agrees_with_alias_prefixes() {
        let prefixes = alias_prefixes();
        // Derived only from the live prefix vector: no hard-coded number.
        assert_eq!(alias_prefix_count(), prefixes.len());
        // It counts distinct prefixes, so dedup must not change the length.
        let mut distinct = prefixes.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(alias_prefix_count(), distinct.len());
        // One row per prefix, counted by its position in the live vector.
        let counted: Vec<(usize, &str)> = prefixes
            .iter()
            .enumerate()
            .map(|(index, prefix)| (index, *prefix))
            .collect();
        assert_eq!(counted.len(), alias_prefix_count());
        for (index, prefix) in counted {
            assert_eq!(prefixes[index], prefix);
        }
    }

    #[test]
    fn alias_prefix_count_agrees_with_has_alias_prefix() {
        // (candidate, accepted by has_alias_prefix) — exact, case-sensitive
        // membership. Exactly the five real prefixes are accepted; unknown
        // names, blank input, case variants and full alias keys are rejected.
        let cases: [(&str, bool); 11] = [
            ("add", true),
            ("create", true),
            ("recall", true),
            ("retain", true),
            ("search", true),
            ("", false),
            ("   ", false),
            ("forget", false),
            ("mem", false),
            ("ADD", false),
            ("add_memory", false), // a full alias key, not a leading segment
        ];
        for (candidate, expected) in cases {
            assert_eq!(
                has_alias_prefix(candidate),
                expected,
                "has_alias_prefix({candidate:?}) is wrong"
            );
        }
        // The count is exactly the number of live prefixes that
        // has_alias_prefix accepts, and no more.
        let accepted = alias_prefixes()
            .iter()
            .filter(|prefix| has_alias_prefix(prefix))
            .count();
        assert_eq!(alias_prefix_count(), accepted);
        assert_eq!(accepted, 5);
    }

    #[test]
    fn alias_prefix_set_pins_the_exact_list() {
        // (sorted position, exact leading segment) — one row per distinct prefix.
        let cases: [(usize, &str); 5] = [
            (0, "add"),
            (1, "create"),
            (2, "recall"),
            (3, "retain"),
            (4, "search"),
        ];
        let set = alias_prefix_set();
        assert_eq!(set.len(), cases.len(), "list size changed silently");
        for (position, prefix) in cases {
            assert_eq!(
                set[position], prefix,
                "alias_prefix_set[{position}] is wrong"
            );
        }
        // The whole list is pinned too, not just its individual rows.
        let expected: Vec<&str> = cases.iter().map(|(_, prefix)| *prefix).collect();
        assert_eq!(set, expected);
    }

    #[test]
    fn alias_prefix_set_is_a_fresh_vector_each_call() {
        let expected = alias_prefix_set();
        let mut first = alias_prefix_set();
        let second = alias_prefix_set();
        assert_eq!(first, second);
        assert_eq!(first, expected);
        // Two live non-empty vectors cannot share backing storage.
        assert_ne!(first.as_ptr(), second.as_ptr());
        // Mutating one leaves the other and a fresh call untouched.
        first[0] = "mutated";
        assert_ne!(first, second);
        assert_eq!(second, expected);
        assert_eq!(second, alias_prefix_set());
        first.clear();
        assert!(first.is_empty());
        assert_eq!(second.len(), expected.len());
    }

    #[test]
    fn alias_prefix_set_is_pure_composition_of_alias_prefixes() {
        // Built only from the live prefix vector: no second table to drift.
        let source = alias_prefixes();
        assert_eq!(alias_prefix_set(), source);
        assert_eq!(alias_prefix_set().len(), source.len());
        for prefix in &source {
            assert!(
                alias_prefix_set().contains(prefix),
                "prefix {prefix} from alias_prefixes is missing from the set"
            );
        }
        // Sorted ascending with no duplicates, just like its source.
        let mut sorted = alias_prefix_set();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(alias_prefix_set(), sorted);
    }

    #[test]
    fn alias_prefix_index_pins_all_five_prefixes_in_order() {
        // (exact leading segment, position in alias_prefixes()) — one row per
        // distinct prefix, in the live vector's sorted order.
        let cases: [(&str, usize); 5] = [
            ("add", 0),
            ("create", 1),
            ("recall", 2),
            ("retain", 3),
            ("search", 4),
        ];
        let prefixes = alias_prefixes();
        for (prefix, index) in cases {
            assert_eq!(
                alias_prefix_index(prefix),
                Some(index),
                "alias_prefix_index({prefix}) is wrong"
            );
            assert_eq!(
                prefixes[index], prefix,
                "alias_prefixes[{index}] disagrees with alias_prefix_index"
            );
        }
    }

    #[test]
    fn alias_prefix_index_rejects_unknown_blank_and_case_variants() {
        // Every one of these must be None: no invented index, no fuzzy match.
        let cases: [&str; 11] = [
            "",           // blank
            "   ",        // whitespace-only is not a prefix
            "forget",     // unknown leading segment
            "mem",        // native-target leading segment
            "kg",         // unknown leading segment
            "ADD",        // case variant
            "Create",     // case variant
            "RECALL",     // case variant
            "ReTaIn",     // case variant
            "SEARCH",     // case variant
            "add_memory", // a full alias key, not a leading segment
        ];
        for prefix in cases {
            assert_eq!(
                alias_prefix_index(prefix),
                None,
                "alias_prefix_index({prefix:?}) must be None"
            );
        }
    }

    #[test]
    fn alias_prefix_index_agrees_with_alias_prefixes_and_has_alias_prefix() {
        let prefixes = alias_prefixes();
        // Forward walk: prefix -> index -> the same prefix. Reverse walk:
        // index -> prefix -> the same index. Both read the one live vector.
        for (index, prefix) in prefixes.iter().enumerate() {
            assert_eq!(
                alias_prefix_index(prefix),
                Some(index),
                "alias_prefix_index({prefix}) disagrees with alias_prefixes"
            );
            let got = alias_prefix_index(prefix).expect("declared prefix must have an index");
            assert_eq!(
                prefixes[got], *prefix,
                "index for {prefix} does not point back to it"
            );
            assert_eq!(
                has_alias_prefix(prefix),
                alias_prefix_index(prefix).is_some(),
                "has_alias_prefix({prefix}) disagrees with alias_prefix_index"
            );
        }
        // Strings the membership check rejects have no index either.
        for prefix in ["", "ADD", "add_memory"] {
            assert_eq!(alias_prefix_index(prefix), None);
            assert!(!has_alias_prefix(prefix));
        }
        let indexed = prefixes
            .iter()
            .filter(|prefix| has_alias_prefix(prefix))
            .count();
        assert_eq!(indexed, alias_prefix_count());
    }

    #[test]
    fn alias_prefix_label_matches_exact_membership_table() {
        // (candidate, expected label) — "present" for the five real leading
        // segments, "absent" for unknown strings, blank input, case variants
        // and full alias keys. Pure composition of alias_prefix_index.
        let cases: [(&str, &str); 11] = [
            ("add", "present"),
            ("create", "present"),
            ("recall", "present"),
            ("retain", "present"),
            ("search", "present"),
            ("", "absent"),
            ("   ", "absent"),
            ("forget", "absent"),
            ("mem", "absent"),
            ("ADD", "absent"),
            ("add_memory", "absent"), // a full alias key, not a leading segment
        ];
        for (candidate, expected) in cases {
            assert_eq!(
                alias_prefix_label(candidate),
                expected,
                "alias_prefix_label({candidate:?}) is wrong"
            );
        }
    }

    #[test]
    fn alias_prefix_label_rejects_every_case_variant() {
        // Case variants of real prefixes are "absent" — matching is exact.
        let cases: [&str; 5] = ["ADD", "Create", "RECALL", "ReTaIn", "SEARCH"];
        for prefix in cases {
            assert_eq!(
                alias_prefix_label(prefix),
                "absent",
                "alias_prefix_label({prefix:?}) must be absent for a case variant"
            );
        }
    }

    #[test]
    fn alias_prefix_label_agrees_with_index_and_has_alias_prefix() {
        let prefixes = alias_prefixes();
        for prefix in &prefixes {
            assert_eq!(alias_prefix_label(prefix), "present");
            assert_eq!(
                alias_prefix_label(prefix) == "present",
                alias_prefix_index(prefix).is_some(),
                "alias_prefix_label({prefix}) disagrees with alias_prefix_index"
            );
            assert_eq!(
                alias_prefix_label(prefix) == "present",
                has_alias_prefix(prefix),
                "alias_prefix_label({prefix}) disagrees with has_alias_prefix"
            );
        }
        // Only the two literals are ever returned.
        let produced: Vec<&str> = prefixes.iter().map(|p| alias_prefix_label(p)).collect();
        assert!(produced.iter().all(|label| *label == "present"));
        // Every string the index rejects is "absent".
        for prefix in ["", "   ", "forget", "mem", "kg", "ADD", "add_memory"] {
            assert_eq!(alias_prefix_index(prefix), None);
            assert_eq!(alias_prefix_label(prefix), "absent");
        }
    }
}
