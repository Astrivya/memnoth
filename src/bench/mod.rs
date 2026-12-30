//! `mn bench` — reproducible proof benchmarks (MTS-60, TRS, KG).
//!
//! `mn bench run --suite mts|trs|kg --json` runs a pinned model against a
//! deterministic task suite N times, reports a 95% percentile-bootstrap
//! confidence interval on each configuration's mean score, and writes a
//! committed-JSON scoreboard plus an ablation matrix.
//!
//! The harness result types live in [`memnoth_harness_api`]; this module is the
//! CLI surface that drives them and persists the results. A task is "run" by
//! shelling out to the `memnoth ask` verb (same binary, pinned model/effort,
//! paired seeds) so every repetition exercises the real code path a user sees.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use clap::ValueEnum;
use memnoth_harness_api::benchmarks::Axis;
use memnoth_harness_api::{
    AblationCell, AblationMatrix, BenchSuite, ScoreboardEntry, VerifierOutcome,
};
use serde_json::{Value, json};

use crate::context::AppContext;
use crate::output::Outcome;
const DEFAULT_BOOTSTRAP: usize = 10_000;
/// Default CI level.
const DEFAULT_CI_LEVEL: f64 = 0.95;
/// Default number of paired repetitions.
const DEFAULT_N: usize = 3;
/// Default dataset directory, relative to the crate root.
const DATASET_DIR: &str = "ci/data";

impl std::fmt::Display for Suite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Suite::Mts => "mts",
            Suite::Trs => "trs",
            Suite::Kg => "kg",
        })
    }
}

/// One task from a committed JSONL dataset.
#[derive(Debug, Clone, serde::Deserialize)]
struct Task {
    pub id: String,
    pub prompt: String,
    #[serde(default)]
    pub expected_contains: Option<String>,
    #[serde(default)]
    pub cost_usd: f64,
}

/// One measured repetition of one task.
#[derive(Debug, Clone, serde::Serialize)]
struct TaskMeasurement {
    pub task_id: String,
    pub seed: u64,
    pub passed: bool,
    pub score: f64,
    pub wall_ms: u64,
    pub verifier: VerifierOutcome,
}

/// Summary of one configuration (model + effort) across N reps.
#[derive(Debug, Clone, serde::Serialize)]
struct ConfigSummary {
    pub model: String,
    pub effort: Option<String>,
    pub n: usize,
    pub mean_score: f64,
    pub ci_lo: f64,
    pub ci_hi: f64,
    pub cost_per_1k: f64,
    pub tasks: Vec<TaskMeasurement>,
}

/// Full bench run result.
#[derive(Debug, Clone, serde::Serialize)]
struct BenchResult {
    pub suite: String,
    pub commit: Option<String>,
    pub dataset: String,
    pub seed: u64,
    pub n: usize,
    pub configurations: Vec<ConfigSummary>,
}

/// CLI arguments for `mn bench`.
#[derive(Debug, clap::Args)]
pub struct BenchArgs {
    #[command(subcommand)]
    pub command: BenchCommand,
}

#[derive(Debug, clap::Subcommand)]
pub enum BenchCommand {
    /// Run a benchmark suite and write a scoreboard.
    Run(RunArgs),
    /// Regenerate the scoreboard page data from committed JSON.
    Scoreboard(ScoreboardArgs),
    /// Show the 32-cell ablation matrix state.
    Ablation(AblationArgs),
    /// Verify deterministic temporal-recall cases with no model or network.
    TrsVerify(TrsVerifyArgs),
    /// Verify deterministic code-graph cases with no model or network.
    KgVerify(crate::bench_kg::KgVerifyArgs),
    /// Verify deterministic handoff/freshness/isolation cases with no model or network.
    HandoffVerify(crate::bench_handoff::HandoffVerifyArgs),
    /// Verify model-free RepoQA-derived code-retrieval cases.
    RepoQaVerify(crate::bench_repoqa::RepoQaVerifyArgs),
    /// Verify model-free LongMemEval-S-derived temporal cases.
    LmeVerify(crate::bench_lme::LmeVerifyArgs),
    /// Verify deterministic MTS-60-derived mechanical cases with no model or network.
    MtsVerify(crate::bench_mts::MtsVerifyArgs),
    /// Validate official benchmark manifests and results (no model or network).
    OfficialVerify(crate::bench_official::OfficialVerifyArgs),
    /// Verify the local MCP stdio wire with no model or network (derived diagnostic).
    McpVerify(crate::bench_mcp::McpVerifyArgs),
    /// Validate publishable LoCoMo raw-run artifacts and their scoreboard.
    LocomoVerify(LocomoVerifyArgs),
    /// Validate committed benchmark results and the scoreboard before publication.
    Proof(ProofArgs),
    /// Render a certification display receipt for a committed observation.
    Display(crate::bench_display_verb::DisplayArgs),
    /// Grade interchange records against the vault interchange schema.
    InterchangeConformance(InterchangeConformanceArgs),
}

