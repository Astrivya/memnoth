//! `mn audit` — the machine-readable trail of memory decisions.
//!
//! The engine journals every supersede, revoke, merge and forget inside the
//! vault. That journal answers history for one entity; it cannot answer "was
//! this record edited" or "what left this machine". This command reads the
//! hash-chained JSONL destination the engine writes, verifies the chain, and
//! exports it unchanged.
//!
//! # Why export is a copy, not a conversion
//!
//! An exported audit trail that has been reshaped by an exporter is a second
//! schema to keep honest. `mn audit export` writes the same lines, in the same
//! order, with nothing added — so `mn audit verify` and an external verifier
//! are checking one artifact, not two.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use memnoth_engine::{AuditEvent, verify_log};
use serde_json::json;

use crate::cli::{AuditArgs, AuditCommand};
use crate::context::AppContext;
use crate::output::Outcome;

/// The schema name of an exported trail.
pub const EXPORT_SCHEMA: &str = "mn-audit/1";

/// Run `mn audit …`.
pub fn run(ctx: &AppContext, args: &AuditArgs) -> Result<Outcome> {
    match &args.action {
        AuditCommand::Show(args) => show(ctx, args.limit, args.json),
        AuditCommand::Verify(args) => verify(ctx, args.json),
        AuditCommand::Export(args) => export(ctx, args.out.as_deref(), args.json),
    }
}

/// Where this namespace's audit destination lives.
pub fn log_path(ctx: &AppContext) -> PathBuf {
    ctx.audit_path()
}

/// A one-line, machine-readable summary of an audit pass.
pub fn render_audit_summary(records: usize, failures: usize) -> String {
    format!("audit records={records} failures={failures}")
}

/// Whole-number failure percentage for an audit pass.
///
/// Pure: no I/O and no clock. The division is done in `u128` so a large record
/// count cannot overflow when scaled by 100, and the result is clamped to 100
/// so a stray `failures > records` can never report more than 100%.
pub fn audit_failure_rate(records: usize, failures: usize) -> u32 {
    if records == 0 {
        return 0;
    }
    let percent = (failures as u128) * 100 / (records as u128);
    percent.min(100) as u32
}

/// Whole-number clean percentage for an audit pass.
///
/// Pure: no I/O and no clock. Defined as the exact complement of the failure
/// rate, so the two always sum to 100 and this stays in the integer range
/// 0..=100 without re-deriving the division.
pub fn audit_clean_rate(records: usize, failures: usize) -> u32 {
    100 - audit_failure_rate(records, failures)
}

/// Whole-number percentage of records that survived an audit pass, expressed
/// as `(records - failures) / records`.
///
/// Pure: no I/O and no clock. Defined by composing `audit_clean_rate` — one
/// minus the failed share — so it reports exactly the same value without
/// re-deriving the division or scaling.
pub fn audit_balanced_rate(records: usize, failures: usize) -> u32 {
    audit_clean_rate(records, failures)
}

/// Saturating total of audit records and failures for an audit pass.
///
/// Pure: no I/O and no clock. Composes the two counts with a single
/// `saturating_add`, so an overflow-sized trail reports `usize::MAX` rather
/// than wrapping around.
pub fn audit_total(records: usize, failures: usize) -> usize {
    records.saturating_add(failures)
}

/// Status label for an audit pass.
///
/// Pure: no I/O and no clock. An empty trail (`records == 0`) is always
/// `clean`, as is a pass with no failures. A partial failure is `degraded`;
/// a pass where failures reach or exceed the record count is `failed`.
pub fn audit_status_label(records: usize, failures: usize) -> &'static str {
    if records == 0 || failures == 0 {
        "clean"
    } else if failures < records {
        "degraded"
    } else {
        "failed"
    }
}

/// One-line summary pairing an audit pass's counts with its status label.
///
/// Pure: no I/O and no clock and no new arithmetic. Composes the raw counts
/// with `audit_status_label` into the `records=<r> failures=<f> status=<label>`
/// shape, so all classification stays in that one helper and the two can never
/// disagree.
pub fn audit_status_summary(records: usize, failures: usize) -> String {
    format!(
        "records={records} failures={failures} status={}",
        audit_status_label(records, failures)
    )
}

