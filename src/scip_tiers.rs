//! SCIP precision tiers (F107): a compiler-grade import is labelled precise,
//! and nothing else is.
//!
//! A SCIP index is produced by a compiler-grade indexer: symbols are
//! resolved, not merely name-matched. That is the only basis on which this
//! module will call an import precise. A lexical import — name matching only
//! — keeps the lexical label even when it arrives through the same import
//! path, and a source this module does not recognise is reported as unknown
//! rather than borrowed into either tier.
//!
//! Two rules shape [`label`]:
//!
//! * **Precise is explicit, never inferred.** Only a source that names the
//!   compiler-grade SCIP tier itself maps to [`Precision::Precise`]. Other
//!   resolved tiers used elsewhere in the graph are not SCIP imports, so
//!   they are not relabelled precise here.
//! * **Lexical is never upgraded.** If a source says lexical, the answer is
//!   lexical even if it also mentions the precise tier — for example a
//!   lexical fallback recorded beside a precise index name. Downgrading is
//!   safe; upgrading would fabricate resolution that never happened.
//!
//! The module is pure: no files, no network, no model. [`report`] counts a
//! batch of sources per tier, and [`run`] turns a JSON object holding a
//! `sources` array into the same auditable receipt.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-scip-tiers/1";

/// Precision tier of an imported source.
///
/// `Precise` is the compiler-grade SCIP tier only. It is never derived from
/// a lexical source by passing through the same importer, and it is never
/// borrowed for a source this module does not recognise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Precision {
    /// Compiler-grade SCIP import: symbols resolved by the indexer that
    /// produced the index, not name matching.
    Precise,
    /// Name matching only; no resolved types. Never upgraded to precise.
    Lexical,
    /// Not a recognised explicit source: reported honestly, counted, and
    /// never silently folded into a known tier.
    #[default]
    Unknown,
}

impl Precision {
    /// Stable wire label for JSON receipts: `"precise"`, `"lexical"` or
    /// `"unknown"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Precise => "precise",
            Self::Lexical => "lexical",
            Self::Unknown => "unknown",
        }
    }
}

/// Label one import `source`.
///
/// Recognition is token-based and case-insensitive: the source is split on
/// non-alphanumeric characters, so `scip`, `SCIP`, `scip-index` and
/// `compiler-grade` all name the compiler-grade tier.
///
/// The checks run in the only order that keeps the label honest:
///
/// 1. A `lexical` token anywhere makes the source [`Precision::Lexical`],
///    even beside a `scip` token — lexical is never upgraded.
/// 2. A negating or explicitly unknown token (`not`, `no`, `non`, `never`,
///    `without`, `unknown`, `unlabeled`, `unlabelled`) makes the source
///    [`Precision::Unknown`], so `not-scip` cannot be read as precise.
/// 3. A `scip` or `compiler` token — and only that — makes the source
///    [`Precision::Precise`].
/// 4. Everything else, including the empty string and tiers this SCIP
///    module does not claim (`lsp`, `tree-sitter`, …), is
///    [`Precision::Unknown`].
pub fn label(source: &str) -> Precision {
    let lowered = source.trim().to_ascii_lowercase();
    if lowered.is_empty() {
        return Precision::Unknown;
    }
    let tokens: Vec<&str> = lowered
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.iter().any(|token| *token == "lexical") {
        return Precision::Lexical;
    }
    let negated = tokens.iter().any(|token| {
        matches!(
            *token,
            "not" | "no" | "non" | "never" | "without" | "unknown" | "unlabeled" | "unlabelled"
        )
    });
    if negated {
        return Precision::Unknown;
    }
    if tokens
        .iter()
        .any(|token| *token == "scip" || *token == "compiler")
    {
        return Precision::Precise;
    }
    Precision::Unknown
}

/// Count a batch of sources per tier and label each one.
///
/// The receipt always carries all three counts and a label for every
/// source — unknown sources are named and counted, never dropped — so a
/// reader can see exactly how much of a batch was actually compiler-grade.
pub fn report(sources: &[&str]) -> Value {
    let mut precise = 0usize;
    let mut lexical = 0usize;
    let mut unknown = 0usize;
    let mut labels = Vec::with_capacity(sources.len());
    for source in sources {
        let tier = label(source);
        match tier {
            Precision::Precise => precise += 1,
            Precision::Lexical => lexical += 1,
            Precision::Unknown => unknown += 1,
        }
        labels.push(json!({ "source": source, "precision": tier.as_str() }));
    }
    json!({
        "schema": SCHEMA,
        "total": sources.len(),
        "counts": {
            "precise": precise,
            "lexical": lexical,
            "unknown": unknown,
        },
        "labels": labels,
    })
}

/// CLI-shaped entry point: read import sources from a JSON value and return
/// the [`report`] receipt.
///
/// Accepted shapes are `{"sources": ["…", …]}`, a single
/// `{"source": "…"}`, or a bare array of source strings. Anything else —
/// a missing field, a non-array `sources`, or a non-string entry — is an
/// error rather than a guessed tier: malformed input must never default
/// to precise or to lexical.
pub fn run(args: &Value) -> Result<Value> {
    let sources = parse_sources(args)?;
    let refs: Vec<&str> = sources.iter().map(String::as_str).collect();
    Ok(report(&refs))
}

fn parse_sources(args: &Value) -> Result<Vec<String>> {
    if let Some(array) = args.as_array() {
        return string_list(array);
    }
    if let Some(value) = args.get("sources") {
        let array = value
            .as_array()
            .ok_or_else(|| anyhow!("'sources' must be an array of strings"))?;
        return string_list(array);
    }
    if let Some(value) = args.get("source") {
        let source = value
            .as_str()
            .ok_or_else(|| anyhow!("'source' must be a string"))?;
        return Ok(vec![source.to_string()]);
    }
    Err(anyhow!("missing 'sources' array of strings"))
}

fn string_list(array: &[Value]) -> Result<Vec<String>> {
    array
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(|source| source.to_string())
                .ok_or_else(|| anyhow!("every source must be a string"))
        })
        .collect()
}
