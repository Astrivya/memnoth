//! Receipt for one proof-tour stop.
//!
//! A receipt binds the identity of the stop, the date it was held and the
//! binary commit that ran it to the acts witnessed there and whether each
//! one passed. The claim a receipt supports is exactly that binding: these
//! acts were witnessed at this stop, on this date, by this binary.
//!
//! Everything here is pure: no I/O, no clocks, no storage. The caller
//! supplies the stop id, the held-on date string and the binary commit;
//! this module seals them together with the acts into a SHA-256 digest, so
//! an edit to any of them after the fact is detectable by recomputation.
//!
//! The canonical preimage is length-prefixed (`len:value|`) field by field,
//! with the act count bound before the acts themselves, so moving a
//! delimiter between neighbouring fields cannot produce the same digest.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One act witnessed at a tour stop, and whether it passed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TourAct {
    /// Act name, e.g. `forget`, `blast-radius` or `as-of`.
    pub name: String,
    /// Whether the act passed as witnessed.
    pub passed: bool,
    /// What was witnessed, in the caller's words.
    pub detail: String,
}

impl TourAct {
    /// Build an act from its name, verdict and witnessed detail.
    pub fn new(name: impl Into<String>, passed: bool, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            passed,
            detail: detail.into(),
        }
    }
}

/// Receipt for one stop: who ran where and when, on which binary, and what
/// was witnessed there.
///
/// `held_on` is a caller-supplied date string (e.g. `2026-12-13`); this
/// module keeps no clock and does not parse it. `digest` seals every other
/// field: build receipts with [`TourReceipt::new`] so the digest is
/// computed, and check a received receipt with [`verify_digest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TourReceipt {
    /// Identity of the stop this receipt belongs to.
    pub stop_id: String,
    /// Date the stop was held, as supplied by the caller.
    pub held_on: String,
    /// Commit of the binary that ran the acts.
    pub binary_commit: String,
    /// Acts witnessed at the stop, in witnessed order.
    pub acts: Vec<TourAct>,
    /// Lowercase hex SHA-256 of [`digest_input`] over the fields above.
    pub digest: String,
}

impl TourReceipt {
    /// Seal a receipt from its stop identity, held-on date, binary commit
    /// and witnessed acts, computing `digest` over all of them.
    pub fn new(
        stop_id: impl Into<String>,
        held_on: impl Into<String>,
        binary_commit: impl Into<String>,
        acts: Vec<TourAct>,
    ) -> Self {
        let stop_id = stop_id.into();
        let held_on = held_on.into();
        let binary_commit = binary_commit.into();
        let digest = digest_for(&stop_id, &held_on, &binary_commit, &acts);
        Self {
            stop_id,
            held_on,
            binary_commit,
            acts,
            digest,
        }
    }

    /// True only when at least one act was witnessed and every act passed.
    ///
    /// An empty act list is not all-passed: a stop that witnessed nothing
    /// makes no claim.
    pub fn all_acts_passed(&self) -> bool {
        !self.acts.is_empty() && self.acts.iter().all(|act| act.passed)
    }

    /// True when the stored `digest` matches a recomputation over the
    /// receipt's fields. Equivalent to the free [`verify_digest`].
    pub fn verify_digest(&self) -> bool {
        digest_for(
            &self.stop_id,
            &self.held_on,
            &self.binary_commit,
            &self.acts,
        ) == self.digest
    }
}

/// Append one length-prefixed field (`len:value|`) to the canonical form.
fn push_field(out: &mut String, value: &str) {
    out.push_str(&value.len().to_string());
    out.push(':');
    out.push_str(value);
    out.push('|');
}

/// Canonical preimage sealed by a tour receipt digest.
///
/// Fields in order, each length-prefixed: `stop_id`, `held_on`,
/// `binary_commit`, the act count, then per act its `name`, its verdict
/// (`true`/`false`) and its `detail`.
pub fn digest_input(stop_id: &str, held_on: &str, binary_commit: &str, acts: &[TourAct]) -> String {
    let mut out = String::with_capacity(128);
    push_field(&mut out, stop_id);
    push_field(&mut out, held_on);
    push_field(&mut out, binary_commit);
    push_field(&mut out, &acts.len().to_string());
    for act in acts {
        push_field(&mut out, &act.name);
        push_field(&mut out, if act.passed { "true" } else { "false" });
        push_field(&mut out, &act.detail);
    }
    out
}

