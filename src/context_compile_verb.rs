//! `context-compile` — the CLI front end for the pure core in
//! [`crate::context_compile`].
//!
//! The core lowers a task IR and a target into a plan: which candidate pieces
//! are kept, which are dropped, and why. It does no I/O and knows nothing about
//! where a candidate came from. This module is the missing wire: it reads a
//! task-context manifest from disk, resolves each candidate's provenance, calls
//! the core, and returns a JSON offer list in which every candidate is
//! accounted for exactly once.
//!
//! # Honesty contract
//!
//! * One deterministic estimator backs this build. Its id is stamped beside
//!   every total, and a manifest that names a different estimator is refused
//!   rather than silently relabelled.
//! * Every offer is a load receipt: it carries the piece id, the tokens charged
//!   to it by the same estimator the core used, whether it is an exact fact, and
//!   its provenance. A provenance field nobody recorded is `null` and named in
//!   `unknown`; it is never filled with a plausible substitute.
//! * Every skipped candidate carries a trim reason copied from the core's own
//!   `DropReason::label`, not a second hand-written guess, plus the budget the
//!   compile actually used. `offered` therefore always equals `shown + skipped`.
//!
//! Reading the file is the only side effect. The lowering itself is still the
//! pure core; this module adds no second planning path.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::context_compile::{
    CandidatePiece, TargetProfile, TaskIr, check_exact_preservation, compile, render_plan_text,
};

/// Manifest schema this build reads. A different major is refused, not guessed.
pub const MANIFEST_SCHEMA: &str = "mn-context-compile-manifest/1";
/// Schema of the offer document written by [`run`] and [`compile_manifest`].
pub const OFFERS_SCHEMA: &str = "mn-context-compile-offers/1";
/// Identity of the one estimator this build uses.
///
/// Counts are estimates, not measurements. The id travels with the total so a
/// caller never mistakes one for the other.
pub const ESTIMATOR_ID: &str = "mn-ratio-chars4/1";

/// CLI arguments for `mn context-compile`.
///
/// Defined here so the only wiring in the CLI is one enum variant, one import
/// and one dispatch arm (see the integration snippets in the handoff).
#[derive(Debug, clap::Args)]
pub struct CompileArgs {
    /// Path to the task-context manifest JSON.
    #[arg(long, value_name = "PATH")]
    pub manifest: PathBuf,
}

/// The input: one task's candidate pieces and the target to compile them for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Must equal [`MANIFEST_SCHEMA`].
    pub schema: String,
    /// Opaque task label, copied into the offer document.
    #[serde(default)]
    pub task: String,
    /// Target profile the candidates are lowered against.
    pub target: ManifestTarget,
    /// Budget requested for this compile, in tokens.
    pub budget_tokens: usize,
    /// Candidate pieces in priority order.
    pub candidates: Vec<ManifestCandidate>,
}

/// Target half of a [`Manifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestTarget {
    pub model: String,
    pub window_tokens: usize,
    /// Must equal [`ESTIMATOR_ID`]; a different label is refused.
    pub tokenizer_id: String,
}

/// One candidate and the provenance of its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestCandidate {
    pub id: String,
    pub text: String,
    /// Whether this piece is an exact fact that may never be trimmed.
    #[serde(default)]
    pub exact: bool,
    pub provenance: Provenance,
}

/// Where a candidate came from.
///
/// A field that was not recorded is `null` and its name appears in `unknown`.
/// That is what separates "nobody recorded an author" from "this text has no
/// provenance at all" — a receipt that turns the first into the string
/// `"unknown"` can no longer be checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub recorded_at: Option<i64>,
    #[serde(default)]
    pub unknown: Vec<String>,
}

/// The one estimator behind [`ESTIMATOR_ID`]: one token per four characters,
/// rounded up; empty text is free.
///
/// Deterministic and model-free, so a manifest cannot smuggle an unlabelled
/// estimator in under someone else's id. This is the same function passed to
/// the core, so a receipt's per-piece tokens and the plan's total come from a
/// single source.
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.chars().count().div_ceil(4).max(1)
    }
}

