//! F91 — receipt tests for forget verification with no missed surface.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing file is modified.

#[allow(dead_code)]
#[path = "../../src/evidence/forget_proof.rs"]
mod forget_proof;

use forget_proof::{Args, SCHEMA, Value, probe, run};

fn f<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing field {key}"))
}

fn surface_names(receipt: &Value) -> Vec<&str> {
    f(receipt, "surfaces")
        .as_array()
        .expect("surfaces array")
        .iter()
        .map(|row| f(row, "name").as_str().expect("surface name"))
        .collect()
}

fn named(parts: &[(&str, &str)]) -> Vec<String> {
    parts
        .iter()
        .map(|(name, content)| format!("{name}:{content}"))
        .collect()
}

#[test]
fn all_surfaces_clean_verifies_every_named_surface() {
    let surfaces = named(&[
        ("vault", "closed entity row"),
        ("kg", "edge from parent to child"),
        ("current", "an unrelated entity"),
    ]);

    let receipt = probe(&surfaces, "alice");

    assert_eq!(f(&receipt, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&receipt, "forgotten").as_str(), Some("alice"));
    assert_eq!(f(&receipt, "verdict").as_str(), Some("verified"));
    assert_eq!(f(&receipt, "verified").as_bool(), Some(true));
    assert_eq!(f(&receipt, "surfaces_probed").as_u64(), Some(3));
    assert_eq!(f(&receipt, "surfaces_reported").as_u64(), Some(3));

    let rows = f(&receipt, "surfaces").as_array().expect("surface rows");
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert_eq!(f(row, "retains").as_bool(), Some(false));
        assert_eq!(f(row, "matches").as_u64(), Some(0));
    }
    assert_eq!(
        f(&receipt, "retained_in")
            .as_array()
            .map(|items| items.len()),
        Some(0)
    );
    assert_eq!(
        f(&receipt, "omitted").as_array().map(|items| items.len()),
        Some(0)
    );

    let via_run = run(&Args {
        surfaces: surfaces.clone(),
        forgotten: "alice".to_owned(),
    })
    .expect("clean report");
    assert_eq!(via_run, receipt);
}

#[test]
fn one_surface_retaining_the_subject_is_named_in_the_receipt() {
    let surfaces = named(&[
        ("vault", "alice closed row"),
        ("kg", "edge from parent to child"),
        ("search", "index still holds alice"),
    ]);

    let receipt = probe(&surfaces, "alice");

    assert_eq!(f(&receipt, "verdict").as_str(), Some("residue_found"));
    assert_eq!(f(&receipt, "verified").as_bool(), Some(false));

    let retained: Vec<&str> = f(&receipt, "retained_in")
        .as_array()
        .expect("retained_in array")
        .iter()
        .map(|value| value.as_str().expect("retained surface name"))
        .collect();
    assert_eq!(retained, ["vault", "search"]);

    let rows: Vec<(&str, bool, u64)> = f(&receipt, "surfaces")
        .as_array()
        .expect("surface rows")
        .iter()
        .map(|row| {
            (
                f(row, "name").as_str().expect("surface name"),
                f(row, "retains").as_bool().expect("retains flag"),
                f(row, "matches").as_u64().expect("match count"),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [("vault", true, 1), ("kg", false, 0), ("search", true, 1)]
    );
    assert_eq!(
        f(&receipt, "omitted").as_array().map(|items| items.len()),
        Some(0)
    );
}

#[test]
fn no_surface_is_omitted_from_the_receipt() {
    let surfaces = named(&[
        ("tombstone", "sealed"),
        ("by_name", "no alice here"),
        ("entity_at", "an unrelated entity"),
        ("current", "an unrelated entity"),
        ("entity_fts", "no alice here"),
        ("hybrid", "no alice here"),
    ]);

    let receipt = probe(&surfaces, "alice");

    assert_eq!(
        surface_names(&receipt),
        [
            "tombstone",
            "by_name",
            "entity_at",
            "current",
            "entity_fts",
            "hybrid"
        ]
    );
    assert_eq!(f(&receipt, "surfaces_probed").as_u64(), Some(6));
    assert_eq!(f(&receipt, "surfaces_reported").as_u64(), Some(6));
    assert_eq!(
        f(&receipt, "omitted").as_array().map(|items| items.len()),
        Some(0)
    );

    let indices: Vec<u64> = f(&receipt, "surfaces")
        .as_array()
        .expect("surface rows")
        .iter()
        .map(|row| f(row, "index").as_u64().expect("row index"))
        .collect();
    assert_eq!(indices, [0, 1, 2, 3, 4, 5]);

    let mixed = vec!["plain_surface".to_owned(), "named:content".to_owned()];
    let mixed_receipt = probe(&mixed, "alice");
    assert_eq!(surface_names(&mixed_receipt), ["plain_surface", "named"]);
    assert_eq!(f(&mixed_receipt, "surfaces_reported").as_u64(), Some(2));
}
