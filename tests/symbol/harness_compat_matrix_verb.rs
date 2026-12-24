//! HA-58 receipts for the wired host × feature compatibility report.
//!
//! Both modules are included by path, so this test needs no `lib.rs` wiring;
//! the exact one-line wiring diff is reported separately for the parent
//! session. Every assertion is on a returned JSON document: no process is
//! spawned and no host is contacted.

#[path = "../../src/code/harness_compat_matrix.rs"]
mod harness_compat_matrix;

#[path = "../../src/code/harness_compat_matrix_verb.rs"]
mod harness_compat_matrix_verb;

use harness_compat_matrix as matrix;
use harness_compat_matrix_verb as verb;
use serde_json::Value;

fn manifest() -> Value {
    matrix::load().expect("the embedded harness-compat manifest must parse")
}

fn report(args: &verb::CompatArgs) -> Value {
    verb::run(args).expect("a valid manifest must always produce a report")
}

fn rows(report: &Value) -> &Vec<Value> {
    report["matrix"].as_array().expect("matrix array")
}

/// The one host that records an explicit handshake expectation, found from
/// the data rather than named in prose.
fn handshake_host() -> String {
    manifest()["clients"]
        .as_object()
        .expect("clients object")
        .iter()
        .find(|(_, client)| client["handshake_protocol_version"].is_string())
        .map(|(name, _)| name.clone())
        .expect("a host records an explicit handshake expectation")
}

/// `unknowns` keys are literal dotted strings, with parent keys covering a
/// whole group, so look up the whole key before walking up a level.
fn unknown_has_key(manifest: &Value, key: &str) -> bool {
    let unknowns = &manifest["unknowns"];
    let mut candidate = key;
    loop {
        if unknowns.get(candidate).is_some() {
            return true;
        }
        let Some(at) = candidate.rfind('.') else {
            return false;
        };
        candidate = &candidate[..at];
    }
}

fn find_cell<'a>(document: &'a Value, host: &str, feature: &str) -> &'a Value {
    rows(document)
        .iter()
        .find(|row| row["host"].as_str() == Some(host) && row["feature"].as_str() == Some(feature))
        .unwrap_or_else(|| panic!("no cell for {host}/{feature}"))
}

#[test]
fn matrix_is_complete() {
    // The report's source must itself be a valid manifest; this also keeps the
    // full validation chain live in the path-included core.
    matrix::validate(&manifest()).expect("the embedded manifest must validate");

    let document = report(&verb::CompatArgs::default());
    assert_eq!(document["schema"], verb::SCHEMA);
    assert_eq!(document["manifest_schema"], matrix::SCHEMA);
    assert_eq!(document["generated"].as_bool(), Some(false));

    let hosts = document["hosts"].as_array().expect("hosts array");
    let features = document["features"].as_array().expect("features array");
    assert_eq!(features.len(), verb::FEATURES.len());
    assert_eq!(rows(&document).len(), hosts.len() * features.len());

    // Exactly one cell per host × feature, each with a known state and a
    // non-empty reason. An empty reason would be an unexplained verdict.
    let mut seen = std::collections::BTreeSet::new();
    for row in rows(&document) {
        let host = row["host"].as_str().expect("cell host");
        let feature = row["feature"].as_str().expect("cell feature");
        assert!(
            hosts.iter().any(|name| name.as_str() == Some(host)),
            "host {host} is not declared in hosts"
        );
        assert!(
            features.iter().any(|name| name.as_str() == Some(feature)),
            "feature {feature} is not declared in features"
        );
        assert!(
            seen.insert((host.to_owned(), feature.to_owned())),
            "duplicate cell {host}/{feature}"
        );
        let state = row["state"].as_str().expect("cell state");
        assert!(
            [
                verb::STATE_OK,
                verb::STATE_PARTIAL,
                verb::STATE_UNKNOWN,
                verb::STATE_FAIL,
                verb::STATE_SKEW,
            ]
            .contains(&state),
            "unexpected state {state}"
        );
        assert!(
            row["reason"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()),
            "{host}/{feature} has no reason"
        );
        assert!(
            row.get("evidence").is_some_and(Value::is_object),
            "{host}/{feature} has no evidence object"
        );
    }
    assert_eq!(seen.len(), hosts.len() * features.len());

    // The shared byte-exact counter owns the ok/partial/fail buckets; the two
    // extra states are reported separately and all five reconcile to total.
    let states: Vec<String> = rows(&document)
        .iter()
        .map(|row| row["state"].as_str().expect("state").to_owned())
        .collect();
    let counted = matrix::compat_counts(&states);
    let counts = &document["counts"];
    assert_eq!(
        counts["supported"].as_u64().unwrap() as usize,
        counted.supported
    );
    assert_eq!(
        counts["partial"].as_u64().unwrap() as usize,
        counted.partial
    );
    assert_eq!(
        counts["unsupported"].as_u64().unwrap() as usize,
        counted.unsupported
    );
    let reconciled = counts["supported"].as_u64().unwrap() as usize
        + counts["partial"].as_u64().unwrap() as usize
        + counts["unsupported"].as_u64().unwrap() as usize
        + counts["unknown"].as_u64().unwrap() as usize
        + counts["version_skew"].as_u64().unwrap() as usize;
    assert_eq!(reconciled, rows(&document).len());
    assert_eq!(
        counts["total"].as_u64().unwrap() as usize,
        rows(&document).len()
    );
    assert_eq!(document["version_skew_detected"].as_bool(), Some(false));
    assert_eq!(document["ok"].as_bool(), Some(true));
    assert_eq!(
        document["hosts"].as_array().unwrap().len(),
        manifest()["clients"].as_object().unwrap().len()
    );
}

