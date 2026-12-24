//! Receipt tests for `context-compile`.
//!
//! The pure lowering core (`src/context_compile.rs`) is pulled in by path so
//! these tests compile before the module is wired into `src/lib.rs`; once it is
//! wired, the same verb module compiles against the library's own copy. No
//! second planner is introduced to make the test pass.
//!
//! Three receipt invariants are checked:
//!
//! 1. `offered` reconciles exactly with `shown + skipped`;
//! 2. every receipt carries provenance, including an honest list of fields
//!    nobody recorded;
//! 3. every trim reason is the core's own label, not a hand-written guess, and
//!    names a piece that was genuinely not shown.

use std::io::Write;

use serde_json::{Value, json};

#[path = "../../src/context/context_compile.rs"]
pub mod context_compile;

#[path = "../../src/context/context_compile_verb.rs"]
pub mod context_compile_verb;

use context_compile::DropReason;
use context_compile_verb::{CompileArgs, MANIFEST_SCHEMA, compile_manifest, run};

/// A short run of `x` characters, so the estimator's count is predictable.
fn text(chars: usize) -> String {
    "x".repeat(chars)
}

/// Three candidates: two narratives at 2 tokens each and one exact fact at 10
/// tokens. Under budget 12 the exact fact and the first narrative are shown;
/// the second narrative is trimmed as over-budget.
fn manifest_value() -> Value {
    json!({
        "schema": MANIFEST_SCHEMA,
        "task": "task-42",
        "target": {
            "model": "model/test",
            "window_tokens": 1000,
            "tokenizer_id": "mn-ratio-chars4/1"
        },
        "budget_tokens": 12,
        "candidates": [
            {
                "id": "narrative-a",
                "text": text(8),
                "exact": false,
                "provenance": {
                    "source": "file:src/a.rs",
                    "author": "user",
                    "unknown": []
                }
            },
            {
                "id": "decision-1",
                "text": text(40),
                "exact": true,
                "provenance": {
                    "source": "vault:fact/7",
                    "author": "reviewer",
                    "recorded_at": 1700000000000i64,
                    "unknown": []
                }
            },
            {
                "id": "narrative-b",
                "text": text(8),
                "exact": false,
                "provenance": {
                    "source": "session:s1",
                    "unknown": ["author"]
                }
            }
        ]
    })
}

fn manifest() -> context_compile_verb::Manifest {
    serde_json::from_value(manifest_value()).expect("manifest parses")
}

fn ids(items: &Value) -> Vec<&str> {
    items
        .as_array()
        .expect("a list of receipts")
        .iter()
        .filter_map(|item| item["piece_id"].as_str())
        .collect()
}

/// Offered reconciles with shown + skipped, the counts match the receipt
/// arrays, and every candidate appears in exactly one of them. This goes
/// through `run`, so it also proves the on-disk path is wired.
#[test]
fn offered_reconciles_with_shown_plus_skipped() {
    let file = tempfile::NamedTempFile::new().expect("temp file");
    serde_json::to_writer(file.as_file(), &manifest_value()).expect("write manifest");
    file.as_file().flush().expect("flush manifest");
    let args = CompileArgs {
        manifest: file.path().to_path_buf(),
    };
    let doc = run(&args).expect("compile a manifest from disk");

    let offered = doc["offered"].as_u64().expect("offered count");
    let shown = doc["shown"].as_u64().expect("shown count");
    let skipped = doc["skipped"].as_u64().expect("skipped count");
    assert_eq!(offered, 3);
    assert_eq!(shown, 2);
    assert_eq!(skipped, 1);
    assert_eq!(
        offered,
        shown + skipped,
        "offered must reconcile with the split"
    );

    let offers = &doc["offers"];
    let trim = &doc["trim_reasons"];
    assert_eq!(offers.as_array().expect("offers").len() as u64, shown);
    assert_eq!(trim.as_array().expect("trim reasons").len() as u64, skipped);

    let shown_ids = ids(offers);
    let skipped_ids = ids(trim);
    assert_eq!(shown_ids, ["narrative-a", "decision-1"]);
    assert_eq!(skipped_ids, ["narrative-b"]);
    let mut all = shown_ids;
    all.extend(skipped_ids);
    assert_eq!(all.len(), offered as usize);
}

/// Provenance is present on every receipt, shown or skipped. A recorded author
/// and date survive the compile untouched; an unrecorded author stays `null`
/// and its name appears in `unknown` instead of being filled with a guess.
#[test]
fn every_receipt_carries_provenance() {
    let doc = compile_manifest(&manifest()).expect("compile");
    let offers = doc["offers"].as_array().expect("offers");
    let trim = doc["trim_reasons"].as_array().expect("trim reasons");

    for receipt in offers.iter().chain(trim.iter()) {
        let provenance = &receipt["provenance"];
        assert!(provenance.is_object(), "a receipt must carry provenance");
        assert!(
            provenance["source"].is_string(),
            "provenance.source must name where the text came from"
        );
        assert!(provenance["unknown"].is_array());
    }

    let decision = offers
        .iter()
        .find(|offer| offer["piece_id"].as_str() == Some("decision-1"))
        .expect("the exact fact is shown");
    assert_eq!(decision["provenance"]["author"].as_str(), Some("reviewer"));
    assert_eq!(
        decision["provenance"]["recorded_at"].as_i64(),
        Some(1700000000000)
    );
    assert!(
        decision["provenance"]["unknown"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let narrative_b = &trim[0]["provenance"];
    assert!(
        narrative_b["author"].is_null(),
        "an unrecorded author stays null"
    );
    let unknown: Vec<&str> = narrative_b["unknown"]
        .as_array()
        .expect("unknown list")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(unknown.contains(&"author"), "the missing field is named");
}

/// Trim reasons are honest: each is the core's own drop-reason label, the
/// detail states the budget actually used, and the trimmed piece is genuinely
/// absent from the shown offers.
#[test]
fn trim_reasons_are_honest() {
    let doc = compile_manifest(&manifest()).expect("compile");
    let trim = doc["trim_reasons"].as_array().expect("trim reasons");
    assert_eq!(trim.len(), 1);

    let dropped = &trim[0];
    assert_eq!(dropped["piece_id"].as_str(), Some("narrative-b"));
    assert_eq!(dropped["status"].as_str(), Some("skipped"));
    assert_eq!(
        dropped["reason"].as_str(),
        Some(DropReason::OverBudget.label())
    );
    assert_eq!(doc["budget_tokens"].as_u64(), Some(12));
    assert!(
        dropped["detail"]
            .as_str()
            .expect("detail is a string")
            .contains("budget 12"),
        "the detail must name the budget the compile actually used"
    );

    let shown_ids = ids(&doc["offers"]);
    assert!(!shown_ids.contains(&"narrative-b"));
    assert_eq!(doc["estimated_tokens"].as_u64(), Some(12));
}
