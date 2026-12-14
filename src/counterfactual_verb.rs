//! Wave-6 F04 — the production path over the pure [`crate::counterfactual`] core.
//!
//! The core is deliberately impure-free: it replays overlay ops over a list of
//! facts and diffs two fact lists, but it owns no ledger and decides no names.
//! This slice does the part the core cannot. It reads a named scenario document,
//! resolves a trunk state and a branch overlay **by name**, checks that the
//! branch actually forks from that trunk, replays the branch over the trunk's
//! declarations, diffs the declarations, and returns a receipt whose hash is a
//! deterministic function of the recorded fields alone.
//!
//! Nothing here writes to the vault, the graph, or the repository. The scenario
//! document is the only input; a receipt is the only output. That is what makes
//! the hash recomputable offline: given the receipt's own fields, [`receipt_hash`]
//! re-derives it without reopening the scenario file or consulting a clock.
//!
//! A missing trunk or branch name is an error that names the missing thing. It
//! is never silently replaced by the first entry in the file: a receipt that
//! answers for the wrong revision is worse than one that refuses to answer.

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::counterfactual::{
    BranchId, BranchOverlay, BranchOverlayEntry, ContentHash, FactDiff, FactRef, ForkPoint,
    diff_facts, replay_branch,
};

/// Schema this verb reads. A document carrying another family or version is
/// refused rather than guessed at.
pub const SCENARIO_SCHEMA: &str = "mn-counterfactual/1";

/// Schema of the receipt this verb returns.
pub const RECEIPT_SCHEMA: &str = "mn-counterfactual-receipt/1";

/// Arguments to a counterfactual replay.
///
/// Kept as plain data so a CLI parser, an MCP tool, or a test can all build the
/// same call. The `trunk` and `branch` fields are names, not indices: both are
/// looked up in the scenario and both are echoed into the receipt.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct CounterfactualArgs {
    /// Path to a `mn-counterfactual/1` scenario document.
    #[arg(long, value_name = "PATH")]
    pub scenario: PathBuf,
    /// Name of the trunk state to fork from.
    #[arg(long, value_name = "NAME")]
    pub trunk: String,
    /// Name of the branch overlay to replay.
    #[arg(long, value_name = "NAME")]
    pub branch: String,
}

/// A named counterfactual scenario: several trunk states, several branches.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scenario {
    /// Must equal [`SCENARIO_SCHEMA`].
    pub schema: String,
    /// Named trunk states, each a declarations list at a ledger sequence.
    #[serde(default)]
    pub trunks: Vec<TrunkState>,
    /// Named branch overlays, each forking from one of the trunk names.
    #[serde(default)]
    pub branches: Vec<BranchSpec>,
}

/// One named trunk state.
///
/// A declaration is a `FactRef`: a stable id and the content hash of the
/// version held at this trunk. The ledger sequence, not a wall date, anchors
/// the fork — exactly as the pure core's [`ForkPoint`] requires.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrunkState {
    /// Name used by `CounterfactualArgs::trunk` and by `BranchSpec::fork`.
    pub name: String,
    /// Ledger sequence this state was taken at.
    pub ledger_seq: u64,
    /// Declarations held at this trunk state.
    pub declarations: Vec<FactRef>,
}

/// One named branch overlay.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchSpec {
    /// Name used by `CounterfactualArgs::branch`.
    pub name: String,
    /// Name of the trunk state this branch forks from.
    pub fork: String,
    /// Assumption texts, hashed in order into the branch's fork point.
    #[serde(default)]
    pub assumptions: Vec<String>,
    /// Hypothetical ops in branch-local sequence order.
    #[serde(default)]
    pub entries: Vec<BranchOverlayEntry>,
}

/// The receipt returned by [`run`].
///
/// Every field is measured from the scenario or derived from the replay. The
/// hash is stored, but is deliberately absent from its own payload, so a reader
/// can recompute it from the other fields with no file and no clock.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CounterfactualReceipt {
    /// Always [`RECEIPT_SCHEMA`] for a document this build returns.
    pub schema: String,
    /// The named trunk state that was replayed over.
    pub trunk_rev: String,
    /// The named branch overlay that was replayed.
    pub branch: String,
    /// Ledger sequence of the fork.
    pub fork_seq: u64,
    /// Assumption texts carried verbatim from the branch.
    pub assumptions: Vec<String>,
    /// Number of trunk declarations the fork started from.
    pub declarations: usize,
    /// Trunk-vs-branch diff over those declarations.
    pub diff: FactDiff,
    /// Overlay entries applied by the replay.
    pub applied: usize,
    /// Overlay entries skipped by the replay, each with a reason in the core.
    pub skipped: usize,
    /// Lowercase hex SHA-256 of [`receipt_payload`].
    pub receipt_hash: String,
}

/// Read and parse a scenario document.
pub fn load_scenario(path: &std::path::Path) -> Result<Scenario> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("read counterfactual scenario {}", path.display()))?;
    let scenario: Scenario = serde_json::from_str(&text)
        .with_context(|| format!("parse counterfactual scenario {}", path.display()))?;
    if scenario.schema != SCENARIO_SCHEMA {
        bail!(
            "unsupported counterfactual schema '{}'; expected '{SCENARIO_SCHEMA}'",
            scenario.schema
        );
    }
    Ok(scenario)
}

