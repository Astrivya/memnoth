//! P0-15 — planted-corruption receipt tests through the real CLI dispatch path.
//!
//! Honesty label: this is a planted-corruption fixture for **placeholder edges
//! only**. It proves the production receipt names one fabricated placeholder
//! edge and refuses to answer from that graph; it is NOT a proof that all
//! corruption is detected.
//!
//! The fixture core is reused, not re-spelled: the edge is planted by the
//! core's `plant` (or by the CLI's `plant` flag, which calls that same core),
//! and every assertion names it with the core's own constants. What this suite
//! adds over the core-only tests is the real `mn corruption-fixture` path —
//! JSON envelope, printed receipt and gate exit code — where a corrupt graph
//! must be named and refused rather than silently accepted as valid.

use std::process::Command;

use memnoth::corruption_fixture::{
    Edge, PLACEHOLDER_KIND, PLANTED_FROM, PLANTED_TO, SCHEMA, answers_clean, detect, plant,
};
use serde_json::{Value, json};

fn real_edges() -> Vec<Edge> {
    vec![
        Edge::new("parser", "ast", "contains"),
        Edge::new("ast", "indexer", "feeds"),
    ]
}

/// Drive the real `mn corruption-fixture` verb and return its output.
///
/// `plant_edge` is the fixture's production `plant` flag: `run` plants the
/// fabricated edge itself before detection. `--json` makes the receipt a
/// parseable envelope, as in the other CLI gate suites.
fn run_cli(edges: &[Edge], plant_edge: bool) -> std::process::Output {
    let dir = tempfile::tempdir().expect("temp home");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("create home");
    let rows: Vec<Value> = edges
        .iter()
        .map(|edge| json!({ "from": edge.from, "to": edge.to, "kind": edge.kind }))
        .collect();
    let input = json!({ "edges": rows, "plant": plant_edge }).to_string();
    Command::new(env!("CARGO_BIN_EXE_memnoth"))
        .args(["corruption-fixture", &input, "--json"])
        .env("MEMNOTH_HOME", &home)
        .env_remove("MEMNOTH_VAULT")
        .output()
        .expect("run memnoth corruption-fixture")
}

fn receipt(output: &std::process::Output) -> Value {
    let envelope: Value = serde_json::from_slice(&output.stdout).expect("JSON envelope");
    assert_eq!(envelope["command"], "corruption-fixture");
    envelope["data"].clone()
}

/// The CLI plants the placeholder edge through the production core, names it
/// in the receipt by its endpoints and kind, and fails the gate: a planted
/// graph is never silently accepted as valid.
#[test]
fn planted_placeholder_edge_is_named_and_refused_by_cli_gate() {
    let out = run_cli(&real_edges(), true);
    assert_ne!(
        out.status.code(),
        Some(0),
        "a planted graph must fail the gate, not be accepted as valid: {}",
        String::from_utf8_lossy(&out.stdout)
    );

    let data = receipt(&out);
    assert_eq!(data["schema"], json!(SCHEMA));
    assert_eq!(data["planted"], json!(true));
    assert_eq!(data["edge_count"], json!(3));
    assert_eq!(data["detected_count"], json!(1));
    assert_eq!(data["answers_clean"], json!(false));

    // The corrupt edge is NAMED, with the core's own spelling — no hand-typed
    // endpoint or kind literal that could drift from the planter.
    let detected = data["detected"].as_array().expect("detected array");
    assert_eq!(detected.len(), 1);
    assert_eq!(detected[0]["from"], json!(PLANTED_FROM));
    assert_eq!(detected[0]["to"], json!(PLANTED_TO));
    assert_eq!(detected[0]["kind"], json!(PLACEHOLDER_KIND));
    let reason = data["reason"].as_str().expect("reason");
    assert!(
        reason.contains("must not be answered from"),
        "the receipt must refuse the graph: {reason}"
    );

    // Only the fabricated row is named as corruption; the real edges are not.
    let rendered = serde_json::to_string(&data).expect("render receipt");
    assert!(
        !rendered.contains("parser"),
        "a real edge was named as corruption: {rendered}"
    );
}

/// Feeding the core's own planted edge set through the CLI names the same row.
/// The core is reused (`plant`/`detect`/`answers_clean`), so this proves the
/// receipt and the core agree rather than testing a second placeholder
/// spelling.
#[test]
fn core_planted_edge_is_the_one_the_cli_names() {
    let clean = real_edges();
    assert!(answers_clean(&clean));
    let corrupted = plant(&clean);
    assert_eq!(clean.len(), 2, "plant must not mutate its input");
    assert_eq!(
        detect(&corrupted),
        vec![Edge {
            from: PLANTED_FROM.to_string(),
            to: PLANTED_TO.to_string(),
            kind: PLACEHOLDER_KIND.to_string(),
        }]
    );
    assert!(!answers_clean(&corrupted));

    let out = run_cli(&corrupted, false);
    assert_ne!(
        out.status.code(),
        Some(0),
        "a core-planted graph must fail the gate: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let data = receipt(&out);
    assert_eq!(data["detected_count"], json!(1));
    assert_eq!(data["detected"][0]["from"], json!(PLANTED_FROM));
    assert_eq!(data["detected"][0]["to"], json!(PLANTED_TO));
    assert_eq!(data["detected"][0]["kind"], json!(PLACEHOLDER_KIND));
    assert_eq!(data["answers_clean"], json!(false));
}

/// The clean case stays clean through the same real path: no edge is named,
/// the graph is reported answerable, and the gate exits zero.
#[test]
fn clean_graph_stays_clean_through_cli_gate() {
    let out = run_cli(&real_edges(), false);
    assert!(
        out.status.success(),
        "a clean graph must pass the gate: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let data = receipt(&out);
    assert_eq!(data["schema"], json!(SCHEMA));
    assert_eq!(data["planted"], json!(false));
    assert_eq!(data["edge_count"], json!(2));
    assert_eq!(data["detected_count"], json!(0));
    assert_eq!(data["detected"], json!([]));
    assert_eq!(data["answers_clean"], json!(true));
    let reason = data["reason"].as_str().expect("reason");
    assert!(
        reason.contains("may be answered from"),
        "a clean graph must be reported answerable: {reason}"
    );
}