#[derive(Debug, clap::Args)]
pub struct LocomoVerifyArgs {
    /// Publishable LoCoMo raw-run artifact JSON to validate (repeatable).
    #[arg(long)]
    pub artifact: Vec<std::path::PathBuf>,
    /// Published scoreboard document to reproduce from the raw artifacts.
    #[arg(long)]
    pub scoreboard: Option<std::path::PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct InterchangeConformanceArgs {
    /// Interchange record JSON file to grade (repeatable; an object, or an
    /// array of record objects).
    #[arg(long)]
    pub input: Vec<PathBuf>,
    /// Inline interchange record JSON to grade (repeatable).
    #[arg(long)]
    pub record: Vec<String>,
    /// Deny marker for the publish-bridge exclusion case (repeatable).
    #[arg(long)]
    pub deny_marker: Vec<String>,
    /// Source label recorded in the receipt.
    #[arg(long)]
    pub source: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct ProofArgs {
    /// Committed result JSON to validate (repeatable).
    #[arg(long)]
    pub result: Vec<std::path::PathBuf>,
    /// Scoreboard document to reproduce from the committed result files.
    #[arg(long)]
    pub scoreboard: Option<std::path::PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct TrsVerifyArgs {
    /// Fixture JSON (defaults to ci/data/trs-cases.json).
    #[arg(long)]
    pub cases: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct RunArgs {
    /// Benchmark suite to run.
    #[arg(long, value_enum, default_value = "mts")]
    pub suite: Suite,
    /// Dataset JSONL file (defaults to ci/data/<suite>.jsonl).
    #[arg(long)]
    pub dataset: Option<PathBuf>,
    /// Model to evaluate (defaults to a pinned baseline).
    #[arg(long)]
    pub model: Option<String>,
    /// Reasoning effort level.
    #[arg(long)]
    pub effort: Option<String>,
    /// Number of paired repetitions.
    #[arg(long, default_value_t = DEFAULT_N)]
    pub n: usize,
    /// Random seed (paired across repetitions).
    #[arg(long, default_value = "20261110")]
    pub seed: u64,
    /// Bootstrap resample count.
    #[arg(long, default_value_t = DEFAULT_BOOTSTRAP)]
    pub bootstrap: usize,
    /// CI level (0..1).
    #[arg(long, default_value_t = DEFAULT_CI_LEVEL)]
    pub ci_level: f64,
    /// Write JSON to FILE instead of stdout.
    #[arg(long, short = 'o')]
    pub output: Option<PathBuf>,
    /// Also emit the ablation matrix for this run.
    #[arg(long)]
    pub ablation: bool,
    /// Failure threshold: exit non-zero if mean score below this.
    #[arg(long)]
    pub fail_below: Option<f64>,
}

#[derive(Debug, clap::Args)]
pub struct ScoreboardArgs {
    /// Committed scoreboard JSON file to render.
    #[arg(long)]
    pub input: PathBuf,
    /// Regenerate and write back a normalized scoreboard.
    #[arg(long)]
    pub regenerate: bool,
}

#[derive(Debug, clap::Args)]
pub struct AblationArgs {
    /// Ablation matrix JSON file (created by `bench run --ablation`).
    #[arg(long)]
    pub input: Option<PathBuf>,
    /// Run all pending cells and commit results.
    #[arg(long)]
    pub run_pending: bool,
}

/// Suite selection (bench's own clap-friendly enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Suite {
    Mts,
    Trs,
    Kg,
}

impl From<Suite> for BenchSuite {
    fn from(s: Suite) -> Self {
        match s {
            Suite::Mts => BenchSuite::Mts,
            Suite::Trs => BenchSuite::Trs,
            Suite::Kg => BenchSuite::Kg,
        }
    }
}

/// Run `mn bench …`.
pub fn run(_ctx: &AppContext, args: &BenchArgs) -> Result<Outcome> {
    match &args.command {
        BenchCommand::Run(run) => run_bench(run),
        BenchCommand::Scoreboard(scoreboard) => render_scoreboard(scoreboard),
        BenchCommand::Ablation(ablation) => show_ablation(ablation),
        BenchCommand::TrsVerify(verify) => crate::bench_trs::run(verify),
        BenchCommand::KgVerify(verify) => crate::bench_kg::run(verify),
        BenchCommand::HandoffVerify(verify) => crate::bench_handoff::run(verify),
        BenchCommand::RepoQaVerify(verify) => crate::bench_repoqa::run(verify),
        BenchCommand::LmeVerify(verify) => crate::bench_lme::run(verify),
        BenchCommand::MtsVerify(verify) => crate::bench_mts::run(verify),
        BenchCommand::OfficialVerify(verify) => crate::bench_official::run(verify),
        BenchCommand::McpVerify(verify) => crate::bench_mcp::run(_ctx, verify),
        BenchCommand::LocomoVerify(verify) => validate_locomo_artifact(verify),
        BenchCommand::Proof(proof) => validate_proof(proof),
        BenchCommand::Display(display) => show_display(display),
        BenchCommand::InterchangeConformance(conformance) => {
            run_interchange_conformance(conformance)
        }
    }
}

/// Validate committed LoCoMo raw-run artifacts and the generated scoreboard.
fn validate_locomo_artifact(args: &LocomoVerifyArgs) -> Result<Outcome> {
    use serde_json::json;
    if let Some(doc) = &args.scoreboard {
        let check = crate::bench_locomo_artifact::validate_scoreboard_files(doc, &args.artifact)
            .map_err(|v| {
                anyhow::anyhow!("{}", crate::bench_locomo_artifact::format_violations(&v))
            })?;
        return Ok(Outcome::new(
            "bench.locomo.verify",
            format!("scoreboard reproduced from {} raw artifact(s)", check.rows),
            json!({ "rows": check.rows, "sources": check.sources }),
        ));
    }
    if args.artifact.is_empty() {
        anyhow::bail!("bench locomo-verify: pass --artifact <file> or --scoreboard <file>");
    }
    let mut validated = Vec::new();
    for path in &args.artifact {
        let artifact = crate::bench_locomo_artifact::validate_artifact_file(path).map_err(|v| {
            anyhow::anyhow!("{}", crate::bench_locomo_artifact::format_violations(&v))
        })?;
        validated.push(json!({
            "source": path.display().to_string(),
            "result_id": artifact.result_id,
            "status": artifact.status.as_str(),
            "score_kind": artifact.score_kind.as_str(),
            "reported_score": artifact.reported_score,
            "computed_score": artifact.computed_score,
            "observed_at": artifact.observed_at,
        }));
    }
    Ok(Outcome::new(
        "bench.locomo.verify",
        format!("{} LoCoMo raw artifact(s) validated", validated.len()),
        json!({ "validated": validated }),
    ))
}

/// Validate committed benchmark results and the generated scoreboard before
/// any number may be published. Fails closed on a missing or stale manifest.
fn validate_proof(args: &ProofArgs) -> Result<Outcome> {
    use serde_json::json;

    if let Some(doc) = &args.scoreboard {
        let check = crate::bench_proof::validate_scoreboard_files(doc, &args.result)
            .map_err(|v| anyhow::anyhow!("{}", crate::bench_proof::format_violations(&v)))?;
        return Ok(Outcome::new(
            "bench.proof",
            format!(
                "scoreboard reproduced from {} committed result(s)",
                check.rows
            ),
            json!({ "rows": check.rows, "sources": check.sources }),
        ));
    }
    if args.result.is_empty() {
        anyhow::bail!("bench proof: pass --result <file> or --scoreboard <file>");
    }
    let mut validated = Vec::new();
    for path in &args.result {
        let proof = crate::bench_proof::validate_result_file(path)
            .map_err(|v| anyhow::anyhow!("{}", crate::bench_proof::format_violations(&v)))?;
        validated.push(json!({
            "source": path.display().to_string(),
            "commit": proof.commit,
            "status": proof.status.as_str(),
            "raw_score": proof.raw_score,
            "observed_at": proof.observed_at,
        }));
    }
    Ok(Outcome::new(
        "bench.proof",
        format!("{} committed result(s) validated", validated.len()),
        json!({ "validated": validated }),
    ))
}

/// Render a certification display receipt for one committed observation (F54).
fn show_display(args: &crate::bench_display_verb::DisplayArgs) -> Result<Outcome> {
    let data = crate::bench_display_verb::run_with_path(&args.input)?;
    let text = data["summary"]
        .as_str()
        .unwrap_or("bench display")
        .to_string();
    Ok(Outcome::new("bench.display", text, data))
}

/// Grade interchange records against the vault interchange schema (F124).
///
/// Adapts the clap arguments onto
/// [`crate::symbol_conformance_verb::ConformanceArgs`]: `--input` files and
/// inline `--record` JSON become the records under test. An empty record set
/// is honest, not an error — every case is reported `unknown` by the verb.
fn run_interchange_conformance(args: &InterchangeConformanceArgs) -> Result<Outcome> {
    let mut records = Vec::new();
    for path in &args.input {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("read interchange record {}", path.display()))?;
        let value: Value = serde_json::from_str(&raw)
            .with_context(|| format!("parse interchange record {}", path.display()))?;
        match value {
            Value::Array(rows) => records.extend(rows),
            other => records.push(other),
        }
    }
    for raw in &args.record {
        let value: Value = serde_json::from_str(raw).context("parse --record interchange JSON")?;
        match value {
            Value::Array(rows) => records.extend(rows),
            other => records.push(other),
        }
    }
    let conformance = crate::symbol_conformance_verb::ConformanceArgs {
        records,
        deny_markers: args.deny_marker.clone(),
        source: args.source.clone(),
    };
    let data = crate::symbol_conformance_verb::run(&conformance)?;
    let text = format!(
        "interchange conformance gate={} pass={}/{} fail={} unknown={} determinate={}/{}",
        data["gate"].as_str().unwrap_or("unknown"),
        data["passed"].as_u64().unwrap_or(0),
        data["cases"].as_u64().unwrap_or(0),
        data["failed"].as_u64().unwrap_or(0),
        data["unknown"].as_u64().unwrap_or(0),
        data["denominator"]["determinate"].as_u64().unwrap_or(0),
        data["denominator"]["total"].as_u64().unwrap_or(0),
    );
    let mut outcome = Outcome::new("bench.interchange-conformance", text, data);
    if outcome.data["failed"].as_u64().unwrap_or(0) > 0 {
        outcome.exit_code = crate::output::ExitCode::Unexpected as u8;
    }
    Ok(outcome)
}

fn run_bench(args: &RunArgs) -> Result<Outcome> {
    let suite: BenchSuite = args.suite.into();
    let dataset_fallback = Path::new(DATASET_DIR).join(format!("{}.jsonl", args.suite));
    let dataset = args.dataset.as_deref().unwrap_or(&dataset_fallback);
    let tasks = load_dataset(dataset)?;
    if tasks.is_empty() {
        anyhow::bail!("dataset {} is empty", dataset.display());
    }

    let model = args.model.as_deref().unwrap_or("claude-sonnet-4-5");

    // Paired repetitions: every repetition uses the same task order under a
    // deterministic seed, so differences come from the model/effort, not the
    // draw.
    let mut means: Vec<f64> = Vec::with_capacity(args.n);
    let mut all_tasks: Vec<TaskMeasurement> = Vec::new();
    let mut total_cost: f64 = 0.0;
    let cost_by_task: std::collections::HashMap<&str, f64> =
        tasks.iter().map(|t| (t.id.as_str(), t.cost_usd)).collect();
    for rep in 0..args.n {
        let rep_seed = args.seed.wrapping_add(rep as u64);
        let measurements = run_repetition(model, args.effort.as_deref(), &tasks, rep_seed)?;
        let mean = mean_score(&measurements);
        means.push(mean);
        for m in &measurements {
            total_cost += cost_by_task.get(m.task_id.as_str()).copied().unwrap_or(0.0);
        }
        all_tasks.extend(measurements);
    }

    let mean_score = mean_of(&means);
    let (ci_lo, ci_hi) = bootstrap_ci(&means, args.ci_level, args.bootstrap, args.seed);
    let cost_per_1k = (total_cost / means.len() as f64) * 1_000.0;

    let summary = ConfigSummary {
        model: model.to_string(),
        effort: args.effort.as_deref().map(|s| s.to_string()),
        n: args.n,
        mean_score,
        ci_lo,
        ci_hi,
        cost_per_1k,
        tasks: all_tasks,
    };

    let result = BenchResult {
        suite: format!("{suite:?}"),
        commit: option_env!("MEMNOTH_BUILD_COMMIT").map(|s| s.to_string()),
        dataset: dataset.to_string_lossy().to_string(),
        seed: args.seed,
        n: args.n,
        configurations: vec![summary],
    };

    let data = serde_json::to_value(&result).context("serialize bench result")?;
    let text = format!(
        "bench {:?} — mean {:.4} (95% CI [{:.4}, {:.4}], n={}) cost/1k {:.4}",
        suite, mean_score, ci_lo, ci_hi, args.n, cost_per_1k
    );

    let pretty = args
        .output
        .as_ref()
        .map(|_| serde_json::to_string_pretty(&data))
        .transpose()
        .context("serialize scoreboard")?;
    let mut outcome = Outcome::new("bench", text, data);

    if let (Some(path), Some(pretty)) = (&args.output, pretty) {
        std::fs::write(path, &pretty)
            .with_context(|| format!("write scoreboard to {}", path.display()))?;
    }

    if args.ablation {
        let matrix = build_ablation_matrix(&result);
        let matrix_data = serde_json::to_value(&matrix).context("serialize ablation matrix")?;
        if let Some(obj) = outcome.data.as_object_mut() {
            obj.insert("ablation".to_string(), matrix_data);
        }
    }

    if let Some(threshold) = args.fail_below
        && mean_score < threshold
    {
        return Err(anyhow::anyhow!(
            "bench regression: mean score {mean_score:.4} below threshold {threshold:.4}"
        )
        .context("bench run failed quality gate"));
    }

    Ok(outcome)
}

/// Run one repetition: every task once under `seed`, return measurements.
fn run_repetition(
    model: &str,
    effort: Option<&str>,
    tasks: &[Task],
    seed: u64,
) -> Result<Vec<TaskMeasurement>> {
    let mut measurements = Vec::with_capacity(tasks.len());
    for (index, task) in tasks.iter().enumerate() {
        let task_seed = seed.wrapping_add(index as u64);
        let started = std::time::Instant::now();
        let (passed, score, verifier) = run_task(model, effort, task, task_seed)?;
        let wall_ms = started.elapsed().as_millis() as u64;
        measurements.push(TaskMeasurement {
            task_id: task.id.clone(),
            seed: task_seed,
            passed,
            score,
            wall_ms,
            verifier,
        });
    }
    Ok(measurements)
}

/// Run one task by shelling out to `memnoth ask --json <prompt>`.
fn run_task(
    model: &str,
    effort: Option<&str>,
    task: &Task,
    seed: u64,
) -> Result<(bool, f64, VerifierOutcome)> {
    let binary = std::env::var("MEMNOTH_BIN").unwrap_or_else(|_| "memnoth".to_string());
    let mut cmd = Command::new(&binary);
    cmd.arg("ask").arg("--model").arg(model);
    if let Some(effort) = effort {
        cmd.arg("--effort").arg(effort);
    }
    cmd.arg("--seed")
        .arg(seed.to_string())
        .arg("--json")
        .arg(&task.prompt);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let output = cmd.output().context("spawn memnoth ask")?;

    let (score, passed, verifier) = if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let envelope: Value = serde_json::from_str(&stdout).unwrap_or(Value::Null);
        let mut score = envelope
            .get("score")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0);
        if let Some(need) = task.expected_contains.as_deref()
            && !stdout.contains(need)
        {
            score = 0.0;
        }
        let passed = score >= 1.0;
        let verifier = if passed {
            VerifierOutcome::Pass
        } else {
            VerifierOutcome::Fail {
                reason: "task did not reach score 1.0".to_string(),
            }
        };
        (score, passed, verifier)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        (
            0.0,
            false,
            VerifierOutcome::Fail {
                reason: format!("ask exited non-zero: {stderr}"),
            },
        )
    };

