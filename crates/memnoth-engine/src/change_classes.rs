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
