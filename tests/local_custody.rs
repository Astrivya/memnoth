//! F98: three guarantees of local custody.
//!
//! Reports carry secret names only, never values; custody drift suspends
//! the grants that depended on the drifted secret; and an empty custody
//! says so plainly instead of reading as healthy.

use memnoth::local_custody::{Custody, SCHEMA, check, leak, run};
use serde_json::json;

#[test]
fn names_only_report_never_emits_values() {
    let api_value = "sk-live-CUSTODY-VALUE-9f27-do-not-emit";
    let db_value = "postgres://db.internal/CUSTODY-VALUE-51ab-do-not-emit";
    let custody = Custody {
        secrets: vec![format!("API_KEY={api_value}"), format!("DB_URL={db_value}")],
        grants: vec!["deploy:API_KEY".to_string()],
    };

    let report = check(&custody);
    assert_eq!(report["schema"], SCHEMA);
    assert_eq!(report["status"], "ok");
    assert_eq!(report["secret_names"], json!(["API_KEY", "DB_URL"]));
    assert_eq!(report["flagged_names"], json!([]));
    assert_eq!(report["active_grants"], json!(["deploy:API_KEY"]));
    assert_eq!(report["drift_suspended_grants"], json!([]));
    assert_eq!(report["drift_detected"], false);
    assert_eq!(report["central_secrets"], 0);
    assert_eq!(report["values_reported"], false);
    assert_eq!(report["leak"], false);
    assert!(!leak(&custody), "no secret value appears in the report");

    let rendered = report.to_string();
    assert!(
        !rendered.contains(api_value),
        "the API key value must never appear in a report"
    );
    assert!(
        !rendered.contains(db_value),
        "the database value must never appear in a report"
    );

    // The detector is not a stub: a value that coincides with a reported
    // name is present in the report text and must be caught.
    let coinciding = Custody {
        secrets: vec!["echo=echo".to_string()],
        grants: Vec::new(),
    };
    assert!(leak(&coinciding), "a value present in the report is a leak");

    // The same guarantee through `run`, with a stray value field dropped
    // into the input alongside the inventory.
    let receipt = run(&json!({
        "action": "check",
        "secrets": [format!("API_KEY={api_value}")],
        "grants": ["deploy:API_KEY"],
        "value": api_value,
        "raw": api_value,
    }))
    .expect("check receipt");
    assert_eq!(receipt["secret_names"], json!(["API_KEY"]));
    assert_eq!(receipt["values_reported"], false);
    assert!(
        !receipt.to_string().contains(api_value),
        "run must not echo a value dropped into its input"
    );
}

#[test]
fn drift_suspends_grant() {
    let api_value = "sk-live-CUSTODY-VALUE-77cd-do-not-emit";
    let custody = Custody {
        secrets: vec![format!("API_KEY={api_value}"), "EMPTY_TOKEN=".to_string()],
        grants: vec![
            "deploy:API_KEY".to_string(),
            "deploy:MISSING_SECRET".to_string(),
            "deploy:EMPTY_TOKEN".to_string(),
        ],
    };

    let report = check(&custody);
    assert_eq!(report["status"], "drift");
    assert_eq!(report["drift_detected"], true);
    assert_eq!(report["active_grants"], json!(["deploy:API_KEY"]));
    assert_eq!(
        report["drift_suspended_grants"],
        json!(["deploy:MISSING_SECRET", "deploy:EMPTY_TOKEN"])
    );
    assert_eq!(report["flagged_names"], json!(["EMPTY_TOKEN"]));
    assert!(
        !report.to_string().contains(api_value),
        "drift reporting names the secret, never its value"
    );

    // Through `run`, a grant whose secret is absent locally is suspended
    // rather than silently active.
    let receipt = run(&json!({
        "secrets": [format!("API_KEY={api_value}")],
        "grants": ["deploy:API_KEY", "deploy:MISSING_SECRET"],
    }))
    .expect("check receipt");
    assert_eq!(receipt["active_grants"], json!(["deploy:API_KEY"]));
    assert_eq!(
        receipt["drift_suspended_grants"],
        json!(["deploy:MISSING_SECRET"])
    );
    assert_eq!(receipt["drift_detected"], true);
}

#[test]
fn empty_custody_is_honest() {
    let custody = Custody::default();

    let report = check(&custody);
    assert_eq!(report["schema"], SCHEMA);
    assert_eq!(report["status"], "empty");
    assert_eq!(report["secret_names"], json!([]));
    assert_eq!(report["flagged_names"], json!([]));
    assert_eq!(report["secret_count"], 0);
    assert_eq!(report["grant_count"], 0);
    assert_eq!(report["active_grants"], json!([]));
    assert_eq!(report["drift_suspended_grants"], json!([]));
    assert_eq!(report["drift_detected"], false);
    assert_eq!(report["central_secrets"], 0);
    assert_eq!(report["values_reported"], false);
    assert_eq!(report["leak"], false);
    assert!(!leak(&custody));

    // An absent inventory is the same honest empty, not an error and not
    // a healthy "ok".
    for input in [json!({}), json!({ "secrets": [], "grants": [] })] {
        let receipt = run(&input).expect("empty receipt");
        assert_eq!(receipt["status"], "empty");
        assert_eq!(receipt["secret_count"], 0);
        assert_eq!(receipt["drift_suspended_grants"], json!([]));
    }
}
