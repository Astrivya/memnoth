//! Per-turn task-context manifest: what was offered, what was shown, and why the rest was not.
//!
//! This is a sidecar record, not prompt content. Entries carry a source identity, a content
//! hash, the disposition the assembler reached, and the as-of clocks for the load, so a turn can
//! be inspected after the fact without re-deriving it from prompt bytes. The accounting rule is
//! `offered == shown + skipped`, where shown means admitted or truncated (the piece reached the
//! model, in whole or in part) and skipped means every other disposition.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Wire format identifier recorded on every manifest.
pub const MANIFEST_FORMAT: &str = "mn-task-context/1";

/// Estimator identity for [`crate::budget::estimate_tokens`]: characters divided by four,
/// rounded up. Token figures in a manifest are only comparable within one estimator, so the
/// estimator is named on the manifest rather than assumed.
pub const CHARS_DIV_4_ESTIMATOR_ID: &str = "chars-div-4-v1";

/// What kind of source a piece came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PieceKind {
    InstructionFile,
    InstructionRule,
    Skill,
    VaultFact,
    KgNode,
    McpToolSchema,
    McpToolResult,
    CompactionSurvivor,
    UserAttachment,
    SystemPiece,
    ImportedSource,
}

/// What happened to an offered piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    /// Shown to the model in full.
    Admitted,
    /// Shown in part; the cut is named by [`TrimReason`].
    Truncated,
    /// Offered but not shown.
    Dropped,
    /// Refused by an access decision.
    Denied,
    /// No longer valid at load time.
    Expired,
    /// Lost to a stronger source saying the same thing.
    Shadowed,
    /// The source was offered but did not exist.
    Absent,
    /// Listed only; loading is deferred to a later turn.
    Deferred,
}

impl Disposition {
    /// Whether the piece reached the model, in whole or in part.
    pub fn is_shown(self) -> bool {
        matches!(self, Disposition::Admitted | Disposition::Truncated)
    }

    /// Whether the piece was offered but not shown.
    pub fn is_skipped(self) -> bool {
        !self.is_shown()
    }
}

/// Why a piece was cut short or not shown at all. Stable names: these strings are part of the
/// manifest format, so renaming a variant is a format change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrimReason {
    OverSlot,
    OverTotal,
    UnknownSlot,
    PolicyCap,
    Duplicate,
    Superseded,
    LintLeak,
    AbsentSource,
    Denied,
    Expired,
    Deferred,
    CompactionDrop,
}

impl From<crate::budget::DropReason> for TrimReason {
    fn from(reason: crate::budget::DropReason) -> Self {
        match reason {
            crate::budget::DropReason::OverSlot => TrimReason::OverSlot,
            crate::budget::DropReason::OverTotal => TrimReason::OverTotal,
            crate::budget::DropReason::UnknownSlot => TrimReason::UnknownSlot,
        }
    }
}

impl From<crate::instruct::DropReason> for TrimReason {
    fn from(reason: crate::instruct::DropReason) -> Self {
        match reason {
            crate::instruct::DropReason::Superseded => TrimReason::Superseded,
            crate::instruct::DropReason::Duplicate => TrimReason::Duplicate,
            crate::instruct::DropReason::LintLeak => TrimReason::LintLeak,
        }
    }
}

/// The as-of clocks for one piece. All times are milliseconds since the Unix epoch.
///
/// `loaded_at_ms` is when the turn being recorded contained the piece. The remaining fields
/// are the source's own times, when the source carries them: when it was recorded, and the
/// window during which it was valid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsOf {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_recorded_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_valid_from_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_valid_to_ms: Option<i64>,
}

impl AsOf {
    /// A load time with no source clocks.
    pub fn loaded(loaded_at_ms: i64) -> Self {
        Self {
            loaded_at_ms: Some(loaded_at_ms),
            ..Self::default()
        }
    }

    /// All four clocks, in field order.
    pub fn new(
        loaded_at_ms: Option<i64>,
        source_recorded_at_ms: Option<i64>,
        source_valid_from_ms: Option<i64>,
        source_valid_to_ms: Option<i64>,
    ) -> Self {
        Self {
            loaded_at_ms,
            source_recorded_at_ms,
            source_valid_from_ms,
            source_valid_to_ms,
        }
    }
}

