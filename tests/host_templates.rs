//! MC-31 receipts: every supported kind emits both transport types, an
//! unknown kind is refused by name, and the matrix counts reconcile
//! against its rows.
//!
//! The module is included by source path so these tests run before the
//! verb is wired into the dispatcher, and so the same file compiles
//! inside the crate.

#[path = "../src/host_templates.rs"]
mod host_templates;

use host_templates::{KINDS, SCHEMA, TOKEN_ENV_REF, matrix, run, template};
use serde_json::{Value, json};

#[test]
fn each_kind_has_stdio_and_http_types() {
    for kind in KINDS {
        let row = template(kind).expect("supported kind template");
        assert_eq!(row["kind"], json!(kind), "{row}");
        let stdio = row["stdio_type"].as_str().expect("stdio type string");
        let http = row["http_type"].as_str().expect("http type string");
        assert!(!stdio.trim().is_empty(), "empty stdio type for {kind}");
        assert!(!http.trim().is_empty(), "empty http type for {kind}");
        assert_ne!(stdio, http, "both transports share one type for {kind}");
    }

    // Lookup is case-insensitive and trims, but the canonical spelling
    // in the row is the matrix spelling, not the caller's.
    let shouted = format!("  {}  ", KINDS[1].to_uppercase());
    let row = template(&shouted).expect("canonicalised template");
    assert_eq!(row["kind"], json!(KINDS[1]));

    let receipt =
        run(&json!({ "action": "template", "kind": KINDS[0] })).expect("template receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("template"));
    assert_eq!(receipt["kind"], json!(KINDS[0]));
    assert!(
        receipt["stdio_type"]
            .as_str()
            .is_some_and(|t| !t.is_empty()),
        "{receipt}"
    );
    assert!(
        receipt["http_type"].as_str().is_some_and(|t| !t.is_empty()),
        "{receipt}"
    );
    // Env refs only: the sole credential-shaped value is a reference.
    assert_eq!(receipt["env_refs"], json!([TOKEN_ENV_REF]));
}

#[test]
fn unknown_kind_is_refused_by_name() {
    let error = template("nope-host").expect_err("unknown kind must be refused");
    assert!(
        error.to_string().contains("nope-host"),
        "error must name the kind as supplied: {error}"
    );

    let error = run(&json!({ "action": "template", "kind": "ghost-kind" }))
        .expect_err("unknown kind must be refused through run");
    assert!(
        error.to_string().contains("ghost-kind"),
        "error must name the kind as supplied: {error}"
    );
}

#[test]
fn matrix_counts_reconcile() {
    let m = matrix(&KINDS);
    assert_eq!(m["schema"], json!(SCHEMA));
    let rows = m["rows"].as_array().expect("matrix rows");
    let requested = m["requested"].as_u64().expect("requested count");
    let supported = m["supported"].as_u64().expect("supported count");
    let unsupported = m["unsupported"].as_u64().expect("unsupported count");
    assert_eq!(requested as usize, KINDS.len());
    assert_eq!(rows.len() as u64, requested);
    assert_eq!(supported + unsupported, requested);
    assert_eq!(unsupported, 0);
    assert_eq!(m["stdio_count"], json!(supported));
    assert_eq!(m["http_count"], json!(supported));

    let mut stdio_rows = 0u64;
    let mut http_rows = 0u64;
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row["kind"], json!(KINDS[index]), "{row}");
        assert_eq!(row["supported"], Value::Bool(true), "{row}");
        if row["stdio_type"].as_str().is_some_and(|t| !t.is_empty()) {
            stdio_rows += 1;
        }
        if row["http_type"].as_str().is_some_and(|t| !t.is_empty()) {
            http_rows += 1;
        }
    }
    assert_eq!(stdio_rows, supported);
    assert_eq!(http_rows, supported);

    // An unknown kind stays as a visible row, and the counts still
    // reconcile: requested is rows, supported plus unsupported.
    let mixed = matrix(&[KINDS[0], "bogus-kind", KINDS[3]]);
    let rows = mixed["rows"].as_array().expect("mixed rows");
    assert_eq!(mixed["requested"], json!(3));
    assert_eq!(mixed["supported"], json!(2));
    assert_eq!(mixed["unsupported"], json!(1));
    assert_eq!(rows.len(), 3);
    assert_eq!(
        mixed["supported"].as_u64().unwrap() + mixed["unsupported"].as_u64().unwrap(),
        mixed["requested"].as_u64().unwrap()
    );
    assert_eq!(rows[1]["supported"], Value::Bool(false));
    assert_eq!(rows[1]["stdio_type"], Value::Null);
    assert_eq!(rows[1]["http_type"], Value::Null);
    assert!(
        rows[1]["error"]
            .as_str()
            .is_some_and(|e| e.contains("bogus-kind")),
        "{row}",
        row = rows[1]
    );

    let receipt =
        run(&json!({ "action": "matrix", "kinds": [KINDS[0], KINDS[3]] })).expect("matrix receipt");
    assert_eq!(receipt["requested"], json!(2));
    assert_eq!(receipt["supported"], json!(2));
    assert_eq!(receipt["unsupported"], json!(0));
    assert_eq!(receipt["rows"].as_array().expect("rows").len(), 2);
    assert_eq!(receipt["env_refs"], json!([TOKEN_ENV_REF]));
}
