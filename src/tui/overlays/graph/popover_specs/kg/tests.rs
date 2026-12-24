use super::*;
use crate::tui::overlays::popover::PopoverOverlay;

fn hit(path: &str, line: i64, call_shaped: bool) -> Value {
    serde_json::json!({
        "path": path, "line": line, "kind": if call_shaped { "call" } else { "reference" },
        "context": "target(1)", "call_shaped": call_shaped
    })
}

#[test]
fn an_explore_is_a_definition_and_three_labelled_lists() {
    let data = serde_json::json!({
        "symbol": "Globe",
        "resolved": true,
        "definition": { "path": "src/globe.rs", "line": 12, "kind": "struct",
                        "snippet": [], "container": "ui" },
        "references": [hit("src/page.rs", 40, false)],
        "callers": [hit("src/app.rs", 7, true)],
        "callees": [],
        "truncated": false
    });
    let spec = PopoverOverlay::for_answer("kg.explore", &data).expect("a window");

    assert_eq!(spec.title, "Explore: Globe");
    // Definition, then only the non-empty lists.
    let headers: Vec<&str> = spec
        .rows
        .iter()
        .filter(|row| row.header)
        .map(|row| row.title.as_str())
        .collect();
    assert_eq!(headers, vec!["definition", "callers (1)", "references (1)"]);

    let tags: Vec<&str> = spec
        .rows
        .iter()
        .filter_map(|row| row.tag.as_deref())
        .collect();
    assert_eq!(tags, vec!["call", "mention"]);
    assert!(
        spec.rows[1].title.contains("ui::"),
        "the definition is qualified by its container: {:?}",
        spec.rows[1]
    );
}

#[test]
fn an_unresolved_symbol_is_a_sentence_not_an_empty_window() {
    let data = serde_json::json!({
        "symbol": "nope", "resolved": false, "definition": null,
        "references": [], "callers": [], "callees": [], "truncated": false
    });
    assert!(PopoverOverlay::for_answer("kg.explore", &data).is_none());
}

#[test]
fn a_tree_row_explores_the_symbol_it_names() {
    let data = serde_json::json!({
        "dir": "src/kg",
        "entries": [{
            "path": "src/kg/mod.rs", "language": "rust",
            "symbols": [
                { "name": "impact", "kind": "fn", "line": 940, "container": null },
                { "name": "ImpactReport", "kind": "struct", "line": 180,
                  "container": Some("kg".to_string()) }
            ]
        }]
    });
    let spec = PopoverOverlay::for_answer("kg.tree", &data).expect("a window");

    assert_eq!(spec.title, "Tree: src/kg");
    assert!(spec.rows[0].header);
    assert_eq!(
        spec.rows[1].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/kg explore impact".into()
        ))
    );
    assert_eq!(spec.note.as_deref(), Some("2 symbols in 1 files"));
}

#[test]
fn a_review_names_its_range_and_counts_the_changed_symbols() {
    let data = serde_json::json!({
        "staged": false,
        "base": "main",
        "changes": [{
            "file": "src/kg/mod.rs", "change_type": "modified",
            "symbols": [{ "name": "impact", "kind": "fn", "line": 940, "references": 7 }],
            "impacted_tests": ["tests/it.rs"]
        }],
        "summary": { "files_changed": 1, "symbols_changed": 1,
                     "references_affected": 7, "test_coverage_delta": -1 }
    });
    let spec = PopoverOverlay::for_answer("kg.review", &data).expect("a window");

    // The range is in the title because the counts only mean something next
    // to the question that produced them.
    assert_eq!(spec.title, "Review: since main");
    let note = spec.note.as_deref().unwrap();
    assert!(
        note.contains("1 file(s) · 1 symbol(s) · 7 ref(s)"),
        "{note}"
    );
    assert!(note.contains("tests -1"), "{note}");
    assert!(note.contains("1 impacted test(s)"), "{note}");
}

#[test]
fn tests_for_says_which_coverage_is_inline() {
    let data = serde_json::json!({
        "symbol": "covered", "resolved": true, "total_coverage": 2,
        "tests": [
            { "path": "tests/it.rs", "line": 1, "test_name": "it_works",
              "coverage_type": "direct" },
            { "path": "src/lib.rs", "line": 10, "test_name": "it_covers",
              "coverage_type": "inline" }
        ]
    });
    let spec = PopoverOverlay::for_answer("kg.tests_for", &data).expect("a window");

    let tags: Vec<&str> = spec
        .rows
        .iter()
        .filter_map(|row| row.tag.as_deref())
        .collect();
    assert_eq!(tags, vec!["direct", "inline"]);
    assert_eq!(spec.note.as_deref(), Some("2 covering test(s) · 1 inline"));
}