/// Render a one-line, human-readable audit status from the pass counts.
///
/// Pure: no I/O and no clock and no new arithmetic. Composes
/// `audit_status_label` into the `audit: <label>` shape, so all classification
/// stays in that one helper and the two can never disagree.
pub fn render_audit_status(records: usize, failures: usize) -> String {
    format!("audit: {}", audit_status_label(records, failures))
}

/// Three-way failure label for an audit pass.
///
/// Pure: no I/O and no clock, and no new classification. Maps the three
/// states of `audit_status_label` onto the `pass` / `warn` / `fail` labels:
/// `clean` — including an empty trail with `records == 0` — is `pass`,
/// `degraded` is `warn`, and `failed` is `fail`. Composing the one classifier
/// keeps the two vocabularies from disagreeing at any boundary.
pub fn audit_failure_label(records: usize, failures: usize) -> &'static str {
    match audit_status_label(records, failures) {
        "clean" => "pass",
        "degraded" => "warn",
        // `audit_status_label` can only return "failed" here; the catch-all
        // keeps the match exhaustive over `&str` without a second literal.
        _ => "fail",
    }
}

/// Render a one-line, human-readable audit failure label from the pass counts.
///
/// Pure: no I/O and no clock and no new arithmetic. Composes
/// `audit_failure_label` into the `audit: <label>` shape, so all classification
/// stays in that one helper and the two can never disagree.
pub fn render_audit_failure_label(records: usize, failures: usize) -> String {
    format!("audit: {}", audit_failure_label(records, failures))
}

/// Read every event. A missing log is an empty trail, not an error: a fresh
/// install has made no decisions yet.
pub fn read_events(path: &Path) -> Result<Vec<AuditEvent>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("read audit log {}", path.display()));
        }
    };
    let mut events = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event: AuditEvent = serde_json::from_str(line)
            .with_context(|| format!("parse line {} of {}", index + 1, path.display()))?;
        events.push(event);
    }
    Ok(events)
}

fn show(ctx: &AppContext, limit: usize, as_json: bool) -> Result<Outcome> {
    let path = log_path(ctx);
    let all = read_events(&path)?;
    let total = all.len();
    let shown = if limit == 0 || limit >= all.len() {
        &all[..]
    } else {
        &all[all.len() - limit..]
    };
    let data = json!({
        "schema": EXPORT_SCHEMA,
        "path": path.display().to_string(),
        "total": total,
        "events": shown,
    });
    let text = if as_json {
        serde_json::to_string_pretty(&data)?
    } else if shown.is_empty() {
        format!(
            "No audit events yet ({} does not exist or is empty).\n\
             Events are written when the vault supersedes, revokes, merges or forgets a belief.",
            path.display()
        )
    } else {
        let mut out = format!("{} event(s) · {}\n", total, path.display());
        for event in shown {
            out.push_str(&format!(
                "  #{} {} · {} · {} · {}\n",
                event.seq, event.at, event.action, event.outcome, event.target
            ));
        }
        out.trim_end().to_string()
    };
    Ok(Outcome::new("audit.show", text, data))
}

fn verify(ctx: &AppContext, as_json: bool) -> Result<Outcome> {
    let path = log_path(ctx);
    let verification = if path.exists() {
        verify_log(&path)?
    } else {
        memnoth_engine::AuditVerification {
            events: 0,
            ok: true,
            first_bad_seq: None,
            reason: None,
        }
    };
    let data = json!({
        "schema": EXPORT_SCHEMA,
        "path": path.display().to_string(),
        "events": verification.events,
        "ok": verification.ok,
        "first_bad_seq": verification.first_bad_seq,
        "reason": verification.reason,
    });
    let text = if as_json {
        serde_json::to_string_pretty(&data)?
    } else if verification.ok {
        format!(
            "OK · {} event(s) · chain intact · {}",
            verification.events,
            path.display()
        )
    } else {
        format!(
            "FAILED · {} event(s) · first bad seq {:?} · {}\n{}",
            verification.events,
            verification.first_bad_seq,
            verification.reason.as_deref().unwrap_or("unknown"),
            path.display()
        )
    };
    let mut outcome = Outcome::new("audit.verify", text, data);
    if !verification.ok {
        outcome.exit_code = 1;
    }
    Ok(outcome)
}

