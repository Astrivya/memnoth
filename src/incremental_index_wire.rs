//! Wave-6 F106 — Wire adapter for [`crate::incremental_index`].
//!
//! The core is pure: it decides what a scan changed, but it opens no file and
//! keeps no state between passes. This module gives it a workspace — a
//! checksummed cache under `.memnoth`, a `(path, content)` scan converted to the
//! core's snapshot shape, and a one-line receipt for the caller.
//!
//! Cache loads fail closed. A damaged cache is an error, never a reason to
//! silently rebuild: losing the fingerprints would make the next pass parse
//! every file while reporting no change.

use std::path::{Path, PathBuf};

use crate::incremental_index::{
    IncrementalIndex, ReconcileReport, RelPath, render_index_delta, snapshot,
};
use anyhow::{Context, Result};

/// The report a reconcile pass returns. This is the core's report, not a second
/// shape: the wire layer adds persistence and formatting, never new fields.
pub type Report = ReconcileReport;

/// Where the snapshot cache for `workspace` lives.
pub fn cache_path(workspace: &Path) -> PathBuf {
    workspace.join(".memnoth").join("incremental-index.json")
}

/// Reconcile a full workspace scan against the persisted snapshot.
///
/// `files` is the scan the caller already performed: workspace-relative paths
/// paired with their current bytes. The core hashes those bytes, so a watcher
/// notification that turned out to be a no-op is skipped here as well.
///
/// The first call creates the cache; later calls load and extend it. A cache
/// that fails validation is returned as an error and left untouched — there is
/// deliberately no rebuild fallback.
pub fn reconcile_from_scan(workspace: &Path, files: &[(RelPath, String)]) -> Result<Report> {
    let path = cache_path(workspace);
    let mut index = if path.is_file() {
        IncrementalIndex::load(&path)
            .with_context(|| format!("opening incremental index cache {}", path.display()))?
    } else {
        IncrementalIndex::new()
    };

    let entries: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect();
    let report = index.reconcile_scan(&snapshot(&entries));
    index
        .save(&path)
        .with_context(|| format!("persisting incremental index cache {}", path.display()))?;
    Ok(report)
}

/// Render a reconcile pass as one line for a log or a terminal.
///
/// The `added/changed/removed` prefix is the core's own `render_index_delta`,
/// so the wire layer cannot drift from the renderer the core tests. The two
/// counts that renderer omits — skipped and invalidated — are appended, and the
/// content root closes the line as a verifiable receipt.
pub fn report_line(report: &Report) -> String {
    format!(
        "{} unchanged={} invalidated={} root={}",
        render_index_delta(
            report.added.len(),
            report.changed.len(),
            report.removed.len()
        ),
        report.unchanged,
        report.invalidated.len(),
        report.root_hash.to_hex()
    )
}
