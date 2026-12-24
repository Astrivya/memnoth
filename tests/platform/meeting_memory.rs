//! F47: meeting to memory — attribution, decisions, honest acceptance.
//!
//! A transcript turn becomes memory only with its speaker attached, and
//! only decision-like statements are accepted as decisions. The three
//! receipts pinned here are: attribution is preserved turn by turn, the
//! decision subset is extracted (questions, hedges and pending items are
//! not decisions), and the accepted count is measured from the extracted
//! pairs — never defaulted.

#[path = "../../src/features/meeting_memory.rs"]
mod meeting_memory;

use meeting_memory::{SCHEMA, UNKNOWN_SPEAKER, decided, extract, run};
use serde_json::json;

fn pair(speaker: &str, statement: &str) -> (String, String) {
    (speaker.to_string(), statement.to_string())
}

#[test]
fn attribution_is_preserved_per_turn() {
    let transcript = vec![
        pair("Alice", "  We decided to   ship on Friday. "),
        pair("Bob", "The memo goes out today."),
        pair("", "Alice: the memo goes out today."),
        pair("Carol", "   "),
        pair("  ", "No name was recorded for this line."),
    ];
    let pairs = extract(&transcript);
    assert_eq!(
        pairs,
        vec![
            pair("Alice", "We decided to ship on Friday."),
            pair("Bob", "The memo goes out today."),
            pair("Alice", "the memo goes out today."),
            pair(UNKNOWN_SPEAKER, "No name was recorded for this line."),
        ],
        "every non-blank turn keeps its own speaker, in order; a blank turn \
         is skipped and a nameless turn names the gap instead of borrowing \
         the previous speaker"
    );

    let receipt = run(&json!({
        "transcript": [
            { "speaker": "Alice", "statement": "We decided to ship on Friday." },
            { "speaker": "Bob", "statement": "The memo goes out today." },
            ["", "Alice: the memo goes out today."],
            { "speaker": "Carol", "statement": "   " },
            { "speaker": "  ", "statement": "No name was recorded for this line." },
        ]
    }))
    .expect("a well-formed transcript produces a receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["counts"]["entries"], 5);
    assert_eq!(receipt["counts"]["statements"], 4);
    let speakers: Vec<&str> = receipt["statements"]
        .as_array()
        .expect("statements is an array")
        .iter()
        .map(|row| row["speaker"].as_str().expect("speaker is a string"))
        .collect();
    assert_eq!(speakers, ["Alice", "Bob", "Alice", "unknown"]);
    assert_eq!(receipt["speakers"], json!(["Alice", "Bob", "unknown"]));
}

#[test]
fn decisions_are_extracted_and_questions_are_not() {
    let pairs = extract(&[
        pair("Alice", "We decided to ship on Friday."),
        pair("Bob", "Maybe we will ship on Friday."),
        pair("Carol", "Agreed: the memo goes out today."),
        pair("Dan", "Should we ship on Friday?"),
        pair("Eve", "We have not decided the vendor yet."),
        pair("Frank", "We will launch the beta in June."),
    ]);
    assert_eq!(
        decided(&pairs),
        [
            "We decided to ship on Friday.",
            "Agreed: the memo goes out today.",
            "We will launch the beta in June.",
        ],
        "a hedged future, a question and an explicitly undecided item are \
         not decisions, however decision-shaped their words look"
    );

    let receipt = run(&json!({
        "transcript": [
            { "speaker": "Alice", "statement": "We decided to ship on Friday." },
            { "speaker": "Bob", "statement": "Maybe we will ship on Friday." },
            { "speaker": "Carol", "statement": "Agreed: the memo goes out today." },
            { "speaker": "Dan", "statement": "Should we ship on Friday?" },
            { "speaker": "Eve", "statement": "We have not decided the vendor yet." },
            { "speaker": "Frank", "statement": "We will launch the beta in June." },
        ]
    }))
    .expect("a well-formed transcript produces a receipt");
    assert_eq!(
        receipt["decision_statements"],
        json!([
            "We decided to ship on Friday.",
            "Agreed: the memo goes out today.",
            "We will launch the beta in June.",
        ])
    );
    let decision_speakers: Vec<&str> = receipt["decisions"]
        .as_array()
        .expect("decisions is an array")
        .iter()
        .map(|row| row["speaker"].as_str().expect("speaker is a string"))
        .collect();
    assert_eq!(decision_speakers, ["Alice", "Carol", "Frank"]);
}

#[test]
fn acceptance_is_counted_honestly() {
    let receipt = run(&json!({
        "transcript": [
            { "speaker": "Alice", "statement": "We decided to ship on Friday." },
            { "speaker": "Bob", "statement": "The memo goes out today." },
            { "speaker": "Carol", "statement": "We will launch the beta in June." },
            { "speaker": "Dan", "statement": "Should we ship on Friday?" },
            { "speaker": "Eve", "statement": "   " },
        ]
    }))
    .expect("a well-formed transcript produces a receipt");
    assert_eq!(receipt["counts"]["entries"], 5);
    assert_eq!(
        receipt["counts"]["statements"], 4,
        "blank turns are not statements"
    );
    assert_eq!(receipt["counts"]["decisions"], 2);
    assert_eq!(receipt["counts"]["accepted"], 2);
    assert_eq!(
        receipt["accepted"], 2,
        "accepted is the measured decision count"
    );
    assert_eq!(
        receipt["decision_statements"].as_array().map(Vec::len),
        Some(2)
    );

    let no_decisions = run(&json!({
        "transcript": [
            { "speaker": "Alice", "statement": "The memo goes out today." },
            { "speaker": "Bob", "statement": "Should we ship on Friday?" },
        ]
    }))
    .expect("a transcript without decisions still produces a receipt");
    assert_eq!(no_decisions["counts"]["statements"], 2);
    assert_eq!(
        no_decisions["accepted"], 0,
        "no decisions means zero accepted, never a defaulted one"
    );

    let empty = run(&json!({ "transcript": [] })).expect("an empty transcript is measurable");
    assert_eq!(empty["counts"]["entries"], 0);
    assert_eq!(empty["counts"]["statements"], 0);
    assert_eq!(empty["accepted"], 0);

    assert!(
        run(&json!({})).is_err(),
        "a missing transcript is an error, not an empty receipt"
    );
    assert!(
        run(&json!({ "transcript": [{ "speaker": "Alice" }] })).is_err(),
        "a malformed entry fails the receipt instead of being dropped and \
         silently counted as not accepted"
    );
}
