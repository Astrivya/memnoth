//! Receipt tests for synthetic teammate personas (F87).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `synthetic_personas` is exported from the library,
//! this file can switch to `use memnoth::synthetic_personas::…` without
//! changing a test body. Every test reads the receipt returned by `run` (or
//! `create`), because the receipt is the contract a caller actually sees.

#[path = "../src/synthetic_personas.rs"]
mod synthetic_personas;

use serde_json::{Value, json};
use synthetic_personas::{
    Persona, SYNTHETIC_MARKER, create, halt_if_unlabelled, is_real_person_id, run,
};

/// Every output of a synthetic persona is labelled synthetic: the receipts
/// from `create`, from `run` (with and without a body) and from a
/// hand-built [`Persona`] all carry the marker in their marker field, their
/// display label and their rendered text.
#[test]
fn every_output_is_labelled_synthetic() {
    let created = create("synthetic-reviewer-01", "Reviewer");
    let ran = run(&json!({ "id": "synthetic-reviewer-01", "label": "Reviewer" }))
        .expect("a synthetic id must produce a receipt");
    let ran_with_text = run(&json!({
        "id": "synthetic-reviewer-01",
        "label": "Reviewer",
        "text": "Ship it",
    }))
    .expect("a synthetic id with text must produce a receipt");
    let persona = Persona {
        id: "synthetic-reviewer-01".to_string(),
        label: "Reviewer".to_string(),
    };
    let from_struct = persona.to_receipt();

    for receipt in [&created, &ran, &ran_with_text, &from_struct] {
        assert_eq!(receipt["synthetic"], json!(true), "{receipt}");
        assert_eq!(receipt["refused"], json!(false), "{receipt}");
        assert_eq!(receipt["halted"], json!(false), "{receipt}");
        assert_eq!(
            receipt["synthetic_marker"],
            json!(SYNTHETIC_MARKER),
            "{receipt}"
        );
        assert!(
            receipt["display_label"]
                .as_str()
                .is_some_and(|text| text.starts_with("[SYNTHETIC]")),
            "display label must be labelled synthetic: {receipt}"
        );
        assert!(
            receipt["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("[SYNTHETIC]")),
            "rendered text must be labelled synthetic: {receipt}"
        );
        assert!(
            receipt.to_string().contains("SYNTHETIC"),
            "serialized output must carry the marker: {receipt}"
        );
        assert!(
            !halt_if_unlabelled(receipt["text"].as_str().expect("text is a string")),
            "labelled output must not halt: {receipt}"
        );
    }
    assert_eq!(
        ran_with_text["text"],
        json!("[SYNTHETIC] Reviewer: Ship it")
    );
    assert_eq!(
        persona.render_text("Ship it"),
        "[SYNTHETIC] Reviewer: Ship it"
    );
    assert!(persona.is_synthetic());
    assert_eq!(
        Persona::create("synthetic-reviewer-01", "Reviewer"),
        created
    );
}

/// The halt rule: text without the synthetic marker halts, including empty
/// text and prose that merely talks about a persona. Labelled text, in
/// either case, does not halt.
#[test]
fn unlabelled_text_halts() {
    assert!(halt_if_unlabelled("Reviewer: Ship it"));
    assert!(halt_if_unlabelled(""));
    assert!(halt_if_unlabelled("your synthetic teammate says hi"));

    assert!(!halt_if_unlabelled("[SYNTHETIC] Reviewer: Ship it"));
    assert!(!halt_if_unlabelled("[synthetic] Reviewer: Ship it"));
}

/// A real person id is refused, fail-closed: `create` returns a refused,
/// halted receipt that is not synthetic, and `run` errors instead of
/// producing a persona receipt for the id. This covers a bare name and an
/// email-shaped id alike.
#[test]
fn real_person_id_is_refused() {
    for id in ["alice", "jane.doe@example.com"] {
        assert!(is_real_person_id(id), "{id} must read as a real person id");
        let receipt: Value = create(id, "Alice");
        assert_eq!(receipt["synthetic"], json!(false), "{id}: {receipt}");
        assert_eq!(receipt["refused"], json!(true), "{id}: {receipt}");
        assert_eq!(receipt["halted"], json!(true), "{id}: {receipt}");
        assert_eq!(receipt["id"], json!(id), "{receipt}");
        let reason = receipt["reason"].as_str().expect("reason is a string");
        assert!(
            reason.contains("refused") && reason.contains("real person"),
            "refusal must say why: {reason}"
        );
    }

    let error = run(&json!({ "id": "alice", "label": "Alice" }))
        .expect_err("a real person id must be refused by run");
    let message = error.to_string();
    assert!(
        message.contains("refused") && message.contains("real person"),
        "run refusal must say why: {message}"
    );
}