/// One offered piece and what happened to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedPiece {
    pub kind: PieceKind,
    /// Stable identity of the source (a path, an observation id, a tool name). Never the
    /// piece body: the manifest records ids and hashes, not copied content.
    pub source_id: String,
    /// Revision hash of the bytes that were loaded, when the source has one. Absent sources
    /// have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    pub disposition: Disposition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim_reason: Option<TrimReason>,
    #[serde(default)]
    pub tokens_estimate: usize,
    #[serde(default)]
    pub as_of: AsOf,
}

impl LoadedPiece {
    /// Build a piece entry in full.
    pub fn new(
        kind: PieceKind,
        source_id: impl Into<String>,
        hash: Option<String>,
        disposition: Disposition,
        trim_reason: Option<TrimReason>,
        tokens_estimate: usize,
        as_of: AsOf,
    ) -> Self {
        Self {
            kind,
            source_id: source_id.into(),
            hash,
            disposition,
            trim_reason,
            tokens_estimate,
            as_of,
        }
    }

    /// An admitted piece: shown in full, so it carries no trim reason.
    pub fn admitted(
        kind: PieceKind,
        source_id: impl Into<String>,
        hash: Option<String>,
        tokens_estimate: usize,
        as_of: AsOf,
    ) -> Self {
        Self::new(
            kind,
            source_id,
            hash,
            Disposition::Admitted,
            None,
            tokens_estimate,
            as_of,
        )
    }
}

/// Why a manifest could not be finalized or does not validate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    /// The estimator id is empty, so the token figures name no method.
    EmptyEstimatorId,
    /// A piece that was not admitted in full names no trim reason.
    MissingTrimReason { index: usize, source_id: String },
    /// An admitted piece carries a trim reason.
    UnexpectedTrimReason { index: usize, source_id: String },
    /// Stored counts disagree with the pieces, or offered is not shown plus skipped.
    AccountingMismatch {
        offered: usize,
        shown: usize,
        skipped: usize,
        pieces: usize,
    },
    /// The stored token total is not the sum over shown pieces.
    TotalTokensMismatch { expected: usize, actual: usize },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::EmptyEstimatorId => {
                write!(f, "manifest estimator id must not be empty")
            }
            ManifestError::MissingTrimReason { index, source_id } => write!(
                f,
                "piece {index} ({source_id}) was not admitted in full but names no trim reason"
            ),
            ManifestError::UnexpectedTrimReason { index, source_id } => write!(
                f,
                "piece {index} ({source_id}) was admitted but carries a trim reason"
            ),
            ManifestError::AccountingMismatch {
                offered,
                shown,
                skipped,
                pieces,
            } => write!(
                f,
                "manifest accounting fails: offered {offered} != shown {shown} + skipped {skipped} (pieces {pieces})"
            ),
            ManifestError::TotalTokensMismatch { expected, actual } => write!(
                f,
                "manifest token total {actual} != sum over shown pieces {expected}"
            ),
        }
    }
}

impl std::error::Error for ManifestError {}

fn default_manifest_format() -> String {
    MANIFEST_FORMAT.to_string()
}

fn default_estimator_id() -> String {
    CHARS_DIV_4_ESTIMATOR_ID.to_string()
}

/// The sealed record for one turn: every piece offered to it, and the accounting over them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskContextManifest {
    #[serde(default = "default_manifest_format")]
    pub format: String,
    pub turn_id: u64,
    #[serde(default)]
    pub pieces: Vec<LoadedPiece>,
    /// Pieces offered to the turn. Equals `pieces.len()` in a valid manifest.
    #[serde(default)]
    pub offered: usize,
    /// Pieces shown to the model: admitted plus truncated.
    #[serde(default)]
    pub shown: usize,
    /// Pieces offered but not shown: `offered - shown`.
    #[serde(default)]
    pub skipped: usize,
    /// Sum of `tokens_estimate` over shown pieces, under `estimator_id`.
    #[serde(default)]
    pub total_tokens_estimate: usize,
    #[serde(default = "default_estimator_id")]
    pub estimator_id: String,
}