/// Read the manifest at `args.manifest` and compile it into an offer document.
///
/// The only I/O in this module. A missing or malformed manifest, an unknown
/// schema, or a tokenizer label that does not match this build's estimator is
/// an error — none of those can produce a trustworthy receipt, so none of them
/// produce a document.
pub fn run(args: &CompileArgs) -> Result<Value> {
    let mut file = std::fs::File::open(&args.manifest)
        .with_context(|| format!("open {}", args.manifest.display()))?;
    let mut raw = String::new();
    file.read_to_string(&mut raw)
        .with_context(|| format!("read {}", args.manifest.display()))?;
    let manifest: Manifest =
        serde_json::from_str(&raw).with_context(|| format!("parse {}", args.manifest.display()))?;
    compile_manifest(&manifest)
}

/// Lower `manifest` into the offer document. Pure in `manifest`.
pub fn compile_manifest(manifest: &Manifest) -> Result<Value> {
    if manifest.schema != MANIFEST_SCHEMA {
        bail!(
            "unsupported manifest schema '{}'; this build reads {MANIFEST_SCHEMA}",
            manifest.schema
        );
    }
    if manifest.target.tokenizer_id != ESTIMATOR_ID {
        bail!(
            "manifest tokenizer_id '{}' does not match this build's estimator {ESTIMATOR_ID}",
            manifest.target.tokenizer_id
        );
    }

    let task = TaskIr::new(
        manifest
            .candidates
            .iter()
            .map(|candidate| candidate.id.clone())
            .collect(),
        manifest
            .candidates
            .iter()
            .filter(|candidate| candidate.exact)
            .map(|candidate| candidate.id.clone())
            .collect(),
    );
    let pieces: Vec<CandidatePiece> = manifest
        .candidates
        .iter()
        .map(|candidate| CandidatePiece::new(candidate.id.clone(), candidate.text.clone()))
        .collect();
    let target = TargetProfile::new(
        manifest.target.model.clone(),
        manifest.target.window_tokens,
        ESTIMATOR_ID,
    );
    let plan = compile(
        &task,
        &pieces,
        &target,
        manifest.budget_tokens,
        estimate_tokens,
    )?;

    // Fail closed before writing receipts: a plan that moved an exact fact is
    // corrupt, and a receipt describing it would be a claim nobody can trust.
    if let Err(failures) = check_exact_preservation(&task, &plan) {
        bail!(
            "compiled plan does not preserve exact facts: {}",
            failures.join(", ")
        );
    }

    let offered = manifest.candidates.len();
    let shown = plan.piece_ids.len();
    let skipped = plan.dropped.len();
    if offered != shown + skipped {
        bail!("compile accounting drift: offered {offered} != shown {shown} + skipped {skipped}");
    }

    let index = candidate_index(&manifest.candidates)?;

    // One load receipt per admitted piece, in candidate order. `tokens` uses
    // the same estimator the core used; `status` is stated, never implied.
    let offers: Vec<Value> = plan
        .piece_ids
        .iter()
        .map(|piece_id| {
            let candidate = index.get(piece_id).copied().expect("indexed candidate");
            json!({
                "piece_id": piece_id,
                "status": "shown",
                "tokens": estimate_tokens(&candidate.text),
                "exact": candidate.exact,
                "provenance": provenance_value(&candidate.provenance),
            })
        })
        .collect();

    // One trim receipt per dropped piece. The reason is the core's own label,
    // and the detail names the budget the compile actually spent.
    let trim_reasons: Vec<Value> = plan
        .dropped
        .iter()
        .map(|drop| {
            let candidate = index
                .get(&drop.piece_id)
                .copied()
                .expect("indexed candidate");
            json!({
                "piece_id": drop.piece_id,
                "status": "skipped",
                "reason": drop.reason.label(),
                "detail": format!(
                    "{} was held out: {} under budget {}",
                    drop.piece_id,
                    drop.reason.label(),
                    plan.budget_tokens
                ),
                "tokens": estimate_tokens(&candidate.text),
                "exact": candidate.exact,
                "provenance": provenance_value(&candidate.provenance),
            })
        })
        .collect();

    Ok(json!({
        "schema": OFFERS_SCHEMA,
        "manifest_schema": MANIFEST_SCHEMA,
        "task": manifest.task,
        "model": manifest.target.model,
        "tokenizer_id": plan.tokenizer_id,
        "budget_tokens": plan.budget_tokens,
        "estimated_tokens": plan.estimated_tokens,
        "offered": offered,
        "shown": shown,
        "skipped": skipped,
        "offers": offers,
        "trim_reasons": trim_reasons,
        "plan_text": render_plan_text(&plan),
    }))
}

