//! F139 — receipt checks for subagent delegation provenance chains.
//!
//! The module is included by path so these tests grade the same pure core the
//! CLI will dispatch to once `src/delegation_provenance.rs` is declared in
//! `lib.rs`. No I/O, no network — only values and arithmetic.

#[path = "../src/delegation_provenance.rs"]
mod delegation_provenance;

use serde_json::{Value, json};

use delegation_provenance::{Link, chain, run};

fn link(parent: Option<&str>, child: &str, grant_ms: u64) -> Link {
    Link {
        parent: parent.map(str::to_owned),
        child: child.to_owned(),
        grant_ms,
    }
}

fn args(links: Vec<Value>) -> Value {
    json!({ "links": links })
}

#[test]
fn chain_is_walkable_from_root_to_leaf() {
    let edges = [
        link(None, "root", 100),
        link(Some("root"), "scout", 50),
        link(Some("scout"), "writer", 25),
    ];
    assert_eq!(chain(&edges), ["root", "scout", "writer"]);

    let receipt = run(&args(vec![
        json!({"parent": null, "child": "root", "grant_ms": 100}),
        json!({"parent": "root", "child": "scout", "grant_ms": 50}),
        json!({"parent": "scout", "child": "writer", "grant_ms": 25}),
    ]))
    .expect("a rooted chain produces a receipt");

    assert_eq!(receipt["kind"], "delegation_provenance");
    assert_eq!(receipt["link_count"], 3);
    assert_eq!(receipt["chain"], json!(["root", "scout", "writer"]));
    assert_eq!(receipt["orphans"], json!([]));
    assert_eq!(receipt["walkable"], true);
    assert_eq!(receipt["complete"], true);

    // A rootless or empty input is not walkable and claims no chain.
    assert_eq!(chain(&[]), Vec::<String>::new());
    let rootless = run(&args(vec![
        json!({"parent": "ghost", "child": "x", "grant_ms": 1}),
    ]))
    .expect("rootless input still parses");
    assert_eq!(rootless["walkable"], false);
    assert_eq!(rootless["chain"], json!([]));
}

#[test]
fn orphan_link_is_detected_in_the_receipt() {
    let receipt = run(&args(vec![
        json!({"parent": null, "child": "root", "grant_ms": 100}),
        json!({"parent": "root", "child": "child", "grant_ms": 40}),
        json!({"parent": "missing-parent", "child": "lost", "grant_ms": 999}),
    ]))
    .expect("an orphan does not refuse the receipt");

    assert_eq!(receipt["chain"], json!(["root", "child"]));
    assert_eq!(receipt["orphans"], json!(["lost"]));
    assert_eq!(
        receipt["walkable"], true,
        "the rooted half is still walkable"
    );
    assert_eq!(
        receipt["complete"], false,
        "an orphan makes the chain incomplete"
    );

    // A second root is an orphan too, and a cycle cannot spin forever.
    let two_roots = run(&args(vec![
        json!({"parent": null, "child": "a", "grant_ms": 1}),
        json!({"parent": null, "child": "b", "grant_ms": 2}),
    ]))
    .expect("two roots parse");
    assert_eq!(two_roots["chain"], json!(["a"]));
    assert_eq!(two_roots["orphans"], json!(["b"]));

    let cyclic = [
        link(None, "a", 1),
        link(Some("a"), "b", 1),
        link(Some("b"), "a", 1),
    ];
    assert_eq!(chain(&cyclic), ["a", "b"], "a visited node ends the walk");
}

#[test]
fn grant_budget_is_visible_and_counts_chain_links_only() {
    let receipt = run(&args(vec![
        json!({"parent": null, "child": "root", "grant_ms": 100}),
        json!({"parent": "root", "child": "child", "grant_ms": 250}),
        json!({"parent": "child", "child": "leaf", "grant_ms": 25}),
        json!({"parent": "nowhere", "child": "orphan", "grant_ms": 9_999}),
    ]))
    .expect("receipt with an orphan grant");

    assert_eq!(
        receipt["grant_budget_ms"],
        json!(375),
        "only walkable chain grants count; the orphan grant is excluded"
    );
    assert_eq!(receipt["chain"], json!(["root", "child", "leaf"]));
    assert_eq!(receipt["orphans"], json!(["orphan"]));

    // Malformed args are refused rather than yielding a partial receipt.
    assert!(run(&json!({})).is_err(), "missing links array");
    assert!(
        run(&args(vec![
            json!({"parent": null, "child": "", "grant_ms": 1})
        ]))
        .is_err(),
        "empty child"
    );
    assert!(
        run(&args(vec![
            json!({"parent": null, "child": "x", "grant_ms": -1})
        ]))
        .is_err(),
        "negative grant"
    );
}
