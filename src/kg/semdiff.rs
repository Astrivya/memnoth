//! Structural diff between two graph snapshots, with a deterministic receipt.
//!
//! This slice computes only facts the stored graph can support: symbols
//! added, removed or changed between two snapshots (matched by identity),
//! and how the mentions of those symbols moved. It makes no behaviour
//! claim: the store carries no body, signature or resolution data, so a
//! changed row is a changed declaration shape, nothing more.
//!
//! Identity is the file path plus the qualified name (enclosing container
//! and declared name) — the strongest join the stored rows offer. A symbol
//! that moved file or was renamed therefore surfaces as a removal plus an
//! addition, never as a guessed match. An identity declared more than once
//! on either side is ambiguous at this tier and is reported as skipped
//! with its reason, so `offered + skipped == total` holds by construction.
//!
//! The receipt is a pure function of the two snapshots: every list is
//! sorted, the precision is the weakest tier carried by the inputs, and
//! `content_hash` is the SHA-256 of the canonical JSON with the hash field
//! blanked. Same inputs, same receipt bytes.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use memnoth_codegraph::precision::Precision;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::kg_precision;
use super::store::{Graph, RefRow, SymbolRow};

/// One declaration as stored in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SymbolSnapshot {
    /// Declared name.
    pub name: String,
    /// Declaration kind.
    pub kind: String,
    /// Defining file, workspace-relative.
    pub path: String,
    /// Declaration line.
    pub line: usize,
    /// Line the declaration closes on.
    pub end_line: usize,
    /// Enclosing declaration, when known.
    pub container: Option<String>,
    /// Whether the declaration is exported from its file.
    pub exported: bool,
}

impl SymbolSnapshot {
    /// Read one stored symbol row.
    #[allow(dead_code)] // reached through `from_graph`; see there
    pub(crate) fn from_row(row: &SymbolRow) -> Self {
        Self {
            name: row.name.clone(),
            kind: row.kind.clone(),
            path: row.path.clone(),
            line: row.line,
            end_line: row.end_line,
            container: row.container.clone(),
            exported: row.exported,
        }
    }

    /// The identity this declaration is matched by across snapshots.
    pub fn identity(&self) -> SymbolIdentity {
        SymbolIdentity {
            path: self.path.clone(),
            container: self.container.clone(),
            name: self.name.clone(),
        }
    }
}

/// One mention row as stored in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefSnapshot {
    /// Name mentioned.
    pub name: String,
    /// File the mention is in.
    pub path: String,
    /// Line the mention is on.
    pub line: usize,
    /// Enclosing declaration at that line, when known.
    pub container: Option<String>,
}

impl RefSnapshot {
    /// Read one stored reference row.
    #[allow(dead_code)] // reached through `from_graph`; see there
    pub(crate) fn from_row(row: &RefRow) -> Self {
        Self {
            name: row.name.clone(),
            path: row.path.clone(),
            line: row.line,
            container: row.container.clone(),
        }
    }
}

/// The join key for a symbol across snapshots: path, name, container.
///
/// Line, kind and exported are attributes of a declaration, not identity,
/// so a change to any of them is a `changed` row rather than a
/// removal-plus-addition. Field order is the sort order: by file, then
/// declared name, then enclosing container.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct SymbolIdentity {
    /// Defining file, workspace-relative.
    pub path: String,
    /// Declared name.
    pub name: String,
    /// Enclosing declaration, when known.
    pub container: Option<String>,
}