/// Lowercase hex SHA-256 of the canonical preimage: the digest a receipt
/// over these fields carries. Identical fields therefore digest
/// identically, and any change to a field changes the digest.
pub fn digest_for(stop_id: &str, held_on: &str, binary_commit: &str, acts: &[TourAct]) -> String {
    hex::encode(Sha256::digest(
        digest_input(stop_id, held_on, binary_commit, acts).as_bytes(),
    ))
}

/// True when `receipt`'s stored digest matches a recomputation over its
/// fields — `false` means a field was edited after the receipt was sealed.
pub fn verify_digest(receipt: &TourReceipt) -> bool {
    receipt.verify_digest()
}

/// Outcome of verifying a batch of tour receipts at once.
///
/// `valid` is true only when every receipt in the batch verifies; an empty
/// batch is vacuously valid. `invalid_ids` lists the `stop_id` of each
/// receipt that failed, in the same order the receipts were supplied, so the
/// caller can map failures back to their stops without reordering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptBatchVerdict {
    /// True when every receipt in the batch verified (vacuously true when empty).
    pub valid: bool,
    /// `stop_id` of each failed receipt, in input order.
    pub invalid_ids: Vec<String>,
}

/// Verify a batch of receipts, composing [`verify_digest`] over each one.
///
/// Pure: it performs no I/O and takes no clock. Every receipt is checked with
/// [`verify_digest`] in the order supplied, and the ids of those that fail are
/// collected into [`ReceiptBatchVerdict::invalid_ids`] in that same order.
/// `valid` is true exactly when no receipt failed, so an empty slice yields
/// `valid: true` and an empty id list.
pub fn verify_receipts(receipts: &[TourReceipt]) -> ReceiptBatchVerdict {
    let mut invalid_ids = Vec::new();
    for receipt in receipts {
        if !verify_digest(receipt) {
            invalid_ids.push(receipt.stop_id.clone());
        }
    }
    ReceiptBatchVerdict {
        valid: invalid_ids.is_empty(),
        invalid_ids,
    }
}

