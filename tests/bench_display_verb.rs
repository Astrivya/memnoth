//! Receipt tests for `mn bench display` (F54).
//!
//! The verb is pulled in by path with a minimal `bench` shim so it compiles and
//! runs standalone — no CLI integration required. Each test writes a real
//! observation JSON to a temp path, calls `bench_display_verb::run`, and checks
//! the receipt it returns. No model, no network, no benchmark is executed.

#[path = "../src/bench/bench_display.rs"]
pub mod bench_display;

/// Minimal stand-in for `crate::bench` so the verb compiles before it is wired
/// into a clap subcommand. `Scoreboard` is the path-bearing variant `run` uses.
pub mod bench {
    use std::path::PathBuf;

    #[derive(Debug)]
    pub struct BenchArgs {
        pub command: BenchCommand,
    }

    #[allow(dead_code)]
    #[derive(Debug)]
    pub enum BenchCommand {
        Scoreboard(ScoreboardArgs),
        Other,
    }

    #[derive(Debug)]
    pub struct ScoreboardArgs {
        pub input: PathBuf,
        pub regenerate: bool,
    }
}

#[path = "../src/bench/bench_display_verb.rs"]
pub mod bench_display_verb;

use serde_json::{Value, json};

use bench::BenchCommand;
use bench_display_verb::{LABEL, SCHEMA, run};

/// A complete observation in the on-disk JSON shape the verb reads.
fn observation_json(name: &str, solved: u64, total: u64, ci: Option<(f64, f64)>) -> String {
    let ci = match ci {
        Some((lower, upper)) => format!("[{lower}, {upper}]"),
        None => "null".to_owned(),
    };
    format!(
        r#"{{"solved":{solved},"total":{total},"ci":{ci},"ci_method":"bootstrap percentile, 95%","dataset":"{name}","scorer":"judge-v3","provenance":"self-measured on local harness","seed":0,"observed_at":"2026-12-14","metric":"strict exact match"}}"#
    )
}

/// Write the JSON to a real path, call the verb, and return its receipt.
fn receipt_for(body: &str) -> Value {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("observation.json");
    std::fs::write(&path, body).expect("write observation");
    let args = crate::bench::BenchArgs {
        command: BenchCommand::Scoreboard(bench::ScoreboardArgs {
            input: path,
            regenerate: false,
        }),
    };
    run(&args).expect("bench display run")
}

#[test]
fn summary_has_denominator() {
    let receipt = receipt_for(&observation_json(
        "LongMemEval-S v1.2 (500q)",
        47,
        500,
        Some((7.1, 12.1)),
    ));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["denominator"], json!("47/500"));
    let summary = receipt["summary"].as_str().expect("summary is text");
    assert!(
        summary.contains("47/500"),
        "summary must carry the denominator: {summary}"
    );
    assert!(
        summary.contains("LongMemEval-S v1.2 (500q)"),
        "summary must name the benchmark: {summary}"
    );
    // CI where available: the interval and its named method are on the receipt.
    let ci = receipt["ci"].as_object().expect("CI was recorded");
    assert_eq!(ci["lower"], json!(7.1));
    assert_eq!(ci["upper"], json!(12.1));
    assert_eq!(ci["method"], json!("bootstrap percentile, 95%"));
}

#[test]
fn derived_only_label() {
    let receipt = receipt_for(&observation_json("suite v1 (10q)", 7, 10, Some((0.4, 0.9))));
    assert_eq!(receipt["name"], json!("suite v1 (10q)"));
    assert_eq!(receipt["label"], json!(LABEL));
    assert!(
        receipt["label"]
            .as_str()
            .expect("label is text")
            .contains("derived diagnostic")
    );
    assert_eq!(receipt["score_kind"], json!("derived"));
    // No competing status, rank or ordinal label is emitted.
    assert!(receipt.get("status").is_none(), "{receipt}");
    assert!(receipt.get("official").is_none(), "{receipt}");
    assert!(receipt.get("rank").is_none(), "{receipt}");
}

#[test]
fn no_official_score() {
    // No interval was recorded for this run, so none is fabricated.
    let receipt = receipt_for(&observation_json("suite v1 (10q)", 10, 10, None));
    assert!(receipt["ci"].is_null(), "no CI was recorded: {receipt}");
    assert!(
        receipt["official_score"].is_null(),
        "no official score may be asserted: {receipt}"
    );
    assert!(
        receipt.get("score").is_none(),
        "no bare score field: {receipt}"
    );
    let summary = receipt["summary"].as_str().expect("summary is text");
    assert!(!summary.contains("#1"), "{summary}");
    assert!(!summary.contains("best-in-class"), "{summary}");
    assert!(
        !summary.contains("100%"),
        "a clean run is not 100%: {summary}"
    );
    assert_eq!(receipt["denominator"], json!("10/10"));
}