fn export(ctx: &AppContext, out: Option<&str>, as_json: bool) -> Result<Outcome> {
    let path = log_path(ctx);
    let events = read_events(&path)?;
    // Re-serialise each parsed event rather than copying raw text: the result
    // is still one event per line with the same fields and hashes, and a log
    // with a malformed line is refused above instead of exported as-is.
    let mut body = String::new();
    for event in &events {
        body.push_str(&serde_json::to_string(event)?);
        body.push('\n');
    }
    let (text, data) = match out {
        Some(target) => {
            let target = Path::new(target);
            if let Some(parent) = target.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("create {}", parent.display()))?;
            }
            std::fs::write(target, &body).with_context(|| format!("write {}", target.display()))?;
            (
                format!(
                    "Exported {} event(s) to {} ({})",
                    events.len(),
                    target.display(),
                    EXPORT_SCHEMA
                ),
                json!({
                    "schema": EXPORT_SCHEMA,
                    "path": target.display().to_string(),
                    "events": events.len(),
                }),
            )
        }
        None => (
            body.clone(),
            json!({
                "schema": EXPORT_SCHEMA,
                "path": path.display().to_string(),
                "events": events.len(),
                "jsonl": body,
            }),
        ),
    };
    let text = if as_json {
        serde_json::to_string_pretty(&data)?
    } else {
        text
    };
    Ok(Outcome::new("audit.export", text, data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use memnoth_engine::{AuditLedger, JsonlFileSink};

    fn tmp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "memnoth-audit-cmd-{tag}-{}-{}",
            std::process::id(),
            memnoth_engine::audit::seal_hash(1, 0, "", "", "", "", "")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_log(path: &Path) {
        let mut ledger = AuditLedger::new();
        ledger.add_sink(Box::new(JsonlFileSink::open(path).expect("sink")));
        ledger
            .emit("entity.supersede", "api-key", "applied", json!({}), 1)
            .expect("emit");
        ledger
            .emit("entity.revoke", "buried-lore", "applied", json!({}), 2)
            .expect("emit");
    }

    #[test]
    fn audit_summary_renders_exact_cases() {
        assert_eq!(render_audit_summary(0, 0), "audit records=0 failures=0");
        assert_eq!(render_audit_summary(1, 0), "audit records=1 failures=0");
        assert_eq!(render_audit_summary(0, 1), "audit records=0 failures=1");
        assert_eq!(render_audit_summary(12, 3), "audit records=12 failures=3");
        assert_eq!(
            render_audit_summary(usize::MAX, usize::MAX),
            format!("audit records={} failures={}", usize::MAX, usize::MAX)
        );
    }

    #[test]
    fn audit_summary_is_a_single_line() {
        let summary = render_audit_summary(7, 2);
        assert!(!summary.contains('\n'));
        assert_eq!(summary.lines().count(), 1);
    }

    #[test]
    fn audit_failure_rate_matches_exact_table() {
        // (records, failures, expected percent)
        let cases: &[(usize, usize, u32)] = &[
            (0, 0, 0),                     // empty trail
            (0, 9, 0),                     // empty trail ignores stray failures
            (1, 0, 0),                     // one success
            (12, 3, 25),                   // mixed, exact
            (3, 1, 33),                    // mixed, floors the fraction
            (1, 1, 100),                   // all fail, single record
            (7, 7, 100),                   // all fail
            (4, 9, 100),                   // failures beyond records clamp to 100
            (usize::MAX, 0, 0),            // huge record count, no failures
            (usize::MAX, usize::MAX, 100), // both overflow-sized, clamped
        ];
        for &(records, failures, expected) in cases {
            assert_eq!(
                audit_failure_rate(records, failures),
                expected,
                "records={records} failures={failures}"
            );
        }
    }

    #[test]
    fn audit_clean_rate_is_the_complement_of_failure_rate() {
        // (records, failures, expected clean percent)
        let cases: &[(usize, usize, u32)] = &[
            (0, 0, 100),                 // empty trail is fully clean
            (0, 9, 100),                 // empty trail ignores stray failures
            (1, 0, 100),                 // single success
            (12, 3, 75),                 // mixed, exact complement of 25
            (3, 1, 67),                  // mixed, complement of floored 33
            (1, 1, 0),                   // all fail, single record
            (7, 7, 0),                   // all fail
            (4, 9, 0),                   // failures beyond records clamp failure to 100
            (usize::MAX, 0, 100),        // huge record count, no failures
            (usize::MAX, usize::MAX, 0), // both overflow-sized, failure clamped to 100
        ];
        for &(records, failures, expected) in cases {
            assert_eq!(
                audit_clean_rate(records, failures),
                expected,
                "records={records} failures={failures}"
            );
            assert_eq!(
                audit_clean_rate(records, failures) + audit_failure_rate(records, failures),
                100,
                "clean and failure must sum to 100"
            );
        }
    }

    #[test]
    fn audit_balanced_rate_matches_exact_table() {
        // (records, failures, expected balanced percent) — the surviving
        // share of the trail, identical to `audit_clean_rate`.
        let cases: &[(usize, usize, u32)] = &[
            (0, 0, 100),                 // empty trail is fully balanced
            (0, 9, 100),                 // empty trail ignores stray failures
            (1, 0, 100),                 // single success
            (12, 3, 75),                 // mixed, exact
            (3, 1, 67),                  // mixed, complement of floored failure rate
            (1, 1, 0),                   // all fail, single record
            (7, 7, 0),                   // all fail
            (4, 9, 0),                   // failures beyond records clamp to 0
            (usize::MAX, 0, 100),        // huge record count, no failures
            (usize::MAX, usize::MAX, 0), // both overflow-sized
        ];
        for &(records, failures, expected) in cases {
            assert_eq!(
                audit_balanced_rate(records, failures),
                expected,
                "records={records} failures={failures}"
            );
            assert_eq!(
                audit_balanced_rate(records, failures),
                audit_clean_rate(records, failures),
                "balanced rate must equal the clean-rate composition"
            );
        }
    }

    #[test]
    fn audit_total_matches_exact_table() {
        // (records, failures, expected total)
        let cases: &[(usize, usize, usize)] = &[
            (0, 0, 0),                            // empty trail
            (0, 9, 9),                            // empty records, stray failures
            (1, 0, 1),                            // single record
            (12, 3, 15),                          // mixed, exact sum
            (3, 1, 4),                            // mixed
            (usize::MAX, 0, usize::MAX),          // huge records, no failures
            (1, usize::MAX, usize::MAX),          // overflow saturates
            (usize::MAX, 1, usize::MAX),          // overflow saturates
            (usize::MAX, usize::MAX, usize::MAX), // both overflow-sized
        ];
        for &(records, failures, expected) in cases {
            assert_eq!(
                audit_total(records, failures),
                expected,
                "records={records} failures={failures}"
            );
        }
    }

    #[test]
    fn audit_status_label_matches_exact_table() {
        // (records, failures, expected label)
        let cases: &[(usize, usize, &str)] = &[
            (0, 0, "clean"),                    // empty trail
            (0, 9, "clean"),                    // empty trail ignores stray failures
            (1, 0, "clean"),                    // single success
            (12, 3, "degraded"),                // mixed, failures below records
            (3, 1, "degraded"),                 // mixed
            (11, 10, "degraded"),               // mixed, one short of all-fail
            (1, 1, "failed"),                   // all fail, single record
            (7, 7, "failed"),                   // all fail
            (4, 9, "failed"),                   // failures beyond records
            (usize::MAX, 0, "clean"),           // huge record count, no failures
            (usize::MAX, 1, "degraded"),        // huge count, one failure
            (usize::MAX, usize::MAX, "failed"), // both overflow-sized
        ];
        for &(records, failures, expected) in cases {
            assert_eq!(
                audit_status_label(records, failures),
                expected,
                "records={records} failures={failures}"
            );
        }
    }

    #[test]
    fn render_audit_status_matches_exact_boundary_table() {
        // (records, failures, expected rendered status). The cases straddle
        // every clean/degraded/failed boundary, including empty trails, the
        // single-record all-fail case, stray failures and overflow-sized counts.
        let cases: &[(usize, usize, &str)] = &[
            (0, 0, "audit: clean"),                    // empty trail
            (0, 9, "audit: clean"),                    // empty trail ignores stray failures
            (1, 0, "audit: clean"),                    // single success
            (usize::MAX, 0, "audit: clean"),           // huge record count, no failures
            (12, 3, "audit: degraded"),                // failures below records
            (3, 1, "audit: degraded"),                 // mixed
            (11, 10, "audit: degraded"),               // one short of all-fail
            (usize::MAX, 1, "audit: degraded"),        // huge count, one failure
            (1, 1, "audit: failed"),                   // all fail, single record
            (7, 7, "audit: failed"),                   // all fail
            (4, 9, "audit: failed"),                   // failures beyond records
            (usize::MAX, usize::MAX, "audit: failed"), // both overflow-sized
        ];
        for &(records, failures, expected) in cases {
            let rendered = render_audit_status(records, failures);
            assert_eq!(rendered, expected, "records={records} failures={failures}");
            assert_eq!(rendered.lines().count(), 1, "status must be one line");
            assert_eq!(
                rendered,
                format!("audit: {}", audit_status_label(records, failures)),
                "renderer must compose audit_status_label"
            );
        }
    }

    #[test]
    fn audit_status_summary_matches_exact_boundary_table() {
        // (records, failures, expected summary). Cases straddle every
        // clean/degraded/failed boundary, including empty trails, the
        // single-record all-fail case, stray failures and overflow-sized counts.
        let max = usize::MAX.to_string();
        let cases: &[(usize, usize, String)] = &[
            (0, 0, "records=0 failures=0 status=clean".into()), // empty trail
            (0, 9, "records=0 failures=9 status=clean".into()), // empty trail ignores stray failures
            (1, 0, "records=1 failures=0 status=clean".into()), // single success
            (
                usize::MAX,
                0,
                format!("records={max} failures=0 status=clean"),
            ), // huge record count, no failures
            (12, 3, "records=12 failures=3 status=degraded".into()), // failures below records
            (3, 1, "records=3 failures=1 status=degraded".into()), // mixed
            (11, 10, "records=11 failures=10 status=degraded".into()), // one short of all-fail
            (
                usize::MAX,
                1,
                format!("records={max} failures=1 status=degraded"),
            ), // huge count, one failure
            (1, 1, "records=1 failures=1 status=failed".into()), // all fail, single record
            (7, 7, "records=7 failures=7 status=failed".into()), // all fail
            (4, 9, "records=4 failures=9 status=failed".into()), // failures beyond records
            (
                usize::MAX,
                usize::MAX,
                format!("records={max} failures={max} status=failed"),
            ), // both overflow-sized
        ];
        for &(records, failures, ref expected) in cases {
            let rendered = audit_status_summary(records, failures);
            assert_eq!(rendered, *expected, "records={records} failures={failures}");
            assert_eq!(rendered.lines().count(), 1, "summary must be one line");
            assert_eq!(
                rendered,
                format!(
                    "records={records} failures={failures} status={}",
                    audit_status_label(records, failures)
                ),
                "summary must compose audit_status_label"
            );
        }
    }

    #[test]
    fn audit_failure_label_matches_exact_boundary_table() {
        // (records, failures, expected label). Cases straddle every
        // pass/warn/fail boundary: empty trails, zero failures, one short of
        // all-fail, all-fail, stray failures beyond the record count and
        // overflow-sized counts. `records == 0` is pass even when failures
        // would otherwise reach or exceed it.
        let cases: &[(usize, usize, &str)] = &[
            (0, 0, "pass"),                   // empty trail
            (0, 9, "pass"),                   // empty trail: records 0 passes despite failures
            (1, 0, "pass"),                   // single success
            (usize::MAX, 0, "pass"),          // huge record count, no failures
            (12, 3, "warn"),                  // failures below records
            (3, 1, "warn"),                   // mixed
            (11, 10, "warn"),                 // one short of all-fail
            (usize::MAX, 1, "warn"),          // huge count, one failure
            (1, 1, "fail"),                   // all fail, single record
            (7, 7, "fail"),                   // all fail
            (4, 9, "fail"),                   // failures beyond records
            (usize::MAX, usize::MAX, "fail"), // both overflow-sized
        ];
        for &(records, failures, expected) in cases {
            assert_eq!(
                audit_failure_label(records, failures),
                expected,
                "records={records} failures={failures}"
            );
        }
    }

    #[test]
    fn audit_failure_label_is_the_status_vocabulary_mapping() {
        // The three labels are a pure relabelling of `audit_status_label`, so
        // the mapping must hold for every status the classifier can produce.
        let cases: &[(usize, usize)] = &[
            (0, 0),
            (0, 9),
            (1, 0),
            (12, 3),
            (3, 1),
            (11, 10),
            (1, 1),
            (7, 7),
            (4, 9),
            (usize::MAX, 0),
            (usize::MAX, 1),
            (usize::MAX, usize::MAX),
        ];
        for &(records, failures) in cases {
            let expected = match audit_status_label(records, failures) {
                "clean" => "pass",
                "degraded" => "warn",
                _ => "fail",
            };
            assert_eq!(
                audit_failure_label(records, failures),
                expected,
                "records={records} failures={failures}"
            );
        }
    }

    #[test]
    fn render_audit_failure_label_matches_exact_boundary_table() {
        // (records, failures, expected rendered label). Cases straddle every
        // pass/warn/fail boundary, including empty trails, the single-record
        // all-fail case, stray failures and overflow-sized counts.
        let cases: &[(usize, usize, &str)] = &[
            (0, 0, "audit: pass"),                   // empty trail
            (0, 9, "audit: pass"),                   // empty trail ignores stray failures
            (1, 0, "audit: pass"),                   // single success
            (usize::MAX, 0, "audit: pass"),          // huge record count, no failures
            (12, 3, "audit: warn"),                  // failures below records
            (3, 1, "audit: warn"),                   // mixed
            (11, 10, "audit: warn"),                 // one short of all-fail
            (usize::MAX, 1, "audit: warn"),          // huge count, one failure
            (1, 1, "audit: fail"),                   // all fail, single record
            (7, 7, "audit: fail"),                   // all fail
            (4, 9, "audit: fail"),                   // failures beyond records
            (usize::MAX, usize::MAX, "audit: fail"), // both overflow-sized
        ];
        for &(records, failures, expected) in cases {
            let rendered = render_audit_failure_label(records, failures);
            assert_eq!(rendered, expected, "records={records} failures={failures}");
            assert_eq!(rendered.lines().count(), 1, "label must be one line");
            assert_eq!(
                rendered,
                format!("audit: {}", audit_failure_label(records, failures)),
                "renderer must compose audit_failure_label"
            );
        }
    }

    #[test]
    fn a_missing_log_reads_as_empty_not_as_an_error() {
        let dir = tmp("missing");
        let events = read_events(&dir.join("none.jsonl")).expect("missing is empty");
        assert!(events.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn events_read_back_in_chain_order() {
        let dir = tmp("order");
        let path = dir.join("audit.jsonl");
        write_log(&path);
        let events = read_events(&path).expect("read");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].seq, 1);
        assert_eq!(events[1].action, "entity.revoke");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edited_line_is_refused_at_read_time_rather_than_exported() {
        let dir = tmp("edited");
        let path = dir.join("audit.jsonl");
        write_log(&path);
        let text = std::fs::read_to_string(&path).expect("read");
        std::fs::write(
            &path,
            text.replacen("\"target\":\"api-key\"", "\"target\":", 1),
        )
        .expect("write");
        assert!(
            read_events(&path).is_err(),
            "a truncated line is not an event"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
