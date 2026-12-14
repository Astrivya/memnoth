//! Focused receipt tests for skill evolution (F84).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Every test reads the receipt returned by `run`, because
//! the receipt is the contract a caller actually sees: precision with its
//! denominator, skills below the 30% bar flagged by name, and a rollback
//! drill that restores the prior version.

#[path = "../src/skill_evolution.rs"]
mod skill_evolution;

use serde_json::{Value, json};
use skill_evolution::{PRECISION_BAR, SCHEMA, SkillUse, precision, rollback, run};

fn skill_use(skill: &str, correct: bool) -> SkillUse {
    SkillUse {
        skill: skill.to_string(),
        correct,
    }
}

/// Precision is correct over total, and the denominator is on the receipt.
#[test]
fn precision_computed_with_denominator() {
    let uses = vec![
        skill_use("alpha", true),
        skill_use("alpha", true),
        skill_use("alpha", true),
        skill_use("alpha", false),
        skill_use("beta", true),
        skill_use("beta", true),
    ];

    let direct = precision(&uses);
    assert_eq!(direct["skills"][0]["precision"], json!(0.75));
    assert_eq!(direct["skills"][0]["denominator"], json!(4));

    let receipt = run(&json!({
        "uses": [
            { "skill": "alpha", "correct": true },
            { "skill": "alpha", "correct": true },
            { "skill": "alpha", "correct": true },
            { "skill": "alpha", "correct": false },
            { "skill": "beta", "correct": true },
            { "skill": "beta", "correct": true },
        ],
    }))
    .expect("recorded uses must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["precision_bar"], json!(PRECISION_BAR));
    assert_eq!(receipt["observed"], json!(6));
    assert_eq!(receipt["skill_count"], json!(2));
    assert_eq!(receipt["flagged"], json!([]));

    let alpha = &receipt["skills"][0];
    assert_eq!(alpha["skill"], json!("alpha"));
    assert_eq!(alpha["correct"], json!(3));
    assert_eq!(alpha["total"], json!(4));
    assert_eq!(alpha["denominator"], json!(4));
    assert_eq!(alpha["precision"], json!(0.75));
    assert_eq!(alpha["below_bar"], json!(false));

    let beta = &receipt["skills"][1];
    assert_eq!(beta["skill"], json!("beta"));
    assert_eq!(beta["correct"], json!(2));
    assert_eq!(beta["total"], json!(2));
    assert_eq!(beta["denominator"], json!(2));
    assert_eq!(beta["precision"], json!(1.0));

    let denominators: u64 = receipt["skills"]
        .as_array()
        .expect("skills must be an array")
        .iter()
        .map(|row| {
            row["denominator"]
                .as_u64()
                .expect("denominator must be an integer")
        })
        .sum();
    assert_eq!(
        denominators,
        receipt["observed"]
            .as_u64()
            .expect("observed is an integer"),
        "per-skill denominators reconcile with every use offered",
    );
}

/// A skill under the 30% bar is flagged by name, per skill and in `flagged`.
#[test]
fn below_bar_flagged() {
    let receipt: Value = run(&json!({
        "uses": [
            { "skill": "alpha", "correct": true },
            { "skill": "alpha", "correct": true },
            { "skill": "alpha", "correct": true },
            { "skill": "alpha", "correct": false },
            { "skill": "weak", "correct": true },
            { "skill": "weak", "correct": false },
            { "skill": "weak", "correct": false },
            { "skill": "weak", "correct": false },
        ],
    }))
    .expect("recorded uses must produce a receipt");

    assert_eq!(receipt["observed"], json!(8));
    assert_eq!(receipt["flagged"], json!(["weak"]));
    assert_eq!(receipt["below_bar_count"], json!(1));

    let alpha = &receipt["skills"][0];
    assert_eq!(alpha["skill"], json!("alpha"));
    assert_eq!(alpha["precision"], json!(0.75));
    assert_eq!(alpha["below_bar"], json!(false));

    let weak = &receipt["skills"][1];
    assert_eq!(weak["skill"], json!("weak"));
    assert_eq!(weak["correct"], json!(1));
    assert_eq!(weak["denominator"], json!(4));
    assert_eq!(weak["precision"], json!(0.25));
    assert_eq!(weak["below_bar"], json!(true));
}

/// The rollback drill restores the prior version, cleanly.
#[test]
fn rollback_restores_prior() {
    let history: Vec<String> = ["v1", "v2", "v3"].iter().map(|v| v.to_string()).collect();
    assert_eq!(rollback(&history), Some("v2".to_string()));
    assert_eq!(rollback(&history[..1]), None);
    assert_eq!(rollback(&[]), None);

    let receipt = run(&json!({
        "uses": [
            { "skill": "alpha", "correct": true },
        ],
        "history": ["v1", "v2", "v3"],
    }))
    .expect("uses and history must produce a receipt");

    assert_eq!(receipt["history"], json!(["v1", "v2", "v3"]));
    assert_eq!(receipt["current"], json!("v3"));
    assert_eq!(receipt["rolled_back_to"], json!("v2"));
    assert_eq!(receipt["rollback"], json!("v2"));
    assert_eq!(receipt["rollback_clean"], json!(true));
}
