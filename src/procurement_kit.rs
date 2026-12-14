//! Wave-6 F170 procurement kit: security-questionnaire answers resolve only to
//! dated evidence artefacts.
//!
//! A questionnaire answer is not resolved because somebody typed an answer
//! into it. It resolves when it names an evidence artefact and that artefact
//! is dated, so a reviewer can ask for the artefact and know it existed at a
//! point in time. [`readiness`] counts an answer as resolved only when its
//! `evidence` is present (non-blank) *and* `dated` is true; every other
//! answer is named, by question, in `gaps` — never silently dropped and
//! never counted on the strength of undated or missing evidence.
//!
//! The module is pure: no files, no network, no clock. Callers supply the
//! answers and read the receipt [`run`] writes.

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-procurement-kit/1";

/// Reason code for a resolved answer: evidence present and dated.
pub const REASON_DATED_EVIDENCE: &str = "dated_evidence";
/// Reason code for a gap: no evidence artefact was named.
pub const REASON_MISSING_EVIDENCE: &str = "missing_evidence";
/// Reason code for a gap: evidence was named but carries no date.
pub const REASON_UNDATED_EVIDENCE: &str = "undated_evidence";

/// One security-questionnaire answer and the evidence artefact behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The questionnaire question, named verbatim in `gaps` when unresolved.
    pub question: String,
    /// The evidence artefact answering the question, or `None` when no
    /// artefact was supplied. A blank string is missing evidence, not an
    /// artefact that happens to have an empty name.
    pub evidence: Option<String>,
    /// Whether the evidence artefact carries a date. Undated evidence never
    /// resolves an answer, however real the artefact looks.
    #[serde(default)]
    pub dated: bool,
}

impl Answer {
    /// Build an answer from its question, optional evidence and dated flag.
    pub fn new(question: impl Into<String>, evidence: Option<String>, dated: bool) -> Self {
        Self {
            question: question.into(),
            evidence,
            dated,
        }
    }

    /// Whether this answer resolves: evidence present *and* dated.
    ///
    /// Both halves are required. Dated with no evidence is a gap, and
    /// evidence with no date is a gap, because either one alone leaves a
    /// reviewer with nothing dated to ask for.
    pub fn is_resolved(&self) -> bool {
        self.evidence
            .as_deref()
            .is_some_and(|evidence| !evidence.trim().is_empty())
            && self.dated
    }

    /// The stable reason code for this answer's status: why it resolved, or
    /// which half of the rule it failed.
    pub fn reason(&self) -> &'static str {
        if self.is_resolved() {
            REASON_DATED_EVIDENCE
        } else if self
            .evidence
            .as_deref()
            .is_none_or(|evidence| evidence.trim().is_empty())
        {
            REASON_MISSING_EVIDENCE
        } else {
            REASON_UNDATED_EVIDENCE
        }
    }

    /// Read an [`Answer`] from a JSON object with `question`, `evidence` and
    /// `dated` fields.
    ///
    /// `question` is required and must be a string. `evidence` may be absent
    /// or null (missing evidence, a gap — not a parse error), and `dated`
    /// may be absent or null, which reads as undated. A wrongly typed field
    /// is an error rather than a guess.
    pub fn from_value(value: &Value) -> Result<Self> {
        let question = value
            .get("question")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("answer.question must be a string"))?
            .to_string();
        let evidence = match value.get("evidence") {
            None | Some(Value::Null) => None,
            Some(other) => Some(
                other
                    .as_str()
                    .ok_or_else(|| anyhow!("answer.evidence must be a string or null"))?
                    .to_string(),
            ),
        };
        let dated = match value.get("dated") {
            None | Some(Value::Null) => false,
            Some(other) => other
                .as_bool()
                .ok_or_else(|| anyhow!("answer.dated must be a boolean"))?,
        };
        Ok(Self {
            question,
            evidence,
            dated,
        })
    }
}

/// Score a kit of answers and write the readiness receipt.
///
/// `resolved` counts only answers whose evidence is present and dated.
/// Every unresolved answer is named, by question and in input order, in
/// `gaps`, and each answer carries its own `status` (`resolved` or `gap`)
/// and `reason` code, so a reviewer can tell "no artefact supplied" from
/// "artefact supplied but undated" without re-reading the kit. `ready` is
/// true only for a non-empty kit with no gaps: an empty kit has resolved
/// nothing, so it does not pass.
pub fn readiness(answers: &[Answer]) -> Value {
    let mut gaps: Vec<String> = Vec::new();
    let mut items: Vec<Value> = Vec::with_capacity(answers.len());
    let mut resolved = 0usize;
    for answer in answers {
        let is_resolved = answer.is_resolved();
        if is_resolved {
            resolved += 1;
        } else {
            gaps.push(answer.question.clone());
        }
        items.push(json!({
            "question": answer.question,
            "evidence": answer.evidence,
            "dated": answer.dated,
            "resolved": is_resolved,
            "status": if is_resolved { "resolved" } else { "gap" },
            "reason": answer.reason(),
        }));
    }
    json!({
        "schema": SCHEMA,
        "total": answers.len(),
        "resolved": resolved,
        "unresolved": answers.len() - resolved,
        "ready": !answers.is_empty() && resolved == answers.len(),
        "gaps": gaps,
        "answers": items,
    })
}

/// CLI-shaped entry point: read `{"answers": [...]}` (or a bare answers
/// array) from a JSON value and return the readiness receipt for it.
///
/// Malformed input is an error naming the offending answer, not a kit scored
/// as empty: a parser that cannot see its input must not report readiness.
pub fn run(args: &Value) -> Result<Value> {
    let raw = args.get("answers").unwrap_or(args);
    let entries = raw
        .as_array()
        .ok_or_else(|| anyhow!("procurement kit needs an 'answers' array"))?;
    let mut answers = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let answer =
            Answer::from_value(entry).map_err(|error| anyhow!("answers[{index}]: {error}"))?;
        answers.push(answer);
    }
    Ok(readiness(&answers))
}
