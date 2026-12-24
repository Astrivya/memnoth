//! F143 — receipt tests for team context search over a cross-repo index.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands (another agent owns `lib.rs`, `cli.rs` and `commands.rs`).
//! Once the module is exported from the library, this file can switch to
//! `use memnoth::team_context_search::…` without changing any test body.
//!
//! Three receipts are checked: a cross-repo answer where every shown row names
//! its source and trim reason; a denied source whose content is absent; and a
//! trim reason that describes exactly what was shown.

#[path = "../../src/team/team_context_search.rs"]
mod team_context_search;

use team_context_search::{
    EXCERPT_LIMIT, SearchAnswer, TeamSearchArgs, TrimReason, answer, render_hit, run, search,
};

fn index() -> Vec<(String, String)> {
    vec![
        (
            "repo-api".to_string(),
            "retry policy uses exponential backoff".to_string(),
        ),
        (
            "repo-web".to_string(),
            "the vault stores bi-temporal facts".to_string(),
        ),
        (
            "repo-cli".to_string(),
            "team context search answers org-wide questions".to_string(),
        ),
    ]
}

/// A cross-repo answer carries one receipt per shown row, each naming its source
/// and the reason its excerpt looks the way it does. The partition reconciles
/// with the rows that were offered.
#[test]
fn cross_repo_answer_carries_a_receipt_per_repo() {
    let index = index();
    let hits = search(&index, "exponential backoff vault");
    assert_eq!(
        hits.len(),
        2,
        "two repos contribute a term each (one twice)"
    );
    assert_eq!(hits[0].source, "repo-api");
    assert_eq!(hits[0].score, 2);
    assert_eq!(hits[0].trim_reason, TrimReason::IncludedFull);
    assert_eq!(hits[1].source, "repo-web");
    assert_eq!(hits[1].score, 1);
    assert_eq!(hits[1].trim_reason, TrimReason::IncludedFull);
    assert!(
        hits.iter().all(|hit| hit.trim_reason.is_shown()),
        "a returned hit must carry a shown reason"
    );

    let answer: SearchAnswer = answer(&index, "exponential backoff vault");
    assert!(answer.accounting_holds());
    assert_eq!(answer.offered_count, 3);
    assert_eq!(answer.shown_count, 2);
    assert_eq!(answer.skipped_count, 1);
    assert_eq!(answer.receipts.len(), 3, "one receipt per offered repo");
    assert_eq!(
        answer.receipts[2].trim_reason,
        TrimReason::NoMatch,
        "the unmatched repo is accounted for, not silently dropped"
    );
    assert!(!answer.receipts[2].shown);
    assert!(answer.receipts[2].excerpt.is_empty());

    let value = run(&TeamSearchArgs {
        query: "exponential backoff vault".to_string(),
        index,
    })
    .expect("a non-empty question answers");
    assert_eq!(value["schema"], "mn-team-context-search/1");
    assert_eq!(value["hits"].as_array().map_or(0, Vec::len), 2);
    assert_eq!(value["receipts"].as_array().map_or(0, Vec::len), 3);
}

/// A denied source is absent from the answer: no hit names it, none of its
/// content reaches the JSON, and its receipt carries an empty excerpt with the
/// reason that says why.
#[test]
fn denied_sources_absent_from_the_answer() {
    let index = vec![
        (
            "repo-a".to_string(),
            "public note about rotation".to_string(),
        ),
        (
            "!repo-secret".to_string(),
            "rotation secret alpha bravo".to_string(),
        ),
    ];
    let hits = search(&index, "rotation");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "repo-a");
    assert!(
        hits.iter().all(|hit| !hit.source.contains("repo-secret")),
        "a denied source never becomes a hit"
    );

    let answer = answer(&index, "rotation");
    assert!(answer.accounting_holds());
    let denied = answer
        .receipts
        .iter()
        .find(|receipt| receipt.source == "repo-secret")
        .expect("the denied row is still accounted for");
    assert_eq!(denied.trim_reason, TrimReason::DeniedSource);
    assert!(!denied.shown);
    assert!(denied.excerpt.is_empty());
    assert!(denied.excerpt != "rotation secret alpha bravo");

    let value = run(&TeamSearchArgs {
        query: "rotation".to_string(),
        index,
    })
    .expect("a non-empty question answers");
    let wire = value.to_string();
    assert!(
        !wire.contains("alpha bravo"),
        "denied content must not leak"
    );
    assert!(!wire.contains("!repo-secret"), "the deny marker is removed");
    assert!(
        wire.contains("denied_source"),
        "the reason is stated honestly"
    );
}

/// A trim reason is a claim about the excerpt: `included_full` only when the
/// whole row is shown, `excerpt_shortened` only when characters were cut, and an
/// empty excerpt for every row that was not shown.
#[test]
fn trim_reasons_honest_about_what_was_shown() {
    let mut long = "filler ".repeat(40);
    long.push_str("needle marker");
    assert!(long.chars().count() > EXCERPT_LIMIT);
    let index = vec![
        ("repo-long".to_string(), long.clone()),
        ("repo-short".to_string(), "a needle here".to_string()),
        ("!repo-denied".to_string(), "needle withheld".to_string()),
        ("repo-none".to_string(), "nothing relevant".to_string()),
    ];

    let hits = search(&index, "needle");
    assert_eq!(hits.len(), 2);
    let shortened = &hits[0];
    assert_eq!(shortened.source, "repo-long");
    assert_eq!(shortened.trim_reason, TrimReason::ExcerptShortened);
    assert!(
        shortened.excerpt.chars().count() <= EXCERPT_LIMIT,
        "the excerpt is actually bounded"
    );
    assert_ne!(shortened.excerpt, long, "the content was really cut");
    assert!(long.contains(&shortened.excerpt), "an excerpt is verbatim");
    assert!(
        shortened.excerpt.contains("needle"),
        "the window keeps the match"
    );
    assert!(
        render_hit(shortened).contains("excerpt_shortened"),
        "the rendered receipt agrees with the reason"
    );

    let full = &hits[1];
    assert_eq!(full.source, "repo-short");
    assert_eq!(full.trim_reason, TrimReason::IncludedFull);
    assert_eq!(full.excerpt, "a needle here");
    assert_eq!(full.score, 1);

    let answer = answer(&index, "needle");
    assert!(answer.accounting_holds());
    for receipt in &answer.receipts {
        if receipt.shown {
            assert!(receipt.trim_reason.is_shown());
            assert!(!receipt.excerpt.is_empty());
        } else {
            assert!(receipt.excerpt.is_empty(), "a skipped row shows no content");
            assert!(!receipt.trim_reason.is_shown());
        }
    }
    assert_eq!(
        answer.receipts[2].trim_reason,
        TrimReason::DeniedSource,
        "the denied row says it was denied"
    );
    assert_eq!(answer.receipts[3].trim_reason, TrimReason::NoMatch);
    assert_eq!(TrimReason::DeniedSource.as_str(), "denied_source");
}
