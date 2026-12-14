//! HA-14: keyboard stack — every Esc / Ctrl+C peels exactly one layer.
//!
//! The three receipts pinned here are: one press peels one layer only (the
//! layers beneath survive), the stack drains last-pushed-first, and a press
//! on an empty stack is the quit signal (`None` / `quit: true`), distinct
//! from peeling a layer.

#[path = "../src/key_stack.rs"]
mod key_stack;

use key_stack::{KeyStack, SCHEMA, run};
use serde_json::json;

#[test]
fn one_press_peels_one_layer_only() {
    let mut stack = KeyStack::new();
    stack.push("session");
    stack.push("palette");
    stack.push("modal");

    assert_eq!(stack.press_esc().as_deref(), Some("modal"));
    assert_eq!(
        stack.layers,
        vec!["session".to_owned(), "palette".to_owned()],
        "esc must peel the top layer only, never the layers beneath it"
    );
    assert_eq!(stack.press_ctrl_c().as_deref(), Some("palette"));
    assert_eq!(stack.layers, vec!["session".to_owned()]);
    assert_eq!(stack.peek(), Some("session"));
    assert_eq!(stack.depth(), 1);

    let via_method = stack
        .run(&json!({ "key": "esc" }))
        .expect("the method receipt peels the top layer");
    assert_eq!(via_method["peeled"], "session");
    assert_eq!(
        stack.layers,
        vec!["session".to_owned()],
        "the method receipt must not mutate the stack it ran on"
    );

    let receipt = run(&json!({
        "layers": ["session", "palette", "modal"],
        "key": "esc",
    }))
    .expect("a single esc press produces a receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["peeled"], "modal");
    assert_eq!(receipt["popped"], json!(["modal"]));
    assert_eq!(receipt["remaining"], json!(["session", "palette"]));
    assert_eq!(receipt["depth"], 2);
    assert_eq!(receipt["quit"], false);
}

#[test]
fn stack_drains_in_order() {
    let mut stack = KeyStack::new();
    for layer in ["session", "palette", "modal", "confirm"] {
        stack.push(layer);
    }

    let drained: Vec<Option<String>> = vec![
        stack.press_esc(),
        stack.press_ctrl_c(),
        stack.press_esc(),
        stack.press_ctrl_c(),
    ];
    assert_eq!(
        drained,
        vec![
            Some("confirm".to_owned()),
            Some("modal".to_owned()),
            Some("palette".to_owned()),
            Some("session".to_owned()),
        ],
        "last pushed is first peeled, one layer per press"
    );
    assert!(stack.is_empty());

    let receipt = run(&json!({
        "layers": ["session", "palette", "modal"],
        "presses": ["esc", "ctrl_c", "escape"],
    }))
    .expect("a press sequence produces a receipt");
    assert_eq!(receipt["popped"], json!(["modal", "palette", "session"]));
    assert_eq!(receipt["remaining"], json!([]));
    assert_eq!(receipt["depth"], 0);
    assert_eq!(
        receipt["quit"], false,
        "exactly draining the stack is not a quit; only a press past empty is"
    );
}

#[test]
fn empty_press_is_quit_signal() {
    let mut stack = KeyStack::new();
    assert_eq!(stack.press_esc(), None);
    assert_eq!(stack.press_ctrl_c(), None);
    assert!(
        stack.is_empty(),
        "repeated presses on an empty stack still peel nothing"
    );

    stack.push("only");
    assert_eq!(stack.press_esc().as_deref(), Some("only"));
    assert_eq!(
        stack.press_ctrl_c(),
        None,
        "the press after the last layer is the quit path, not a peel"
    );

    let receipt = run(&json!({ "layers": [], "key": "ctrl_c" }))
        .expect("a press on an empty stack still produces a receipt");
    assert_eq!(receipt["peeled"], json!(null));
    assert_eq!(receipt["popped"], json!([]));
    assert_eq!(receipt["depth"], 0);
    assert_eq!(
        receipt["quit"], true,
        "an empty-stack press is reported as the quit signal, distinctly"
    );

    let drained = run(&json!({
        "layers": ["only"],
        "presses": ["esc", "esc"],
    }))
    .expect("pressing past the last layer produces a receipt");
    assert_eq!(drained["popped"], json!(["only"]));
    assert_eq!(drained["quit"], true);
}
