//! `mn extension new|list|uninstall|doctor` — manage extensions.
//!
//! One extension format: a directory with manifest.json plus agents/, skills/,
//! commands/, hooks/, mcp/, themes/, README.md. Install/uninstall/doctor.

use anyhow::Result;
use serde_json::json;

use crate::context::AppContext;
use crate::output::{ErrorOutcome, Outcome};
use memnoth_skills::extension::ExtensionStore;

/// `mn extension` — dispatch the extension subcommand.
pub fn run(
    ctx: &AppContext,
    action: &crate::cli::ExtensionCommand,
) -> Result<Outcome, ErrorOutcome> {
    match action {
        crate::cli::ExtensionCommand::New(args) => extension_new(ctx, args),
        crate::cli::ExtensionCommand::List(args) => extension_list(args),
        crate::cli::ExtensionCommand::Uninstall(args) => extension_uninstall(args),
        crate::cli::ExtensionCommand::Doctor(args) => extension_doctor(args),
        crate::cli::ExtensionCommand::Run(args) => extension_run(ctx, args),
    }
}

/// `mn extension run <EXT>:<COMMAND>` — print the prompt the command resolves
/// to.
///
/// Printing rather than executing is the honest half: the prompt is the
/// extension's contribution, and running it needs a session. `/ext:<name>` in a
/// session resolves the same file through the same resolver.
fn extension_run(
    ctx: &AppContext,
    args: &crate::cli::ExtensionRunArgs,
) -> Result<Outcome, ErrorOutcome> {
    let prompt = crate::extension_commands::resolve(&ctx.home, &args.command)
        .map_err(|error| ErrorOutcome::from_anyhow(&error))?;
    let text = format!(
        "extension command {}:{} ({} bytes)\n\n{}",
        prompt.extension,
        prompt.name,
        prompt.body.len(),
        prompt.body
    );
    Ok(Outcome::new(
        "extension.run",
        text,
        serde_json::json!({
            "extension": prompt.extension,
            "command": prompt.name,
            "path": prompt.path.display().to_string(),
            "body": prompt.body,
        }),
    ))
}

fn extensions_dir(ctx: &AppContext) -> Result<std::path::PathBuf> {
    Ok(ctx.home.join("extensions"))
}

/// `mn extension new <path>` — install an extension from a directory.
fn extension_new(
    ctx: &AppContext,
    args: &crate::cli::ExtensionNewArgs,
) -> Result<Outcome, ErrorOutcome> {
    let dir = extensions_dir(ctx)?;
    let store = ExtensionStore::new(dir);
    let installed = store
        .install(std::path::Path::new(&args.path))
        .map_err(|e| ErrorOutcome::new(crate::output::ExitCode::Unexpected, format!("{e}")))?;
    let text = format!(
        "extension {}\n  version: {}\n  path: {}\n  installed: agents={} skills={} commands={}\n",
        installed.name,
        installed.version,
        installed.path.display(),
        installed.manifest.agents.len(),
        installed.manifest.skills.len(),
        installed.manifest.commands.len(),
    );
    let data = json!({
        "name": installed.name,
        "version": installed.version,
        "path": installed.path.display().to_string(),
    });
    Ok(Outcome::new("extension.new", text.trim_end(), data))
}

