use super::*;

fn complete() -> Value {
    eval_manifest(
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "mn-reader",
        "2.3.1",
        0.0,
        "mn-judge",
        "4.0.0",
        "mn-reader",
        "full",
        20,
        3,
        vec![json!({"task_id": "t1", "tokens": 12, "tool_calls": 2})],
        vec!["t7 timed out".to_string()],
        "2026-11-21",
        &[("MEMNOTH_E2E_READER_TOKENS", "4096".to_string())],
    )
}

#[test]
fn complete_manifest_is_accepted() {
    let manifest = complete();
    assert!(
        manifest_violations(&manifest).is_empty(),
        "{:?}",
        manifest_violations(&manifest)
    );
    assert!(guard_publishable_manifest(&manifest).is_ok());
}

#[test]
fn each_missing_field_is_rejected() {
    for field in MANIFEST_REQUIRED_FIELDS {
        let mut manifest = complete();
        manifest.as_object_mut().unwrap().remove(*field);
        let violations = manifest_violations(&manifest);
        assert!(
            violations.iter().any(|v| v.contains(field)),
            "removing `{field}` produced no violation: {violations:?}"
        );
        assert!(
            guard_publishable_manifest(&manifest).is_err(),
            "a manifest without `{field}` was not refused"
        );
    }
}

#[test]
fn temperature_must_be_zero() {
    let mut manifest = complete();
    manifest["temperature"] = json!(0.7);
    assert!(
        manifest_violations(&manifest)
            .iter()
            .any(|v| v.contains("temperature"))
    );
}

#[test]
fn secret_is_redacted_and_cleartext_is_refused() {
    let manifest = eval_manifest(
        "sha",
        "reader",
        "1",
        0.0,
        "judge",
        "1",
        "reader",
        "subset",
        1,
        1,
        vec![json!({"tokens": 1, "tool_calls": 0})],
        vec![],
        "2026-11-21",
        &[("MEMNOTH_E2E_KEYS", "sk-live-secret-value".to_string())],
    );
    let shown = manifest["config"]["MEMNOTH_E2E_KEYS"].as_str().unwrap();
    assert!(shown.starts_with("<redacted:"), "{shown}");
    assert!(!shown.contains("sk-live-secret-value"));
    assert!(manifest_violations(&manifest).is_empty());

    let mut leaked = manifest.clone();
    leaked["config"]["MEMNOTH_E2E_KEYS"] = json!("sk-live-secret-value");
    assert!(
        manifest_violations(&leaked)
            .iter()
            .any(|v| v.contains("redacted") || v.contains("secret"))
    );
    assert!(guard_publishable_manifest(&leaked).is_err());
}
