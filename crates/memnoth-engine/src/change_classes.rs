//! Change classes for a graph-change observation: a pure classification
//! core with no I/O, no clocks and no storage access.
//!
//! [`classify_change`] maps one before/after observation of a symbol to
//! the single most significant [`ChangeClass`] that describes it, or
//! `None` when nothing changed. When several changes coincide in one
//! observation the precedence is fixed and deterministic:
//!
//! `moved > removed > added > signature > doc-only`
//!
//! Kinds and hashes are `Option`s: `None` for a kind means the symbol was
//! absent on that side of the observation, and `None` for a hash means no
//! hash was recorded on that side. A kind change between two present
//! symbols counts as a signature change, as does any difference between
//! the before/after signature hashes (including one side having none).
//! The doc-only class requires the kind and the signature hash to be
//! unchanged and the doc hashes to differ. An observation with the symbol
//! absent on both sides is no change, whatever its hashes say.
//!
//! [`classify_changes`] applies [`classify_change`] to a batch while
//! keeping each result paired with its original index,
//! [`summarize_classes`] reduces such pairs to per-class counts,
//! [`render_change_summary`] renders pairs as a plain-text summary, and
//! [`summarize_observations`] composes the last two steps for a batch of
//! observations.

/// The class of a single graph change to one symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeClass {
    /// The symbol was absent before and present after.
    AddedSymbol,
    /// The symbol was present before and absent after.
    RemovedSymbol,
    /// The symbol stayed present but its kind or signature hash changed.
    SignatureChanged,
    /// The symbol moved; outranks every other simultaneous change.
    MovedSymbol,
    /// The symbol stayed present with the same kind and signature, but
    /// its documentation hash changed.
    DocOnlyChanged,
}

impl ChangeClass {
    /// The canonical wire name of this class.
    pub fn as_str(&self) -> &'static str {
        match self {
            ChangeClass::AddedSymbol => "added_symbol",
            ChangeClass::RemovedSymbol => "removed_symbol",
            ChangeClass::SignatureChanged => "signature_changed",
            ChangeClass::MovedSymbol => "moved_symbol",
            ChangeClass::DocOnlyChanged => "doc_only_changed",
        }
    }
}

impl std::fmt::Display for ChangeClass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Every [`ChangeClass`] in declaration order, paired with its canonical
/// wire label.
///
/// This is a pure view of the class surface with no I/O, clocks or storage
/// access. Each label comes from [`ChangeClass::as_str`], so a label and
/// its class cannot drift apart. The order is the [`ChangeClass`]
/// declaration order, matching [`summarize_classes`].
pub fn class_labels() -> Vec<(&'static str, ChangeClass)> {
    [
        ChangeClass::AddedSymbol,
        ChangeClass::RemovedSymbol,
        ChangeClass::SignatureChanged,
        ChangeClass::MovedSymbol,
        ChangeClass::DocOnlyChanged,
    ]
    .iter()
    .copied()
    .map(|class| (class.as_str(), class))
    .collect()
}

/// One before/after observation of a symbol, as a code graph reports it.
///
/// All-`None` with `moved: false` is the no-change observation. Callers
/// building a real observation fill in the kind and hashes of the symbol
/// on each side; how those hashes are computed is the caller's concern —
/// this core only compares them for equality.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeObservation {
    /// The symbol's kind before the change, or `None` when absent.
    pub before_kind: Option<String>,
    /// The symbol's kind after the change, or `None` when absent.
    pub after_kind: Option<String>,
    /// The symbol's signature hash before the change, when recorded.
    pub before_signature_hash: Option<String>,
    /// The symbol's signature hash after the change, when recorded.
    pub after_signature_hash: Option<String>,
    /// The symbol's documentation hash before the change, when recorded.
    pub before_doc_hash: Option<String>,
    /// The symbol's documentation hash after the change, when recorded.
    pub after_doc_hash: Option<String>,
    /// Whether the symbol moved, independent of the fields above.
    pub moved: bool,
}

/// Classify one [`ChangeObservation`], or return `None` when nothing
/// changed.
///
/// Precedence is `moved > removed > added > signature > doc-only`, so an
/// observation carrying several changes at once always reports the same
/// single class.
pub fn classify_change(observation: &ChangeObservation) -> Option<ChangeClass> {
    if observation.moved {
        return Some(ChangeClass::MovedSymbol);
    }
    match (&observation.before_kind, &observation.after_kind) {
        (Some(_), None) => Some(ChangeClass::RemovedSymbol),
        (None, Some(_)) => Some(ChangeClass::AddedSymbol),
        (Some(before), Some(after))
            if before != after
                || observation.before_signature_hash != observation.after_signature_hash =>
        {
            Some(ChangeClass::SignatureChanged)
        }
        (Some(_), Some(_)) if observation.before_doc_hash != observation.after_doc_hash => {
            Some(ChangeClass::DocOnlyChanged)
        }
        _ => None,
    }
}

