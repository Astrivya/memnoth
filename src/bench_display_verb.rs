//! Wave-6 F54 — `mn bench display`: certification display for committed benchmark
//! observations.
//!
//! [`crate::bench_display`] and [`crate::bench_stats`] are `std`-only pure
//! cores: they refuse to label a figure without its denominator, interval and
//! provenance, and they never emit an ordinal rank. This module is the thin I/O
//! edge that makes those rules reachable from a real command path. It reads one
//! committed observation JSON from the real file path carried by [`BenchArgs`]
//! and returns a JSON receipt.
//!
//! HONESTY: every receipt is stamped with [`LABEL`]. It carries the real
//! `solved/total` denominator, the interval only when one was recorded
//! (`ci: null` otherwise) and an explicit `official_score: null`. No bare
//! score and no ordinal rank is ever produced. A `derived` figure stays derived
//! whatever the underlying observation claims about itself.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::bench::{BenchArgs, BenchCommand};
use crate::bench_display::{
    Observation, ci_method_label, dataset_label, seed_label, unsolved_count,
};

/// Schema tag for the display receipt.
pub const SCHEMA: &str = "mn-bench-display/1";

/// CLI arguments for a dedicated `mn bench display` subcommand. Defined here
/// so wiring it into `bench.rs` is one enum variant and one dispatch arm.
#[derive(Debug, clap::Args)]
pub struct DisplayArgs {
    /// Committed observation JSON to render (a real file path).
    #[arg(long)]
    pub input: PathBuf,
}

/// The only status label this verb may emit. A derived diagnostic is never an
/// official score, regardless of how the observation describes itself.
pub const LABEL: &str = "derived diagnostic, not official score";

/// Owned, deserializable mirror of [`Observation`].
///
/// `Observation::ci_method` is a `&'static str`, which cannot be borrowed out
/// of a local read buffer, so the on-disk form owns it and the conversion leaks
/// just that one label for the process lifetime. A display verb prints once and
/// exits; no other field needs the same treatment.
#[derive(Debug, Deserialize)]
struct ObservationDoc {
    solved: usize,
    total: usize,
    ci: Option<(f64, f64)>,
    ci_method: String,
    dataset: String,
    scorer: String,
    provenance: String,
    seed: Option<u64>,
    observed_at: String,
    metric: String,
}

impl ObservationDoc {
    fn into_observation(self) -> Observation {
        Observation {
            solved: self.solved,
            total: self.total,
            ci: self.ci,
            ci_method: Box::leak(self.ci_method.into_boxed_str()),
            dataset: self.dataset,
            scorer: self.scorer,
            provenance: self.provenance,
            seed: self.seed,
            observed_at: self.observed_at,
            metric: self.metric,
        }
    }
}

/// The real committed-JSON path already present on `BenchArgs`.
///
/// `bench scoreboard --input <file>` is the path-bearing command today, so the
/// verb needs no new clap variant to compile. Adding a dedicated `bench display
/// --input` variant later only requires one more arm here; every other command
/// carries no file and is refused by [`run`] rather than getting invented data.
fn input_path(args: &BenchArgs) -> Option<&Path> {
    match &args.command {
        BenchCommand::Scoreboard(scoreboard) => Some(scoreboard.input.as_path()),
        _ => None,
    }
}

/// Read and parse a committed observation from a real path.
///
/// Missing or malformed files fail closed with the path named: no figure is
/// invented to fill the gap.
fn load_observation(path: &Path) -> Result<Observation> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("read benchmark observation {}", path.display()))?;
    let doc: ObservationDoc = serde_json::from_str(&raw)
        .with_context(|| format!("parse benchmark observation {}", path.display()))?;
    Ok(doc.into_observation())
}

/// Render a named certification receipt from an observation.
///
/// Pure and deterministic: only the observation's own fields are read. The
/// summary names the benchmark and carries the real `solved/total`
/// denominator; the interval appears only when one was recorded. The status is
/// always [`LABEL`], `score_kind` is always `derived`, and `official_score` is
/// always null, so no caller can turn this into an official-score claim.
pub fn render_receipt(name: &str, observation: &Observation) -> Value {
    let denominator = format!("{}/{}", observation.solved, observation.total);
    let summary = format!(
        "mn benchmark {name} {denominator} solved unsolved={} seed={} ({}) — {LABEL}",
        unsolved_count(observation),
        seed_label(observation),
        ci_method_label(observation),
    );
    let ci = observation.ci.map(|(lower, upper)| {
        json!({
            "lower": lower,
            "upper": upper,
            "method": ci_method_label(observation),
        })
    });
    json!({
        "schema": SCHEMA,
        "command": "bench.display",
        "name": name,
        "dataset": dataset_label(observation),
        "scorer": observation.scorer,
        "observed_at": observation.observed_at,
        "metric": observation.metric,
        "provenance": observation.provenance,
        "summary": summary,
        "denominator": denominator,
        "unsolved": unsolved_count(observation),
        "seed": seed_label(observation),
        "ci": ci,
        "label": LABEL,
        "score_kind": "derived",
        "official_score": Value::Null,
    })
}

/// Render a receipt from an explicit real path.
///
/// This is what a dedicated `BenchCommand::Display(d)` dispatch arm calls.
/// [`run`] is the `&BenchArgs`-shaped entry point used when the path comes from
/// a variant that already exists.
pub fn run_with_path(path: &Path) -> Result<Value> {
    let observation = load_observation(path)?;
    let name = dataset_label(&observation);
    let mut receipt = render_receipt(&name, &observation);
    receipt["source"] = json!(path.to_string_lossy());
    Ok(receipt)
}

/// Run the display verb.
///
/// Returns a receipt only when `args` names a real committed-JSON path; a
/// command with no input file fails closed instead of rendering a figure that
/// was never measured.
pub fn run(args: &BenchArgs) -> Result<Value> {
    let path = input_path(args)
        .ok_or_else(|| anyhow!("bench display: this command carries no committed input path"))?;
    run_with_path(path)
}