/// Resolve a trunk state by name. The miss names the name that was asked for.
pub fn select_trunk<'a>(scenario: &'a Scenario, name: &str) -> Result<&'a TrunkState> {
    scenario
        .trunks
        .iter()
        .find(|trunk| trunk.name == name)
        .ok_or_else(|| anyhow!("unknown trunk revision '{name}' in scenario"))
}

/// Resolve a branch overlay by name. The miss names the name that was asked for.
pub fn select_branch<'a>(scenario: &'a Scenario, name: &str) -> Result<&'a BranchSpec> {
    scenario
        .branches
        .iter()
        .find(|branch| branch.name == name)
        .ok_or_else(|| anyhow!("unknown branch '{name}' in scenario"))
}

/// Build the ordered overlay, validating the invariants the pure core documents
/// but cannot check while merely deserialising: every reason must be non-blank
/// and every branch sequence must strictly increase.
pub fn build_overlay(branch: &BranchSpec, ledger_seq: u64) -> Result<BranchOverlay> {
    let branch_id =
        BranchId::new(&branch.name).with_context(|| format!("branch name '{}'", branch.name))?;
    let assumption_refs: Vec<&str> = branch.assumptions.iter().map(String::as_str).collect();
    let fork = ForkPoint::new(ledger_seq, &assumption_refs)
        .with_context(|| format!("fork assumptions for branch '{}'", branch.name))?;
    let mut overlay = BranchOverlay::new(branch_id, fork);
    for entry in &branch.entries {
        if entry.reason.trim().is_empty() {
            bail!(
                "branch '{}' entry at seq {} carries no reason",
                branch.name,
                entry.branch_seq
            );
        }
        overlay
            .apply(entry.clone())
            .with_context(|| format!("apply branch '{}' overlay", branch.name))?;
    }
    Ok(overlay)
}

/// The canonical byte payload hashed into [`receipt_hash`].
///
/// Fields are written in a fixed order with `name=<len>:<value>` framing, so no
/// value can graze into the next (a branch called `a\ndiff=…` cannot forge a
/// diff line). The diff is its struct-order JSON, and the core's collections are
/// sorted by id or sequence, so equal receipts always produce equal bytes.
pub fn receipt_payload(receipt: &CounterfactualReceipt) -> String {
    let mut out = String::new();
    let mut push = |label: &str, value: &str| {
        out.push_str(label);
        out.push('=');
        out.push_str(&value.len().to_string());
        out.push(':');
        out.push_str(value);
        out.push('\n');
    };
    push("schema", &receipt.schema);
    push("trunk", &receipt.trunk_rev);
    push("branch", &receipt.branch);
    push("fork_seq", &receipt.fork_seq.to_string());
    for (index, assumption) in receipt.assumptions.iter().enumerate() {
        push(&format!("assumption[{index}]"), assumption);
    }
    push("declarations", &receipt.declarations.to_string());
    // A FactDiff contains only strings, hashes and integers in struct order;
    // serialising it cannot fail.
    let diff = serde_json::to_string(&receipt.diff).expect("a FactDiff is serialisable");
    push("diff", &diff);
    push("applied", &receipt.applied.to_string());
    push("skipped", &receipt.skipped.to_string());
    out
}

/// Deterministic receipt hash: lowercase hex SHA-256 of [`receipt_payload`].
///
/// Pure with respect to the receipt: no file, no clock, no environment. A
/// reader holding only the JSON can recompute this and compare.
pub fn receipt_hash(receipt: &CounterfactualReceipt) -> String {
    ContentHash::from_bytes(receipt_payload(receipt).as_bytes()).to_hex()
}

/// Replay a named branch over a named trunk state and return its receipt.
///
/// The fork sequence comes from the selected trunk, never from the branch: a
/// branch cannot claim a different anchor than the state it says it forks from.
pub fn run(args: &CounterfactualArgs) -> Result<Value> {
    let scenario = load_scenario(&args.scenario)?;
    let trunk = select_trunk(&scenario, &args.trunk)?;
    let branch = select_branch(&scenario, &args.branch)?;
    if branch.fork != trunk.name {
        bail!(
            "branch '{}' forks from '{}', not '{}'",
            branch.name,
            branch.fork,
            trunk.name
        );
    }

    let overlay = build_overlay(branch, trunk.ledger_seq)?;
    let state = replay_branch(&trunk.declarations, &overlay.entries);
    let diff = diff_facts(&trunk.declarations, &state.facts);
    let (_total, applied, skipped) = state.accounting();

    let mut receipt = CounterfactualReceipt {
        schema: RECEIPT_SCHEMA.to_string(),
        trunk_rev: trunk.name.clone(),
        branch: branch.name.clone(),
        fork_seq: trunk.ledger_seq,
        assumptions: branch.assumptions.clone(),
        declarations: trunk.declarations.len(),
        diff,
        applied,
        skipped,
        receipt_hash: String::new(),
    };
    receipt.receipt_hash = receipt_hash(&receipt);
    serde_json::to_value(&receipt).context("encode counterfactual receipt")
}