/// Classify a batch of observations, keeping each changed observation's
/// original index.
///
/// Observations for which [`classify_change`] returns `None` are skipped,
/// so the returned pairs are in input order but their indices may have
/// gaps where nothing changed.
pub fn classify_changes(observations: &[ChangeObservation]) -> Vec<(usize, ChangeClass)> {
    observations
        .iter()
        .enumerate()
        .filter_map(|(index, observation)| classify_change(observation).map(|class| (index, class)))
        .collect()
}

/// Count classified pairs per [`ChangeClass`].
///
/// The counts are returned in [`ChangeClass`] declaration order
/// (`AddedSymbol`, `RemovedSymbol`, `SignatureChanged`, `MovedSymbol`,
/// `DocOnlyChanged`), regardless of the order of `pairs`, and classes
/// with a zero count are omitted. The indices in `pairs` are ignored:
/// they only tie each class back to its observation.
pub fn summarize_classes(pairs: &[(usize, ChangeClass)]) -> Vec<(ChangeClass, usize)> {
    const DECLARATION_ORDER: [ChangeClass; 5] = [
        ChangeClass::AddedSymbol,
        ChangeClass::RemovedSymbol,
        ChangeClass::SignatureChanged,
        ChangeClass::MovedSymbol,
        ChangeClass::DocOnlyChanged,
    ];
    DECLARATION_ORDER
        .iter()
        .copied()
        .filter_map(|class| {
            let count = pairs
                .iter()
                .filter(|(_, pair_class)| *pair_class == class)
                .count();
            (count > 0).then_some((class, count))
        })
        .collect()
}

/// Render classified pairs as a plain-text summary.
///
/// Each pair is rendered in slice order as `<index>: <class>`, followed by
/// one `<class>: <count>` line per class from [`summarize_classes`] (in
/// [`ChangeClass`] declaration order, with zero counts omitted). Lines are
/// joined by `\n` with no trailing newline. An empty slice renders as
/// `no changes`.
pub fn render_change_summary(pairs: &[(usize, ChangeClass)]) -> String {
    if pairs.is_empty() {
        return "no changes".to_string();
    }
    let mut rendered = String::new();
    for (index, class) in pairs {
        if !rendered.is_empty() {
            rendered.push('\n');
        }
        rendered.push_str(&format!("{index}: {}", class.as_str()));
    }
    for (class, count) in summarize_classes(pairs) {
        rendered.push('\n');
        rendered.push_str(&format!("{}: {count}", class.as_str()));
    }
    rendered
}

