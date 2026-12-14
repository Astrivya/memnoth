//! Wave-6 F41 — org brain cited answers: only cited claims may be answered.
//!
//! A question put to the organisation's sources is answered from those
//! sources alone. [`answer`] emits a claim only when the source text contains
//! a question term and the source carries a non-blank citation id; the claim
//! is copied from that source and names the id in `citations`. A matching
//! source with no citation id is refused — it never becomes a claim, and its
//! text is never copied into the answer — and a caller-supplied claim is
//! never read at all, because [`run`] only reads `question` and `sources`.
//!
//! Every offered source is accounted for exactly once in the trim receipts:
//! `offered_count` partitions into `cited_count` plus `trimmed_count`, and
//! the trimmed part partitions into refused-uncited, empty-text and
//! unmatched rows. Receipts carry ids and reasons only, never the withheld
//! text, so counting what was trimmed cannot leak what was trimmed.
//!
//! Pure over its arguments: no files, network, clock or model. Gathering the
//! sources is the caller's job; this module only decides what may be cited.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag for the answer document.
pub const SCHEMA: &str = "mn-org-brain-answers/1";

/// One citable source: the citation `id` a claim must name, and its `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Citation identifier. A blank id can never support a claim.
    pub id: String,
    /// The source text a claim is copied from, verbatim apart from outer
    /// whitespace.
    pub text: String,
}

/// Why an offered source ended up where it did. Exactly one disposition per
/// offered row, so the trim counts partition the offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disposition {
    Cited,
    RefusedUncited,
    EmptyText,
    Unmatched,
}

impl Disposition {
    /// The stable wire label for this disposition.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Cited => "cited",
            Self::RefusedUncited => "refused_uncited",
            Self::EmptyText => "empty_text",
            Self::Unmatched => "unmatched",
        }
    }

    /// The stable wire label for the reason behind this disposition.
    const fn reason(self) -> &'static str {
        match self {
            Self::Cited => "matched_question_terms",
            Self::RefusedUncited => "missing_citation_id",
            Self::EmptyText => "empty_text",
            Self::Unmatched => "no_question_term",
        }
    }
}

/// Lowercase alphanumeric terms from `text`, sorted and deduplicated.
fn terms(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            current.extend(ch.to_lowercase());
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out.sort();
    out.dedup();
    out
}

/// The question terms occurring in `text`, in sorted order.
fn matched_terms(text: &str, question_terms: &[String]) -> Vec<String> {
    let folded = text.to_lowercase();
    question_terms
        .iter()
        .filter(|term| folded.contains(term.as_str()))
        .cloned()
        .collect()
}

/// Answer `question` from `sources`, citing every claim.
///
/// Classification is checked in one fixed order — citation id, then text,
/// then match — so an uncited source is refused even when its text matches
/// and is non-empty. A claim is emitted only for a cited row, copied from
/// that row's text, with the row's id as its single citation. Uncited,
/// empty-text and unmatched rows appear only as trim receipts: an id (blank
/// for a refused row) and a reason, never their text. An empty question has
/// no terms, so nothing can match and every row is trimmed.
#[must_use]
pub fn answer(question: &str, sources: &[Source]) -> Value {
    let question_terms = terms(question);
    let mut claims = Vec::new();
    let mut receipts = Vec::new();
    let mut cited_count = 0usize;
    let mut refused_uncited_count = 0usize;
    let mut empty_text_count = 0usize;
    let mut unmatched_count = 0usize;

    for (index, source) in sources.iter().enumerate() {
        let id = source.id.trim();
        let matched = matched_terms(&source.text, &question_terms);
        let disposition = if id.is_empty() {
            refused_uncited_count += 1;
            Disposition::RefusedUncited
        } else if source.text.trim().is_empty() {
            empty_text_count += 1;
            Disposition::EmptyText
        } else if matched.is_empty() {
            unmatched_count += 1;
            Disposition::Unmatched
        } else {
            cited_count += 1;
            claims.push(json!({
                "text": source.text.trim(),
                "citations": [id],
                "matched_terms": matched,
            }));
            Disposition::Cited
        };
        receipts.push(json!({
            "index": index,
            "id": id,
            "disposition": disposition.as_str(),
            "reason": disposition.reason(),
        }));
    }

    let offered_count = sources.len();
    json!({
        "schema": SCHEMA,
        "question": question,
        "claims": claims,
        "trim": {
            "offered_count": offered_count,
            "cited_count": cited_count,
            "trimmed_count": offered_count - cited_count,
            "refused_uncited_count": refused_uncited_count,
            "empty_text_count": empty_text_count,
            "unmatched_count": unmatched_count,
            "receipts": receipts,
        },
    })
}

/// Entry point returning the JSON answer document.
///
/// Reads `question` and `sources` (an array of `{id, text}` objects) and
/// ignores every other field, so a claim smuggled into the input without a
/// citable source cannot enter the answer. An empty question is refused
/// rather than answered with an empty claim list that reads as
/// "nothing found"; an empty source list is an honest offer of zero rows.
///
/// # Errors
///
/// Returns an error when the input is not a JSON object, the question is
/// missing, not a string or blank, `sources` is not an array, or a source
/// entry is not an object with string `id`/`text` fields.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("an org brain answers call needs a JSON object");
    }
    let question = optional_str(input, "question")?.unwrap_or("");
    if question.trim().is_empty() {
        bail!("org brain answers need a question; an empty query has no answer");
    }
    let sources = parse_sources(input)?;
    Ok(answer(question, &sources))
}

/// An optional string field; null and absent both mean "not supplied".
fn optional_str<'a>(obj: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

/// Read the caller's sources. A malformed entry fails the call; an absent
/// array means no sources were offered. Missing `id`/`text` fields read as
/// empty strings, so they are refused or trimmed by [`answer`] rather than
/// silently dropped from the accounting.
fn parse_sources(input: &Value) -> Result<Vec<Source>> {
    let entries = match input.get("sources") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => bail!("`sources` must be an array"),
    };
    entries
        .iter()
        .map(|entry| {
            if !entry.is_object() {
                bail!("`sources` entries must be objects");
            }
            Ok(Source {
                id: optional_str(entry, "id")?.unwrap_or("").to_string(),
                text: optional_str(entry, "text")?.unwrap_or("").to_string(),
            })
        })
        .collect()
}
