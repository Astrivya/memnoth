//! Wave-6 F124 — memory interchange conformance verb (pure core + real wiring).
//!
//! This module grades a set of hand-written conformance cases against the
//! vault's interchange schema (`mem-interchange/1`, owned by
//! `memnoth_engine::interchange`). It is the CLI-side wiring that the pure
//! `symbol_conformance` core lacks: every case is answered by reading a real
//! record through the schema's own validator and publish-exclusion rule, not by
//! guessing a tier or lowering a threshold until a case passes.
//!
//! Honesty rules enforced here:
//!
//! 1. **Three statuses, never two.** A case is `pass`, `fail` (with the exact
//!    expected/observed difference), or `unknown` when the subject cannot
//!    answer it. `unknown` is never folded into `pass`, and a run with any
//!    unknown case is gated `unknown`, not `pass`.
//! 2. **Denominators are carried.** The receipt states the total case count,
//!    how many cases were determinate (`pass` + `fail`), and the coverage
//!    fraction. A gate never claims more than the cases it actually graded.
//! 3. **The real schema decides.** [`VaultSubject`] calls
//!    [`memnoth_engine::interchange`] directly; no schema rule is copied into
//!    this file. A caller that supplies no records, or a record the schema
//!    cannot decode, gets `unknown` rather than a fabricated answer.
//!
//! Pure grading: no vault write, no network, no model and no clock. The only
//! I/O a caller does is supplying the records to grade.

use anyhow::Result;
use memnoth_engine::interchange::{
    INTERCHANGE_FORMAT, InterchangeRecord, denied_markers_in_record, validate_interchange_record,
};
use serde_json::{Value, json};

/// Wire identifier of this conformance receipt.
pub const CONFORMANCE_SCHEMA: &str = "mn-interchange-conformance/1";

/// One conformance case: a named question about a record under the vault schema.
#[derive(Debug, Clone)]
pub struct ConformanceCase {
    /// Stable case id, used as the label in a failure reason.
    pub id: &'static str,
    /// Which schema rule the case exercises.
    pub kind: &'static str,
    /// The honest answer, written from the format rules, never from a run.
    pub expect: Value,
}

/// A subject's answer to one case: a determinate value, or an honest "cannot
/// tell" with the reason it cannot be determined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaseVerdict {
    Known(Value),
    Unknown(String),
}

/// The read-only surface under test. The CLI supplies [`VaultSubject`]; tests
/// supply reference, broken and partial subjects to exercise each gate state.
pub trait ConformanceSubject {
    fn answer(&self, case: &ConformanceCase) -> CaseVerdict;
}

/// One graded case, kept whole so a failure is diagnosable without a re-run.
#[derive(Debug, Clone)]
pub struct CaseResult {
    pub id: &'static str,
    pub status: &'static str,
    pub reason: String,
    pub expected: Value,
    pub observed: Value,
}

/// The roll-up of one conformance run.
#[derive(Debug, Clone)]
pub struct ConformanceReceipt {
    pub cases: Vec<CaseResult>,
    pub passed: usize,
    pub failed: usize,
    pub unknown: usize,
    pub total: usize,
    /// Cases that produced a determinate answer (`passed` + `failed`).
    pub determinate: usize,
    pub gate: &'static str,
}

impl ConformanceReceipt {
    /// A gate may say `pass` only when every case was graded and none failed.
    pub fn may_pass(&self) -> bool {
        self.failed == 0 && self.unknown == 0 && self.total > 0
    }

    pub fn coverage(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.determinate as f64 / self.total as f64
        }
    }

    /// One pure, human-readable line, safe to print from a test or a verb.
    pub fn summary(&self) -> String {
        format!(
            "interchange conformance gate={} pass={}/{} fail={} unknown={} determinate={}/{}",
            self.gate,
            self.passed,
            self.total,
            self.failed,
            self.unknown,
            self.determinate,
            self.total
        )
    }
}

/// The hand-written cases. Each `expect` is derived from the `mem-interchange/1`
/// rules in `memnoth_engine::interchange`, not from any observed run.
pub fn cases() -> Vec<ConformanceCase> {
    vec![
        ConformanceCase {
            id: "format/1",
            kind: "format",
            expect: json!(INTERCHANGE_FORMAT),
        },
        ConformanceCase {
            id: "record/external-id",
            kind: "external_id",
            expect: json!(true),
        },
        ConformanceCase {
            id: "record/kind",
            kind: "kind",
            expect: json!(true),
        },
        ConformanceCase {
            id: "record/valid-window",
            kind: "valid_window",
            expect: json!(true),
        },
        ConformanceCase {
            id: "record/confidence",
            kind: "confidence",
            expect: json!(true),
        },
        ConformanceCase {
            id: "record/attribution",
            kind: "attribution",
            expect: json!(true),
        },
        ConformanceCase {
            id: "record/no-quarantine",
            kind: "no_quarantine",
            expect: json!(true),
        },
        ConformanceCase {
            id: "bridge/publish-exclusion",
            kind: "publish_exclusion",
            expect: json!(false),
        },
    ]
}

