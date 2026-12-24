//! Wave-6 F47 — meeting to memory: attributed statements and the decisions in them.
//!
//! A meeting transcript becomes vault-ready memory only when two things stay
//! attached to every line: *who* said it, and whether it was a decision or
//! just talk. [`extract`] carries the speaker through untouched, one pair per
//! non-blank turn. [`decided`] then keeps only the decision-like statements —
//! a question, a tentative suggestion and an explicitly undecided item are
//! not decisions, however decision-shaped their words look.
//!
//! This is a pure core. It reads no files, opens no sockets and holds no
//! state. A transcript arrives as `(speaker, utterance)` pairs, or through
//! [`run`] as JSON; persistence belongs to the caller. The module depends
//! only on `anyhow` and `serde_json`, so it can be compiled on its own or
//! pulled into a test directly with `#[path]`.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-meeting-memory/1";

/// Speaker named when a turn carries no speaker and none can be read from
/// the utterance itself. It names the gap; it is never a person's name.
pub const UNKNOWN_SPEAKER: &str = "unknown";

/// Phrases that settle a statement on their own: said, it was decided.
const STRONG_MARKERS: &[&str] = &[
    "decided",
    "decision:",
    "decision -",
    "agreed",
    "approved",
    "accepted",
    "resolved to",
    "committed to",
    "going with",
    "going to go with",
    "chosen to",
    "choose to",
];

/// Future-commitment phrases, counted only when nothing hedges them.
const FUTURE_MARKERS: &[&str] = &["we will", "we'll", "we are going to", "we're going to"];

/// Words that turn a future statement into a suggestion, not a decision.
const TENTATIVE_MARKERS: &[&str] = &["maybe", "might", "could", "possibly", "perhaps"];

/// Statements that explicitly say nothing was settled yet. These contain
/// strong-marker words ("not decided" contains "decided"), so they veto.
const PENDING_MARKERS: &[&str] = &[
    "not decided",
    "no decision",
    "undecided",
    "to be decided",
    "not yet decided",
    "haven't decided",
    "has not been decided",
    "not agreed",
    "no agreement",
    "still deciding",
    "need to decide",
    "needs to decide",
    "yet to decide",
];

/// Collapse each whitespace run to one space and trim the ends.
fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Read an embedded `Speaker: statement` prefix, when the text carries one.
///
/// The prefix must look like a name — a short run of letters, spaces,
/// hyphens and apostrophes — so a timestamp (`10:30`) or a time-like prefix
/// is never mistaken for a speaker.
fn split_speaker_prefix(text: &str) -> Option<(String, String)> {
    let (prefix, rest) = text.split_once(':')?;
    let prefix = normalize_whitespace(prefix);
    let rest = normalize_whitespace(rest);
    let words = prefix.split_whitespace().count();
    let looks_like_name = !prefix.is_empty()
        && prefix.chars().count() <= 40
        && (1..=4).contains(&words)
        && prefix.chars().next().is_some_and(|c| c.is_alphabetic())
        && prefix
            .chars()
            .all(|c| c.is_alphanumeric() || c == ' ' || c == '-' || c == '\'');
    (looks_like_name && !rest.is_empty()).then_some((prefix, rest))
}

/// Turn transcript turns into attributed `(speaker, statement)` pairs.
///
/// One pair per non-blank turn, in transcript order. Speaker and statement
/// are whitespace-normalised; the speaker named by the turn is preserved
/// verbatim (after trimming) and never replaced with the previous speaker
/// or guessed. Two honest exceptions, both named rather than hidden:
///
/// * a blank turn is skipped — there is nothing to remember;
/// * a turn whose speaker field is blank but whose text opens with
///   `Name: …` takes that name, and a turn with no recoverable speaker is
///   attributed to [`UNKNOWN_SPEAKER`] instead of borrowing a neighbour's
///   name.
pub fn extract(transcript: &[(String, String)]) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for (speaker, utterance) in transcript {
        let mut who = normalize_whitespace(speaker);
        let mut what = normalize_whitespace(utterance);
        if what.is_empty() {
            continue;
        }
        if let Some((embedded, rest)) = split_speaker_prefix(&what)
            && (who.is_empty() || who.eq_ignore_ascii_case(&embedded))
        {
            who = embedded;
            what = rest;
        }
        if what.is_empty() {
            continue;
        }
        if who.is_empty() {
            who = UNKNOWN_SPEAKER.to_string();
        }
        pairs.push((who, what));
    }
    pairs
}

/// Whether one statement reads as a decision: settled, not proposed.
///
/// Case-insensitive. A statement ending in `?` is a question and never a
/// decision; an explicitly pending statement ("not decided yet") is vetoed
/// even though it contains a strong marker; a hedged future statement
/// ("maybe we will ship") needs a strong marker to count, a bare one does
/// not survive its hedge.
fn is_decision(statement: &str) -> bool {
    let lower = statement.to_ascii_lowercase();
    if lower.trim_end().ends_with('?') {
        return false;
    }
    if PENDING_MARKERS.iter().any(|m| lower.contains(m)) {
        return false;
    }
    if STRONG_MARKERS.iter().any(|m| lower.contains(m)) {
        return true;
    }
    FUTURE_MARKERS.iter().any(|m| lower.contains(m))
        && !TENTATIVE_MARKERS.iter().any(|m| lower.contains(m))
}