#[test]
fn status_without_an_index_stays_text_and_an_indexed_one_lists_languages() {
    let not_indexed = serde_json::json!({ "indexed": false, "languages": [] });
    assert!(PopoverOverlay::for_answer("kg.status", &not_indexed).is_none());

    let indexed = serde_json::json!({
        "indexed": true, "root": "/repo", "path": "/repo/.memnoth/graph.db",
        "files": 3, "symbols": 9, "references": 12, "built_at_ms": 0,
        "stale_files": 2,
        "languages": [{ "language": "rust", "files": 3, "symbols": 9 }]
    });
    let spec = PopoverOverlay::for_answer("kg.status", &indexed).expect("a window");
    assert_eq!(spec.rows[0].title, "rust");
    assert!(spec.note.as_deref().unwrap().contains("2 file(s) changed"));
}

#[test]
fn an_id_this_module_does_not_own_is_not_claimed() {
    // `kg.refs` has a window in `popover.rs`; claiming it here would put two
    // renderers behind one command.
    assert!(spec("kg.refs", &serde_json::json!({ "references": [] })).is_none());
    // A `def` with no declaration has no row to act on, so it stays prose.
    assert!(
        spec(
            "kg.def",
            &serde_json::json!({ "symbol": "x", "resolved": false, "definition": null })
        )
        .is_none()
    );
}

#[test]
fn a_def_is_one_row_with_the_questions_that_follow_it() {
    let data = serde_json::json!({
        "symbol": "open_store",
        "resolved": true,
        "definition": {
            "path": "src/kg/store.rs", "line": 42, "kind": "fn",
            "snippet": ["", "pub fn open_store(path: &Path) -> Result<Store> {"],
            "container": "store"
        }
    });
    let spec = PopoverOverlay::for_answer("kg.def", &data).expect("a window");

    assert_eq!(spec.title, "Definition: open_store");
    assert_eq!(spec.rows.len(), 1);
    let detail = &spec.rows[0].detail;
    assert!(detail.contains("src/kg/store.rs:42"), "{detail}");
    assert!(detail.contains("[fn]"), "{detail}");
    assert!(detail.contains("in store"), "{detail}");
    // The blank first snippet line is skipped: a preview of nothing is not a
    // preview.
    assert!(detail.contains("pub fn open_store"), "{detail}");
    assert_eq!(
        spec.rows[0].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/kg explore open_store".into()
        ))
    );
    // The box is only worth opening because the footer asks the next four
    // questions about the same name.
    for key in ['r', 'c', 'a', 'i'] {
        assert!(
            spec.buttons.iter().any(|button| button.key == key),
            "missing button {key}"
        );
    }
}

#[test]
fn a_callpath_is_numbered_top_down_and_names_a_declarationless_hop_as_a_mention() {
    let data = serde_json::json!({
        "from": "handle", "to": "write_row", "resolved": true, "hops": 2,
        "path": [
            { "symbol": "handle", "kind": "fn", "file": "src/api.rs", "line": 10 },
            { "symbol": "store", "kind": "", "file": "src/store.rs", "line": 0 },
            { "symbol": "write_row", "kind": "fn", "file": "src/store.rs", "line": 88 }
        ]
    });
    let spec = PopoverOverlay::for_answer("kg.callpath", &data).expect("a window");

    assert_eq!(spec.title, "Call path: handle → write_row");
    assert_eq!(spec.rows[0].title, "1. handle");
    assert_eq!(spec.rows[1].title, "2. store");
    assert!(
        spec.rows[1].detail.contains("[mention]"),
        "a hop with no kind is the word `kg refs` uses: {:?}",
        spec.rows[1]
    );
    // A declarationless hop is not tagged: the tag is a kind, and there is
    // none to print.
    assert_eq!(spec.rows[1].tag, None);
    assert_eq!(spec.rows[2].tag.as_deref(), Some("fn"));
    assert_eq!(
        spec.rows[2].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/kg explore write_row".into()
        ))
    );
    assert_eq!(spec.note.as_deref(), Some("2 hop(s)"));
}

#[test]
fn an_outline_groups_by_container_and_indents_children() {
    let data = serde_json::json!({
        "file": "src/kg/mod.rs", "language": "rust",
        "symbols": [
            { "name": "Store", "kind": "struct", "line": 12, "end_line": 40,
              "container": null, "children": [] },
            { "name": "open", "kind": "fn", "line": 60, "end_line": 80,
              "container": "impl Store", "children": [
                { "name": "retry", "kind": "fn", "line": 66, "end_line": 70,
                  "container": "impl Store", "children": [] }
            ] }
        ]
    });
    let spec = PopoverOverlay::for_answer("kg.outline", &data).expect("a window");

    assert_eq!(spec.title, "Outline");
    let headers: Vec<&str> = spec
        .rows
        .iter()
        .filter(|row| row.header)
        .map(|row| row.title.as_str())
        .collect();
    assert_eq!(headers, vec!["src/kg/mod.rs (top level)", "impl Store"]);
    assert_eq!(spec.rows[1].title, "Store");
    assert_eq!(spec.rows[3].title, "open");
    assert_eq!(spec.rows[4].title, "  retry", "a child is indented");
    assert_eq!(
        spec.rows[3].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/kg explore open".into()
        ))
    );
    // Children are counted: the window says three symbols, not two.
    assert_eq!(spec.note.as_deref(), Some("3 symbol(s) · rust"));
}