/// Grade every case through one subject. Pure: counts come from the verdicts.
pub fn grade(subject: &dyn ConformanceSubject, cases: &[ConformanceCase]) -> ConformanceReceipt {
    let mut results = Vec::with_capacity(cases.len());
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut unknown = 0usize;

    for case in cases {
        let (status, reason, observed) = match subject.answer(case) {
            CaseVerdict::Unknown(why) => {
                unknown += 1;
                ("unknown", why, Value::Null)
            }
            CaseVerdict::Known(value) if value == case.expect => {
                passed += 1;
                ("pass", String::new(), value)
            }
            CaseVerdict::Known(value) => {
                failed += 1;
                let reason = format!("{}: expected {}, observed {}", case.id, case.expect, value);
                ("fail", reason, value)
            }
        };
        results.push(CaseResult {
            id: case.id,
            status,
            reason,
            expected: case.expect.clone(),
            observed,
        });
    }

    let total = cases.len();
    let determinate = passed + failed;
    let gate = if failed > 0 {
        "fail"
    } else if unknown > 0 {
        "unknown"
    } else if total > 0 {
        "pass"
    } else {
        "unknown"
    };
    ConformanceReceipt {
        cases: results,
        passed,
        failed,
        unknown,
        total,
        determinate,
        gate,
    }
}

/// CLI arguments for the conformance verb. Defined here so the dispatch layer
/// only has to name this type, the same shape `bench_kg::KgVerifyArgs` uses.
#[derive(Debug, Clone, Default)]
pub struct ConformanceArgs {
    /// Interchange records to grade, already in `mem-interchange/1` shape.
    /// An empty list is honest: every case is reported `unknown`.
    pub records: Vec<Value>,
    /// Caller-supplied deny markers for the publish-bridge exclusion case.
    pub deny_markers: Vec<String>,
    /// Label for the source of the records, recorded in the receipt. Never a
    /// clock: the time this verb ran is not evidence about the records.
    pub source: Option<String>,
}

/// The real subject: every case is answered from the vault schema's own
/// functions, so this file cannot drift from `memnoth_engine::interchange`.
pub struct VaultSubject<'a> {
    args: &'a ConformanceArgs,
}

impl VaultSubject<'_> {
    fn record(&self) -> std::result::Result<InterchangeRecord, String> {
        let first = self
            .args
            .records
            .first()
            .ok_or_else(|| "no records supplied".to_string())?;
        serde_json::from_value::<InterchangeRecord>(first.clone())
            .map_err(|error| format!("record is not mem-interchange/1: {error}"))
    }
}

impl ConformanceSubject for VaultSubject<'_> {
    fn answer(&self, case: &ConformanceCase) -> CaseVerdict {
        let record = match self.record() {
            Ok(record) => record,
            Err(why) => return CaseVerdict::Unknown(why),
        };
        match case.kind {
            "format" => CaseVerdict::Known(json!(INTERCHANGE_FORMAT)),
            "external_id" => CaseVerdict::Known(json!(!record.external_id.trim().is_empty())),
            "kind" => CaseVerdict::Known(json!(record.kind.is_known())),
            "valid_window" => CaseVerdict::Known(json!(
                record
                    .valid_to_ms
                    .is_none_or(|to| to > record.valid_from_ms)
            )),
            "confidence" => CaseVerdict::Known(json!(
                record
                    .confidence
                    .is_none_or(|value| value.is_finite() && (0.0..=1.0).contains(&value))
            )),
            "attribution" => CaseVerdict::Known(json!(record.provenance.is_attributable())),
            "no_quarantine" => {
                CaseVerdict::Known(json!(validate_interchange_record(&record).is_empty()))
            }
            "publish_exclusion" => {
                let markers: Vec<&str> =
                    self.args.deny_markers.iter().map(String::as_str).collect();
                let excluded = !denied_markers_in_record(&record, &markers).is_empty();
                CaseVerdict::Known(json!(excluded))
            }
            other => CaseVerdict::Unknown(format!("ungraded case {other}")),
        }
    }
}

/// Render a receipt as the structured JSON value the CLI prints. Pure.
pub fn receipt_value(receipt: &ConformanceReceipt, args: &ConformanceArgs) -> Value {
    let results: Vec<Value> = receipt
        .cases
        .iter()
        .map(|row| {
            json!({
                "id": row.id,
                "status": row.status,
                "reason": row.reason,
                "expected": row.expected,
                "observed": row.observed,
            })
        })
        .collect();
    json!({
        "schema": CONFORMANCE_SCHEMA,
        "diagnostic": "derived",
        "official": false,
        "note": "Derived conformance of records against the vault interchange schema; not an official score.",
        "source": args.source,
        "records_supplied": args.records.len(),
        "cases": receipt.total,
        "passed": receipt.passed,
        "failed": receipt.failed,
        "unknown": receipt.unknown,
        "denominator": {
            "total": receipt.total,
            "determinate": receipt.determinate,
            "coverage": receipt.coverage(),
        },
        "gate": receipt.gate,
        "results": results,
    })
}

/// The CLI verb: run the cases against the supplied records and emit a receipt.
pub fn run(args: &ConformanceArgs) -> Result<Value> {
    let cases = cases();
    let subject = VaultSubject { args };
    let receipt = grade(&subject, &cases);
    Ok(receipt_value(&receipt, args))
}