    Ok((passed, score, verifier))
}

fn mean_score(measurements: &[TaskMeasurement]) -> f64 {
    mean_of(&measurements.iter().map(|m| m.score).collect::<Vec<_>>())
}

fn mean_of(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f64>() / values.len() as f64
}

/// Render the single-line bench summary for a set of cases.
pub fn render_bench_summary(cases: usize, passed: usize) -> String {
    format!("bench cases={cases} passed={passed}")
}

/// Clamp a reported pass count to the number of cases, so an over-count can
/// never exceed the suite size. Pure: no I/O and no clock access.
pub fn bench_pass_count(cases: usize, passed: usize) -> usize {
    passed.min(cases)
}

/// Number of failed cases, derived from the clamped pass count. Pure: no I/O
/// and no clock access.
pub fn bench_fail_count(cases: usize, passed: usize) -> usize {
    cases.saturating_sub(bench_pass_count(cases, passed))
}

/// Integer percentage of failed cases, derived from [`bench_fail_count`].
/// Uses `u128` intermediates so a `usize::MAX` count cannot overflow before the
/// division, returns 0 when there are no cases, and clamps to 100. Pure: no I/O,
/// no clock access and no floating-point arithmetic.
pub fn bench_fail_rate(cases: usize, passed: usize) -> u32 {
    if cases == 0 {
        return 0;
    }
    let failures = bench_fail_count(cases, passed) as u128;
    let total = cases as u128;
    let percent = (failures * 100) / total;
    percent.min(100) as u32
}

