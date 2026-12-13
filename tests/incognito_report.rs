//! F103 receipt tests for the incognito zero-trace report.
//!
//! The module is included by source path so these tests grade the same code the
//! CLI will dispatch to once `src/incognito_report.rs` is declared in `lib.rs`.
//! No model, no network, no files — only the probe rows the caller supplies.

#[path = "../src/incognito_report.rs"]
mod incognito_report;

use incognito_report::{SCHEMA, STATUS_CLEAN, STATUS_RESIDUE, render, run};
use serde_json::{Value, json};

fn rows(entries: &[(&str, usize)]) -> Vec<(String, usize)> {
    entries
        .iter()
        .map(|(surface, residue)| ((*surface).to_string(), *residue))
        .collect()
}

/// A run that left nothing behind renders as a clean receipt: every checked
/// surface is still named, and the machine-readable flags all say "no residue".
#[test]
fn zero_residue_renders_clean() {
    let receipt = render(&rows(&[("session", 0), ("vault", 0)]));

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], STATUS_CLEAN);
    assert_eq!(receipt["ok"], true);
    assert_eq!(receipt["failed"], false);
    assert_eq!(receipt["residue_total"], 0);
    assert_eq!(receipt["failing_surfaces"].as_array().unwrap().len(), 0);
    assert_eq!(receipt["surfaces_checked"], 2);

    // The CLI entry point agrees with the renderer for the same probe.
    let args = json!({ "surfaces": [["session", 0], ["vault", 0]] });
    assert_eq!(run(&args).unwrap(), receipt);
}

/// One positive count is enough to fail the run, and the receipt names the
/// surface responsible rather than hiding it behind a boolean.
#[test]
fn nonzero_names_surface() {
    let receipt = render(&rows(&[("session", 0), ("vault", 3), ("telemetry", 0)]));

    assert_eq!(receipt["status"], STATUS_RESIDUE);
    assert_eq!(receipt["ok"], false);
    assert_eq!(receipt["failed"], true);
    assert_eq!(receipt["residue_total"], 3);
    assert_eq!(
        receipt["failing_surfaces"],
        Value::Array(vec![Value::String("vault".to_string())])
    );
    assert!(
        receipt["reason"].as_str().unwrap().contains("vault"),
        "the human reason must name the leaking surface: {}",
        receipt["reason"]
    );
}

/// Every surface the probe inspected appears exactly once, in input order,
/// clean ones included — a filtered list could not show what was checked.
#[test]
fn all_surfaces_listed() {
    let input = rows(&[("session", 0), ("vault", 2), ("session", 1)]);
    let receipt = render(&input);
    let surfaces = receipt["surfaces"].as_array().unwrap();

    assert_eq!(surfaces.len(), input.len());
    for (row, (surface, residue)) in surfaces.iter().zip(input.iter()) {
        assert_eq!(row["surface"], *surface);
        assert_eq!(row["residue"], *residue);
    }
    assert_eq!(receipt["surfaces_checked"], 3);
    assert_eq!(receipt["residue_total"], 3);
}
