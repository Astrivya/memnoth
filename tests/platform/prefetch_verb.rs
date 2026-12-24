//! F81 slice 4 receipt tests for the wired prefetch path.
//!
//! Both modules are included by source path so these tests grade exactly the
//! code a `pub mod prefetch_verb;` in `lib.rs` will compile. Once wired, these
//! includes can become `use memnoth::prefetch::…` and
//! `use memnoth::prefetch_verb::…` without changing a test body. There is no
//! PTY, store, network or clock: the planner and the receipt are both pure.

#[path = "../../src/integrations/prefetch.rs"]
pub mod prefetch;
#[path = "../../src/integrations/prefetch_verb.rs"]
pub mod prefetch_verb;

use prefetch::{PieceKind, TurnSignal};
use prefetch_verb::{PrefetchArgs, SCHEMA, run};
use serde_json::json;

fn signal(piece_ref: &str, kind: PieceKind, used: bool, at_ms: i64) -> TurnSignal {
    TurnSignal::new(piece_ref.to_string(), kind, used, at_ms).expect("valid test signal")
}

fn args(history: Vec<TurnSignal>, used: u64, wasted: u64, missed: u64) -> PrefetchArgs {
    PrefetchArgs {
        history,
        used,
        wasted,
        missed,
        threshold: 0.5,
        min_support: 1,
        graph_generation: 812,
        git_head: "a1b2c3d".to_string(),
        vault_as_of: 1_700_000_000,
    }
}

/// First-seen order is gamma, alpha, beta, noise; per-reference rates are
/// alpha 2/2 = 1.0, beta 3/4 = 0.75, gamma 2/3 = 0.667, noise 1/2 = 0.5.
/// Only the first three clear the 0.5 threshold, and the receipt must rank
/// them by p_use rather than by first-seen order.
fn history() -> Vec<TurnSignal> {
    vec![
        signal("gamma", PieceKind::Fact, true, 1),
        signal("alpha", PieceKind::SymbolSlice, true, 2),
        signal("beta", PieceKind::SymbolSlice, true, 3),
        signal("gamma", PieceKind::Fact, true, 4),
        signal("noise", PieceKind::Fact, true, 5),
        signal("alpha", PieceKind::SymbolSlice, true, 6),
        signal("beta", PieceKind::SymbolSlice, true, 7),
        signal("gamma", PieceKind::Fact, false, 8),
        signal("beta", PieceKind::SymbolSlice, true, 9),
        signal("noise", PieceKind::Fact, false, 10),
        signal("beta", PieceKind::SymbolSlice, false, 11),
    ]
}

#[test]
fn candidates_are_ranked_by_predicted_use_not_first_seen_order() {
    let doc = run(&args(history(), 0, 0, 0)).expect("prefetch receipt");

    assert_eq!(doc["schema"], json!(SCHEMA));
    let candidates = doc["candidates"].as_array().expect("candidates");
    assert_eq!(
        candidates.len(),
        3,
        "the 0.5-rate noise reference is excluded"
    );

    let refs: Vec<&str> = candidates
        .iter()
        .map(|row| row["piece_ref"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(refs, ["alpha", "beta", "gamma"]);

    let ranks: Vec<u64> = candidates
        .iter()
        .map(|row| row["rank"].as_u64().unwrap_or(0))
        .collect();
    assert_eq!(ranks, [1, 2, 3]);

    let p_uses: Vec<f64> = candidates
        .iter()
        .map(|row| row["p_use"].as_f64().unwrap_or(f64::NAN))
        .collect();
    assert!((p_uses[0] - 1.0).abs() < 1e-12);
    assert!((p_uses[1] - 0.75).abs() < 1e-12);
    assert!((p_uses[2] - 2.0 / 3.0).abs() < 1e-12);
    assert!(
        p_uses.windows(2).all(|pair| pair[0] >= pair[1]),
        "ranking must be monotone non-increasing: {p_uses:?}"
    );

    assert_eq!(candidates[0]["kind"], json!("symbol_slice"));
    assert_eq!(candidates[0]["support_n"], json!(2));
    assert_eq!(candidates[0]["grade"], json!("learned"));
    assert_eq!(candidates[0]["verification"], json!("needs_review"));

    assert_eq!(doc["audit"]["piece_count"], json!(3));
    assert!((doc["audit"]["min_p_use"].as_f64().unwrap() - 2.0 / 3.0).abs() < 1e-12);
    assert!((doc["audit"]["max_p_use"].as_f64().unwrap() - 1.0).abs() < 1e-12);
}

#[test]
fn counters_reconcile_and_refuse_an_impossible_account() {
    let doc = run(&args(history(), 2, 1, 4)).expect("three predicted pieces fit 2 used + 1 wasted");
    let counters = &doc["counters"];

    assert_eq!(counters["predicted"], json!(3));
    assert_eq!(counters["used"], json!(2));
    assert_eq!(counters["wasted"], json!(1));
    assert_eq!(counters["missed"], json!(4));
    assert_eq!(counters["unaccounted"], json!(0));
    assert!((counters["precision"].as_f64().unwrap() - 2.0 / 3.0).abs() < 1e-12);
    assert!((counters["waste_rate"].as_f64().unwrap() - 1.0 / 3.0).abs() < 1e-12);
    assert!((counters["coverage"].as_f64().unwrap() - 2.0 / 6.0).abs() < 1e-12);

    // A skipped piece stays visible rather than being silently disposed of.
    let partial = run(&args(history(), 1, 1, 0)).expect("counts fit");
    assert_eq!(partial["counters"]["unaccounted"], json!(1));

    // Disposing of more than the capsule offered is refused, not reported.
    assert!(run(&args(history(), 3, 1, 0)).is_err());

    // Zero denominators are null, never a fabricated zero.
    let empty = run(&args(Vec::new(), 0, 0, 0)).expect("empty plan fits");
    assert_eq!(empty["counters"]["predicted"], json!(0));
    assert_eq!(empty["counters"]["precision"], json!(null));
    assert_eq!(empty["counters"]["waste_rate"], json!(null));
    assert_eq!(empty["counters"]["coverage"], json!(null));
}

#[test]
fn shadow_mode_never_injects_candidates_into_a_prompt() {
    let doc = run(&args(history(), 0, 0, 0)).expect("prefetch receipt");

    assert_eq!(doc["mode"], json!("shadow"));
    assert_eq!(doc["shadow"], json!(true));
    assert_eq!(doc["audit"]["shadow"], json!(true));
    assert_eq!(doc["serveable"], json!(false));
    assert_eq!(doc["auto_inject"], json!(false));
    assert_eq!(doc["injectable"], json!(false));
    assert_eq!(doc["served_pieces"].as_array().map(Vec::len), Some(0));

    // The candidates are still computed in full for observation; the shadow
    // flag withholds exposure, not the measurement.
    assert_eq!(doc["candidates"].as_array().map(Vec::len), Some(3));
}
