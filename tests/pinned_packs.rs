//! Focused receipt tests for pinned context packs (HA-48).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `pinned_packs` is exported from the library,
//! this file can switch to `use memnoth::pinned_packs::…` without changing
//! a test body. Every test reads the receipt returned by `run` or
//! `publish`, because the receipt is the contract a caller actually sees.

#[path = "../src/pinned_packs.rs"]
mod pinned_packs;

use pinned_packs::{Pack, SCHEMA, publish, run};
use serde_json::{Value, json};

fn pack(pin: &str, items: &[&str], trimmed: &[&str]) -> Pack {
    Pack {
        pin: pin.to_owned(),
        items: items.iter().map(|item| item.to_string()).collect(),
        trimmed: trimmed.iter().map(|item| item.to_string()).collect(),
    }
}

fn receipt(pack: &Pack) -> Value {
    let args = json!({
        "pin": pack.pin,
        "items": pack.items,
        "trimmed": pack.trimmed,
    });
    run(&args).expect("a well-formed pack must produce a receipt")
}

fn count(receipt: &Value, key: &str) -> u64 {
    receipt[key]
        .as_u64()
        .unwrap_or_else(|| panic!("`{key}` must be a count"))
}

/// A pinned publish keeps its items, names every trim with reason
/// `trimmed`, and the counts reconcile: offered == published + trimmed.
#[test]
fn pinned_publish_reconciles_with_trim_named() {
    let pack = pack("pack-2026-12-14", &["alpha", "beta"], &["stale-note"]);
    let receipt = receipt(&pack);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("pinned"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["pinned"], json!(true));
    assert_eq!(receipt["refused"], json!(false));
    assert_eq!(receipt["blocked"], json!(false));
    assert_eq!(receipt["empty"], json!(false));
    assert_eq!(receipt["pin"], json!("pack-2026-12-14"));
    assert_eq!(receipt["reason"], Value::Null);
    assert_eq!(receipt["published_items"], json!(["alpha", "beta"]));
    assert_eq!(receipt["trimmed_items"], json!(["stale-note"]));
    assert_eq!(
        receipt["trimmed"],
        json!([{ "item": "stale-note", "reason": "trimmed" }])
    );
    let offered = count(&receipt, "offered_count");
    let published = count(&receipt, "published_count");
    let trimmed = count(&receipt, "trimmed_count");
    assert_eq!((offered, published, trimmed), (3, 2, 1));
    assert_eq!(offered, published + trimmed);
    assert_eq!(receipt["reconciled"], json!(true));
    assert_eq!(receipt["counts"]["offered"], json!(3));
    assert_eq!(receipt["counts"]["published"], json!(2));
    assert_eq!(receipt["counts"]["trimmed"], json!(1));
    assert_eq!(publish(&pack), receipt);
}

/// A blank pin refuses pinned output: nothing is published as pinned, the
/// trim is still named, and the offered items are not silently passed off.
#[test]
fn blank_pin_refused() {
    let pack = pack("   ", &["alpha"], &["stale-note"]);
    let receipt = receipt(&pack);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["pinned"], json!(false));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["blocked"], json!(true));
    assert_eq!(receipt["pin"], json!(""));
    assert_eq!(receipt["reason"], json!("blank pin refused"));
    assert_eq!(receipt["published_items"], json!([]));
    assert_eq!(
        receipt["trimmed"],
        json!([{ "item": "stale-note", "reason": "trimmed" }])
    );
    assert_eq!(count(&receipt, "offered_count"), 2);
    assert_eq!(count(&receipt, "published_count"), 0);
    assert_eq!(count(&receipt, "trimmed_count"), 1);
    assert_eq!(count(&receipt, "unpublished_count"), 1);
    assert_eq!(receipt["items"], json!(["alpha"]));
    assert_eq!(publish(&pack)["status"], json!("refused"));
}

/// An empty pack with a valid pin is honest: status `empty`, zero counts
/// that still reconcile, and no item claimed as published.
#[test]
fn empty_pack_honest() {
    let pack = pack("pack-empty", &[], &[]);
    let receipt = receipt(&pack);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("empty"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["pinned"], json!(true));
    assert_eq!(receipt["empty"], json!(true));
    assert_eq!(receipt["reason"], json!("empty pack"));
    assert_eq!(receipt["published_items"], json!([]));
    assert_eq!(receipt["trimmed_items"], json!([]));
    assert_eq!(receipt["trimmed"], json!([]));
    let offered = count(&receipt, "offered_count");
    let published = count(&receipt, "published_count");
    let trimmed = count(&receipt, "trimmed_count");
    assert_eq!((offered, published, trimmed), (0, 0, 0));
    assert_eq!(offered, published + trimmed);
    assert_eq!(receipt["reconciled"], json!(true));
    assert_eq!(publish(&pack), receipt);
}
