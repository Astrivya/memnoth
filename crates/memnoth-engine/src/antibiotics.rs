//! Detector core for memory antibiotics: deterministic, offline scanning of
//! candidate fact text for poison shapes.
//!
//! [`scan_text`] returns value-free findings only — a hit class, a byte span
//! into the scanned text, and the SHA-256 hex of the matched slice. Matched
//! text is never stored on a hit, so a finding can be logged or receipted
//! without becoming a second copy of a secret or an instruction.
//!
//! The patterns are a minimal tripwire, not proof that unscanned text is
//! clean: they are ASCII case-insensitive byte patterns with no
//! normalisation pass, so obfuscated or paraphrased payloads can pass.
//! [`decide_on_write`] is the write-path gate built on the scan: any hit
//! quarantines, and graph corroboration lowers the provenance tier of a
//! hit-free fact without admitting hit-bearing text. [`assess_write`]
//! composes the scan and the gate, [`assess_writes`] maps it over a batch
//! in order, [`summarize_assessments`] counts a batch's verdicts and hit
//! classes, [`quarantine_record`] turns a quarantined verdict into a
//! value-free receipt, [`render_assessment_text`] renders an assessment as
//! plain text: hit classes, spans, and truncated digests of the matched
//! slices, never the matched text itself, [`render_summary_text`]
//! renders a batch summary as plain-text counts, and
//! [`render_quarantine_records_text`] renders quarantine records as
//! classes and truncated digests, never matched text. [`hits_for_class`]
//! selects one class's hits from an assessment, and
//! [`has_quarantine_hit`] reports whether an assessment carries any hit
//! at all.

use sha2::{Digest, Sha256};
#[cfg(test)]
mod tests;

include!("antibiotics/core.rs");
include!("antibiotics/model.rs");
include!("antibiotics/ops.rs");
include!("antibiotics/view.rs");
