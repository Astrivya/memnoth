//! Production entry point for team context packs.
//!
//! [`crate::team_pack`] is the pure manifest core: it builds, trims, plans and
//! applies, but nothing calls it. This module gives it a real verb.
//!
//! `build` validates a manifest and returns its canonical hash. `preview`
//! trims for one viewer and returns accounting only — counts by reason, never
//! a withheld section id. `apply` plans first and is a dry run unless `--apply`
//! is given: a body that conflicts with its pinned hash is reported as a skip
//! and never proposed, and the no-flag path opens no vault at all.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::str::FromStr;

use anyhow::{Context, Result, anyhow};
use clap::{Args, Subcommand};
use memnoth_engine::MemoryEngine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::team_pack::{
    ApplySkipReason, ApplySkippedSection, ContextPack, PackSectionRef, PackSpec, SectionKind,
    SkipReason, SkippedSection, TrimmedPack, ViewerGrants, apply_pack, build_pack, plan_apply,
    trim_pack,
};

/// One `mn team-pack ...` invocation.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TeamPackArgs {
    #[command(subcommand)]
    pub action: TeamPackAction,
}

/// The three production actions over the same manifest core.
#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamPackAction {
    Build(BuildArgs),
    Preview(PreviewArgs),
    Apply(ApplyArgs),
}

/// `build`: a spec plus section refs, each section carrying the text it pins.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct BuildArgs {
    #[arg(long)]
    pub name: String,
    #[arg(long, default_value_t = 1)]
    pub version: u32,
    #[arg(long)]
    pub team_id: Option<String>,
    #[arg(long)]
    pub project_id: Option<String>,
    #[arg(long)]
    pub owner: String,
    #[arg(long)]
    pub expires_at_ms: Option<i64>,
    #[arg(long = "section", value_name = "JSON")]
    pub sections: Vec<SectionInput>,
}

/// One section as written on the command line; its hash is derived here from
/// the bytes, never trusted from the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SectionInput {
    pub kind: SectionKind,
    pub id: String,
    pub content: String,
    #[serde(default)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
}

impl FromStr for SectionInput {
    type Err = String;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        serde_json::from_str(raw).map_err(|error| format!("invalid --section JSON: {error}"))
    }
}

impl SectionInput {
    fn to_ref(&self) -> PackSectionRef {
        let mut section =
            PackSectionRef::from_content(self.kind, self.id.clone(), self.content.as_bytes());
        if let Some(team_id) = &self.team_id {
            section = section.with_team_id(team_id);
        }
        if let Some(project_id) = &self.project_id {
            section = section.with_project_id(project_id);
        }
        if let Some(expires_at_ms) = self.expires_at_ms {
            section = section.with_expires_at_ms(expires_at_ms);
        }
        section
    }
}

/// A manifest read from `--pack` JSON. Validated before it is trimmed or
/// planned, so a received manifest cannot slip past the core's checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PackInput(pub ContextPack);

impl FromStr for PackInput {
    type Err = String;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        serde_json::from_str(raw).map_err(|error| format!("invalid --pack JSON: {error}"))
    }
}

/// Section id to body text, supplied by the party that owns the bodies. The
/// verb never fetches a body itself; it only checks it against the pin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BodiesInput(pub BTreeMap<String, String>);

impl FromStr for BodiesInput {
    type Err = String;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        serde_json::from_str(raw).map_err(|error| format!("invalid --body JSON: {error}"))
    }
}

/// Inputs shared by `preview` and `apply`: the manifest, the viewer's live
/// grants, explicit denials and an optional clock for expiry checks.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ViewerInput {
    #[arg(long = "pack", value_name = "JSON")]
    pub pack: PackInput,
    #[arg(long = "team", value_name = "ID")]
    pub team_ids: Vec<String>,
    #[arg(long = "project", value_name = "ID")]
    pub project_ids: Vec<String>,
    #[arg(long = "deny", value_name = "ID")]
    pub denied_ids: Vec<String>,
    #[arg(long)]
    pub now_ms: Option<i64>,
}

impl ViewerInput {
    fn trimmed(&self) -> Result<TrimmedPack> {
        self.pack.0.validate()?;
        let grants = ViewerGrants {
            team_ids: self.team_ids.iter().cloned().collect(),
            project_ids: self.project_ids.iter().cloned().collect(),
        };
        let denied: BTreeSet<String> = self.denied_ids.iter().cloned().collect();
        Ok(trim_pack(&self.pack.0, &grants, &denied, self.now_ms))
    }
}

/// `preview`: render the trim accounting for one viewer.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct PreviewArgs {
    #[command(flatten)]
    pub viewer: ViewerInput,
}