#[test]
fn unknown_is_honest() {
    let manifest = manifest();
    let document = report(&verb::CompatArgs::default());
    let unknowns: Vec<&Value> = rows(&document)
        .iter()
        .filter(|row| row["state"].as_str() == Some(verb::STATE_UNKNOWN))
        .collect();
    assert!(
        !unknowns.is_empty(),
        "no live run is recorded, so unknowns must appear"
    );

    let reasons: Vec<&str> = manifest["unknowns"]
        .as_object()
        .expect("unknowns object")
        .values()
        .filter_map(Value::as_str)
        .collect();
    for row in unknowns {
        let path = row["null_path"]
            .as_str()
            .expect("unknown carries null_path");
        let target = matrix::get(&manifest, path)
            .unwrap_or_else(|| panic!("{path} does not resolve in the manifest"));
        assert!(
            target.is_null(),
            "{path} must be a real null in the manifest"
        );
        let key = row["reason_key"].as_str().expect("reason_key");
        let reason = row["reason"].as_str().expect("reason").trim();
        assert!(!reason.is_empty(), "{path} has an empty reason");
        assert!(
            reasons.contains(&reason),
            "{path} reason is not one of the manifest's own explanations: {reason}"
        );
        assert!(
            unknown_has_key(&manifest, key),
            "reason key {key} has no entry in unknowns"
        );
        assert_ne!(row["state"].as_str(), Some(verb::STATE_OK));
        assert_ne!(row["state"].as_str(), Some(verb::STATE_FAIL));
    }

    // compat_counts never folds an unknown into unsupported, and the report
    // still refuses to call itself fully verified.
    let states: Vec<String> = rows(&document)
        .iter()
        .map(|row| row["state"].as_str().expect("state").to_owned())
        .collect();
    let counted = matrix::compat_counts(&states);
    assert_eq!(counted.unsupported, 0);
    assert!(counted.supported + counted.partial < states.len());
    assert_eq!(document["fully_verified"].as_bool(), Some(false));
    assert_eq!(
        document["health_semantics"]["last_seen_is_live_health"].as_bool(),
        Some(false)
    );
    assert_eq!(document["ok"].as_bool(), Some(true));
}

#[test]
fn skew_is_detected() {
    let host = handshake_host();
    let baseline = report(&verb::CompatArgs::default());
    assert_eq!(baseline["version_skew_detected"].as_bool(), Some(false));
    assert_eq!(
        find_cell(&baseline, &host, "handshake")["state"].as_str(),
        Some(verb::STATE_PARTIAL)
    );

    // A revision the server does not publish is skew at the server level and
    // on the host that records an explicit expectation. It is never silently
    // promoted to supported.
    let args = verb::CompatArgs {
        protocol_version: Some("2024-01-01".to_owned()),
        required_only: false,
    };
    let document = report(&args);
    assert_eq!(document["version_skew_detected"].as_bool(), Some(true));
    assert_eq!(document["ok"].as_bool(), Some(false));
    let skews = document["version_skew"].as_array().expect("skew entries");
    assert!(!skews.is_empty());
    assert!(skews.iter().any(|entry| entry["host"].is_null()
        && entry["version"].as_str() == Some("2024-01-01")
        && entry["kind"].as_str() == Some("server-request")));
    assert!(
        skews
            .iter()
            .any(|entry| entry["host"].as_str() == Some(host.as_str()))
    );

    let cell = find_cell(&document, &host, "handshake");
    assert_eq!(cell["state"].as_str(), Some(verb::STATE_SKEW));
    assert!(
        cell["reason"]
            .as_str()
            .is_some_and(|text| text.contains("disagrees")),
        "skew must be explained, not just flagged"
    );
    assert!(
        document["counts"]["version_skew"].as_u64().unwrap() >= 1,
        "the skewed cell must be counted"
    );

    // An explicitly requested revision the server does publish is not skew,
    // even though the host documents a different legacy revision.
    let aligned = report(&verb::CompatArgs {
        protocol_version: Some("2025-11-25".to_owned()),
        required_only: false,
    });
    assert_eq!(aligned["version_skew_detected"].as_bool(), Some(false));
    assert_eq!(aligned["ok"].as_bool(), Some(true));
    assert_eq!(
        find_cell(&aligned, &host, "handshake")["state"].as_str(),
        Some(verb::STATE_PARTIAL)
    );

    // Narrowing to the required hosts changes coverage, not the verdict basis.
    let narrow = report(&verb::CompatArgs {
        required_only: true,
        ..Default::default()
    });
    assert_eq!(
        narrow["hosts"].as_array().unwrap().len(),
        matrix::REQUIRED_CLIENTS.len()
    );
    assert_eq!(narrow["version_skew_detected"].as_bool(), Some(false));
    assert_eq!(
        rows(&narrow).len(),
        narrow["hosts"].as_array().unwrap().len() * verb::FEATURES.len()
    );
}