/// Build the id → candidate index used to attach provenance to receipts.
///
/// A duplicate id or an empty id is refused: two receipts with one id would
/// make `offered` reconcile by accident while attributing one piece's text to
/// another's source.
fn candidate_index(
    candidates: &[ManifestCandidate],
) -> Result<HashMap<String, &ManifestCandidate>> {
    let mut index: HashMap<String, &ManifestCandidate> = HashMap::with_capacity(candidates.len());
    for candidate in candidates {
        if candidate.id.trim().is_empty() {
            bail!("manifest has a candidate with an empty id");
        }
        if index.insert(candidate.id.clone(), candidate).is_some() {
            bail!("manifest has a duplicate candidate id: {}", candidate.id);
        }
    }
    Ok(index)
}

/// Serialize a provenance record, naming every field nobody recorded.
fn provenance_value(provenance: &Provenance) -> Value {
    let normalized = normalize_provenance(provenance);
    json!({
        "source": &normalized.source,
        "author": &normalized.author,
        "recorded_at": normalized.recorded_at,
        "unknown": &normalized.unknown,
    })
}

/// Name blank provenance fields in `unknown` without inventing values for them.
///
/// The recorded fields themselves stay `null`; only their names are added. A
/// field the caller already listed is not listed twice.
fn normalize_provenance(provenance: &Provenance) -> Provenance {
    let mut unknown = provenance.unknown.clone();
    let source = provenance
        .source
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if source.is_none() && !unknown.iter().any(|name| name == "source") {
        unknown.push("source".to_string());
    }
    let author = provenance
        .author
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if author.is_none() && !unknown.iter().any(|name| name == "author") {
        unknown.push("author".to_string());
    }
    Provenance {
        source,
        author,
        recorded_at: provenance.recorded_at,
        unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A blank source is reported as missing, not silently turned into `""`.
    #[test]
    fn a_blank_provenance_field_is_named_in_unknown() {
        let p = Provenance {
            source: Some("  ".to_string()),
            author: None,
            recorded_at: None,
            unknown: vec![],
        };
        let value = provenance_value(&p);
        assert!(value["source"].is_null());
        assert!(value["author"].is_null());
        let unknown = value["unknown"].as_array().expect("unknown is a list");
        let names: Vec<&str> = unknown.iter().filter_map(Value::as_str).collect();
        assert!(names.contains(&"source"));
        assert!(names.contains(&"author"));
    }

    /// `run` is the only disk path: it reads the same bytes `compile_manifest`
    /// would have taken in memory and returns the same document.
    #[test]
    fn run_reads_the_manifest_from_disk() {
        let manifest = Manifest {
            schema: MANIFEST_SCHEMA.to_string(),
            task: "on-disk".to_string(),
            target: ManifestTarget {
                model: "model/test".to_string(),
                window_tokens: 1_000,
                tokenizer_id: ESTIMATOR_ID.to_string(),
            },
            budget_tokens: 12,
            candidates: vec![],
        };
        let file = tempfile::NamedTempFile::new().expect("temp file");
        serde_json::to_writer(file.as_file(), &manifest).expect("write manifest");
        let args = CompileArgs {
            manifest: file.path().to_path_buf(),
        };
        let doc = run(&args).expect("compile a manifest from disk");
        assert_eq!(doc["schema"], Value::String(OFFERS_SCHEMA.to_string()));
        assert_eq!(doc["task"], Value::String("on-disk".to_string()));
        assert_eq!(doc["offered"], Value::from(0));
    }

    /// A manifest naming another estimator is refused rather than relabelled.
    #[test]
    fn a_foreign_tokenizer_label_is_refused() {
        let mut manifest = Manifest {
            schema: MANIFEST_SCHEMA.to_string(),
            task: "t".to_string(),
            target: ManifestTarget {
                model: "model/test".to_string(),
                window_tokens: 1_000,
                tokenizer_id: "someone-elses-tokenizer".to_string(),
            },
            budget_tokens: 12,
            candidates: vec![],
        };
        let err = compile_manifest(&manifest).expect_err("foreign estimator is refused");
        assert!(err.to_string().contains(ESTIMATOR_ID));

        manifest.target.tokenizer_id = ESTIMATOR_ID.to_string();
        assert!(compile_manifest(&manifest).is_ok());
    }
}
