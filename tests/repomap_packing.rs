//! HA-51 receipt tests: map-off is an honest empty, the chat boost
//! ranks first among equal mentions with the common-definer penalty
//! last, and budget overflow is named at a byte-exact prefix.
//!
//! The module is included by path so these tests run without any change
//! to the library's module list. Integrating it into the binary only
//! adds a `pub mod` line in `src/lib.rs`; the tests keep compiling
//! either way.

#[path = "../src/repomap_packing.rs"]
mod repomap_packing;

use repomap_packing::{SCHEMA, Sym, pack, run};
use serde_json::json;

fn sym(name: &str, mentions: u64, in_chat: bool, common_definer: bool, bytes: u64) -> Sym {
    Sym {
        name: name.to_string(),
        mentions,
        in_chat,
        common_definer,
        bytes,
    }
}

#[test]
fn map_off_is_honest_empty_not_fake_packed() {
    let syms = vec![
        sym("alpha", 9, true, false, 4),
        sym("beta", 3, false, false, 4),
    ];

    let receipt = pack(&syms, 100, false);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["map_enabled"], false);
    assert_eq!(receipt["map_off"], true);
    assert_eq!(receipt["status"], "map_off");
    assert!(
        receipt["reason"]
            .as_str()
            .expect("map-off receipt names its reason")
            .contains("map_off")
    );
    assert_eq!(receipt["packed"], json!([]));
    assert_eq!(receipt["packed_count"], 0);
    assert_eq!(receipt["packed_bytes"], 0);
    assert_eq!(receipt["budget_bytes"], 100);
    assert_eq!(receipt["total_count"], 2);
    assert_eq!(receipt["omitted_count"], 2);
    assert_eq!(receipt["withheld_map_off_count"], 2);
    assert_eq!(
        receipt["overflow_count"], 0,
        "withheld by the map switch is not budget overflow"
    );

    // The JSON entry point names the same honest empty.
    let via_run = run(&json!({
        "symbols": [
            { "name": "alpha", "mentions": 9, "in_chat": true, "bytes": 4 },
            { "name": "beta", "mentions": 3, "bytes": 4 },
        ],
        "budget_bytes": 100,
        "map_enabled": false,
    }))
    .expect("map-off receipt through run");
    assert_eq!(via_run["map_off"], true);
    assert_eq!(via_run["packed"], json!([]));
    assert_eq!(via_run["omitted_count"], 2);
}

#[test]
fn chat_boost_ranks_first_and_common_definer_last_among_equals() {
    let syms = vec![
        sym("common_one", 10, false, true, 5),
        sym("plain", 10, false, false, 5),
        sym("in_chat_one", 10, true, false, 5),
        sym("most_mentioned", 11, false, false, 5),
    ];

    let receipt = pack(&syms, 100, true);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["map_enabled"], true);
    assert_eq!(receipt["map_off"], false);
    assert_eq!(
        receipt["packed"],
        json!(["most_mentioned", "in_chat_one", "plain", "common_one"]),
        "mentions first; among equals the chat symbol leads and the \
         common-definer symbol comes last"
    );
    assert_eq!(receipt["packed_count"], 4);
    assert_eq!(receipt["packed_bytes"], 20);
    assert_eq!(receipt["overflow_count"], 0);
    assert_eq!(receipt["truncated"], false);
}

#[test]
fn budget_overflow_is_named_at_byte_exact_prefix() {
    // An exact fill fits: 6 + 4 bytes against a budget of 10.
    let syms = vec![
        sym("first", 30, false, false, 6),
        sym("second", 20, false, false, 4),
        sym("third", 10, false, false, 1),
    ];
    let exact = pack(&syms, 10, true);
    assert_eq!(exact["packed"], json!(["first", "second"]));
    assert_eq!(exact["packed_bytes"], 10);
    assert_eq!(exact["budget_bytes"], 10);
    assert_eq!(exact["overflow"], json!(["third"]));
    assert_eq!(exact["overflow_count"], 1);
    assert_eq!(exact["truncated"], true);

    // The pack is a prefix: once `wide` stops it, the smaller
    // `small_later` behind it is named in overflow, not skipped to.
    let syms = vec![
        sym("head", 30, false, false, 6),
        sym("wide", 20, false, false, 5),
        sym("small_later", 10, false, false, 4),
    ];
    let receipt = pack(&syms, 10, true);
    assert_eq!(receipt["packed"], json!(["head"]));
    assert_eq!(receipt["packed_bytes"], 6);
    assert_eq!(receipt["overflow"], json!(["wide", "small_later"]));
    assert_eq!(receipt["overflow_count"], 2);
    assert_eq!(receipt["overflowed_count"], 2);
    assert_eq!(receipt["omitted_count"], 2);
    assert_eq!(receipt["total_count"], 3);

    // The JSON entry point names the same overflow.
    let via_run = run(&json!({
        "symbols": [
            { "name": "head", "mentions": 30, "bytes": 6 },
            { "name": "wide", "mentions": 20, "bytes": 5 },
            { "name": "small_later", "mentions": 10, "bytes": 4 },
        ],
        "budget_bytes": 10,
    }))
    .expect("overflow receipt through run");
    assert_eq!(via_run["packed"], json!(["head"]));
    assert_eq!(via_run["overflow"], json!(["wide", "small_later"]));
    assert_eq!(via_run["overflow_count"], 2);
}