impl SymbolIdentity {
    /// `container::name`, or just `name` at top level.
    pub fn qualified_name(&self) -> String {
        match &self.container {
            Some(container) => format!("{container}::{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// One whole-graph snapshot: the pure input to [`semantic_diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphSnapshot {
    /// Caller-supplied revision label, carried into the receipt verbatim.
    pub label: String,
    /// Tier the edges in this snapshot were produced at.
    pub precision: Precision,
    /// Declarations, sorted by identity then position.
    pub symbols: Vec<SymbolSnapshot>,
    /// Mentions, sorted and deduplicated.
    pub references: Vec<RefSnapshot>,
}

impl GraphSnapshot {
    /// Build a snapshot from parts, applying the canonical sort so input
    /// order cannot leak into the receipt.
    pub fn new(
        label: impl Into<String>,
        precision: Precision,
        mut symbols: Vec<SymbolSnapshot>,
        mut references: Vec<RefSnapshot>,
    ) -> Self {
        symbols.sort_by(|a, b| {
            a.identity()
                .cmp(&b.identity())
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.end_line.cmp(&b.end_line))
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| a.exported.cmp(&b.exported))
        });
        references.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.container.cmp(&b.container))
        });
        references.dedup();
        Self {
            label: label.into(),
            precision,
            symbols,
            references,
        }
    }

    /// Read a snapshot out of an existing graph through the store queries.
    ///
    /// Declarations come from `all_symbols`; mentions come from `refs_for`
    /// over the declared names, sized one past the stored row count so the
    /// slice is never silently truncated by the query limit.
    #[allow(dead_code)] // slice 2's verb/tool is the caller; tests exercise it here
    pub(crate) fn from_graph(
        graph: &Graph,
        label: impl Into<String>,
        precision: Precision,
    ) -> Result<Self> {
        let symbols: Vec<SymbolSnapshot> = graph
            .all_symbols()?
            .iter()
            .map(SymbolSnapshot::from_row)
            .collect();
        let names: Vec<String> = graph.symbol_names()?.into_iter().collect();
        let limit = graph.counts()?.references + 1;
        let references: Vec<RefSnapshot> = graph
            .refs_for(&names, limit)?
            .iter()
            .map(RefSnapshot::from_row)
            .collect();
        Ok(Self::new(label, precision, symbols, references))
    }
}

/// A stored attribute that differs between two matched declarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangedField {
    /// The declaration kind differs.
    Kind,
    /// The exported flag differs.
    Exported,
    /// The declaration line differs.
    Line,
    /// The closing line differs.
    EndLine,
}

/// One identity present on both sides with differing stored attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChangedSymbol {
    /// The matched identity.
    pub identity: SymbolIdentity,
    /// The declaration as it stood in the base snapshot.
    pub before: SymbolSnapshot,
    /// The declaration as it stands in the head snapshot.
    pub after: SymbolSnapshot,
    /// Which stored attributes differ, in fixed declaration order.
    pub changed_fields: Vec<ChangedField>,
    /// True when only position moved: the shape is identical, the lines
    /// shifted. Kept apart so a line insertion above a symbol is not read
    /// as a change to the symbol itself.
    pub position_only: bool,
}

/// Why an identity was not offered for classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The identity is declared more than once on one side, and the stored
    /// rows carry nothing (no signature, no body) to say which declaration
    /// the other side's row corresponds to.
    AmbiguousIdentity,
}

/// An identity counted in `total` but in neither added, removed, changed
/// nor unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedSymbol {
    /// The ambiguous identity.
    pub identity: SymbolIdentity,
    /// Why it was skipped.
    pub reason: SkipReason,
    /// Declarations carrying this identity in the base snapshot.
    pub base_count: usize,
    /// Declarations carrying this identity in the head snapshot.
    pub head_count: usize,
}

/// One mention of a changed symbol, by place.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ImpactRef {
    /// File the mention is in.
    pub path: String,
    /// Line the mention is on.
    pub line: usize,
    /// Enclosing declaration at that line, when known.
    pub container: Option<String>,
}

/// How the mentions of one added, removed or changed symbol moved.
///
/// Mentions join by name — that is all the stored graph knows — so this delta
/// is a statement about the name's mentions, labelled with the receipt's
/// precision tier, not about resolved callers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImpactDelta {
    /// The symbol whose mentions moved.
    pub identity: SymbolIdentity,
    /// Mentions present in the head snapshot only, sorted.
    pub gained: Vec<ImpactRef>,
    /// Mentions present in the base snapshot only, sorted.
    pub lost: Vec<ImpactRef>,
    /// Mentions present in both snapshots.
    pub unchanged_count: usize,
    /// Mentions of the name in the base snapshot.
    pub base_references: usize,
    /// Mentions of the name in the head snapshot.
    pub head_references: usize,
}

/// The counts every receipt carries beside its rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct SemanticDiffCounts {
    /// Declarations in the base snapshot.
    pub base_symbols: usize,
    /// Declarations in the head snapshot.
    pub head_symbols: usize,
    /// Mention rows in the base snapshot.
    pub base_references: usize,
    /// Mention rows in the head snapshot.
    pub head_references: usize,
    /// Identities only in the head snapshot.
    pub added: usize,
    /// Identities only in the base snapshot.
    pub removed: usize,
    /// Identities on both sides with differing attributes.
    pub changed: usize,
    /// Identities on both sides, identical.
    pub unchanged: usize,
    /// Identities classified into exactly one of the four buckets above.
    pub offered: usize,
    /// Identities skipped with a reason.
    pub skipped: usize,
    /// Distinct identities in the union of both snapshots.
    /// Always `offered + skipped`.
    pub total: usize,
    /// Mention rows (both snapshots) whose name no declaration in the same
    /// snapshot carries. Counted, never silently dropped.
    pub unattributed_references: usize,
}