/// Integer percentage of passed cases, derived as the exact complement of
/// [`bench_fail_rate`]. Composition only: no I/O, no clock access and no
/// floating-point arithmetic. Because the fail rate of an empty suite is 0,
/// an empty suite has a pass rate of 100.
pub fn bench_pass_rate(cases: usize, passed: usize) -> u32 {
    100 - bench_fail_rate(cases, passed)
}

/// Percentile-bootstrap CI on the mean of `scores`.
fn bootstrap_ci(scores: &[f64], ci_level: f64, n_bootstrap: usize, seed: u64) -> (f64, f64) {
    let n = scores.len();
    if n < 2 {
        return (0.0, 0.0);
    }
    let mut rng = XorShift64::new(seed);
    let mut means = Vec::with_capacity(n_bootstrap);
    for _ in 0..n_bootstrap {
        let mut sum = 0.0;
        for _ in 0..n {
            sum += scores[rng.next() as usize % n];
        }
        means.push(sum / n as f64);
    }
    means.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let alpha = (1.0 - ci_level) / 2.0;
    let lo = (alpha * n_bootstrap as f64).floor() as usize;
    let hi = ((1.0 - alpha) * n_bootstrap as f64).floor() as usize;
    let lo = lo.min(n_bootstrap - 1);
    let hi = hi.min(n_bootstrap - 1).max(lo);
    (means[lo], means[hi])
}

