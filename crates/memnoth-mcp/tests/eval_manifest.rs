//! Source-level contract tests for the immutable eval manifest guard in
//! `src/eval.rs` and its split parts under `src/eval/`.
//!
//! The guard lives in a `#![cfg(test)]` module whose surrounding code reaches
//! private `crate::` items, so an integration crate cannot link it directly.
//! The behavioural tests (complete accepted, each field rejected, secret
//! redacted) run inline next to the validator; these tests pin its *contract*
//! at the source so the required-field set cannot quietly shrink and the
//! report writer cannot stop routing publishable results through the guard.

const EVAL_RS: &str = include_str!("../src/eval.rs");

/// Every file the eval module is split into, in `include!` order. The shim
/// alone no longer holds the pinned markers, so the contract is checked
/// across the parts that carry it.
const EVAL_PARTS: &[(&str, &str)] = &[
    ("eval.rs", EVAL_RS),
    ("eval/core_1.rs", include_str!("../src/eval/core_1.rs")),
    ("eval/core_2.rs", include_str!("../src/eval/core_2.rs")),
    ("eval/core_3.rs", include_str!("../src/eval/core_3.rs")),
    ("eval/core_4.rs", include_str!("../src/eval/core_4.rs")),
    ("eval/core_5.rs", include_str!("../src/eval/core_5.rs")),
    ("eval/core_6.rs", include_str!("../src/eval/core_6.rs")),
    ("eval/core_7.rs", include_str!("../src/eval/core_7.rs")),
    ("eval/core_8.rs", include_str!("../src/eval/core_8.rs")),
    ("eval/model_1.rs", include_str!("../src/eval/model_1.rs")),
    ("eval/model_2.rs", include_str!("../src/eval/model_2.rs")),
    ("eval/model_3.rs", include_str!("../src/eval/model_3.rs")),
    ("eval/model_4.rs", include_str!("../src/eval/model_4.rs")),
    ("eval/ops_1.rs", include_str!("../src/eval/ops_1.rs")),
    ("eval/ops_2.rs", include_str!("../src/eval/ops_2.rs")),
    ("eval/ops_3.rs", include_str!("../src/eval/ops_3.rs")),
    ("eval/ops_4.rs", include_str!("../src/eval/ops_4.rs")),
    ("eval/view_1.rs", include_str!("../src/eval/view_1.rs")),
    ("eval/view_2.rs", include_str!("../src/eval/view_2.rs")),
];

/// The slice between two markers in the part that carries `start`, with a
/// clear message if it is missing from every part. When `end` lives in a
/// different part, the slice runs to the end of the part holding `start`.
fn between(start: &str, end: &str) -> &'static str {
    for (_, src) in EVAL_PARTS {
        if let Some(after) = src.find(start) {
            let tail = &src[after + start.len()..];
            return match tail.find(end) {
                Some(stop) => &tail[..stop],
                None => tail,
            };
        }
    }
    panic!("marker not found in eval.rs or its parts: {start}")
}

/// The body of `MANIFEST_REQUIRED_FIELDS`, the single source of truth for what
/// a publishable result must carry.
fn required_fields_block() -> &'static str {
    between(
        "pub(crate) const MANIFEST_REQUIRED_FIELDS: &[&str] = &[",
        "];",
    )
}

/// Every field the release plan says a real eval run must carry.
const MANDATED_FIELDS: &[&str] = &[
    "dataset_sha256",
    "model_id",
    "model_version",
    "temperature",
    "judge_id",
    "judge_version",
    "reader_id",
    "status",
    "sample_count",
    "trials",
    "per_task",
    "failures",
    "observed_date",
];

#[test]
fn manifest_declares_every_mandated_field() {
    let block = required_fields_block();
    for field in MANDATED_FIELDS {
        assert!(
            block.contains(&format!("\"{field}\"")),
            "`{field}` is missing from MANIFEST_REQUIRED_FIELDS: {block}"
        );
    }
    // `full`/`subset` status is expressed by the `status` field's value domain,
    // which the validator pins to exactly those two values.
    let violations = between("fn manifest_violations(", "/// The gate:");
    assert!(violations.contains("\"full\" | \"subset\""));
}

#[test]
fn report_writer_refuses_an_incomplete_manifest() {
    let writer = between("fn record_report(kind: &str", "/// One judged answer.");
    assert!(
        writer.contains("guard_publishable_manifest"),
        "the report writer must route publishable results through the manifest guard"
    );
    assert!(
        writer.contains("guard_publishable_manifest(manifest)?"),
        "the guard's verdict must refuse emission, not merely be consulted"
    );
}

#[test]
fn builder_redacts_secrets_through_provenance_value() {
    let builder = between("pub(crate) fn eval_manifest(", "/// Every reason");
    assert!(
        builder.contains("provenance_value"),
        "config must be captured through the existing redactor, not copied raw"
    );
}

#[test]
fn temperature_is_checked_and_not_just_present() {
    let validator = between("fn manifest_violations(", "/// The gate:");
    assert!(
        validator.contains("temperature") && validator.contains("0.0"),
        "presence alone is not enough: the validator must require temperature 0"
    );
}