/// Keep only the decision-like statements from attributed `pairs`.
///
/// Returns the statements themselves, in transcript order. Attribution is
/// not repeated here: [`run`] keeps it by filtering the same pairs into
/// objects, so the two views cannot disagree about which lines counted.
pub fn decided(pairs: &[(String, String)]) -> Vec<String> {
    pairs
        .iter()
        .filter(|(_, statement)| is_decision(statement))
        .map(|(_, statement)| statement.clone())
        .collect()
}

/// One transcript entry as `(speaker, statement)` strings.
///
/// An entry is an object with string `speaker` and `statement` keys
/// (`text` and `utterance` also answer for the statement, `name` for the
/// speaker), or a two-element `[speaker, statement]` array of strings.
/// Anything else is an error naming the entry: a malformed row must fail
/// the receipt loudly rather than be dropped and counted as accepted.
fn parse_entry(entry: &Value, index: usize) -> Result<(String, String)> {
    match entry {
        Value::Array(items) if items.len() == 2 => {
            let speaker = items[0]
                .as_str()
                .ok_or_else(|| anyhow!("transcript entry {index} speaker must be a string"))?;
            let statement = items[1]
                .as_str()
                .ok_or_else(|| anyhow!("transcript entry {index} statement must be a string"))?;
            Ok((speaker.to_string(), statement.to_string()))
        }
        Value::Object(_) => {
            let speaker = entry
                .get("speaker")
                .or_else(|| entry.get("name"))
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("transcript entry {index} needs a 'speaker' string"))?;
            let statement = entry
                .get("statement")
                .or_else(|| entry.get("text"))
                .or_else(|| entry.get("utterance"))
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("transcript entry {index} needs a 'statement' string"))?;
            Ok((speaker.to_string(), statement.to_string()))
        }
        _ => bail!("transcript entry {index} must be an object or a [speaker, statement] pair"),
    }
}

/// Build a meeting-memory receipt from JSON args.
///
/// Args must be an object with a `transcript` array (a `turns` array also
/// answers). The receipt carries every extracted statement with its
/// speaker, the decision subset twice — as attributed objects and as the
/// plain strings [`decided`] returns — and the distinct speakers seen.
/// `accepted` counts exactly the decisions: it is measured from the
/// extracted pairs, never defaulted, so a transcript with no decisions
/// reports `0` and an empty transcript reports `0` everywhere. A missing
/// or malformed `transcript` is an error, not an empty receipt.
pub fn run(args: &Value) -> Result<Value> {
    let field: &Value = match args.get("transcript").or_else(|| args.get("turns")) {
        Some(value) => value,
        None if args.is_array() => args,
        None => bail!("meeting memory requires a 'transcript' array"),
    };
    let entries = field
        .as_array()
        .ok_or_else(|| anyhow!("'transcript' must be an array"))?;

    let mut raw: Vec<(String, String)> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        raw.push(parse_entry(entry, index)?);
    }
    let pairs = extract(&raw);
    let decision_pairs: Vec<&(String, String)> = pairs
        .iter()
        .filter(|(_, statement)| is_decision(statement))
        .collect();
    let decision_statements = decided(&pairs);
    debug_assert_eq!(decision_pairs.len(), decision_statements.len());

    let mut speakers: Vec<String> = Vec::new();
    for (speaker, _) in &pairs {
        if !speakers.contains(speaker) {
            speakers.push(speaker.clone());
        }
    }
    speakers.sort();

    let statements: Vec<Value> = pairs
        .iter()
        .map(|(speaker, statement)| json!({ "speaker": speaker, "statement": statement }))
        .collect();
    let decisions: Vec<Value> = decision_pairs
        .iter()
        .map(|(speaker, statement)| json!({ "speaker": speaker, "statement": statement }))
        .collect();
    let accepted = decision_statements.len();
    let speaker_count = speakers.len();

    Ok(json!({
        "schema": SCHEMA,
        "kind": "meeting_memory",
        "statements": statements,
        "decisions": decisions,
        "decision_statements": decision_statements,
        "speakers": speakers,
        "counts": {
            "entries": raw.len(),
            "statements": pairs.len(),
            "decisions": accepted,
            "accepted": accepted,
            "speakers": speaker_count,
        },
        "accepted": accepted,
        "reason": format!(
            "{} attributed statement(s) extracted from {} transcript entr{}; {} decision(s) accepted into memory",
            pairs.len(),
            raw.len(),
            if raw.len() == 1 { "y" } else { "ies" },
            accepted,
        ),
    }))
}