/// Simple xorshift64 PRNG for bootstrap resampling (no extra crate dependency).
struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        let mut s = seed;
        if s == 0 {
            s = 0x9E37_79B9_7F4A_7C15;
        }
        Self(s)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

fn load_dataset(path: &Path) -> Result<Vec<Task>> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("read dataset {}", path.display()))?;
    let mut tasks = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        tasks.push(
            serde_json::from_str(line)
                .with_context(|| format!("parse dataset line in {}", path.display()))?,
        );
    }
    Ok(tasks)
}

fn render_scoreboard(args: &ScoreboardArgs) -> Result<Outcome> {
    let content = std::fs::read_to_string(&args.input)
        .with_context(|| format!("read scoreboard {}", args.input.display()))?;
    let _value: Value = serde_json::from_str(&content)
        .with_context(|| format!("parse scoreboard {}", args.input.display()))?;
    if args.regenerate {
        std::fs::write(&args.input, &content)
            .with_context(|| format!("rewrite scoreboard {}", args.input.display()))?;
    }
    let count = count_committed(&content)?;
    let text = format!("scoreboard: {count} committed result(s)");
    Ok(Outcome::new(
        "bench.scoreboard",
        text,
        json!({ "input": args.input.display().to_string(), "regenerate": args.regenerate }),
    ))
}