/// Summarize a batch of observations as a plain-text summary.
///
/// This is exactly `render_change_summary(&classify_changes(observations))`:
/// unchanged observations are skipped, changed ones keep their original
/// indices, and an input with no changes renders as `no changes`.
pub fn summarize_observations(observations: &[ChangeObservation]) -> String {
    render_change_summary(&classify_changes(observations))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn present(kind: &str) -> ChangeObservation {
        ChangeObservation {
            before_kind: Some(kind.to_string()),
            after_kind: Some(kind.to_string()),
            before_signature_hash: Some("sig".to_string()),
            after_signature_hash: Some("sig".to_string()),
            before_doc_hash: Some("doc".to_string()),
            after_doc_hash: Some("doc".to_string()),
            ..ChangeObservation::default()
        }
    }

    #[test]
    fn class_labels_match_as_str_and_cover_every_class() {
        let labels = class_labels();

        assert_eq!(labels.len(), 5);
        for (label, class) in &labels {
            assert_eq!(*label, class.as_str());
        }
        assert_eq!(
            labels.iter().map(|(_, class)| *class).collect::<Vec<_>>(),
            vec![
                ChangeClass::AddedSymbol,
                ChangeClass::RemovedSymbol,
                ChangeClass::SignatureChanged,
                ChangeClass::MovedSymbol,
                ChangeClass::DocOnlyChanged,
            ]
        );
    }

    #[test]
    fn batch_classification_skips_unchanged_and_keeps_original_indices() {
        let observations = vec![
            present("fn"),
            ChangeObservation {
                after_kind: Some("fn".to_string()),
                ..ChangeObservation::default()
            },
            ChangeObservation {
                before_doc_hash: Some("before".to_string()),
                after_doc_hash: Some("after".to_string()),
                ..present("fn")
            },
            ChangeObservation {
                before_kind: Some("fn".to_string()),
                ..ChangeObservation::default()
            },
            ChangeObservation::default(),
            ChangeObservation {
                moved: true,
                ..present("fn")
            },
            ChangeObservation {
                after_signature_hash: Some("other".to_string()),
                ..present("fn")
            },
        ];

        assert_eq!(
            classify_changes(&observations),
            vec![
                (1, ChangeClass::AddedSymbol),
                (2, ChangeClass::DocOnlyChanged),
                (3, ChangeClass::RemovedSymbol),
                (5, ChangeClass::MovedSymbol),
                (6, ChangeClass::SignatureChanged),
            ]
        );
    }

    #[test]
    fn summary_counts_follow_declaration_order_and_omit_zero_classes() {
        let pairs = vec![
            (5, ChangeClass::MovedSymbol),
            (0, ChangeClass::AddedSymbol),
            (3, ChangeClass::DocOnlyChanged),
            (1, ChangeClass::AddedSymbol),
            (9, ChangeClass::MovedSymbol),
            (2, ChangeClass::SignatureChanged),
        ];

        assert_eq!(
            summarize_classes(&pairs),
            vec![
                (ChangeClass::AddedSymbol, 2),
                (ChangeClass::SignatureChanged, 1),
                (ChangeClass::MovedSymbol, 2),
                (ChangeClass::DocOnlyChanged, 1),
            ]
        );
    }

    #[test]
    fn render_summary_lists_pairs_in_slice_order_then_counts_in_declaration_order() {
        let pairs = vec![
            (5, ChangeClass::MovedSymbol),
            (0, ChangeClass::AddedSymbol),
            (3, ChangeClass::DocOnlyChanged),
            (1, ChangeClass::AddedSymbol),
            (9, ChangeClass::MovedSymbol),
            (2, ChangeClass::SignatureChanged),
        ];

        assert_eq!(
            render_change_summary(&pairs),
            "5: moved_symbol\n\
             0: added_symbol\n\
             3: doc_only_changed\n\
             1: added_symbol\n\
             9: moved_symbol\n\
             2: signature_changed\n\
             added_symbol: 2\n\
             signature_changed: 1\n\
             moved_symbol: 2\n\
             doc_only_changed: 1"
        );
    }

    #[test]
    fn render_summary_of_empty_pairs_is_no_changes() {
        assert_eq!(render_change_summary(&[]), "no changes");
    }

    #[test]
    fn empty_input_yields_empty_output() {
        assert!(classify_changes(&[]).is_empty());
        assert!(summarize_classes(&[]).is_empty());
    }

    #[test]
    fn summarize_observations_matches_manual_composition_and_exact_string() {
        let observations = vec![
            present("fn"),
            ChangeObservation {
                after_kind: Some("fn".to_string()),
                ..ChangeObservation::default()
            },
            ChangeObservation {
                before_doc_hash: Some("before".to_string()),
                after_doc_hash: Some("after".to_string()),
                ..present("fn")
            },
            ChangeObservation {
                before_kind: Some("fn".to_string()),
                ..ChangeObservation::default()
            },
            ChangeObservation::default(),
            ChangeObservation {
                moved: true,
                ..present("fn")
            },
            ChangeObservation {
                after_signature_hash: Some("other".to_string()),
                ..present("fn")
            },
        ];

        let expected = "1: added_symbol\n\
                        2: doc_only_changed\n\
                        3: removed_symbol\n\
                        5: moved_symbol\n\
                        6: signature_changed\n\
                        added_symbol: 1\n\
                        removed_symbol: 1\n\
                        signature_changed: 1\n\
                        moved_symbol: 1\n\
                        doc_only_changed: 1";

        assert_eq!(summarize_observations(&observations), expected);
        assert_eq!(
            summarize_observations(&observations),
            render_change_summary(&classify_changes(&observations))
        );
    }

    #[test]
    fn summarize_observations_of_all_unchanged_is_no_changes() {
        let observations = vec![
            present("fn"),
            present("struct"),
            ChangeObservation::default(),
        ];

        assert_eq!(summarize_observations(&observations), "no changes");
    }

    #[test]
    fn summarize_observations_of_empty_input_is_no_changes() {
        assert_eq!(summarize_observations(&[]), "no changes");
    }
}
