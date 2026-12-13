//! F18 — receipt checks for attestation-only ownership inference.
//!
//! Compiled with plain `rustc --test` as well as `cargo test`: the module is
//! pulled in by path so no change to `src/lib.rs` is needed to run these. Every
//! test reads the receipt returned by `run`, because the receipt is the contract
//! a caller actually sees. Abstention is checked through the first-class
//! `Option` returned by `attested_owner`.

#[path = "../src/ownership_inference.rs"]
mod ownership_inference;

use std::collections::BTreeMap;

use ownership_inference::{Value, attested_owner, from_json, infer, run};

fn args_for(paths: &[&str]) -> Value {
    let paths = Value::Arr(
        paths
            .iter()
            .map(|path| Value::Str((*path).to_owned()))
            .collect(),
    );
    Value::Obj(BTreeMap::from([("paths".to_owned(), paths)]))
}

fn receipt(paths: &[&str]) -> Value {
    run(&args_for(paths)).expect("a paths array always produces a receipt")
}

/// An explicit attestation yields exactly that owner, in a receipt and directly.
#[test]
fn attested_owner_is_returned() {
    let raw = "src/payments/refund.rs|owner=alice";

    assert_eq!(
        attested_owner(raw),
        Some("alice".to_owned()),
        "the owner comes from the attestation, not from the path"
    );
    assert_eq!(
        infer(&[raw.to_owned()]),
        vec![("src/payments/refund.rs".to_owned(), "alice".to_owned())]
    );

    let args = from_json(r#"{"paths":["src/payments/refund.rs|owner=alice"]}"#)
        .expect("args parse as JSON");
    let receipt = run(&args).expect("an attested path produces a receipt");
    assert_eq!(receipt.get("attested"), Some(&Value::Num(1)));
    assert_eq!(receipt.get("abstained"), Some(&Value::Num(0)));
    let owners = receipt.get("owners").and_then(Value::as_array).unwrap();
    assert_eq!(owners.len(), 1);
    assert_eq!(
        owners[0].get("path"),
        Some(&Value::Str("src/payments/refund.rs".to_owned()))
    );
    assert_eq!(
        owners[0].get("owner"),
        Some(&Value::Str("alice".to_owned()))
    );
    assert_eq!(
        receipt.get("abstained_paths"),
        Some(&Value::Arr(Vec::new()))
    );
    assert!(
        receipt.to_json().contains(r#""owner":"alice""#),
        "the rendered receipt carries the attested owner"
    );
}

/// A path with no attestation abstains: no owner is emitted, and it is listed.
#[test]
fn unattested_path_abstains() {
    let raw = "src/payments/refund.rs";

    assert_eq!(attested_owner(raw), None, "no claim means abstain");
    assert_eq!(infer(&[raw.to_owned()]), Vec::new());

    let receipt = receipt(&[raw]);
    assert_eq!(receipt.get("attested"), Some(&Value::Num(0)));
    assert_eq!(receipt.get("abstained"), Some(&Value::Num(1)));
    assert_eq!(receipt.get("owners"), Some(&Value::Arr(Vec::new())));
    assert_eq!(
        receipt.get("abstained_paths"),
        Some(&Value::Arr(vec![Value::Str(raw.to_owned())]))
    );
    assert_eq!(receipt.get("guessed"), Some(&Value::Bool(false)));
}

/// Nothing resembling an owner is ever guessed from path shape, even a strong
/// hint such as a person's name in the directory or a conventional layout.
#[test]
fn no_owner_is_guessed_from_path_shape() {
    let paths = [
        "src/payments/refund.rs",
        "src/payments/mod.rs",
        "docs/payments.md",
        "alice/notes.txt",
        "src/x.rs|owner=",
    ];

    assert!(
        paths.iter().all(|path| attested_owner(path).is_none()),
        "every input here is unattested"
    );
    assert_eq!(
        infer(&paths.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>()),
        Vec::new()
    );

    let receipt = receipt(&paths);
    assert_eq!(receipt.get("attested"), Some(&Value::Num(0)));
    assert_eq!(receipt.get("guessed"), Some(&Value::Bool(false)));
    assert_eq!(receipt.get("owners"), Some(&Value::Arr(Vec::new())));
}