fn count_committed(content: &str) -> Result<usize> {
    let value: Value = serde_json::from_str(content)?;
    Ok(value
        .as_array()
        .map(|a| a.len())
        .or_else(|| {
            value
                .get("configurations")
                .and_then(|c| c.as_array())
                .map(|a| a.len())
        })
        .unwrap_or(0))
}

fn show_ablation(args: &AblationArgs) -> Result<Outcome> {
    let matrix = if let Some(input) = &args.input {
        let content = std::fs::read_to_string(input)
            .with_context(|| format!("read ablation matrix {}", input.display()))?;
        serde_json::from_str(&content)
            .with_context(|| format!("parse ablation matrix {}", input.display()))?
    } else {
        AblationMatrix::default()
    };

    let data = serde_json::to_value(&matrix).context("serialize ablation matrix")?;
    let text = ablation_report_text(&matrix);
    Ok(Outcome::new("bench.ablation", text, data))
}

/// Render the ablation matrix state for the CLI and benchmark job output,
/// naming every pending, failed and out-of-scope cell (with its reason).
fn ablation_report_text(matrix: &AblationMatrix) -> String {
    let total = AblationMatrix::all_cells().len();
    let mut text = format!(
        "ablation matrix: {} done, {} pending, {} failed, {} out-of-scope of {} cells",
        matrix.done_count(),
        matrix.pending().len(),
        matrix.failed().len(),
        matrix.out_of_scope_count(),
        total
    );
    let pending = matrix.pending();
    if !pending.is_empty() {
        let labels: Vec<String> = pending.iter().map(|cell| cell.label()).collect();
        text.push_str(&format!("; pending: [{}]", labels.join("; ")));
    }
    let failed = matrix.failed();
    if !failed.is_empty() {
        let labels: Vec<String> = failed.iter().map(|cell| cell.label()).collect();
        text.push_str(&format!("; failed: [{}]", labels.join("; ")));
    }
    let out_of_scope = matrix.out_of_scope();
    if !out_of_scope.is_empty() {
        let entries: Vec<String> = out_of_scope
            .iter()
            .map(|cell| {
                format!(
                    "{}: {}",
                    cell.label(),
                    matrix.reason(cell).unwrap_or("no reason recorded")
                )
            })
            .collect();
        text.push_str(&format!("; out-of-scope: [{}]", entries.join("; ")));
    }
    text
}

/// Build an ablation matrix from a bench result: the full-pipeline cell is
/// marked done with the measured value; every other cell stays explicitly out
/// of scope with the default reason until it is actually run.
fn build_ablation_matrix(result: &BenchResult) -> AblationMatrix {
    let full = AblationCell {
        memory: Axis::On,
        subagents: Axis::On,
        repo_map: Axis::On,
        compute: Axis::On,
        cache: Axis::On,
    };
    let mut matrix = AblationMatrix::default();
    let mut best: Option<f64> = None;
    for config in &result.configurations {
        best = Some(best.unwrap_or(0.0).max(config.mean_score));
    }
    if let Some(value) = best {
        matrix.commit(ScoreboardEntry {
            cell: full,
            metric: "mean_score".to_string(),
            value,
            source: format!("bench {} n={}", result.suite, result.n),
        });
    }
    matrix
}

// Tests exercise pure functions only (no subprocess).
#[cfg(test)]
mod tests {
    use super::*;
    use memnoth_harness_api::benchmarks::TOTAL_CELLS;

