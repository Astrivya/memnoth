//! Receipt tests for skill discovery (HA-53).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Every test reads the receipt returned by `run`,
//! because the receipt — preview beside loader — is the contract a
//! caller actually sees.

#[path = "../src/skill_discovery.rs"]
mod skill_discovery;

use serde_json::{Value, json};
use skill_discovery::{SCHEMA, SkillFile, loader, preview, run};

fn file(path: &str, valid: bool, trusted: bool) -> SkillFile {
    SkillFile {
        path: path.to_string(),
        valid,
        trusted,
    }
}

fn args(files: &[SkillFile]) -> Value {
    json!({
        "files": files
            .iter()
            .map(|file| json!({
                "path": file.path,
                "valid": file.valid,
                "trusted": file.trusted,
            }))
            .collect::<Vec<_>>(),
    })
}

/// On a mixed set the preview is the loader result: same paths, same
/// order, with the shipped `SKILL.md` among them.
#[test]
fn preview_equals_loader_on_mixed_set() {
    let files = vec![
        file("skills/review/SKILL.md", true, true),
        file("skills/draft/SKILL.md", true, false),
        file("skills/broken/SKILL.md", false, true),
        file("skills/notes/SKILL.md", true, true),
    ];
    let expected = vec!["skills/review/SKILL.md", "skills/notes/SKILL.md"];
    assert_eq!(preview(&files), expected);
    assert_eq!(loader(&files), expected);
    assert_eq!(preview(&files), loader(&files));

    let receipt = run(&args(&files)).expect("mixed set must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["preview"], json!(expected));
    assert_eq!(receipt["loader"], json!(expected));
    assert_eq!(receipt["preview"], receipt["loader"]);
    assert_eq!(receipt["preview_eq_loader"], json!(true));
    assert_eq!(receipt["loadable"], json!(expected));
    assert_eq!(receipt["file_count"], json!(4));
    assert_eq!(receipt["loadable_count"], json!(2));
}

/// An invalid file is excluded from preview and loader alike, even when
/// it is trusted.
#[test]
fn invalid_excluded_from_both() {
    let files = vec![
        file("skills/broken/SKILL.md", false, true),
        file("skills/review/SKILL.md", true, true),
    ];
    let expected = vec!["skills/review/SKILL.md"];
    assert_eq!(preview(&files), expected);
    assert_eq!(loader(&files), expected);
    assert!(
        !preview(&files)
            .iter()
            .any(|path| path == "skills/broken/SKILL.md")
    );
    assert!(
        !loader(&files)
            .iter()
            .any(|path| path == "skills/broken/SKILL.md")
    );

    let receipt = run(&args(&files)).expect("invalid set must produce a receipt");
    assert_eq!(receipt["preview"], json!(expected));
    assert_eq!(receipt["loader"], json!(expected));
    assert_eq!(receipt["excluded"], json!(["skills/broken/SKILL.md"]));
    assert_eq!(receipt["preview_eq_loader"], json!(true));
}

/// An untrusted file is excluded from preview and loader alike, even
/// when it is valid.
#[test]
fn untrusted_excluded_from_both() {
    let files = vec![
        file("skills/draft/SKILL.md", true, false),
        file("skills/review/SKILL.md", true, true),
    ];
    let expected = vec!["skills/review/SKILL.md"];
    assert_eq!(preview(&files), expected);
    assert_eq!(loader(&files), expected);
    assert!(
        !preview(&files)
            .iter()
            .any(|path| path == "skills/draft/SKILL.md")
    );
    assert!(
        !loader(&files)
            .iter()
            .any(|path| path == "skills/draft/SKILL.md")
    );

    let receipt = run(&args(&files)).expect("untrusted set must produce a receipt");
    assert_eq!(receipt["preview"], json!(expected));
    assert_eq!(receipt["loader"], json!(expected));
    assert_eq!(receipt["excluded"], json!(["skills/draft/SKILL.md"]));
    assert_eq!(receipt["preview_eq_loader"], json!(true));
}
