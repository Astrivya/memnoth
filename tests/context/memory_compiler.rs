//! F89 receipt tests: under budget compiles exact, over budget collapses to
//! diet with only measured arithmetic, and a model mismatch is refused.
//!
//! The module is included by path so these tests run without any change to
//! the library's module list. Integrating it into the binary only adds a
//! `pub mod` line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../../src/context/memory_compiler.rs"]
mod memory_compiler;

use memory_compiler::{CompileInput, SCHEMA, compile, run};
use serde_json::json;

#[test]
fn under_budget_compiles_exact() {
    let input = CompileInput {
        tokens: 800,
        budget: 1000,
        model: "model/pilot-a".to_string(),
    };
    let receipt = compile(&input);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["model"], "model/pilot-a");
    assert_eq!(receipt["decision"], "retarget-verify");
    assert_eq!(receipt["retarget"], "exact");
    assert_eq!(receipt["verify"], "passed");
    assert_eq!(receipt["pilots"]["retarget"], "exact");
    assert_eq!(receipt["pilots"]["verify"], "passed");
    assert_eq!(receipt["input_tokens"], 800);
    assert_eq!(receipt["budget"], 1000);
    assert_eq!(receipt["output_tokens"], 800);
    // Exact means exact: nothing removed, no saving claimed.
    assert_eq!(receipt["saved_tokens"], 0);
    assert_eq!(receipt["trimmed_tokens"], 0);
    assert_eq!(receipt["excess_tokens"], 0);
    assert_eq!(receipt["over_budget"], false);
    assert_eq!(receipt["diet"], false);

    // The CLI-shaped entry point agrees on flat JSON arguments.
    let via_run = run(&json!({ "tokens": 800, "budget": 1000, "model": "model/pilot-a" }))
        .expect("under-budget input compiles");
    assert_eq!(via_run, receipt);
}

#[test]
fn over_budget_collapses_to_diet_honestly() {
    let input = CompileInput {
        tokens: 1500,
        budget: 1000,
        model: "model/pilot-a".to_string(),
    };
    let receipt = compile(&input);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["decision"], "diet");
    assert_eq!(receipt["retarget"], "collapsed-to-diet");
    assert_eq!(receipt["verify"], "collapsed-to-diet");
    assert_eq!(receipt["pilots"]["retarget"], "collapsed-to-diet");
    assert_eq!(receipt["pilots"]["verify"], "collapsed-to-diet");
    assert_eq!(receipt["input_tokens"], 1500);
    assert_eq!(receipt["budget"], 1000);
    // Trimmed to exactly the budget — no invented compression beyond that.
    assert_eq!(receipt["output_tokens"], 1000);
    assert_eq!(receipt["output_tokens"], receipt["budget"]);
    assert_eq!(receipt["saved_tokens"], 500);
    assert_eq!(receipt["trimmed_tokens"], 500);
    assert_eq!(receipt["excess_tokens"], 500);
    assert_eq!(receipt["over_budget"], true);
    assert_eq!(receipt["diet"], true);
    // The only saving reported is the measured difference.
    assert_eq!(
        receipt["input_tokens"].as_u64().unwrap() - receipt["output_tokens"].as_u64().unwrap(),
        receipt["saved_tokens"].as_u64().unwrap()
    );
    assert!(receipt.get("saved_percent").is_none());
    assert!(receipt.get("estimated_savings").is_none());
}

#[test]
fn model_mismatch_is_refused() {
    let args = json!({
        "tokens": 800,
        "budget": 1000,
        "model": "model/pilot-a",
        "target_model": "model/pilot-b",
    });
    let err = run(&args).expect_err("a count measured for one model must not compile for another");
    let text = err.to_string();
    assert!(text.contains("model mismatch"), "{text}");
    assert!(text.contains("model/pilot-a"), "{text}");
    assert!(text.contains("model/pilot-b"), "{text}");

    // An unnamed model is refused the same way, never silently assumed.
    let unnamed = json!({ "tokens": 800, "budget": 1000, "model": "  " });
    let err = run(&unnamed).expect_err("an empty model names no target");
    assert!(err.to_string().contains("named model"), "{err}");
}
