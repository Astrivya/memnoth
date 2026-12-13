//! F149 — receipt tests for the auto team wiki.
//!
//! The module is included by path so these tests compile with a plain `rustc
//! --test` as well as under `cargo test`. No existing crate file is modified.

// The tests exercise the generation path; the helpers and export path are
// compiled here too, so allow dead code for parts this file does not call.
#[allow(dead_code)]
#[path = "../src/auto_wiki.rs"]
mod auto_wiki;

use auto_wiki::{Args, Decision, Reason, Value, build, generate, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
}

fn as_arr(value: &Value) -> &[Value] {
    value
        .as_arr()
        .unwrap_or_else(|| panic!("expected array, got {value:?}"))
}

fn as_str(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("expected string, got {value:?}"))
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected boolean, got {value:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        _ => panic!("expected number, got {value:?}"),
    }
}

#[test]
fn page_cites_sources_every_published_claim_resolves() {
    let sources = vec![
        (
            "vault:team.md".to_owned(),
            "@page Operations\nStandup is daily at 09:00 [@vault:team.md]\nOn-call rotates weekly [@vault:team.md]"
                .to_owned(),
        ),
        (
            "graph:fn:oncall".to_owned(),
            "@page Operations\nOn-call owner is linked in the graph [@graph:fn:oncall]".to_owned(),
        ),
    ];

    let wiki = build(&sources);
    assert_eq!(wiki.pages.len(), 1);
    assert_eq!(wiki.pages[0].title, "Operations");
    assert_eq!(wiki.pages[0].claims.len(), 3);
    assert!(wiki.pages[0].demoted.is_empty());
    assert_eq!(wiki.receipts.len(), 3);
    assert!(
        wiki.receipts
            .iter()
            .all(|r| r.decision == Decision::Cited && r.reason == Reason::Cited)
    );
    assert!(wiki.published_claims_are_cited(&wiki.source_ids));

    let value = generate(&sources);
    assert_eq!(as_str(field(&value, "schema")), auto_wiki::SCHEMA);
    assert!(as_bool(field(
        field(&value, "invariant"),
        "published_claims_are_cited"
    )));
    assert_eq!(as_num(field(field(&value, "counts"), "cited")), 3);

    let pages = as_arr(field(&value, "pages"));
    let claims = as_arr(field(&pages[0], "claims"));
    assert_eq!(claims.len(), 3);
    let known = ["vault:team.md", "graph:fn:oncall"];
    for claim in claims {
        let ids = as_arr(field(claim, "sources"));
        assert!(!ids.is_empty(), "a published claim must be cited");
        for id in ids {
            assert!(known.contains(&as_str(id)), "unresolvable source: {id:?}");
        }
    }

    let report = run(&Args::new(sources)).expect("valid source set");
    let export = as_str(field(&report, "export"));
    assert!(export.contains("# Operations"));
    assert!(export.contains("[@vault:team.md]"));
    assert!(!export.contains("Demoted"));
    assert!(
        report
            .to_json_string()
            .contains("\"schema\":\"mn-auto-wiki/1\"")
    );
}

#[test]
fn uncited_claim_is_refused_not_published() {
    let sources = vec![
        (
            "vault:a.md".to_owned(),
            "This sentence has no citation".to_owned(),
        ),
        (
            "vault:b.md".to_owned(),
            "Cited claim [@vault:b.md]".to_owned(),
        ),
    ];

    let wiki = build(&sources);
    assert_eq!(wiki.pages.len(), 1);
    assert_eq!(
        wiki.pages[0].claims.len(),
        1,
        "only the cited claim is published"
    );
    let uncited = wiki
        .receipts
        .iter()
        .find(|r| r.claim == "This sentence has no citation")
        .expect("a refusal receipt is always emitted");
    assert_eq!(uncited.decision, Decision::Refused);
    assert_eq!(uncited.reason, Reason::Uncited);
    assert!(uncited.sources.is_empty());

    let ghost_sources = vec![(
        "vault:a.md".to_owned(),
        "Ghost claim [@missing:source]".to_owned(),
    )];
    let ghost_wiki = build(&ghost_sources);
    assert!(
        ghost_wiki.pages.is_empty(),
        "an unresolved claim must not create a page"
    );
    let ghost = &ghost_wiki.receipts[0];
    assert_eq!(ghost.decision, Decision::Refused);
    assert_eq!(ghost.reason, Reason::UnresolvedSource);
    assert_eq!(ghost.sources, vec!["missing:source".to_owned()]);

    let value = generate(&sources);
    assert_eq!(as_num(field(field(&value, "counts"), "refused")), 1);
    assert!(
        as_arr(field(&value, "receipts"))
            .iter()
            .any(|r| as_str(field(r, "decision")) == "refused")
    );
    assert!(wiki.published_claims_are_cited(&wiki.source_ids));

    let duplicates = Args::new(vec![
        ("same".to_owned(), "a [@same]".to_owned()),
        ("same".to_owned(), "b [@same]".to_owned()),
    ]);
    assert!(
        run(&duplicates).is_err(),
        "an ambiguous id set fails closed"
    );
}

#[test]
fn stale_source_claim_is_demoted_with_receipt() {
    let sources = vec![
        (
            "vault:current.md".to_owned(),
            "@page Runbook\nFresh claim [@vault:current.md]".to_owned(),
        ),
        (
            "vault:old.md".to_owned(),
            "@page Runbook\n@stale superseded by migration\nOld claim [@vault:old.md]".to_owned(),
        ),
    ];

    let wiki = build(&sources);
    let page = &wiki.pages[0];
    assert_eq!(
        page.claims.len(),
        1,
        "stale evidence is not a current claim"
    );
    assert_eq!(page.demoted.len(), 1);
    assert_eq!(page.demoted[0].sources, vec!["vault:old.md".to_owned()]);
    let receipt = wiki
        .receipts
        .iter()
        .find(|r| r.claim == "Old claim")
        .expect("a demotion receipt is always emitted");
    assert_eq!(receipt.decision, Decision::Demoted);
    assert_eq!(receipt.reason, Reason::StaleSource);
    assert!(wiki.published_claims_are_cited(&wiki.source_ids));

    let value = generate(&sources);
    assert_eq!(as_num(field(field(&value, "counts"), "demoted")), 1);
    let pages = as_arr(field(&value, "pages"));
    let demoted = as_arr(field(&pages[0], "demoted"));
    assert_eq!(demoted.len(), 1);
    let ids = as_arr(field(&demoted[0], "sources"));
    assert_eq!(ids.len(), 1);
    assert_eq!(as_str(&ids[0]), "vault:old.md");

    let report = run(&Args::new(sources)).expect("valid source set");
    let export = as_str(field(&report, "export"));
    assert!(export.contains("## Demoted (stale evidence)"));
    assert!(export.contains("Old claim [@vault:old.md]"));
}
