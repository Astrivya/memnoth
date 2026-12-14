//! Receipt tests for MC-13 mcps overlay frame logic.
//!
//! The module is included by source path, so these tests grade the same code
//! the CLI will dispatch to once `src/mcps_frame.rs` is declared in
//! `lib.rs`. No model, no network, no process spawn — only the pure frame
//! functions and the JSON receipts they emit.

#[path = "../src/mcps_frame.rs"]
mod mcps_frame;

use mcps_frame::{EMPTY_FRAME_LINE, RECEIPT_SCHEMA, Row, first_frame, run, write_targets};
use serde_json::{Value, json};

fn row(host: &str, checked: bool, probed: bool) -> Row {
    Row {
        host: host.to_string(),
        checked,
        probed,
    }
}

#[test]
fn first_frame_has_no_probe_data() {
    let rows = vec![
        row("alpha", true, true),
        row("bravo", true, false),
        row("charlie", false, true),
    ];

    // Every row's checkbox is on the first frame — checked hosts so the
    // person sees what will be written, unchecked ones so they can be
    // checked — and nothing else is.
    let frame = first_frame(&rows);
    assert_eq!(frame, ["[x] alpha", "[x] bravo", "[ ] charlie"]);

    // No probe result, marker or pending state rides on the frame, however
    // a probe went for a given host.
    for line in &frame {
        for banned in ["probe", "probed", "pending", "ok", "fail", "live"] {
            assert!(
                !line.to_lowercase().contains(banned),
                "probe data {banned:?} leaked into first frame line {line:?}"
            );
        }
    }

    // Flipping probed on every row changes nothing: the first frame is
    // drawn before any probe, not after one.
    let flipped: Vec<Row> = rows
        .iter()
        .map(|row| Row {
            host: row.host.clone(),
            checked: row.checked,
            probed: !row.probed,
        })
        .collect();
    assert_eq!(first_frame(&flipped), frame);

    // The same probe-free frame rides on the receipt.
    let receipt = run(&json!({
        "rows": [
            { "host": "alpha", "checked": true, "probed": true },
            { "host": "bravo", "checked": true, "probed": false },
            { "host": "charlie", "checked": false, "probed": true },
        ],
    }))
    .expect("frame receipt");
    assert_eq!(receipt["schema"], RECEIPT_SCHEMA);
    assert_eq!(receipt["first_frame"], json!(frame));
    let frame_text = receipt["first_frame"]
        .as_array()
        .expect("first_frame array")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    assert!(!frame_text.contains("prob"), "probe data in receipt frame");
}

#[test]
fn unchecked_host_never_written() {
    let rows = vec![
        row("alpha", true, false),
        row("bravo", false, true),
        row("charlie", false, false),
        row("  ", true, true),
    ];

    // Only the checked host is written: bravo is probed but unchecked, and
    // the blank checked row names nothing to write to.
    assert_eq!(write_targets(&rows), ["alpha"], "unchecked host written");

    // A checked host is written even though its probe has not run: the
    // pending probe does not veto the person's checkbox.
    let receipt = run(&json!({
        "rows": [
            { "host": "alpha", "checked": true, "probed": false },
            { "host": "bravo", "checked": false, "probed": true },
        ],
    }))
    .expect("frame receipt");
    assert_eq!(receipt["write_targets"], json!(["alpha"]));
    assert_eq!(receipt["checked_count"], 1);
    assert_eq!(receipt["row_count"], 2);
    let targets = receipt["write_targets"].as_array().expect("write_targets");
    assert!(
        !targets.iter().any(|target| target == "bravo"),
        "unchecked host bravo in write targets: {receipt}"
    );

    // A missing checked flag is not consent: the row defaults to unchecked.
    let defaults = run(&json!({ "rows": [{ "host": "delta" }] })).expect("frame receipt");
    assert_eq!(defaults["write_targets"], json!([]));
    assert_eq!(defaults["checked_count"], 0);
}

#[test]
fn empty_is_honest() {
    // No rows: the frame names the absence in one line instead of drawing
    // a blank picker, and there is nothing to write.
    assert_eq!(first_frame(&[]), [EMPTY_FRAME_LINE]);
    assert_eq!(EMPTY_FRAME_LINE, "no hosts detected");
    assert!(write_targets(&[]).is_empty());

    for args in [
        json!({}),
        json!({ "rows": [] }),
        json!({ "rows": [{ "host": "  ", "checked": true, "probed": true }] }),
    ] {
        let receipt = run(&args).expect("empty frame receipt");
        assert_eq!(receipt["schema"], RECEIPT_SCHEMA, "{args}");
        assert_eq!(receipt["status"], "empty", "{args}");
        assert_eq!(receipt["empty"], true, "{args}");
        assert_eq!(receipt["row_count"], 0, "{args}");
        assert_eq!(receipt["checked_count"], 0, "{args}");
        assert_eq!(
            receipt["first_frame"],
            json!([EMPTY_FRAME_LINE]),
            "{args}: empty must be named, not blank"
        );
        assert_eq!(receipt["write_targets"], json!([]), "{args}");
        assert!(
            receipt["note"]
                .as_str()
                .is_some_and(|note| note.contains("No hosts supplied")),
            "{args}: missing honest note: {receipt}"
        );
    }

    // Non-object args are a named error, never an empty-looking receipt.
    assert!(run(&json!([])).is_err());
}
