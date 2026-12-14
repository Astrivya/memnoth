//! Receipt tests for the cliff identity probe.
//!
//! The module is included by path so this suite compiles and runs before
//! the library wiring lands. Every test reads the receipt returned by
//! `run`, because the receipt is the contract a caller actually sees.

#[path = "../src/cliff_identity_probe.rs"]
mod cliff_identity_probe;

use cliff_identity_probe::{Probe, SCHEMA, probe, run};
use serde_json::{Value, json};

fn sample(repo: &str, vault: &str, at_ms: u64) -> Probe {
    Probe {
        repo: repo.to_string(),
        vault: vault.to_string(),
        at_ms,
    }
}

fn args(probes: &[Probe], deadline_ms: u64) -> Value {
    let probe_values: Vec<Value> = probes
        .iter()
        .map(|probe| {
            json!({
                "repo": probe.repo,
                "vault": probe.vault,
                "at_ms": probe.at_ms,
            })
        })
        .collect();
    json!({ "probes": probe_values, "deadline_ms": deadline_ms })
}

/// The same repo resolves to the same vault at two distinct times before
/// the cliff deadline, so identity is proved by re-resolution.
#[test]
fn two_probes_same_vault_before_the_deadline_prove_identity() {
    let probes = vec![
        sample("repo-alpha", "vault-a", 1_000),
        sample("repo-alpha", "vault-a", 2_000),
    ];

    let receipt = run(&args(&probes, 3_000)).expect("on-time probes must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("identity_ok"));
    assert_eq!(receipt["identity_ok"], json!(true));
    assert_eq!(receipt["counts"]["total"], json!(2));
    assert_eq!(receipt["counts"]["on_time"], json!(2));
    assert_eq!(receipt["counts"]["late"], json!(0));
    assert_eq!(receipt["late_probe_count"], json!(0));
    assert_eq!(receipt["late_probes"], json!([]));
    assert_eq!(receipt["matched_identity"]["repo"], json!("repo-alpha"));
    assert_eq!(receipt["matched_identity"]["vault"], json!("vault-a"));
    assert_eq!(
        receipt["matched_identity"]["distinct_on_time_at_ms"],
        json!([1_000, 2_000])
    );
    assert_eq!(receipt["identities"][0]["identity_ok"], json!(true));
    assert_eq!(
        receipt["identities"][0]["distinct_at_ms"],
        json!([1_000, 2_000])
    );
    for row in receipt["probes"].as_array().expect("probes is an array") {
        assert_eq!(row["status"], json!("on_time"));
        assert_eq!(row["on_time"], json!(true));
        assert_eq!(row["late"], json!(false));
        assert_eq!(row["late_by_ms"], json!(0));
    }

    // The pure probe and the CLI-shaped entry point agree on the receipt.
    assert_eq!(probe(&probes, 3_000), receipt);
}

/// A probe after the cliff deadline is named late — in its row, in
/// `late_probes`, and in the reason — and cannot complete the proof, so
/// one on-time resolution plus one late resolution is not identity proof.
#[test]
fn a_late_probe_is_named_and_cannot_complete_the_proof() {
    let probes = vec![
        sample("repo-alpha", "vault-a", 1_000),
        sample("repo-alpha", "vault-a", 4_000),
    ];

    let receipt = run(&args(&probes, 3_000)).expect("a late probe must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("identity_not_proved"));
    assert_eq!(receipt["identity_ok"], json!(false));
    assert_eq!(receipt["matched_identity"], Value::Null);
    assert_eq!(receipt["counts"]["total"], json!(2));
    assert_eq!(receipt["counts"]["on_time"], json!(1));
    assert_eq!(receipt["counts"]["late"], json!(1));
    assert_eq!(receipt["late_probe_count"], json!(1));
    assert_eq!(
        receipt["late_probes"],
        json!([{"repo": "repo-alpha", "vault": "vault-a", "at_ms": 4_000}])
    );
    assert_eq!(receipt["identities"][0]["identity_ok"], json!(false));
    assert_eq!(
        receipt["identities"][0]["distinct_on_time_at_ms"],
        json!([1_000])
    );
    assert_eq!(
        receipt["identities"][0]["distinct_at_ms"],
        json!([1_000, 4_000])
    );

    let late_row = &receipt["probes"][1];
    assert_eq!(late_row["repo"], json!("repo-alpha"));
    assert_eq!(late_row["vault"], json!("vault-a"));
    assert_eq!(late_row["status"], json!("late"));
    assert_eq!(late_row["on_time"], json!(false));
    assert_eq!(late_row["late"], json!(true));
    assert_eq!(late_row["late_by_ms"], json!(1_000));
    assert!(late_row["reason"].as_str().is_some_and(|reason| {
        reason.contains("repo 'repo-alpha'")
            && reason.contains("vault 'vault-a'")
            && reason.contains("after the cliff deadline")
    }));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("repo-alpha") && reason.contains("was late")),
        "the overall reason must name the late probe"
    );
    assert_eq!(receipt["probes"][0]["status"], json!("on_time"));
}

/// One repo resolving to two different vaults is not a proof, however
/// often it is probed: no `(repo, vault)` pair repeats.
#[test]
fn differing_vaults_for_one_repo_are_not_an_identity_proof() {
    let probes = vec![
        sample("repo-alpha", "vault-a", 1_000),
        sample("repo-alpha", "vault-b", 2_000),
    ];

    let receipt = run(&args(&probes, 3_000)).expect("differing vaults must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("identity_not_proved"));
    assert_eq!(receipt["identity_ok"], json!(false));
    assert_eq!(receipt["matched_identity"], Value::Null);
    assert_eq!(receipt["counts"]["total"], json!(2));
    assert_eq!(receipt["counts"]["on_time"], json!(2));
    assert_eq!(receipt["counts"]["late"], json!(0));
    assert_eq!(receipt["late_probes"], json!([]));

    let identities = receipt["identities"]
        .as_array()
        .expect("identities is an array");
    assert_eq!(identities.len(), 2);
    for identity in identities {
        assert_eq!(identity["repo"], json!("repo-alpha"));
        assert_eq!(identity["probe_count"], json!(1));
        assert_eq!(identity["identity_ok"], json!(false));
    }
    assert_eq!(identities[0]["vault"], json!("vault-a"));
    assert_eq!(identities[1]["vault"], json!("vault-b"));
    for row in receipt["probes"].as_array().expect("probes is an array") {
        assert_eq!(row["status"], json!("on_time"));
        assert_eq!(row["late"], json!(false));
    }
}