/// Render a [`TourReceipt`] as deterministic plain text, with no trailing
/// newline.
///
/// ```text
/// tour <stop_id> on <held_on> commit=<binary_commit>
/// all acts passed: <true|false>
/// act <name>: <passed|failed> <detail>
/// ...
/// digest: <digest>
/// ```
///
/// The verdict line comes from [`TourReceipt::all_acts_passed`]. Acts render
/// in witnessed order, each as `passed` or `failed` followed by its detail;
/// ids, the held-on date and the digest are taken verbatim from the receipt.
/// Pure: identical receipts render identically.
pub fn render_receipt_text(receipt: &TourReceipt) -> String {
    let mut lines = vec![
        format!(
            "tour {} on {} commit={}",
            receipt.stop_id, receipt.held_on, receipt.binary_commit
        ),
        format!("all acts passed: {}", receipt.all_acts_passed()),
    ];
    for act in &receipt.acts {
        lines.push(format!(
            "act {}: {} {}",
            act.name,
            if act.passed { "passed" } else { "failed" },
            act.detail
        ));
    }
    lines.push(format!("digest: {}", receipt.digest));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_acts() -> Vec<TourAct> {
        vec![
            TourAct::new("forget", true, "absent after forget"),
            TourAct::new("as-of", true, "belief at T matched"),
        ]
    }

    fn sample_receipt() -> TourReceipt {
        TourReceipt::new("stop-2026-12-13", "2026-12-13", "abc1234", sample_acts())
    }

    #[test]
    fn digest_is_stable_across_calls() {
        let first = sample_receipt();
        let second = sample_receipt();
        assert_eq!(first, second);
        assert_eq!(
            first.digest,
            digest_for("stop-2026-12-13", "2026-12-13", "abc1234", &sample_acts())
        );
        assert_eq!(first.digest.len(), 64);
        assert!(
            first
                .digest
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }

    #[test]
    fn digest_matches_known_vector() {
        // SHA-256 hex of the canonical preimage for the sample receipt.
        assert_eq!(
            sample_receipt().digest,
            "ad6ac52fd10ef959305cb56c56893c5b3495ca5276dd47abc2c66be00b3804bd"
        );
    }

    #[test]
    fn untouched_receipt_verifies() {
        let receipt = sample_receipt();
        assert!(verify_digest(&receipt));
        assert!(receipt.verify_digest());
    }

    #[test]
    fn tampered_act_fails_verify() {
        let mut edited_detail = sample_receipt();
        edited_detail.acts[0].detail = "still present after forget".to_string();
        assert!(!verify_digest(&edited_detail));

        let mut flipped_verdict = sample_receipt();
        flipped_verdict.acts[0].passed = false;
        assert!(!verify_digest(&flipped_verdict));

        let mut edited_stop = sample_receipt();
        edited_stop.binary_commit = "def5678".to_string();
        assert!(!verify_digest(&edited_stop));
    }

    #[test]
    fn empty_acts_are_not_all_passed() {
        let receipt = TourReceipt::new("stop-2026-12-13", "2026-12-13", "abc1234", Vec::new());
        assert!(!receipt.all_acts_passed());
        assert!(verify_digest(&receipt));
    }

    #[test]
    fn all_acts_passed_needs_every_act_passed() {
        assert!(sample_receipt().all_acts_passed());

        let mut receipt = sample_receipt();
        receipt.acts[1].passed = false;
        assert!(!receipt.all_acts_passed());
    }

    #[test]
    fn digest_input_binds_field_boundaries() {
        let acts = sample_acts();
        assert_ne!(
            digest_for("ab", "c", "abc1234", &acts),
            digest_for("a", "bc", "abc1234", &acts)
        );
        assert_ne!(
            digest_for("stop-2026-12-13", "2026-12-13", "abc1234", &acts),
            digest_for(
                "stop-2026-12-13",
                "2026-12-13",
                "abc1234",
                &acts[..acts.len() - 1]
            )
        );
    }

    #[test]
    fn render_receipt_text_matches_exact_fixture() {
        assert_eq!(
            render_receipt_text(&sample_receipt()),
            "tour stop-2026-12-13 on 2026-12-13 commit=abc1234\n\
             all acts passed: true\n\
             act forget: passed absent after forget\n\
             act as-of: passed belief at T matched\n\
             digest: ad6ac52fd10ef959305cb56c56893c5b3495ca5276dd47abc2c66be00b3804bd"
        );
    }

    #[test]
    fn render_receipt_text_matches_failed_act_fixture() {
        let receipt = TourReceipt::new(
            "stop-2026-12-13",
            "2026-12-13",
            "abc1234",
            vec![
                TourAct::new("forget", true, "absent after forget"),
                TourAct::new("as-of", false, "belief at T mismatched"),
            ],
        );
        assert!(receipt.verify_digest());
        assert!(!receipt.all_acts_passed());
        assert_eq!(
            render_receipt_text(&receipt),
            "tour stop-2026-12-13 on 2026-12-13 commit=abc1234\n\
             all acts passed: false\n\
             act forget: passed absent after forget\n\
             act as-of: failed belief at T mismatched\n\
             digest: 638b74a4d7190b64377e62226f91e781206e8f6571f40cca6a24c489daad27c8"
        );
    }

    #[test]
    fn verify_receipts_accepts_all_valid() {
        let receipts = vec![
            sample_receipt(),
            TourReceipt::new("stop-b", "2026-12-12", "abc1234", sample_acts()),
        ];
        let verdict = verify_receipts(&receipts);
        assert!(verdict.valid);
        assert!(verdict.invalid_ids.is_empty());
    }

    #[test]
    fn verify_receipts_rejects_one_tampered() {
        let mut tampered = sample_receipt();
        tampered.acts[0].passed = false;
        let receipts = vec![sample_receipt(), tampered, sample_receipt()];
        let verdict = verify_receipts(&receipts);
        assert!(!verdict.valid);
        assert_eq!(verdict.invalid_ids, vec!["stop-2026-12-13".to_string()]);
    }

    #[test]
    fn verify_receipts_empty_is_valid() {
        let verdict = verify_receipts(&[]);
        assert!(verdict.valid);
        assert!(verdict.invalid_ids.is_empty());
    }

    #[test]
    fn verify_receipts_preserves_input_order_of_invalid_ids() {
        let mut first = TourReceipt::new("stop-a", "2026-12-11", "abc1234", sample_acts());
        first.digest = "0".repeat(64);
        let mut second = TourReceipt::new("stop-b", "2026-12-12", "abc1234", sample_acts());
        second.digest = "0".repeat(64);
        let receipts = vec![sample_receipt(), second, first, sample_receipt()];
        let verdict = verify_receipts(&receipts);
        assert!(!verdict.valid);
        assert_eq!(
            verdict.invalid_ids,
            vec!["stop-b".to_string(), "stop-a".to_string()]
        );
    }
}