/// The deterministic receipt for one snapshot pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SemanticDiffReceipt {
    /// Label of the base snapshot, as supplied by the caller.
    pub base_label: String,
    /// Label of the head snapshot, as supplied by the caller.
    pub head_label: String,
    /// Weakest precision tier present in either input.
    pub precision: Precision,
    /// Precision tier carried by the base snapshot.
    pub base_precision: Precision,
    /// Precision tier carried by the head snapshot.
    pub head_precision: Precision,
    /// Declarations only in the head snapshot, sorted by identity.
    pub added: Vec<SymbolSnapshot>,
    /// Declarations only in the base snapshot, sorted by identity.
    pub removed: Vec<SymbolSnapshot>,
    /// Matched identities with differing attributes, sorted by identity.
    pub changed: Vec<ChangedSymbol>,
    /// Matched identities, identical on both sides, sorted.
    pub unchanged: Vec<SymbolIdentity>,
    /// Mention movement for every added, removed and changed symbol,
    /// sorted by identity. Unchanged and skipped symbols have no row.
    pub impact: Vec<ImpactDelta>,
    /// Identities not classified, each with its reason, sorted.
    pub skipped: Vec<SkippedSymbol>,
    /// Row counts and the offered/skipped accounting.
    pub counts: SemanticDiffCounts,
    /// SHA-256 of the canonical JSON with this field blanked.
    pub content_hash: String,
}

impl SemanticDiffReceipt {
    /// The canonical JSON form: struct field order, sorted lists, no
    /// timestamps. Two receipts from the same inputs serialise identically.
    pub fn to_canonical_json(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }

    /// Recompute the hash over this receipt's own content and compare.
    pub fn verify_content_hash(&self) -> bool {
        content_hash(self) == self.content_hash
    }
}

/// SHA-256 of the canonical JSON with `content_hash` blanked.
fn content_hash(receipt: &SemanticDiffReceipt) -> String {
    let mut probe = receipt.clone();
    probe.content_hash = String::new();
    let bytes = serde_json::to_vec(&probe).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}

/// Mentions of `name` in one snapshot, as a set of places.
fn impact_refs(snapshot: &GraphSnapshot, name: &str) -> BTreeSet<ImpactRef> {
    snapshot
        .references
        .iter()
        .filter(|reference| reference.name == name)
        .map(|reference| ImpactRef {
            path: reference.path.clone(),
            line: reference.line,
            container: reference.container.clone(),
        })
        .collect()
}

/// Mention rows whose name the same snapshot never declares.
fn unattributed(snapshot: &GraphSnapshot) -> usize {
    let declared: BTreeSet<&str> = snapshot
        .symbols
        .iter()
        .map(|symbol| symbol.name.as_str())
        .collect();
    snapshot
        .references
        .iter()
        .filter(|reference| !declared.contains(reference.name.as_str()))
        .count()
}

/// The structural diff of two snapshots: added, removed and changed symbols
/// by identity, the mention delta for each, and the receipt accounting.
///
/// Pure and infallible: no clocks, no I/O, no iteration-order dependence.
/// Declarations of one snapshot grouped by identity, each group in the
/// snapshot's canonical order.
fn group_by_identity<'a>(
    snapshot: &'a GraphSnapshot,
) -> BTreeMap<SymbolIdentity, Vec<&'a SymbolSnapshot>> {
    let mut groups: BTreeMap<SymbolIdentity, Vec<&'a SymbolSnapshot>> = BTreeMap::new();
    for symbol in &snapshot.symbols {
        groups.entry(symbol.identity()).or_default().push(symbol);
    }
    groups
}