/// `mn extension list` — list installed extensions.
fn extension_list(args: &crate::cli::ExtensionListArgs) -> Result<Outcome, ErrorOutcome> {
    let dir = std::env::var("MEMNOTH_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| dirs::home_dir().unwrap_or_default().join(".memnoth"))
        .join("extensions");
    let store = ExtensionStore::new(dir);
    let list = store
        .list()
        .map_err(|e| ErrorOutcome::new(crate::output::ExitCode::Unexpected, format!("{e}")))?;
    if args.json {
        let data = json!({
            "extensions": list.iter().map(|e| json!({
                "name": e.name,
                "version": e.version,
                "path": e.path.display().to_string(),
            })).collect::<Vec<_>>(),
        });
        return Ok(Outcome::new(
            "extension.list",
            serde_json::to_string_pretty(&data).unwrap(),
            data,
        ));
    }
    let mut text = String::from("extensions\n");
    for e in &list {
        text.push_str(&format!(
            "  {} v{} ({})\n",
            e.name,
            e.version,
            e.path.display()
        ));
    }
    if list.is_empty() {
        text.push_str("  none installed\n");
    }
    Ok(Outcome::new(
        "extension.list",
        text.trim_end(),
        json!({"count": list.len()}),
    ))
}

/// `mn extension uninstall <name>` — remove an extension.
fn extension_uninstall(args: &crate::cli::ExtensionUninstallArgs) -> Result<Outcome, ErrorOutcome> {
    let dir = std::env::var("MEMNOTH_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| dirs::home_dir().unwrap_or_default().join(".memnoth"))
        .join("extensions");
    let store = ExtensionStore::new(dir);
    store
        .uninstall(&args.name)
        .map_err(|e| ErrorOutcome::new(crate::output::ExitCode::Unexpected, format!("{e}")))?;
    Ok(Outcome::new(
        "extension.uninstall",
        format!("extension {} removed", args.name),
        json!({"name": args.name}),
    ))
}

/// `mn extension doctor` — verify installed extension manifests.
fn extension_doctor(args: &crate::cli::ExtensionDoctorArgs) -> Result<Outcome, ErrorOutcome> {
    let dir = std::env::var("MEMNOTH_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| dirs::home_dir().unwrap_or_default().join(".memnoth"))
        .join("extensions");
    let store = ExtensionStore::new(dir);
    let problems = store
        .doctor()
        .map_err(|e| ErrorOutcome::new(crate::output::ExitCode::Unexpected, format!("{e}")))?;
    if args.json {
        let data = json!({
            "problems": problems,
        });
        return Ok(Outcome::new(
            "extension.doctor",
            serde_json::to_string_pretty(&data).unwrap(),
            data,
        ));
    }
    let mut text = String::from("extension doctor\n");
    if problems.is_empty() {
        text.push_str("  all extensions valid\n");
    } else {
        for p in &problems {
            text.push_str(&format!("  {}\n", p));
        }
    }
    Ok(Outcome::new(
        "extension.doctor",
        text.trim_end(),
        json!({"problems": problems.len()}),
    ))
}

/// Render installed extension names as text: one `<name>` line per entry, in
/// input order. Pure — it only formats its input, with no store access and no
/// I/O. An empty slice renders as exactly `no extensions` (no trailing newline).
pub fn render_extension_list(names: &[String]) -> String {
    if names.is_empty() {
        return "no extensions".to_string();
    }
    names.join("\n")
}

/// Counts describing a list of extension names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionStats {
    /// Number of entries, including blanks and duplicates.
    pub total: usize,
    /// Distinct exact non-blank names; duplicates collapse to one.
    pub unique: usize,
    /// Entries that are empty or whitespace-only.
    pub blank: usize,
}

/// Summarize extension names. Pure — it only reads its input, with no store
/// access and no I/O. Every entry counts toward `total`; whitespace-only
/// entries also count toward `blank`; and only distinct, exact, non-blank
/// names count toward `unique` (duplicates count toward `total` but not
/// `unique`).
pub fn extension_stats(names: &[String]) -> ExtensionStats {
    let mut unique = std::collections::HashSet::new();
    let mut blank = 0usize;
    for name in names {
        if name.trim().is_empty() {
            blank += 1;
        } else {
            unique.insert(name.as_str());
        }
    }
    ExtensionStats {
        total: names.len(),
        unique: unique.len(),
        blank,
    }
}

/// Return the trimmed, non-blank extension names in input order. Pure — it
/// only reads its input, with no store access, I/O, or clock. Leading and
/// trailing whitespace is trimmed from each entry; entries that are empty or
/// whitespace-only after trimming are dropped. Duplicates and the exact
/// unicode content of each retained name are preserved.
pub fn non_blank_extensions(names: &[String]) -> Vec<&str> {
    names
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Count entries whose exact non-blank name has already appeared earlier in
/// the slice. Pure — it only reads its input, with no store access, I/O, or
/// clock. Comparison is case-sensitive and uses the exact string, with no
/// trimming or normalization: only an entry exactly equal to an earlier entry
/// counts. Blank (empty or whitespace-only) entries are ignored entirely —
/// they are neither counted nor added to the set of seen names — and the first
/// occurrence of a name is never counted.
pub fn duplicate_extension_count(names: &[String]) -> usize {
    let mut seen = std::collections::HashSet::new();
    let mut duplicates = 0usize;
    for name in names {
        if name.trim().is_empty() {
            continue;
        }
        if !seen.insert(name.as_str()) {
            duplicates += 1;
        }
    }
    duplicates
}

/// Return the indices of the first occurrence of each exact non-blank name,
/// in input order. Pure — it only reads its input, with no store access, I/O,
/// or clock. Comparison is case-sensitive and uses the exact string, with no
/// trimming or normalization: two entries match only when exactly equal.
/// Blank (empty or whitespace-only) entries are ignored entirely — they are
/// neither given an index nor added to the set of seen names. A name that
/// reappears later is skipped; only its earliest index is returned, and that
/// index is the original position in `names` (not a compacted position).
pub fn first_occurrence_indices(names: &[String]) -> Vec<usize> {
    let mut seen = std::collections::HashSet::new();
    let mut indices = Vec::new();
    for (index, name) in names.iter().enumerate() {
        if name.trim().is_empty() {
            continue;
        }
        if seen.insert(name.as_str()) {
            indices.push(index);
        }
    }
    indices
}

/// Return the original position in `names` of the last exact, non-blank match
/// for `name`, or `None` when there is no match. Pure — it only reads its
/// input, with no store access, I/O, or clock. Comparison is case-sensitive
/// and uses the exact string, with no trimming or normalization on either
/// side: an entry matches only when exactly equal to `name`. A blank `name`
/// (empty or whitespace-only) returns `None` immediately. Blank entries in
/// `names` are ignored and can never match a non-blank `name`. When a match
/// exists the index is the highest original position in `names`, not a
/// compacted position.
pub fn last_occurrence_index(names: &[String], name: &str) -> Option<usize> {
    if name.trim().is_empty() {
        return None;
    }
    names
        .iter()
        .rposition(|candidate| !candidate.trim().is_empty() && candidate.as_str() == name)
}

/// Count exact, non-blank entries strictly after `index`. Pure — it only
/// reads its input, with no store access, I/O, or clock. Only original
/// positions greater than `index` are considered; the entry at `index` itself
/// is never counted, and positions are the original ones in `names` (no
/// compaction of blanks). An entry is counted exactly as stored, with no
/// trimming or normalization applied to it; blank (empty or whitespace-only)
/// entries are ignored. An out-of-range `index` (greater than or equal to
/// `names.len()`) returns 0.
pub fn count_after_index(names: &[String], index: usize) -> usize {
    names
        .iter()
        .enumerate()
        .filter(|(position, name)| *position > index && !name.trim().is_empty())
        .count()
}

/// Count exact, non-blank entries that start with `prefix`. Pure — it only
/// reads its input, with no store access, I/O, or clock. Comparison is
/// case-sensitive and uses the exact strings, with no trimming or
/// normalization on either side: an entry is counted only when its exact
/// stored form begins with `prefix`. Blank (empty or whitespace-only) entries
/// are ignored entirely — they are never counted. An empty `prefix` therefore
/// matches every non-blank entry; a whitespace-only `prefix` matches only
/// non-blank entries that literally begin with that whitespace.
pub fn count_with_prefix(names: &[String], prefix: &str) -> usize {
    names
        .iter()
        .filter(|name| !name.trim().is_empty() && name.starts_with(prefix))
        .count()
}

/// Count exact, non-blank entries that end with `suffix`. Pure — it only
/// reads its input, with no store access, I/O, or clock. Comparison is
/// case-sensitive and uses the exact strings, with no trimming or
/// normalization on either side: an entry is counted only when its exact
/// stored form ends with `suffix`. Blank (empty or whitespace-only) entries
/// are ignored entirely — they are never counted. An empty `suffix`
/// therefore matches every non-blank entry; a whitespace-only `suffix`
/// matches only non-blank entries that literally end with that whitespace.
pub fn count_with_suffix(names: &[String], suffix: &str) -> usize {
    names
        .iter()
        .filter(|name| !name.trim().is_empty() && name.ends_with(suffix))
        .count()
}

/// Count exact, non-blank entries that contain `needle` as a case-sensitive
/// substring. Pure — it only reads its input, with no store access, I/O, or
/// clock. Comparison is case-sensitive and uses the exact strings, with no
/// trimming or normalization on either side: an entry is counted only when its
/// exact stored form contains `needle`, wherever the substring occurs.
/// Blank (empty or whitespace-only) entries are ignored entirely — they are
/// never counted. An empty `needle` therefore matches every non-blank entry;
/// a whitespace-only `needle` matches only non-blank entries that literally
/// contain that whitespace.
pub fn count_containing(names: &[String], needle: &str) -> usize {
    names
        .iter()
        .filter(|name| !name.trim().is_empty() && name.contains(needle))
        .count()
}

/// Count entries whose trimmed form is non-empty. Pure — it only reads its
/// input, with no store access, I/O, or clock. An entry counts once as long as
/// anything other than whitespace remains after trimming; empty and
/// whitespace-only entries do not count. Duplicates count individually: this
/// composes `non_blank_extensions` and takes its length, so the result equals
/// the number of entries that helper retains. Unicode whitespace (for example
/// U+2003, U+00A0, U+3000) blanks an entry just as ASCII whitespace does;
/// non-blank unicode text counts normally.
pub fn nonblank_count(names: &[String]) -> usize {
    non_blank_extensions(names).len()
}

/// Return the greatest length, counted in Unicode scalar values, of the exact
/// non-blank names. Pure — it only reads its input, with no store access, I/O,
/// or clock. Length is measured on the exact stored string via
/// `chars().count()` (characters, not bytes), with no trimming or normalization
/// applied: a name like `"  beta  "` counts all of its surrounding spaces.
/// Blank (empty or whitespace-only) entries are ignored entirely — they never
/// contribute a length. An empty slice, or a slice whose every entry is blank,
/// returns 0.
pub fn max_name_length(names: &[String]) -> usize {
    names
        .iter()
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.chars().count())
        .max()
        .unwrap_or(0)
}

/// Return the least length, counted in Unicode scalar values, of the exact
/// non-blank names. Pure — it only reads its input, with no store access, I/O,
/// or clock. Length is measured on the exact stored string via
/// `chars().count()` (characters, not bytes), with no trimming or normalization
/// applied: a name like `"  beta  "` counts all of its surrounding spaces.
/// Blank (empty or whitespace-only) entries are ignored entirely — they never
/// contribute a length. An empty slice, or a slice whose every entry is blank,
/// returns 0.
pub fn min_name_length(names: &[String]) -> usize {
    names
        .iter()
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.chars().count())
        .min()
        .unwrap_or(0)
}

/// Return the `(minimum, maximum)` length, counted in Unicode scalar values,
/// of the exact non-blank names. Pure — it only reads its input, with no store
/// access, I/O, or clock. This composes `min_name_length` and `max_name_length`
/// rather than re-deriving either: the first tuple element is the least length
/// and the second is the greatest, both measured on the exact stored string
/// via `chars().count()` (characters, not bytes), with no trimming or
/// normalization applied, and ignoring blank (empty or whitespace-only)
/// entries entirely. An empty slice, or one whose every entry is blank,
/// returns `(0, 0)`.
pub fn name_length_range(names: &[String]) -> (usize, usize) {
    (min_name_length(names), max_name_length(names))
}

/// Return the integer mean length, counted in Unicode scalar values, of the
/// exact non-blank names. Pure — it only reads its input, with no store access,
/// I/O, or clock. Length is measured on the exact stored string via
/// `chars().count()` (characters, not bytes), with no trimming or normalization
/// applied: a name like `"  beta  "` contributes all of its surrounding
/// spaces. Blank (empty or whitespace-only) entries are ignored entirely —
/// they contribute neither a length nor a count. The mean is integer division
/// (the fractional part is discarded); an empty slice, or a slice whose every
/// entry is blank, returns 0. Duplicates contribute once per entry, so they
/// weigh the mean just as they do for the other length helpers.
pub fn average_name_length(names: &[String]) -> usize {
    let mut total = 0usize;
    let mut count = 0usize;
    for name in names {
        if name.trim().is_empty() {
            continue;
        }
        total += name.chars().count();
        count += 1;
    }
    if count == 0 { 0 } else { total / count }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_extension_list_is_exact_for_mixed_names_in_input_order() {
        let names = vec!["zeta".to_string(), "alpha".to_string(), "mid".to_string()];
        assert_eq!(render_extension_list(&names), "zeta\nalpha\nmid");
    }

    #[test]
    fn render_extension_list_is_exact_for_empty_names() {
        assert_eq!(render_extension_list(&[]), "no extensions");
    }

    #[test]
    fn extension_stats_table_driven() {
        let cases: Vec<(&str, Vec<String>, ExtensionStats)> = vec![
            (
                "empty",
                vec![],
                ExtensionStats {
                    total: 0,
                    unique: 0,
                    blank: 0,
                },
            ),
            (
                "mixed",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                ExtensionStats {
                    total: 3,
                    unique: 3,
                    blank: 0,
                },
            ),
            (
                "duplicate",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                ExtensionStats {
                    total: 3,
                    unique: 2,
                    blank: 0,
                },
            ),
            (
                "blank",
                vec!["alpha".into(), "".into(), "   ".into(), "   ".into()],
                ExtensionStats {
                    total: 4,
                    unique: 1,
                    blank: 3,
                },
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "café".into(),
                    "\u{2003}".into(),
                    "日本語".into(),
                ],
                ExtensionStats {
                    total: 4,
                    unique: 2,
                    blank: 1,
                },
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(extension_stats(&names), expected, "case: {label}");
        }
    }

    #[test]
    fn non_blank_extensions_table_driven() {
        let cases: Vec<(&str, Vec<String>, Vec<&str>)> = vec![
            ("empty", vec![], vec![]),
            (
                "mixed",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                vec!["zeta", "alpha", "mid"],
            ),
            (
                "duplicates",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                vec!["alpha", "alpha", "beta"],
            ),
            (
                "blank whitespace",
                vec![
                    "alpha".into(),
                    "".into(),
                    "   ".into(),
                    "\t".into(),
                    "  beta  ".into(),
                ],
                vec!["alpha", "beta"],
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "café".into(),
                    "\u{2003}".into(),
                    "日本語".into(),
                ],
                vec!["café", "café", "日本語"],
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(non_blank_extensions(&names), expected, "case: {label}");
        }
    }

    #[test]
    fn duplicate_extension_count_table_driven() {
        let cases: Vec<(&str, Vec<String>, usize)> = vec![
            ("empty", vec![], 0),
            (
                "mixed",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                0,
            ),
            (
                "duplicates",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                1,
            ),
            (
                "repeated many",
                vec!["alpha".into(), "alpha".into(), "alpha".into()],
                2,
            ),
            (
                "blanks",
                vec!["alpha".into(), "".into(), "   ".into(), "\t".into()],
                0,
            ),
            (
                "blanks ignored between duplicates",
                vec!["alpha".into(), "".into(), "   ".into(), "alpha".into()],
                1,
            ),
            (
                "case-sensitive",
                vec![
                    "alpha".into(),
                    "Alpha".into(),
                    "ALPHA".into(),
                    "alpha".into(),
                ],
                1,
            ),
            (
                "exact no trim",
                vec![" alpha".into(), "alpha ".into(), " alpha".into()],
                1,
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "café".into(),
                    "\u{2003}".into(),
                    "日本語".into(),
                    "日本語".into(),
                ],
                2,
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(duplicate_extension_count(&names), expected, "case: {label}");
        }
    }

    #[test]
    fn first_occurrence_indices_table_driven() {
        let cases: Vec<(&str, Vec<String>, Vec<usize>)> = vec![
            ("empty", vec![], vec![]),
            (
                "mixed",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                vec![0, 1, 2],
            ),
            (
                "duplicates",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                vec![0, 2],
            ),
            (
                "repeated many",
                vec!["alpha".into(), "alpha".into(), "alpha".into()],
                vec![0],
            ),
            (
                "blanks",
                vec!["alpha".into(), "".into(), "   ".into(), "\t".into()],
                vec![0],
            ),
            (
                "blanks ignored between duplicates",
                vec!["alpha".into(), "".into(), "   ".into(), "alpha".into()],
                vec![0],
            ),
            (
                "indices are original positions",
                vec!["".into(), "alpha".into(), "beta".into(), "alpha".into()],
                vec![1, 2],
            ),
            (
                "case-sensitive",
                vec![
                    "alpha".into(),
                    "Alpha".into(),
                    "ALPHA".into(),
                    "alpha".into(),
                ],
                vec![0, 1, 2],
            ),
            (
                "exact no trim",
                vec![" alpha".into(), "alpha ".into(), " alpha".into()],
                vec![0, 1],
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "café".into(),
                    "\u{2003}".into(),
                    "日本語".into(),
                    "日本語".into(),
                ],
                vec![0, 3],
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(first_occurrence_indices(&names), expected, "case: {label}");
        }
    }

    #[test]
    fn last_occurrence_index_table_driven() {
        let cases: Vec<(&str, Vec<String>, &str, Option<usize>)> = vec![
            ("empty", vec![], "alpha", None),
            ("single match", vec!["alpha".into()], "alpha", Some(0)),
            ("single no match", vec!["alpha".into()], "beta", None),
            (
                "duplicates",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                "alpha",
                Some(1),
            ),
            (
                "repeated many",
                vec!["alpha".into(), "alpha".into(), "alpha".into()],
                "alpha",
                Some(2),
            ),
            ("blank name", vec!["alpha".into(), "beta".into()], "", None),
            (
                "whitespace-only name",
                vec!["alpha".into(), "beta".into()],
                "   ",
                None,
            ),
            (
                "blanks ignored",
                vec!["alpha".into(), "".into(), "   ".into(), "\t".into()],
                "alpha",
                Some(0),
            ),
            (
                "blanks ignored indexes are original positions",
                vec!["".into(), "alpha".into(), "\t".into(), "alpha".into()],
                "alpha",
                Some(3),
            ),
            (
                "case-sensitive alpha",
                vec![
                    "alpha".into(),
                    "Alpha".into(),
                    "ALPHA".into(),
                    "alpha".into(),
                ],
                "alpha",
                Some(3),
            ),
            (
                "case-sensitive Alpha",
                vec![
                    "alpha".into(),
                    "Alpha".into(),
                    "ALPHA".into(),
                    "alpha".into(),
                ],
                "Alpha",
                Some(1),
            ),
            (
                "case-sensitive no match",
                vec!["alpha".into(), "Alpha".into(), "ALPHA".into()],
                "aLpHa",
                None,
            ),
            (
                "exact no trim match",
                vec![" alpha".into(), "alpha ".into(), " alpha".into()],
                " alpha",
                Some(2),
            ),
            (
                "exact no trim no match",
                vec![" alpha".into(), "alpha ".into(), " alpha".into()],
                "alpha",
                None,
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "café".into(),
                    "\u{2003}".into(),
                    "日本語".into(),
                    "日本語".into(),
                ],
                "日本語",
                Some(4),
            ),
            (
                "unicode cafe",
                vec![
                    "café".into(),
                    "café".into(),
                    "\u{2003}".into(),
                    "日本語".into(),
                ],
                "café",
                Some(1),
            ),
        ];
        for (label, names, name, expected) in cases {
            assert_eq!(
                last_occurrence_index(&names, name),
                expected,
                "case: {label}"
            );
        }
    }

    #[test]
    fn count_after_index_table_driven() {
        let cases: Vec<(&str, Vec<String>, usize, usize)> = vec![
            ("empty", vec![], 0, 0),
            (
                "middle",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                1,
                1,
            ),
            (
                "first counts every later entry",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                0,
                2,
            ),
            (
                "last",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                2,
                0,
            ),
            (
                "out-of-range equal to len",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                3,
                0,
            ),
            (
                "out-of-range far",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                99,
                0,
            ),
            (
                "out-of-range usize max",
                vec!["alpha".into()],
                usize::MAX,
                0,
            ),
            (
                "blanks skipped",
                vec![
                    "alpha".into(),
                    "".into(),
                    "   ".into(),
                    "beta".into(),
                    "\t".into(),
                    "gamma".into(),
                ],
                1,
                2,
            ),
            (
                "blank at index itself ignored",
                vec!["alpha".into(), "".into(), "beta".into(), "gamma".into()],
                1,
                2,
            ),
            (
                "exact no trim of retained entries",
                vec![
                    " alpha".into(),
                    "alpha ".into(),
                    " beta".into(),
                    "gamma".into(),
                ],
                0,
                3,
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "café".into(),
                    "\u{2003}".into(),
                    "日本語".into(),
                    "日本語".into(),
                ],
                0,
                3,
            ),
        ];
        for (label, names, index, expected) in cases {
            assert_eq!(count_after_index(&names, index), expected, "case: {label}");
        }
    }

    #[test]
    fn count_with_prefix_table_driven() {
        let cases: Vec<(&str, Vec<String>, &str, usize)> = vec![
            ("empty", vec![], "alpha", 0),
            (
                "mixed",
                vec![
                    "zeta".into(),
                    "alpha".into(),
                    "mid".into(),
                    "alphabet".into(),
                ],
                "alpha",
                2,
            ),
            (
                "blank prefix matches every non-blank entry",
                vec!["alpha".into(), "beta".into(), "".into(), "   ".into()],
                "",
                2,
            ),
            (
                "whitespace-only prefix is not normalized",
                vec!["   x".into(), "x".into(), "  y".into()],
                "   ",
                1,
            ),
            (
                "duplicates each count",
                vec![
                    "alpha-a".into(),
                    "alpha-a".into(),
                    "alpha-b".into(),
                    "beta".into(),
                ],
                "alpha",
                3,
            ),
            (
                "blanks ignored",
                vec![
                    "alpha".into(),
                    "".into(),
                    "   ".into(),
                    "\t".into(),
                    "alpha-x".into(),
                ],
                "alpha",
                2,
            ),
            (
                "case-sensitive",
                vec![
                    "alpha".into(),
                    "Alpha".into(),
                    "ALPHA".into(),
                    "alphabet".into(),
                ],
                "alpha",
                2,
            ),
            (
                "exact no trim",
                vec![" alpha".into(), "alpha ".into(), "alpha".into()],
                "alpha",
                2,
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "café-journal".into(),
                    "日本".into(),
                    "日本語".into(),
                ],
                "café",
                2,
            ),
            (
                "unicode prefix",
                vec!["日本".into(), "日本語".into(), "café".into()],
                "日本",
                2,
            ),
        ];
        for (label, names, prefix, expected) in cases {
            assert_eq!(count_with_prefix(&names, prefix), expected, "case: {label}");
        }
    }

    #[test]
    fn count_with_suffix_table_driven() {
        let cases: Vec<(&str, Vec<String>, &str, usize)> = vec![
            ("empty", vec![], "alpha", 0),
            (
                "mixed",
                vec![
                    "zeta".into(),
                    "alpha".into(),
                    "mid".into(),
                    "beta-alpha".into(),
                ],
                "alpha",
                2,
            ),
            (
                "blank suffix matches every non-blank entry",
                vec!["alpha".into(), "beta".into(), "".into(), "   ".into()],
                "",
                2,
            ),
            (
                "whitespace-only suffix is not normalized",
                vec!["x   ".into(), "x".into(), "y  ".into()],
                "   ",
                1,
            ),
            (
                "duplicates each count",
                vec![
                    "a-alpha".into(),
                    "a-alpha".into(),
                    "b-alpha".into(),
                    "beta".into(),
                ],
                "alpha",
                3,
            ),
            (
                "blanks ignored",
                vec![
                    "alpha".into(),
                    "".into(),
                    "   ".into(),
                    "\t".into(),
                    "beta-alpha".into(),
                ],
                "alpha",
                2,
            ),
            (
                "case-sensitive",
                vec![
                    "alpha".into(),
                    "Alpha".into(),
                    "ALPHA".into(),
                    "beta-alpha".into(),
                ],
                "alpha",
                2,
            ),
            (
                "exact no trim",
                vec!["alpha ".into(), " alpha".into(), "alpha".into()],
                "alpha",
                2,
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "journal-café".into(),
                    "日本".into(),
                    "日本語".into(),
                ],
                "café",
                2,
            ),
            (
                "unicode suffix",
                vec!["日本".into(), "日本語".into(), "café".into()],
                "語",
                1,
            ),
        ];
        for (label, names, suffix, expected) in cases {
            assert_eq!(count_with_suffix(&names, suffix), expected, "case: {label}");
        }
    }

    #[test]
    fn count_containing_table_driven() {
        let cases: Vec<(&str, Vec<String>, &str, usize)> = vec![
            ("empty", vec![], "alpha", 0),
            (
                "mixed",
                vec![
                    "zeta".into(),
                    "alpha".into(),
                    "mid".into(),
                    "beta-alpha".into(),
                ],
                "alpha",
                2,
            ),
            (
                "blank needle matches every non-blank entry",
                vec!["alpha".into(), "beta".into(), "".into(), "   ".into()],
                "",
                2,
            ),
            (
                "whitespace-only needle is not normalized",
                vec!["x y".into(), "xy".into(), "y ".into(), "\tx".into()],
                " ",
                2,
            ),
            (
                "duplicates each count",
                vec![
                    "alpha-a".into(),
                    "alpha-a".into(),
                    "alpha-b".into(),
                    "beta".into(),
                ],
                "alpha",
                3,
            ),
            (
                "blanks ignored",
                vec![
                    "alpha".into(),
                    "".into(),
                    "   ".into(),
                    "\t".into(),
                    "beta-alpha".into(),
                ],
                "alpha",
                2,
            ),
            (
                "case-sensitive",
                vec![
                    "alpha".into(),
                    "Alpha".into(),
                    "ALPHA".into(),
                    "alphabet".into(),
                ],
                "alpha",
                2,
            ),
            (
                "case-sensitive uppercase needle",
                vec![
                    "alpha".into(),
                    "Alpha".into(),
                    "ALPHA".into(),
                    "alphabet".into(),
                ],
                "ALPHA",
                1,
            ),
            (
                "needle with leading whitespace is literal",
                vec![" alpha".into(), "alpha ".into(), "alpha".into()],
                " alpha",
                1,
            ),
            (
                "needle longer than every entry",
                vec!["a".into(), "bb".into(), "ccc".into()],
                "abcd",
                0,
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "journal-café".into(),
                    "日本".into(),
                    "日本語".into(),
                ],
                "café",
                2,
            ),
            (
                "unicode needle",
                vec!["日本".into(), "日本語".into(), "café".into()],
                "語",
                1,
            ),
        ];
        for (label, names, needle, expected) in cases {
            assert_eq!(count_containing(&names, needle), expected, "case: {label}");
        }
    }

    #[test]
    fn nonblank_count_table_driven() {
        let cases: Vec<(&str, Vec<String>, usize)> = vec![
            ("empty", vec![], 0),
            (
                "mixed",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                3,
            ),
            (
                "duplicates each count",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                3,
            ),
            (
                "blanks",
                vec!["alpha".into(), "".into(), "   ".into(), "\t".into()],
                1,
            ),
            (
                "all blanks",
                vec!["".into(), "   ".into(), "\t".into(), "\n".into()],
                0,
            ),
            (
                "unicode whitespace is blank",
                vec!["\u{2003}".into(), "\u{00A0}".into(), "\u{3000}".into()],
                0,
            ),
            (
                "unicode text",
                vec![
                    "café".into(),
                    "café".into(),
                    "\u{2003}".into(),
                    "日本語".into(),
                ],
                3,
            ),
            (
                "leading and trailing whitespace trimmed but still counts",
                vec!["  alpha  ".into(), "\tbeta\t".into()],
                2,
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(nonblank_count(&names), expected, "case: {label}");
        }
    }

    #[test]
    fn max_name_length_table_driven() {
        let cases: Vec<(&str, Vec<String>, usize)> = vec![
            ("empty", vec![], 0),
            (
                "mixed",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                5,
            ),
            ("single", vec!["a".into()], 1),
            (
                "duplicates",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                5,
            ),
            (
                "blanks ignored",
                vec!["alpha".into(), "".into(), "   ".into(), "\t".into()],
                5,
            ),
            (
                "all blanks",
                vec!["".into(), "   ".into(), "\t".into(), "\n".into()],
                0,
            ),
            (
                "unicode whitespace is blank",
                vec!["\u{2003}".into(), "\u{00A0}".into(), "\u{3000}".into()],
                0,
            ),
            (
                "length is exact, not trimmed",
                vec!["  beta  ".into(), "alpha".into()],
                8,
            ),
            ("chars not bytes for accented", vec!["é".into()], 1),
            (
                "unicode chars not bytes",
                vec!["café".into(), "日本語".into()],
                4,
            ),
            ("CJK chars not bytes", vec!["日本語".into()], 3),
        ];
        for (label, names, expected) in cases {
            assert_eq!(max_name_length(&names), expected, "case: {label}");
        }
    }

    #[test]
    fn min_name_length_table_driven() {
        let cases: Vec<(&str, Vec<String>, usize)> = vec![
            ("empty", vec![], 0),
            (
                "mixed",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                3,
            ),
            ("single", vec!["a".into()], 1),
            (
                "duplicates",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                4,
            ),
            (
                "blanks ignored",
                vec!["alpha".into(), "".into(), "   ".into(), "\t".into()],
                5,
            ),
            (
                "all blanks",
                vec!["".into(), "   ".into(), "\t".into(), "\n".into()],
                0,
            ),
            (
                "unicode whitespace is blank",
                vec!["\u{2003}".into(), "\u{00A0}".into(), "\u{3000}".into()],
                0,
            ),
            (
                "length is exact, not trimmed",
                vec!["  beta  ".into(), "alpha".into()],
                5,
            ),
            ("chars not bytes for accented", vec!["é".into()], 1),
            (
                "unicode chars not bytes",
                vec!["café".into(), "日本語".into()],
                3,
            ),
            ("CJK chars not bytes", vec!["日本語".into()], 3),
        ];
        for (label, names, expected) in cases {
            assert_eq!(min_name_length(&names), expected, "case: {label}");
        }
    }

    #[test]
    fn name_length_range_table_driven() {
        let cases: Vec<(&str, Vec<String>, (usize, usize))> = vec![
            ("empty", vec![], (0, 0)),
            ("single", vec!["a".into()], (1, 1)),
            (
                "mixed",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                (3, 5),
            ),
            (
                "duplicates",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                (4, 5),
            ),
            (
                "blanks ignored",
                vec!["alpha".into(), "".into(), "   ".into(), "\t".into()],
                (5, 5),
            ),
            (
                "all blanks",
                vec!["".into(), "   ".into(), "\t".into(), "\n".into()],
                (0, 0),
            ),
            (
                "unicode whitespace is blank",
                vec!["\u{2003}".into(), "\u{00A0}".into(), "\u{3000}".into()],
                (0, 0),
            ),
            (
                "length is exact, not trimmed",
                vec!["  beta  ".into(), "alpha".into()],
                (5, 8),
            ),
            ("chars not bytes for accented", vec!["é".into()], (1, 1)),
            (
                "unicode chars not bytes",
                vec!["café".into(), "日本語".into()],
                (3, 4),
            ),
            ("CJK chars not bytes", vec!["日本語".into()], (3, 3)),
        ];
        for (label, names, expected) in cases {
            assert_eq!(name_length_range(&names), expected, "case: {label}");
            assert_eq!(
                name_length_range(&names),
                (min_name_length(&names), max_name_length(&names)),
                "composition case: {label}"
            );
        }
    }

    #[test]
    fn average_name_length_table_driven() {
        let cases: Vec<(&str, Vec<String>, usize)> = vec![
            ("empty", vec![], 0),
            (
                "mixed",
                vec!["zeta".into(), "alpha".into(), "mid".into()],
                4,
            ),
            ("single", vec!["a".into()], 1),
            (
                "duplicates each weigh",
                vec!["alpha".into(), "alpha".into(), "beta".into()],
                4,
            ),
            (
                "blanks ignored",
                vec!["alpha".into(), "".into(), "   ".into(), "\t".into()],
                5,
            ),
            (
                "all blanks",
                vec!["".into(), "   ".into(), "\t".into(), "\n".into()],
                0,
            ),
            (
                "unicode whitespace is blank",
                vec!["\u{2003}".into(), "\u{00A0}".into(), "\u{3000}".into()],
                0,
            ),
            (
                "length is exact, not trimmed",
                vec!["  beta  ".into(), "alpha".into()],
                6,
            ),
            (
                "integer division discards remainder",
                vec!["a".into(), "bb".into()],
                1,
            ),
            ("chars not bytes for accented", vec!["é".into()], 1),
            (
                "unicode chars not bytes",
                vec!["café".into(), "日本語".into()],
                3,
            ),
            ("CJK chars not bytes", vec!["日本語".into()], 3),
            (
                "unicode with blank ignored",
                vec![
                    "café".into(),
                    "café".into(),
                    "\u{2003}".into(),
                    "日本語".into(),
                ],
                3,
            ),
        ];
        for (label, names, expected) in cases {
            assert_eq!(average_name_length(&names), expected, "case: {label}");
        }
    }
}