#[test]
fn a_hotspot_row_opens_its_file_outline_and_shows_the_score_it_was_ranked_by() {
    let data = serde_json::json!({
        "total": 2,
        "hotspots": [
            { "file": "src/kg/mod.rs", "churn": 9, "complexity": 41, "score": 12.5,
              "symbols": ["impact", "review"] },
            { "file": "src/tui/app.rs", "churn": 4, "complexity": 12, "score": 6.25,
              "symbols": [] }
        ]
    });
    let spec = PopoverOverlay::for_answer("kg.hotspots", &data).expect("a window");

    assert_eq!(spec.title, "Hotspots (2)");
    let detail = &spec.rows[0].detail;
    assert!(detail.contains("score 12.50"), "{detail}");
    assert!(detail.contains("churn 9"), "{detail}");
    assert!(detail.contains("2 symbol(s)"), "{detail}");
    assert_eq!(
        spec.rows[0].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/kg outline src/kg/mod.rs".into()
        ))
    );
    assert_eq!(spec.note.as_deref(), Some("2 file(s) ranked"));
}

#[test]
fn an_unused_export_is_tagged_by_the_visibility_that_made_it_look_reachable() {
    let data = serde_json::json!({
        "total": 1,
        "exports": [
            { "name": "helper", "kind": "fn", "file": "src/lib.rs", "line": 12,
              "visibility": "pub" }
        ]
    });
    let spec = PopoverOverlay::for_answer("kg.unused_exports", &data).expect("a window");

    assert_eq!(spec.title, "Unused exports (1)");
    assert_eq!(spec.rows[0].tag.as_deref(), Some("pub"));
    assert!(
        spec.rows[0].detail.contains("src/lib.rs:12"),
        "{:?}",
        spec.rows[0]
    );
    assert_eq!(
        spec.rows[0].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/kg refs helper".into()
        ))
    );
    assert!(spec.note.as_deref().unwrap().contains("1 export(s)"));
}

#[test]
fn a_diff_impact_counts_the_references_instead_of_listing_them() {
    let data = serde_json::json!({
        "staged": true,
        "total_references": 7,
        "changes": [{
            "symbol": "impact", "change_type": "modified",
            "path": "src/kg/mod.rs", "line": 940,
            "references": [
                hit("src/a.rs", 1, true), hit("src/b.rs", 2, true),
                hit("src/c.rs", 3, true), hit("src/d.rs", 4, true),
                hit("src/e.rs", 5, true), hit("src/f.rs", 6, true),
                hit("src/g.rs", 7, true)
            ]
        }]
    });
    let spec = PopoverOverlay::for_answer("kg.diff_impact", &data).expect("a window");

    assert_eq!(spec.title, "Diff impact: staged (1)");
    assert_eq!(spec.rows.len(), 1, "one row per changed symbol");
    assert_eq!(spec.rows[0].tag.as_deref(), Some("modified"));
    assert!(
        spec.rows[0].detail.contains("7 reference(s)"),
        "{:?}",
        spec.rows[0]
    );
    assert_eq!(
        spec.rows[0].action,
        Some(crate::tui::overlays::popover::PopoverAction::Run(
            "/kg impact impact".into()
        ))
    );
    assert_eq!(
        spec.note.as_deref(),
        Some("7 reference(s) behind 1 symbol(s)")
    );
}

#[test]
fn every_new_spec_leaves_an_empty_answer_as_a_sentence() {
    for (command, payload) in [
        (
            "kg.callpath",
            serde_json::json!({ "resolved": false, "path": [] }),
        ),
        (
            "kg.outline",
            serde_json::json!({ "file": "a.rs", "symbols": [] }),
        ),
        (
            "kg.hotspots",
            serde_json::json!({ "hotspots": [], "total": 0 }),
        ),
        (
            "kg.unused_exports",
            serde_json::json!({ "exports": [], "total": 0 }),
        ),
        (
            "kg.diff_impact",
            serde_json::json!({ "staged": false, "changes": [], "total_references": 0 }),
        ),
    ] {
        assert!(
            PopoverOverlay::for_answer(command, &payload).is_none(),
            "{command} opened a window with no rows"
        );
    }
}