pub fn semantic_diff(base: &GraphSnapshot, head: &GraphSnapshot) -> SemanticDiffReceipt {
    let base_groups = group_by_identity(base);
    let head_groups = group_by_identity(head);

    let identities: BTreeSet<&SymbolIdentity> =
        base_groups.keys().chain(head_groups.keys()).collect();

    let mut added: Vec<SymbolSnapshot> = Vec::new();
    let mut removed: Vec<SymbolSnapshot> = Vec::new();
    let mut changed: Vec<ChangedSymbol> = Vec::new();
    let mut unchanged: Vec<SymbolIdentity> = Vec::new();
    let mut impact: Vec<ImpactDelta> = Vec::new();
    let mut skipped: Vec<SkippedSymbol> = Vec::new();

    for identity in &identities {
        let before: &[&SymbolSnapshot] = base_groups.get(*identity).map_or(&[], Vec::as_slice);
        let after: &[&SymbolSnapshot] = head_groups.get(*identity).map_or(&[], Vec::as_slice);

        // More than one declaration carries this identity on a side, and the
        // stored rows offer nothing to pair them by. Skipped, not guessed.
        if before.len() > 1 || after.len() > 1 {
            skipped.push(SkippedSymbol {
                identity: (*identity).clone(),
                reason: SkipReason::AmbiguousIdentity,
                base_count: before.len(),
                head_count: after.len(),
            });
            continue;
        }

        let matched_before: Option<&SymbolSnapshot> = before.first().copied();
        let matched_after: Option<&SymbolSnapshot> = after.first().copied();
        let is_changed = match (matched_before, matched_after) {
            (Some(before_row), Some(after_row)) => {
                let mut fields = Vec::new();
                if before_row.kind != after_row.kind {
                    fields.push(ChangedField::Kind);
                }
                if before_row.exported != after_row.exported {
                    fields.push(ChangedField::Exported);
                }
                if before_row.line != after_row.line {
                    fields.push(ChangedField::Line);
                }
                if before_row.end_line != after_row.end_line {
                    fields.push(ChangedField::EndLine);
                }
                if fields.is_empty() {
                    unchanged.push((*identity).clone());
                    false
                } else {
                    let position_only = fields
                        .iter()
                        .all(|field| matches!(field, ChangedField::Line | ChangedField::EndLine));
                    changed.push(ChangedSymbol {
                        identity: (*identity).clone(),
                        before: before_row.clone(),
                        after: after_row.clone(),
                        changed_fields: fields,
                        position_only,
                    });
                    true
                }
            }
            (Some(before_row), None) => {
                removed.push(before_row.clone());
                true
            }
            (None, Some(after_row)) => {
                added.push(after_row.clone());
                true
            }
            (None, None) => false,
        };

        if is_changed {
            let base_refs = impact_refs(base, &identity.name);
            let head_refs = impact_refs(head, &identity.name);
            impact.push(ImpactDelta {
                identity: (*identity).clone(),
                gained: head_refs.difference(&base_refs).cloned().collect(),
                lost: base_refs.difference(&head_refs).cloned().collect(),
                unchanged_count: base_refs.intersection(&head_refs).count(),
                base_references: base_refs.len(),
                head_references: head_refs.len(),
            });
        }
    }

    let offered = added.len() + removed.len() + changed.len() + unchanged.len();
    let counts = SemanticDiffCounts {
        base_symbols: base.symbols.len(),
        head_symbols: head.symbols.len(),
        base_references: base.references.len(),
        head_references: head.references.len(),
        added: added.len(),
        removed: removed.len(),
        changed: changed.len(),
        unchanged: unchanged.len(),
        offered,
        skipped: skipped.len(),
        total: identities.len(),
        unattributed_references: unattributed(base) + unattributed(head),
    };

    let mut receipt = SemanticDiffReceipt {
        base_label: base.label.clone(),
        head_label: head.label.clone(),
        precision: base.precision.weakest(head.precision),
        base_precision: base.precision,
        head_precision: head.precision,
        added,
        removed,
        changed,
        unchanged,
        impact,
        skipped,
        counts,
        content_hash: String::new(),
    };
    receipt.content_hash = content_hash(&receipt);
    receipt
}

/// [`semantic_diff`] over two stored graphs, read through the store queries.
///
/// Both snapshots are labelled with the tier this build's graph scanner
/// honestly earns ([`kg_precision`]), never the strongest compiled-in tier.
/// Crate-visible because [`Graph`] itself is: slice 2's verb and tool are
/// the callers this is for.
#[allow(dead_code)] // slice 2's verb/tool is the caller; tests exercise it here
pub(crate) fn semantic_diff_graphs(
    base: &Graph,
    head: &Graph,
    base_label: impl Into<String>,
    head_label: impl Into<String>,
) -> Result<SemanticDiffReceipt> {
    let base = GraphSnapshot::from_graph(base, base_label, kg_precision())?;
    let head = GraphSnapshot::from_graph(head, head_label, kg_precision())?;
    Ok(semantic_diff(&base, &head))
}

