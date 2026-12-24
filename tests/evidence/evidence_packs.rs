//! Focused receipt tests for the enterprise evidence-pack gate (F58).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `evidence_packs` is exported from the
//! library, this file can switch to `use memnoth::evidence_packs::…`
//! without changing a test body. Every test reads the receipt returned
//! by `run`, because the receipt is the contract a caller actually sees.

#[path = "../../src/evidence/evidence_packs.rs"]
mod evidence_packs;

use evidence_packs::{Pilot, REQUIRED_PACK_CLOSES, SCHEMA, run, verdict};
use serde_json::{Value, json};

fn pilot(id: &str, used_pack: bool, closed: bool) -> Pilot {
    Pilot {
        id: id.to_owned(),
        used_pack,
        closed,
    }
}

fn receipt(pilots: &[Pilot]) -> Value {
    let args = json!({
        "pilots": pilots
            .iter()
            .map(|pilot| json!({
                "id": pilot.id,
                "used_pack": pilot.used_pack,
                "closed": pilot.closed,
            }))
            .collect::<Vec<_>>(),
    });
    run(&args).expect("a well-formed pilot slice must produce a receipt")
}

/// Two pilots closing using a pack is the live threshold: live, no reason.
#[test]
fn two_pack_using_closes_are_live() {
    let pilots = vec![
        pilot("alpha", true, true),
        pilot("beta", true, true),
        pilot("gamma", true, false),
    ];
    assert_eq!(verdict(&pilots)["verdict"], json!("live"));
    let receipt = receipt(&pilots);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("live"));
    assert_eq!(receipt["decision"], json!("live"));
    assert_eq!(receipt["live"], json!(true));
    assert_eq!(receipt["reason"], Value::Null);
    assert_eq!(receipt["required_pack_closes"], json!(REQUIRED_PACK_CLOSES));
    assert_eq!(receipt["pack_closes"], json!(2));
    assert_eq!(receipt["closed_without_pack"], json!(0));
    assert_eq!(receipt["counted_pilot_ids"], json!(["alpha", "beta"]));
}

/// One pack-using close is below the threshold: kill, with a named reason.
#[test]
fn one_pack_using_close_kills() {
    let pilots = vec![pilot("alpha", true, true), pilot("beta", true, false)];
    assert_eq!(verdict(&pilots)["verdict"], json!("kill"));
    let receipt = receipt(&pilots);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("kill"));
    assert_eq!(receipt["live"], json!(false));
    assert_eq!(receipt["reason"], json!("insufficient_pack_closes"));
    assert_eq!(receipt["pack_closes"], json!(1));
    assert_eq!(receipt["closed_without_pack"], json!(0));
    assert_eq!(receipt["counted_pilot_ids"], json!(["alpha"]));
}

/// Pilots that closed without a pack do not count: two such closes still
/// kill, and the receipt names that as the reason.
#[test]
fn closed_without_pack_does_not_count() {
    let pilots = vec![pilot("alpha", false, true), pilot("beta", false, true)];
    assert_eq!(verdict(&pilots)["verdict"], json!("kill"));
    let receipt = receipt(&pilots);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("kill"));
    assert_eq!(receipt["live"], json!(false));
    assert_eq!(
        receipt["reason"],
        json!("closed_without_pack_does_not_count")
    );
    assert_eq!(receipt["pack_closes"], json!(0));
    assert_eq!(receipt["closed_without_pack"], json!(2));
    assert_eq!(receipt["counted_pilot_ids"], json!([]));
}