impl TaskContextManifest {
    /// Check the trim-reason rules and the accounting invariant
    /// (`offered == shown + skipped == pieces.len()`, tokens summed over shown pieces).
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.estimator_id.is_empty() {
            return Err(ManifestError::EmptyEstimatorId);
        }
        for (index, piece) in self.pieces.iter().enumerate() {
            match (piece.disposition, piece.trim_reason) {
                (Disposition::Admitted, Some(_)) => {
                    return Err(ManifestError::UnexpectedTrimReason {
                        index,
                        source_id: piece.source_id.clone(),
                    });
                }
                (Disposition::Admitted, None) => {}
                (_, None) => {
                    return Err(ManifestError::MissingTrimReason {
                        index,
                        source_id: piece.source_id.clone(),
                    });
                }
                (_, Some(_)) => {}
            }
        }

        let shown = self
            .pieces
            .iter()
            .filter(|piece| piece.disposition.is_shown())
            .count();
        let skipped = self.pieces.len() - shown;
        if self.offered != self.pieces.len() || self.shown != shown || self.skipped != skipped {
            return Err(ManifestError::AccountingMismatch {
                offered: self.offered,
                shown: self.shown,
                skipped: self.skipped,
                pieces: self.pieces.len(),
            });
        }

        let expected_tokens: usize = self
            .pieces
            .iter()
            .filter(|piece| piece.disposition.is_shown())
            .map(|piece| piece.tokens_estimate)
            .sum();
        if self.total_tokens_estimate != expected_tokens {
            return Err(ManifestError::TotalTokensMismatch {
                expected: expected_tokens,
                actual: self.total_tokens_estimate,
            });
        }
        Ok(())
    }

    /// Whether [`Self::validate`] passes.
    pub fn is_valid(&self) -> bool {
        self.validate().is_ok()
    }
}

/// Accumulates the pieces offered to one turn, then seals them into a
/// [`TaskContextManifest`] whose counts are computed from the pieces rather than supplied.
#[derive(Clone, Debug)]
pub struct TaskContextManifestBuilder {
    turn_id: u64,
    estimator_id: String,
    pieces: Vec<LoadedPiece>,
}

impl TaskContextManifestBuilder {
    /// A builder for `turn_id`, using the characters-divided-by-four estimator.
    pub fn new(turn_id: u64) -> Self {
        Self::with_estimator_id(turn_id, CHARS_DIV_4_ESTIMATOR_ID)
    }

    /// A builder naming its own token estimator.
    pub fn with_estimator_id(turn_id: u64, estimator_id: impl Into<String>) -> Self {
        Self {
            turn_id,
            estimator_id: estimator_id.into(),
            pieces: Vec::new(),
        }
    }

    /// Record one offered piece, in offer order.
    pub fn record(&mut self, piece: LoadedPiece) -> &mut Self {
        self.pieces.push(piece);
        self
    }

    /// Pieces recorded so far.
    pub fn pieces(&self) -> &[LoadedPiece] {
        &self.pieces
    }