/// Counts-only view of a [`SemanticDiffReceipt`]: the row counts a caller
/// needs without carrying the receipt's lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct DiffSummary {
    /// Declarations only in the head snapshot (`receipt.added` rows).
    pub added: usize,
    /// Declarations only in the base snapshot (`receipt.removed` rows).
    pub removed: usize,
    /// Matched identities with differing attributes (`receipt.changed` rows).
    pub changed: usize,
    /// Renames identified by identity matching. Always zero for a receipt
    /// from [`semantic_diff`]: a rename changes the identity (path or
    /// qualified name), so it surfaces as one removal plus one addition
    /// and is never guessed into a rename.
    pub renamed: usize,
}

/// Summarize a receipt into its added, removed, changed and renamed counts.
///
/// Pure: the counts are the lengths of the receipt's own rows, matching
/// `receipt.counts.added` / `removed` / `changed`. There is no renamed
/// row in a receipt to count — see [`DiffSummary::renamed`].
#[allow(dead_code)] // a later slice wires this into rendering; tests exercise it here
pub fn summarize_diff(diff: &SemanticDiffReceipt) -> DiffSummary {
    DiffSummary {
        added: diff.added.len(),
        removed: diff.removed.len(),
        changed: diff.changed.len(),
        renamed: 0,
    }
}