/// `apply`: plan (always) and propose (only with `--apply`).
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ApplyArgs {
    #[command(flatten)]
    pub viewer: ViewerInput,
    #[arg(long = "body", value_name = "JSON", default_value = "{}")]
    #[serde(default)]
    pub bodies: BodiesInput,
    /// Actually write proposals. Without this flag the verb only plans.
    #[arg(long)]
    #[serde(default)]
    pub apply: bool,
    /// Vault written to with `--apply`; the dry-run path opens no vault.
    #[arg(long)]
    #[serde(default)]
    pub vault: Option<PathBuf>,
}

/// The dispatcher entry point. A real apply opens the vault named in the
/// arguments; every other path is pure and needs no store. Tests and other
/// in-process callers can supply an open engine with [`run_with_engine`].
pub fn run(args: &TeamPackArgs) -> Result<Value> {
    if let TeamPackAction::Apply(apply) = &args.action
        && apply.apply
    {
        let path = apply
            .vault
            .as_deref()
            .ok_or_else(|| anyhow!("--vault is required with --apply"))?;
        let engine = memnoth_engine::open_vault(path)
            .with_context(|| format!("open vault {}", path.display()))?;
        return run_with_engine(args, Some(&engine));
    }
    run_with_engine(args, None)
}

/// The same verb with an already-open engine, for callers that own the vault.
pub fn run_with_engine(args: &TeamPackArgs, engine: Option<&MemoryEngine>) -> Result<Value> {
    match &args.action {
        TeamPackAction::Build(build) => run_build(build),
        TeamPackAction::Preview(preview) => run_preview(&preview.viewer),
        TeamPackAction::Apply(apply) => run_apply(apply, engine),
    }
}

fn run_build(args: &BuildArgs) -> Result<Value> {
    let sections = args.sections.iter().map(SectionInput::to_ref).collect();
    let pack = build_pack(
        PackSpec {
            name: args.name.clone(),
            version: args.version,
            team_id: args.team_id.clone(),
            project_id: args.project_id.clone(),
            owner: args.owner.clone(),
            expires_at_ms: args.expires_at_ms,
        },
        sections,
    )?;
    let manifest_hash = pack.manifest_hash();
    let section_count = pack.sections.len();
    Ok(json!({
        "action": "build",
        "pack": pack,
        "manifest_hash": manifest_hash,
        "section_count": section_count,
    }))
}

fn run_preview(viewer: &ViewerInput) -> Result<Value> {
    let trimmed = viewer.trimmed()?;
    Ok(json!({
        "action": "preview",
        "offered": trimmed.offered(),
        "disclosed": trimmed.disclosed(),
        "skipped": trimmed.skipped.len(),
        "skipped_by_reason": trim_skip_counts(&trimmed.skipped),
    }))
}

fn run_apply(args: &ApplyArgs, engine: Option<&MemoryEngine>) -> Result<Value> {
    let trimmed = args.viewer.trimmed()?;
    let bodies = |section: &PackSectionRef| {
        args.bodies
            .0
            .get(&section.id)
            .map(|text| text.as_bytes().to_vec())
    };
    let plan = plan_apply(&trimmed, &bodies);
    let offered = plan.offered();
    let planned = plan.items.len();
    let skip_counts = apply_skip_counts(&plan.skipped);
    let trim_skipped = plan.trim_skipped;
    let manifest_hash = plan.pack_manifest_hash.clone();

    if !args.apply {
        return Ok(json!({
            "action": "apply",
            "dry_run": true,
            "offered": offered,
            "planned": planned,
            "skipped": plan.skipped.len(),
            "skipped_by_reason": skip_counts,
            "trim_skipped": trim_skipped,
            "manifest_hash": manifest_hash,
            "proposals_created": 0,
        }));
    }

    let engine = engine.context("--apply needs an open vault")?;
    let report = apply_pack(engine, &plan)?;
    Ok(json!({
        "action": "apply",
        "dry_run": false,
        "offered": offered,
        "planned": planned,
        "manifest_hash": manifest_hash,
        "proposals_created": report.created_count(),
        "joined": report.joined_count(),
        "report": report,
    }))
}

fn trim_skip_counts(skipped: &[SkippedSection]) -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    for entry in skipped {
        let reason = match entry.reason {
            SkipReason::Denied => "denied",
            SkipReason::Expired => "expired",
            SkipReason::NotGranted => "not_granted",
        };
        *counts.entry(reason).or_default() += 1;
    }
    counts
}

fn apply_skip_counts(skipped: &[ApplySkippedSection]) -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    for entry in skipped {
        let reason = match entry.reason {
            ApplySkipReason::BodyMissing => "body_missing",
            ApplySkipReason::HashMissing => "hash_missing",
            ApplySkipReason::HashMismatch => "hash_mismatch",
            ApplySkipReason::NonUtf8 => "non_utf8",
            ApplySkipReason::EmptyContent => "empty_content",
        };
        *counts.entry(reason).or_default() += 1;
    }
    counts
}
