//! Wave-6 F142 — focused receipt tests for the shared skills library.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Every test reads the manifest/receipt the caller
//! actually sees: a pinned export that imports losslessly, a tampered body
//! (or pinned flag) that is refused, and an unpinned skill that is flagged
//! rather than silently presented as pinned.

#[path = "../src/skills_library.rs"]
mod skills_library;

use serde_json::json;
use skills_library::{HASH_ALGORITHM, SCHEMA, Skill, export, import, run};

fn skill(id: &str, body: &str, pinned: bool) -> Skill {
    Skill {
        id: id.to_string(),
        body: body.to_string(),
        pinned,
    }
}

/// Export then import reproduces every skill byte-for-byte, and re-exporting
/// the import reproduces the pinned manifest exactly.
#[test]
fn export_import_roundtrip_lossless() {
    let skills = vec![
        skill("review-loop", "read the diff\ncheck the receipt\n", true),
        skill("release-check", "run the gate; do not skip the gate", true),
    ];

    let manifest = export(&skills);
    assert_eq!(manifest["schema"], json!(SCHEMA));
    assert_eq!(manifest["event"], json!("export"));
    assert_eq!(manifest["pinned"], json!(true));
    assert_eq!(manifest["hash_algorithm"], json!(HASH_ALGORITHM));
    assert_eq!(manifest["skill_count"], json!(2));
    assert_eq!(manifest["pinned_count"], json!(2));
    assert_eq!(manifest["unpinned"], json!([]));
    assert_eq!(manifest["flagged"], json!([]));

    let manifest_hash = manifest["manifest_hash"]
        .as_str()
        .expect("manifest_hash must be a string");
    assert_eq!(manifest_hash.len(), 64);
    assert!(manifest_hash.bytes().all(|b| b.is_ascii_hexdigit()));

    for (row, original) in manifest["skills"]
        .as_array()
        .expect("skills rows")
        .iter()
        .zip(&skills)
    {
        assert_eq!(row["id"], json!(original.id));
        assert_eq!(row["body"], json!(original.body));
        assert_eq!(row["pinned"], json!(original.pinned));
        assert_eq!(row["flagged"], json!(false));
        let hash = row["hash"].as_str().expect("per-skill hash");
        assert_eq!(hash.len(), 64);
        assert_eq!(row["sha256"], json!(hash));
    }
    assert_ne!(manifest["skills"][0]["hash"], manifest["skills"][1]["hash"]);

    let imported = import(&manifest).expect("a clean manifest must import");
    assert_eq!(imported, skills, "round-trip must be lossless");
    assert_eq!(
        export(&imported),
        manifest,
        "re-export must reproduce the pin"
    );

    // The same round-trip through the CLI-shaped entry point.
    let receipt = run(&json!({
        "skills": [
            { "id": "review-loop", "body": "read the diff\ncheck the receipt\n", "pinned": true },
            { "id": "release-check", "body": "run the gate; do not skip the gate", "pinned": true },
        ],
    }))
    .expect("export via run must produce a receipt");
    assert_eq!(receipt, manifest);
    assert_eq!(import(&receipt).expect("run receipt must import"), skills);

    let import_receipt =
        run(&json!({ "manifest": manifest })).expect("import via run must produce a receipt");
    assert_eq!(import_receipt["event"], json!("import"));
    assert_eq!(import_receipt["skill_count"], json!(2));
    assert_eq!(
        import_receipt["manifest_hash"],
        json!(manifest_hash),
        "the verified pin is echoed, not recomputed away",
    );
}

/// A body edited after export — or a pinned flag flipped — fails hash
/// verification and nothing is imported.
#[test]
fn tampered_body_refused() {
    let skills = vec![
        skill("alpha", "the original body", true),
        skill("beta", "a second body", true),
    ];
    let manifest = export(&skills);

    let mut tampered = manifest.clone();
    tampered["skills"][0]["body"] = json!("a forged body");
    let error = import(&tampered).expect_err("a tampered body must be refused");
    assert!(
        error.contains("tampered"),
        "error names the tamper: {error}"
    );
    assert!(error.contains("alpha"), "error names the skill: {error}");

    let run_error = run(&json!({ "manifest": tampered }))
        .expect_err("run must refuse a tampered manifest, not partially import it");
    assert!(format!("{run_error}").contains("tampered"));

    let mut flipped = manifest;
    flipped["skills"][0]["pinned"] = json!(false);
    let error = import(&flipped).expect_err("a flipped pinned flag must be refused");
    assert!(
        error.contains("tampered"),
        "error names the tamper: {error}"
    );
}

/// An unpinned skill still exports and imports, but it is flagged by id and
/// per row — never silently presented as pinned.
#[test]
fn unpinned_skill_flagged() {
    let skills = vec![
        skill("stable", "locked body", true),
        skill("draft", "still moving", false),
    ];

    let manifest = export(&skills);
    assert_eq!(manifest["skill_count"], json!(2));
    assert_eq!(manifest["pinned_count"], json!(1));
    assert_eq!(manifest["unpinned_count"], json!(1));
    assert_eq!(manifest["unpinned"], json!(["draft"]));
    assert_eq!(manifest["flagged"], json!(["draft"]));

    let stable = &manifest["skills"][0];
    assert_eq!(stable["id"], json!("stable"));
    assert_eq!(stable["pinned"], json!(true));
    assert_eq!(stable["flagged"], json!(false));

    let draft = &manifest["skills"][1];
    assert_eq!(draft["id"], json!("draft"));
    assert_eq!(draft["pinned"], json!(false));
    assert_eq!(draft["flagged"], json!(true));

    // Flagged is not refused: the skill imports losslessly, flag intact.
    let imported = import(&manifest).expect("an unpinned skill must still import");
    assert_eq!(imported, skills);

    // The CLI-shaped receipts flag it the same way, in both directions.
    let exported = run(&json!({
        "skills": [
            { "id": "stable", "body": "locked body", "pinned": true },
            { "id": "draft", "body": "still moving" },
        ],
    }))
    .expect("export via run must produce a receipt");
    assert_eq!(exported["flagged"], json!(["draft"]));
    assert_eq!(exported["unpinned"], json!(["draft"]));

    let receipt =
        run(&json!({ "manifest": manifest })).expect("import via run must produce a receipt");
    assert_eq!(receipt["event"], json!("import"));
    assert_eq!(receipt["flagged"], json!(["draft"]));
    assert_eq!(receipt["unpinned_count"], json!(1));
    assert_eq!(receipt["skills"][1]["id"], json!("draft"));
    assert_eq!(receipt["skills"][1]["flagged"], json!(true));
}