/// Render a summary as deterministic text: one `name: count` line per
/// count, in field order, each line newline-terminated.
#[allow(dead_code)] // a later slice wires this into rendering; tests exercise it here
pub fn render_summary_text(summary: &DiffSummary) -> String {
    format!(
        "added: {}\nremoved: {}\nchanged: {}\nrenamed: {}\n",
        summary.added, summary.removed, summary.changed, summary.renamed
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::extract::ExtractedSymbol;
    use super::*;

    /// One fixture file and its declarations.
    type SymFile<'a> = (&'a str, &'a [ExtractedSymbol]);
    /// One fixture mention: name, line, enclosing declaration.
    type MentionRow<'a> = (&'a str, usize, Option<&'a str>);
    /// One fixture file and its mentions.
    type RefFile<'a> = (&'a str, &'a [MentionRow<'a>]);

    fn sym(
        name: &str,
        kind: &'static str,
        line: usize,
        container: Option<&str>,
        exported: bool,
    ) -> ExtractedSymbol {
        ExtractedSymbol {
            name: name.into(),
            kind,
            line,
            end_line: line + 2,
            container: container.map(Into::into),
            exported,
        }
    }

    /// A tiny fixture graph written through the same store writes the
    /// indexer uses, so the diff reads exactly what production reads.
    fn write_graph(path: &Path, files: &[SymFile<'_>], refs: &[RefFile<'_>]) -> Graph {
        let graph = Graph::open(path).unwrap();
        for (file, symbols) in files {
            graph.insert_symbols(file, symbols).unwrap();
        }
        for (file, rows) in refs {
            let owned: Vec<(String, usize, Option<String>)> = rows
                .iter()
                .map(|(name, line, container)| (name.to_string(), *line, container.map(Into::into)))
                .collect();
            graph.insert_refs(file, &owned).unwrap();
        }
        graph
    }

    fn snapshot(graph: &Graph, label: &str, precision: Precision) -> GraphSnapshot {
        GraphSnapshot::from_graph(graph, label, precision).unwrap()
    }

    #[test]
    fn structural_diff_reports_added_removed_and_changed_by_identity() {
        let dir = tempfile::tempdir().unwrap();
        // Inserted out of order on purpose: the receipt must come out sorted.
        let base = write_graph(
            &dir.path().join("base.db"),
            &[
                ("src/b.rs", &[sym("gone", "fn", 3, None, false)]),
                (
                    "src/a.rs",
                    &[
                        sym("beta", "fn", 20, None, false),
                        sym("stable", "fn", 1, None, true),
                        sym("alpha", "fn", 10, Some("Outer"), true),
                    ],
                ),
            ],
            &[
                (
                    "src/c.rs",
                    &[("beta", 4, Some("caller")), ("alpha", 2, None)],
                ),
                ("src/b.rs", &[("beta", 3, None)]),
            ],
        );
        let head = write_graph(
            &dir.path().join("head.db"),
            &[
                (
                    "src/a.rs",
                    &[
                        sym("alpha", "fn", 13, Some("Outer"), true),
                        sym("stable", "fn", 1, None, true),
                        sym("beta", "method", 20, None, true),
                    ],
                ),
                ("src/b.rs", &[sym("newbie", "fn", 3, None, false)]),
            ],
            &[
                ("src/d.rs", &[("beta", 7, Some("caller"))]),
                ("src/b.rs", &[("beta", 3, None), ("alpha", 2, None)]),
            ],
        );

        let receipt = semantic_diff(
            &snapshot(&base, "base", Precision::Lexical),
            &snapshot(&head, "head", Precision::TreeSitter),
        );

        // Precision is carried from the inputs and composed weakest-first.
        assert_eq!(receipt.base_precision, Precision::Lexical);
        assert_eq!(receipt.head_precision, Precision::TreeSitter);
        assert_eq!(receipt.precision, Precision::Lexical);
        assert_eq!(receipt.base_label, "base");
        assert_eq!(receipt.head_label, "head");

        let added_names: Vec<&str> = receipt.added.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(added_names, ["newbie"]);
        let removed_names: Vec<&str> = receipt.removed.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(removed_names, ["gone"]);

        // `alpha` only moved down three lines; `beta` changed kind and
        // exported. Both are `changed`, never a removal-plus-addition.
        let changed_names: Vec<&str> = receipt
            .changed
            .iter()
            .map(|change| change.identity.name.as_str())
            .collect();
        assert_eq!(changed_names, ["alpha", "beta"]);
        let alpha = &receipt.changed[0];
        assert_eq!(alpha.identity.qualified_name(), "Outer::alpha");
        assert_eq!(
            alpha.changed_fields,
            [ChangedField::Line, ChangedField::EndLine]
        );
        assert!(alpha.position_only);
        assert_eq!((alpha.before.line, alpha.after.line), (10, 13));
        let beta = &receipt.changed[1];
        assert_eq!(
            beta.changed_fields,
            [ChangedField::Kind, ChangedField::Exported]
        );
        assert!(!beta.position_only);

        let unchanged_names: Vec<&str> = receipt
            .unchanged
            .iter()
            .map(|identity| identity.name.as_str())
            .collect();
        assert_eq!(unchanged_names, ["stable"]);

        // Impact delta follows the mentions of the changed names only.
        let beta_impact = receipt
            .impact
            .iter()
            .find(|delta| delta.identity.name == "beta")
            .expect("beta carries an impact row");
        assert_eq!(beta_impact.base_references, 2);
        assert_eq!(beta_impact.head_references, 2);
        assert_eq!(beta_impact.unchanged_count, 1);
        assert_eq!(beta_impact.lost.len(), 1);
        assert_eq!(beta_impact.lost[0].path, "src/c.rs");
        assert_eq!(beta_impact.lost[0].line, 4);
        assert_eq!(beta_impact.gained.len(), 1);
        assert_eq!(beta_impact.gained[0].path, "src/d.rs");
        assert_eq!(beta_impact.gained[0].line, 7);
        // `stable` is unchanged and `gone`/`newbie` have no mentions, but
        // every classified-as-changed identity still carries its row.
        assert!(receipt.impact.iter().all(|d| d.identity.name != "stable"));
        assert_eq!(receipt.impact.len(), 4);

        let counts = receipt.counts;
        assert_eq!(counts.base_symbols, 4);
        assert_eq!(counts.head_symbols, 4);
        assert_eq!(counts.added, 1);
        assert_eq!(counts.removed, 1);
        assert_eq!(counts.changed, 2);
        assert_eq!(counts.unchanged, 1);
        assert_eq!(counts.skipped, 0);
        assert_eq!(counts.total, 5);
        assert_eq!(counts.offered + counts.skipped, counts.total);
        assert_eq!(counts.unattributed_references, 0);
        assert!(receipt.verify_content_hash());
    }

    #[test]
    fn same_inputs_produce_identical_receipts_regardless_of_insert_order() {
        let dir = tempfile::tempdir().unwrap();
        let base_files: &[SymFile<'_>] = &[
            (
                "src/a.rs",
                &[
                    sym("alpha", "fn", 1, None, true),
                    sym("beta", "fn", 9, None, false),
                ],
            ),
            ("src/b.rs", &[sym("gone", "fn", 3, None, false)]),
        ];
        let head_files: &[SymFile<'_>] = &[(
            "src/a.rs",
            &[
                sym("alpha", "fn", 1, None, true),
                sym("beta", "fn", 12, None, false),
            ],
        )];
        let base_refs: &[RefFile<'_>] = &[("src/c.rs", &[("beta", 5, None), ("alpha", 6, None)])];
        let head_refs: &[RefFile<'_>] = &[("src/c.rs", &[("alpha", 6, None), ("beta", 8, None)])];

        let first = semantic_diff(
            &snapshot(
                &write_graph(&dir.path().join("b1.db"), base_files, base_refs),
                "base",
                Precision::Lexical,
            ),
            &snapshot(
                &write_graph(&dir.path().join("h1.db"), head_files, head_refs),
                "head",
                Precision::Lexical,
            ),
        );

        // The same graphs rebuilt with every insertion reversed.
        let base_files_2: &[SymFile<'_>] = &[
            ("src/b.rs", &[sym("gone", "fn", 3, None, false)]),
            (
                "src/a.rs",
                &[
                    sym("beta", "fn", 9, None, false),
                    sym("alpha", "fn", 1, None, true),
                ],
            ),
        ];
        let head_files_2: &[SymFile<'_>] = &[(
            "src/a.rs",
            &[
                sym("beta", "fn", 12, None, false),
                sym("alpha", "fn", 1, None, true),
            ],
        )];
        let base_refs_2: &[RefFile<'_>] = &[("src/c.rs", &[("alpha", 6, None), ("beta", 5, None)])];
        let head_refs_2: &[RefFile<'_>] = &[("src/c.rs", &[("beta", 8, None), ("alpha", 6, None)])];

        let second = semantic_diff(
            &snapshot(
                &write_graph(&dir.path().join("b2.db"), base_files_2, base_refs_2),
                "base",
                Precision::Lexical,
            ),
            &snapshot(
                &write_graph(&dir.path().join("h2.db"), head_files_2, head_refs_2),
                "head",
                Precision::Lexical,
            ),
        );

        assert_eq!(first, second);
        assert_eq!(
            first.to_canonical_json().unwrap(),
            second.to_canonical_json().unwrap()
        );
        assert_eq!(first.content_hash, second.content_hash);
        assert_eq!(first.content_hash.len(), 64);
        assert!(first.verify_content_hash());

        // A tampered receipt fails verification instead of passing silently.
        let mut tampered = first.clone();
        tampered.unchanged.pop();
        assert!(!tampered.verify_content_hash());
    }

    #[test]
    fn empty_against_empty_is_an_empty_receipt_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let base = Graph::open(&dir.path().join("base.db")).unwrap();
        let head = Graph::open(&dir.path().join("head.db")).unwrap();

        let receipt = semantic_diff_graphs(&base, &head, "base", "head").unwrap();

        assert!(receipt.added.is_empty());
        assert!(receipt.removed.is_empty());
        assert!(receipt.changed.is_empty());
        assert!(receipt.unchanged.is_empty());
        assert!(receipt.impact.is_empty());
        assert!(receipt.skipped.is_empty());
        assert_eq!(receipt.counts.total, 0);
        assert_eq!(receipt.counts.offered, 0);
        assert_eq!(receipt.counts.skipped, 0);
        assert_eq!(
            receipt.counts.offered + receipt.counts.skipped,
            receipt.counts.total
        );
        assert_eq!(receipt.precision, Precision::Lexical);
        assert!(receipt.verify_content_hash());
        let json = receipt.to_canonical_json().unwrap();
        assert!(json.contains("\"added\":[]"), "{json}");
    }

    #[test]
    fn an_identity_declared_twice_is_skipped_not_guessed() {
        let dir = tempfile::tempdir().unwrap();
        let base = write_graph(
            &dir.path().join("base.db"),
            &[(
                "src/a.rs",
                &[
                    sym("dup", "fn", 1, None, false),
                    sym("stable", "fn", 20, None, true),
                    sym("dup", "fn", 9, None, false),
                ],
            )],
            &[],
        );
        let head = write_graph(
            &dir.path().join("head.db"),
            &[(
                "src/a.rs",
                &[
                    sym("dup", "fn", 1, None, false),
                    sym("stable", "fn", 20, None, true),
                ],
            )],
            &[],
        );

        let receipt = semantic_diff(
            &snapshot(&base, "base", Precision::Lexical),
            &snapshot(&head, "head", Precision::Lexical),
        );

        assert_eq!(receipt.skipped.len(), 1);
        let skipped = &receipt.skipped[0];
        assert_eq!(skipped.identity.name, "dup");
        assert_eq!(skipped.identity.path, "src/a.rs");
        assert_eq!(skipped.reason, SkipReason::AmbiguousIdentity);
        assert_eq!(skipped.base_count, 2);
        assert_eq!(skipped.head_count, 1);

        // The ambiguous identity appears in no classification bucket and
        // carries no impact row; the unambiguous one still classifies.
        assert!(receipt.added.iter().all(|s| s.name != "dup"));
        assert!(receipt.removed.iter().all(|s| s.name != "dup"));
        assert!(receipt.changed.iter().all(|c| c.identity.name != "dup"));
        assert!(receipt.unchanged.iter().all(|i| i.name != "dup"));
        assert!(receipt.impact.iter().all(|d| d.identity.name != "dup"));
        assert_eq!(receipt.unchanged.len(), 1);
        assert_eq!(receipt.unchanged[0].name, "stable");

        assert_eq!(receipt.counts.total, 2);
        assert_eq!(receipt.counts.offered, 1);
        assert_eq!(receipt.counts.skipped, 1);
        assert_eq!(
            receipt.counts.offered + receipt.counts.skipped,
            receipt.counts.total
        );
    }

    #[test]
    fn summary_counts_match_the_receipt_rows() {
        let dir = tempfile::tempdir().unwrap();
        let base = write_graph(
            &dir.path().join("base.db"),
            &[
                ("src/b.rs", &[sym("gone", "fn", 3, None, false)]),
                (
                    "src/a.rs",
                    &[
                        sym("beta", "fn", 20, None, false),
                        sym("stable", "fn", 1, None, true),
                        sym("alpha", "fn", 10, Some("Outer"), true),
                    ],
                ),
            ],
            &[],
        );
        let head = write_graph(
            &dir.path().join("head.db"),
            &[
                (
                    "src/a.rs",
                    &[
                        sym("alpha", "fn", 13, Some("Outer"), true),
                        sym("stable", "fn", 1, None, true),
                        sym("beta", "method", 20, None, true),
                    ],
                ),
                ("src/b.rs", &[sym("newbie", "fn", 3, None, false)]),
            ],
            &[],
        );

        let receipt = semantic_diff(
            &snapshot(&base, "base", Precision::Lexical),
            &snapshot(&head, "head", Precision::Lexical),
        );
        let summary = summarize_diff(&receipt);

        assert_eq!(
            summary,
            DiffSummary {
                added: 1,
                removed: 1,
                changed: 2,
                renamed: 0,
            }
        );
        assert_eq!(summary.added, receipt.counts.added);
        assert_eq!(summary.removed, receipt.counts.removed);
        assert_eq!(summary.changed, receipt.counts.changed);

        let expected = "added: 1\nremoved: 1\nchanged: 2\nrenamed: 0\n";
        assert_eq!(render_summary_text(&summary), expected);
        // Same summary, same bytes: rendering carries no hidden state.
        assert_eq!(render_summary_text(&summary), expected);
    }

    #[test]
    fn empty_diff_summarizes_to_zeroes() {
        let receipt = semantic_diff(
            &GraphSnapshot::new("base", Precision::Lexical, Vec::new(), Vec::new()),
            &GraphSnapshot::new("head", Precision::Lexical, Vec::new(), Vec::new()),
        );

        let summary = summarize_diff(&receipt);

        assert_eq!(summary, DiffSummary::default());
        assert_eq!(
            summary,
            DiffSummary {
                added: 0,
                removed: 0,
                changed: 0,
                renamed: 0,
            }
        );
        assert_eq!(
            render_summary_text(&summary),
            "added: 0\nremoved: 0\nchanged: 0\nrenamed: 0\n"
        );
    }

    #[test]
    fn a_rename_surfaces_as_added_plus_removed_never_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let base = write_graph(
            &dir.path().join("base.db"),
            &[("src/a.rs", &[sym("old_name", "fn", 1, None, false)])],
            &[],
        );
        let head = write_graph(
            &dir.path().join("head.db"),
            &[("src/a.rs", &[sym("new_name", "fn", 1, None, false)])],
            &[],
        );

        let receipt = semantic_diff(
            &snapshot(&base, "base", Precision::Lexical),
            &snapshot(&head, "head", Precision::Lexical),
        );
        let summary = summarize_diff(&receipt);

        // Same file, kind and position, new name: identity changed, so the
        // diff reports a removal plus an addition. The summary does not
        // guess that pair back into a rename.
        assert_eq!(
            summary,
            DiffSummary {
                added: 1,
                removed: 1,
                changed: 0,
                renamed: 0,
            }
        );
        assert_eq!(
            render_summary_text(&summary),
            "added: 1\nremoved: 1\nchanged: 0\nrenamed: 0\n"
        );
    }
}