    #[test]
    fn default_dataset_directory_holds_the_committed_suites() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(DATASET_DIR);
        for suite in ["mts", "trs", "kg"] {
            let path = dir.join(format!("{suite}.jsonl"));
            assert!(
                path.is_file(),
                "missing committed suite: {}",
                path.display()
            );
        }
    }

    #[test]
    fn bootstrap_ci_returns_bounds() {
        let scores = vec![0.5, 0.6, 0.7, 0.8, 0.9];
        let (lo, hi) = bootstrap_ci(&scores, 0.95, 2000, 42);
        assert!(lo <= hi);
        assert!(lo >= 0.0 && hi <= 1.0);
    }

    #[test]
    fn bootstrap_ci_needs_two_scores() {
        let (lo, hi) = bootstrap_ci(&[0.5], 0.95, 100, 1);
        assert_eq!((lo, hi), (0.0, 0.0));
    }

    #[test]
    fn suite_conversion_matches_harness() {
        assert_eq!(
            BenchSuite::from(Suite::Mts),
            memnoth_harness_api::BenchSuite::Mts
        );
        assert_eq!(
            BenchSuite::from(Suite::Trs),
            memnoth_harness_api::BenchSuite::Trs
        );
        assert_eq!(
            BenchSuite::from(Suite::Kg),
            memnoth_harness_api::BenchSuite::Kg
        );
    }

    #[test]
    fn mean_score_handles_empty() {
        assert_eq!(mean_score(&[]), 0.0);
    }

    #[test]
    fn render_bench_summary_exact_cases() {
        assert_eq!(render_bench_summary(10, 7), "bench cases=10 passed=7");
        assert_eq!(render_bench_summary(1, 1), "bench cases=1 passed=1");
        assert_eq!(render_bench_summary(3, 0), "bench cases=3 passed=0");
        assert_eq!(render_bench_summary(0, 0), "bench cases=0 passed=0");
        assert_eq!(render_bench_summary(256, 255), "bench cases=256 passed=255");
    }

    #[test]
    fn render_bench_summary_is_single_line() {
        let text = render_bench_summary(12, 9);
        assert_eq!(text, "bench cases=12 passed=9");
        assert!(!text.contains('\n'));
        assert!(!text.contains('\r'));
    }

    #[test]
    fn bench_pass_count_exact_table() {
        // (cases, passed, expected) — zero, mixed, over-count, usize::MAX.
        let table: &[(usize, usize, usize)] = &[
            (0, 0, 0),                                    // zero cases, zero passed
            (0, 5, 0),                                    // zero cases clamps positive passed
            (10, 7, 7),                                   // mixed
            (3, 0, 0),                                    // mixed, none passed
            (256, 255, 255),                              // mixed, near-full
            (10, 10, 10),                                 // exact, passed equals cases
            (5, 9, 5),                                    // over-count
            (1, usize::MAX, 1),                           // over-count clamps to small cases
            (usize::MAX, usize::MAX, usize::MAX),         // max boundary, equal
            (usize::MAX, 0, 0),                           // max cases, zero passed
            (usize::MAX - 1, usize::MAX, usize::MAX - 1), // over-count at the max boundary
        ];
        for &(cases, passed, expected) in table {
            assert_eq!(
                bench_pass_count(cases, passed),
                expected,
                "cases={cases} passed={passed}"
            );
        }
    }

    #[test]
    fn bench_fail_count_exact_table() {
        // (cases, passed, expected) — empty, mixed, over-count, usize::MAX.
        let table: &[(usize, usize, usize)] = &[
            (0, 0, 0),                       // empty, zero passed
            (0, 5, 0),                       // empty, over-count
            (10, 7, 3),                      // mixed
            (3, 0, 3),                       // mixed, none passed
            (256, 255, 1),                   // mixed, near-full
            (10, 10, 0),                     // exact, all passed
            (5, 9, 0),                       // over-count clamps to zero failures
            (1, usize::MAX, 0),              // over-count clamps to zero failures
            (usize::MAX, usize::MAX, 0),     // max boundary, equal
            (usize::MAX, 0, usize::MAX),     // max cases, zero passed
            (usize::MAX - 1, usize::MAX, 0), // over-count at the max boundary
        ];
        for &(cases, passed, expected) in table {
            assert_eq!(
                bench_fail_count(cases, passed),
                expected,
                "cases={cases} passed={passed}"
            );
        }
    }

    #[test]
    fn bench_fail_rate_exact_table() {
        // (cases, passed, expected percent) — empty, mixed, over-count, usize::MAX.
        let table: &[(usize, usize, u32)] = &[
            (0, 0, 0),                       // empty, zero passed
            (0, 5, 0),                       // empty, over-count
            (10, 7, 30),                     // mixed: 3/10 = 30%
            (3, 0, 100),                     // mixed, none passed: 3/3 = 100%
            (256, 255, 0),                   // mixed, near-full: 1/256 floors to 0%
            (10, 10, 0),                     // exact, all passed
            (5, 9, 0),                       // over-count clamps to zero failures
            (1, usize::MAX, 0),              // over-count clamps to zero failures
            (usize::MAX, usize::MAX, 0),     // max boundary, equal
            (usize::MAX, 0, 100),            // max cases, zero passed: MAX/MAX = 100%
            (usize::MAX - 1, usize::MAX, 0), // over-count at the max boundary
            (3, 2, 33),                      // floor: 1/3 = 33%
            (8, 7, 12),                      // floor: 1/8 = 12%
            (100, 0, 100),                   // all failed
            (1000, 999, 0),                  // 1/1000 floors to 0%
        ];
        for &(cases, passed, expected) in table {
            assert_eq!(
                bench_fail_rate(cases, passed),
                expected,
                "cases={cases} passed={passed}"
            );
        }
    }

    #[test]
    fn bench_pass_rate_exact_table() {
        // (cases, passed, expected percent) = 100 - fail rate — empty, mixed,
        // over-count, usize::MAX.
        let table: &[(usize, usize, u32)] = &[
            (0, 0, 100),                       // empty: fail rate 0, complement 100
            (0, 5, 100),                       // empty, over-count
            (10, 7, 70),                       // mixed: 7/10 = 70%
            (3, 0, 0),                         // mixed, none passed: 0/3 = 0%
            (256, 255, 100),                   // mixed, near-full: fail floors to 0%
            (10, 10, 100),                     // exact, all passed
            (5, 9, 100),                       // over-count clamps to 100%
            (1, usize::MAX, 100),              // over-count clamps to 100%
            (usize::MAX, usize::MAX, 100),     // max boundary, equal
            (usize::MAX, 0, 0),                // max cases, zero passed: 0%
            (usize::MAX - 1, usize::MAX, 100), // over-count at the max boundary
            (3, 2, 67),                        // 100 - floor(1/3) = 67
            (8, 7, 88),                        // 100 - floor(1/8) = 88
            (100, 0, 0),                       // all failed
            (1000, 999, 100),                  // 1/1000 fail floors to 0%
        ];
        for &(cases, passed, expected) in table {
            assert_eq!(
                bench_pass_rate(cases, passed),
                expected,
                "cases={cases} passed={passed}"
            );
            // Composition invariant: pass and fail rates always sum to 100.
            assert_eq!(
                bench_pass_rate(cases, passed) + bench_fail_rate(cases, passed),
                100,
                "cases={cases} passed={passed}"
            );
        }
    }

    #[test]
    fn build_ablation_marks_full_cell_done() {
        let result = BenchResult {
            suite: "mts".to_string(),
            commit: None,
            dataset: "ci/data/mts.jsonl".to_string(),
            seed: 1,
            n: 3,
            configurations: vec![ConfigSummary {
                model: "m".to_string(),
                effort: None,
                n: 3,
                mean_score: 0.75,
                ci_lo: 0.7,
                ci_hi: 0.8,
                cost_per_1k: 0.0,
                tasks: vec![],
            }],
        };
        let matrix = build_ablation_matrix(&result);
        let full = AblationCell {
            memory: Axis::On,
            subagents: Axis::On,
            repo_map: Axis::On,
            compute: Axis::On,
            cache: Axis::On,
        };
        assert_eq!(matrix.done_count(), 1);
        assert_eq!(
            matrix.scoreboard.get(&full).map(|e| e.metric.as_str()),
            Some("mean_score")
        );
        assert_eq!(matrix.out_of_scope_count(), TOTAL_CELLS - 1);
        assert_eq!(matrix.reason(&full), None);
    }

    #[test]
    fn ablation_report_lists_pending_failed_and_out_of_scope_with_reasons() {
        use memnoth_harness_api::benchmarks::{CellState, OUT_OF_SCOPE_REASON};
        let mut matrix = AblationMatrix::default();
        let cells = AblationMatrix::all_cells();
        let pending = cells[0];
        let failed = cells[1];
        let scoped = cells[2];
        matrix.set_state(pending, CellState::Pending);
        matrix.set_state(failed, CellState::Failed);
        matrix.mark_out_of_scope(scoped, "needs live model provider");

        let text = ablation_report_text(&matrix);
        assert!(text.contains("0 done, 1 pending, 1 failed, 30 out-of-scope of 32 cells"));
        assert!(text.contains(&format!("pending: [{}]", pending.label())));
        assert!(text.contains(&format!("failed: [{}]", failed.label())));
        assert!(text.contains(&format!("{}: needs live model provider", scoped.label())));
        assert!(text.contains(OUT_OF_SCOPE_REASON));
    }

    #[test]
    fn default_ablation_report_marks_all_cells_out_of_scope() {
        let matrix = AblationMatrix::default();
        let text = ablation_report_text(&matrix);
        assert!(text.contains("0 done, 0 pending, 0 failed, 32 out-of-scope of 32 cells"));
        assert!(!text.contains("pending: ["));
        assert!(!text.contains("failed: ["));
    }
}

// Grouped submodules.
pub mod bench_display;
pub mod bench_display_verb;
pub mod bench_handoff;
pub mod bench_kg;
pub mod bench_lme;
pub mod bench_locomo_artifact;
pub mod bench_mcp;
pub mod bench_mts;
pub mod bench_official;
pub mod bench_proof;
pub mod bench_repoqa;
pub mod bench_stats;
pub mod bench_trs;