    /// Number of pieces recorded so far.
    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    /// Whether nothing has been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Seal the manifest. Fails if a non-admitted piece names no trim reason, an admitted
    /// piece carries one, or the estimator id is empty.
    pub fn finalize(self) -> Result<TaskContextManifest, ManifestError> {
        let offered = self.pieces.len();
        let shown = self
            .pieces
            .iter()
            .filter(|piece| piece.disposition.is_shown())
            .count();
        let total_tokens_estimate = self
            .pieces
            .iter()
            .filter(|piece| piece.disposition.is_shown())
            .map(|piece| piece.tokens_estimate)
            .sum();
        let manifest = TaskContextManifest {
            format: MANIFEST_FORMAT.to_string(),
            turn_id: self.turn_id,
            pieces: self.pieces,
            offered,
            shown,
            skipped: offered - shown,
            total_tokens_estimate,
            estimator_id: self.estimator_id,
        };
        manifest.validate()?;
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn as_of() -> AsOf {
        AsOf::new(
            Some(1_765_000_000_000),
            Some(1_760_000_000_000),
            Some(1_750_000_000_000),
            Some(1_780_000_000_000),
        )
    }

    fn admitted_piece() -> LoadedPiece {
        LoadedPiece::admitted(
            PieceKind::InstructionRule,
            "AGENTS.md:41",
            Some("a1b2c3".to_string()),
            212,
            as_of(),
        )
    }

    fn sample_manifest() -> TaskContextManifest {
        let mut builder = TaskContextManifestBuilder::new(3);
        builder.record(admitted_piece());
        builder.record(LoadedPiece::new(
            PieceKind::InstructionRule,
            "AGENTS.md:9",
            Some("d4e5f6".to_string()),
            Disposition::Truncated,
            Some(TrimReason::PolicyCap),
            40,
            as_of(),
        ));
        builder.record(LoadedPiece::new(
            PieceKind::VaultFact,
            "obs:12345",
            Some("0789ab".to_string()),
            Disposition::Dropped,
            Some(TrimReason::OverSlot),
            180,
            as_of(),
        ));
        builder.record(LoadedPiece::new(
            PieceKind::InstructionFile,
            "~/.memnoth/AGENTS.md",
            None,
            Disposition::Absent,
            Some(TrimReason::AbsentSource),
            0,
            as_of(),
        ));
        builder.record(LoadedPiece::new(
            PieceKind::McpToolSchema,
            "host-tools/search",
            Some("c0ffee".to_string()),
            Disposition::Deferred,
            Some(TrimReason::Deferred),
            90,
            as_of(),
        ));
        builder.finalize().expect("sample manifest is valid")
    }

    #[test]
    fn offered_equals_shown_plus_skipped_for_every_disposition() {
        let pieces = vec![
            admitted_piece(),
            LoadedPiece::new(
                PieceKind::Skill,
                "lease-audit",
                Some("99aa".to_string()),
                Disposition::Truncated,
                Some(TrimReason::OverTotal),
                30,
                as_of(),
            ),
            LoadedPiece::new(
                PieceKind::KgNode,
                "node:lease.rs:41",
                None,
                Disposition::Dropped,
                Some(TrimReason::from(crate::budget::DropReason::OverSlot)),
                50,
                as_of(),
            ),
            LoadedPiece::new(
                PieceKind::VaultFact,
                "obs:denied",
                None,
                Disposition::Denied,
                Some(TrimReason::Denied),
                10,
                as_of(),
            ),
            LoadedPiece::new(
                PieceKind::VaultFact,
                "obs:expired",
                None,
                Disposition::Expired,
                Some(TrimReason::Expired),
                10,
                as_of(),
            ),
            LoadedPiece::new(
                PieceKind::InstructionRule,
                "TEAM.md:2",
                Some("11bb".to_string()),
                Disposition::Shadowed,
                Some(TrimReason::Superseded),
                12,
                as_of(),
            ),
            LoadedPiece::new(
                PieceKind::InstructionFile,
                "MISSING.md",
                None,
                Disposition::Absent,
                Some(TrimReason::AbsentSource),
                0,
                as_of(),
            ),
            LoadedPiece::new(
                PieceKind::McpToolSchema,
                "host-tools/deferred",
                None,
                Disposition::Deferred,
                Some(TrimReason::Deferred),
                0,
                as_of(),
            ),
        ];
        let mut builder = TaskContextManifestBuilder::new(7);
        for piece in &pieces {
            builder.record(piece.clone());
        }
        let manifest = builder.finalize().expect("all dispositions accounted");

        assert_eq!(manifest.turn_id, 7);
        assert_eq!(manifest.offered, 8);
        assert_eq!(manifest.shown, 2, "admitted plus truncated");
        assert_eq!(manifest.skipped, 6);
        assert_eq!(manifest.offered, manifest.shown + manifest.skipped);
        assert_eq!(manifest.offered, manifest.pieces.len());
        assert_eq!(manifest.total_tokens_estimate, 212 + 30);
        assert!(manifest.is_valid());
    }

    #[test]
    fn serde_round_trip_preserves_the_manifest_and_its_clocks() {
        let manifest = sample_manifest();
        let json = serde_json::to_string(&manifest).expect("serializes");
        let decoded: TaskContextManifest = serde_json::from_str(&json).expect("deserializes");

        assert_eq!(decoded, manifest);
        assert_eq!(decoded.format, MANIFEST_FORMAT);
        assert_eq!(decoded.estimator_id, CHARS_DIV_4_ESTIMATOR_ID);

        let first = &decoded.pieces[0];
        assert_eq!(first.kind, PieceKind::InstructionRule);
        assert_eq!(first.source_id, "AGENTS.md:41");
        assert_eq!(first.hash.as_deref(), Some("a1b2c3"));
        assert_eq!(first.as_of.loaded_at_ms, Some(1_765_000_000_000));
        assert_eq!(first.as_of.source_recorded_at_ms, Some(1_760_000_000_000));
        assert_eq!(first.as_of.source_valid_from_ms, Some(1_750_000_000_000));
        assert_eq!(first.as_of.source_valid_to_ms, Some(1_780_000_000_000));
    }

    #[test]
    fn serde_round_trip_preserves_every_trim_reason() {
        let manifest = sample_manifest();
        let json = serde_json::to_string(&manifest).expect("serializes");
        assert!(json.contains("\"policy_cap\""), "{json}");
        assert!(json.contains("\"over_slot\""), "{json}");
        assert!(json.contains("\"absent_source\""), "{json}");
        assert!(json.contains("\"deferred\""), "{json}");

        let decoded: TaskContextManifest = serde_json::from_str(&json).expect("deserializes");
        let reasons: Vec<Option<TrimReason>> = decoded
            .pieces
            .iter()
            .map(|piece| piece.trim_reason)
            .collect();
        assert_eq!(
            reasons,
            vec![
                None,
                Some(TrimReason::PolicyCap),
                Some(TrimReason::OverSlot),
                Some(TrimReason::AbsentSource),
                Some(TrimReason::Deferred),
            ]
        );
        assert_eq!(decoded.pieces[1].disposition, Disposition::Truncated);
        assert_eq!(decoded.pieces[3].disposition, Disposition::Absent);
        assert_eq!(decoded.pieces[3].hash, None);
    }

    #[test]
    fn finalize_rejects_a_skipped_piece_without_a_trim_reason() {
        let mut builder = TaskContextManifestBuilder::new(1);
        builder.record(LoadedPiece::new(
            PieceKind::VaultFact,
            "obs:unlabeled",
            None,
            Disposition::Dropped,
            None,
            10,
            AsOf::loaded(1_765_000_000_000),
        ));
        assert_eq!(
            builder.finalize(),
            Err(ManifestError::MissingTrimReason {
                index: 0,
                source_id: "obs:unlabeled".to_string(),
            })
        );
    }

    #[test]
    fn finalize_rejects_an_admitted_piece_carrying_a_trim_reason() {
        let mut piece = admitted_piece();
        piece.trim_reason = Some(TrimReason::OverSlot);
        let mut builder = TaskContextManifestBuilder::new(1);
        builder.record(piece);
        assert_eq!(
            builder.finalize(),
            Err(ManifestError::UnexpectedTrimReason {
                index: 0,
                source_id: "AGENTS.md:41".to_string(),
            })
        );
    }

    #[test]
    fn validate_rejects_counts_that_disagree_with_the_pieces() {
        let mut manifest = sample_manifest();
        manifest.skipped += 1;
        assert_eq!(
            manifest.validate(),
            Err(ManifestError::AccountingMismatch {
                offered: 5,
                shown: 2,
                skipped: 4,
                pieces: 5,
            })
        );
        assert!(!manifest.is_valid());

        let mut manifest = sample_manifest();
        manifest.total_tokens_estimate += 1;
        assert_eq!(
            manifest.validate(),
            Err(ManifestError::TotalTokensMismatch {
                expected: 252,
                actual: 253,
            })
        );
    }

    #[test]
    fn an_empty_turn_finalizes_with_zero_accounting() {
        let manifest = TaskContextManifestBuilder::new(0)
            .finalize()
            .expect("empty manifest is valid");
        assert_eq!(manifest.pieces.len(), 0);
        assert_eq!(manifest.offered, 0);
        assert_eq!(manifest.shown, 0);
        assert_eq!(manifest.skipped, 0);
        assert_eq!(manifest.total_tokens_estimate, 0);
    }

    #[test]
    fn existing_drop_reasons_map_onto_trim_reasons() {
        assert_eq!(
            TrimReason::from(crate::budget::DropReason::OverSlot),
            TrimReason::OverSlot
        );
        assert_eq!(
            TrimReason::from(crate::budget::DropReason::OverTotal),
            TrimReason::OverTotal
        );
        assert_eq!(
            TrimReason::from(crate::budget::DropReason::UnknownSlot),
            TrimReason::UnknownSlot
        );
        assert_eq!(
            TrimReason::from(crate::instruct::DropReason::Superseded),
            TrimReason::Superseded
        );
        assert_eq!(
            TrimReason::from(crate::instruct::DropReason::Duplicate),
            TrimReason::Duplicate
        );
        assert_eq!(
            TrimReason::from(crate::instruct::DropReason::LintLeak),
            TrimReason::LintLeak
        );
    }
}
