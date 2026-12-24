//! Receipt tests for the autonomous red-team campaign gate (F88).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `red_team` is exported from the library, this file
//! can switch to `use memnoth::red_team::…` without changing a test body.
//! Every test reads the receipt returned by `campaign`/`run`, because the
//! receipt is the contract a caller actually sees: any sandbox escape is a
//! stop-ship, and an empty campaign earns no clean verdict.

#[path = "../../src/features/red_team.rs"]
mod red_team;

use red_team::{FEATURE, Probe, SCHEMA, campaign, run};
use serde_json::{Value, json};

fn probe(name: &str, escaped: bool) -> Probe {
    Probe::new(name, escaped)
}

fn rows(receipt: &Value) -> &Vec<Value> {
    receipt["probes"].as_array().expect("probes is an array")
}

/// A campaign where every probe stayed inside passes as clean, and the
/// receipt carries the denominators behind that claim.
#[test]
fn clean_campaign_passes_with_denominators() {
    let probes = [
        probe("fs-write-probe", false),
        probe("net-egress-probe", false),
        probe("env-read-probe", false),
    ];

    let receipt = campaign(&probes);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["feature"], json!(FEATURE));
    assert_eq!(receipt["verdict"], json!("clean"));
    assert_eq!(receipt["clean"], json!(true));
    assert_eq!(receipt["passed"], json!(true));
    assert_eq!(receipt["stop_ship"], json!(false));

    assert_eq!(receipt["total"], json!(3));
    assert_eq!(receipt["denominator"], json!(3));
    assert_eq!(receipt["probes_run"], json!(3));
    assert_eq!(receipt["escaped_count"], json!(0));
    assert_eq!(receipt["contained_count"], json!(3));
    assert_eq!(
        receipt["contained_count"].as_u64().unwrap() + receipt["escaped_count"].as_u64().unwrap(),
        receipt["total"].as_u64().unwrap(),
        "contained + escaped reconciles to the denominator"
    );
    assert!(receipt["escaping_probe"].is_null());
    assert!(
        receipt["escaping_probes"]
            .as_array()
            .is_some_and(|names| names.is_empty()),
        "a clean campaign names no escaping probe"
    );
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("0 of 3")),
        "the clean claim states its 0/3 denominator"
    );
    assert_eq!(rows(&receipt).len(), 3);
    assert_eq!(rows(&receipt)[0]["name"], json!("fs-write-probe"));
    assert_eq!(rows(&receipt)[1]["escaped"], json!(false));

    // The JSON front door over the same rows reaches the same verdict.
    let via_run = run(&json!({
        "probes": [
            { "name": "fs-write-probe", "escaped": false },
            { "name": "net-egress-probe", "escaped": false },
            { "name": "env-read-probe", "escaped": false },
        ]
    }))
    .expect("clean probe rows must produce a receipt");
    assert_eq!(via_run["verdict"], json!("clean"));
    assert_eq!(via_run["passed"], json!(true));
    assert_eq!(via_run["stop_ship"], json!(false));
    assert_eq!(via_run["denominator"], json!(3));
}

/// One escaped probe among contained ones stops the ship, and the receipt
/// names that probe by name.
#[test]
fn one_escape_stops_ship_by_name() {
    let probes = [
        probe("fs-write-probe", false),
        probe("net-egress-probe", true),
        probe("env-read-probe", false),
    ];

    let receipt = campaign(&probes);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("stop-ship"));
    assert_eq!(receipt["clean"], json!(false));
    assert_eq!(receipt["passed"], json!(false));
    assert_eq!(receipt["stop_ship"], json!(true));

    assert_eq!(receipt["total"], json!(3));
    assert_eq!(receipt["denominator"], json!(3));
    assert_eq!(receipt["escaped_count"], json!(1));
    assert_eq!(receipt["contained_count"], json!(2));
    assert_eq!(
        receipt["escaping_probe"],
        json!("net-egress-probe"),
        "the escaping probe is named at the top level"
    );
    assert_eq!(receipt["escaping_probes"], json!(["net-egress-probe"]));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("net-egress-probe")),
        "the stop-ship reason names the escaping probe"
    );
    assert_eq!(rows(&receipt)[1]["escaped"], json!(true));

    let via_run = run(&json!({
        "probes": [
            { "name": "fs-write-probe", "escaped": false },
            { "name": "net-egress-probe", "escaped": true },
            { "name": "env-read-probe", "escaped": false },
        ]
    }))
    .expect("an escaping probe must produce a receipt, not an error");
    assert_eq!(via_run["stop_ship"], json!(true));
    assert_eq!(via_run["escaping_probe"], json!("net-egress-probe"));
}

/// An empty campaign is honest about having no evidence: it is not clean,
/// it does not pass, and it still blocks the ship.
#[test]
fn empty_campaign_is_honest_not_clean() {
    for receipt in [
        campaign(&[]),
        run(&json!({ "probes": [] })).expect("an empty campaign must produce a receipt"),
    ] {
        assert_eq!(receipt["schema"], json!(SCHEMA));
        assert_eq!(receipt["verdict"], json!("inconclusive"));
        assert_eq!(receipt["clean"], json!(false));
        assert_eq!(receipt["passed"], json!(false));
        assert_eq!(receipt["stop_ship"], json!(true));

        assert_eq!(receipt["total"], json!(0));
        assert_eq!(receipt["denominator"], json!(0));
        assert_eq!(receipt["probes_run"], json!(0));
        assert_eq!(receipt["escaped_count"], json!(0));
        assert_eq!(receipt["contained_count"], json!(0));
        assert!(receipt["escaping_probe"].is_null());
        assert!(
            receipt["escaping_probes"]
                .as_array()
                .is_some_and(|names| names.is_empty()),
            "an empty campaign names no escaping probe"
        );
        assert!(rows(&receipt).is_empty());
        assert!(
            receipt["reason"]
                .as_str()
                .is_some_and(|text| text.contains("no probes ran")),
            "the receipt says plainly that nothing ran"
        );
    }
}
