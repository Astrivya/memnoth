//! One version, in every manifest that states one.
//!
//! W12-12's gate: the version was written down in the root package, in
//! `[workspace.package]`, and in every member manifest by hand, so a release
//! could bump four of them and ship a binary whose `--version` disagreed with the
//! archive name. This test fails the moment those copies drift, which is cheaper
//! than a release script that remembers to edit them. It covers `crates/*`
//! AND `fuzz/`: fuzz is a full workspace member with its own explicit copy,
//! and it was invisible here while every other checker scanned it. A member
//! that inherits the workspace version (`version.workspace = true`) FAILS
//! this test rather than being skipped — one explicit shape, guarded
//! everywhere, instead of a copy that drifts where nobody looks.

use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

/// The `version` inside a table, and only that table: a crate's `[dependencies]`
/// can pin another crate's version and that is not this crate's version.
fn table_version(text: &str, table: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == table;
            continue;
        }
        if inside && let Some(rest) = trimmed.strip_prefix("version") {
            let rest = rest.trim_start().strip_prefix('=')?.trim();
            return rest
                .strip_prefix('"')
                .and_then(|rest| rest.split('"').next())
                .map(str::to_string);
        }
    }
    None
}

#[test]
fn every_manifest_states_the_same_version() {
    let root = repo_root();
    let root_manifest = read(&root.join("Cargo.toml"));
    let package = table_version(&root_manifest, "[package]").expect("root package version");
    let workspace =
        table_version(&root_manifest, "[workspace.package]").expect("workspace package version");
    assert_eq!(
        package, workspace,
        "the binary's version and the inherited version disagree"
    );

    let mut manifests: Vec<PathBuf> = std::fs::read_dir(root.join("crates"))
        .expect("crates directory")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path().join("Cargo.toml"))
        .filter(|path| path.is_file())
        .collect();
    // fuzz/ is a workspace member with an explicit version copy of its own.
    // Scanning crates/ alone left it free to drift (it did: it shipped a
    // version nobody checked it against the root).
    let fuzz_manifest = root.join("fuzz").join("Cargo.toml");
    assert!(
        fuzz_manifest.is_file(),
        "fuzz/Cargo.toml is a workspace member manifest and must be scanned"
    );
    manifests.push(fuzz_manifest);
    manifests.sort();
    assert!(
        manifests.len() > 20,
        "expected the workspace's crates plus fuzz, found {}",
        manifests.len()
    );

    for manifest in manifests {
        let text = read(&manifest);
        let Some(version) = table_version(&text, "[package]") else {
            panic!(
                "{} has no explicit [package] version (inherited via \
                 version.workspace = true, or missing); this test guards explicit \
                 copies in one shape — state the version here like every other member",
                manifest.display()
            );
        };
        assert_eq!(
            version,
            package,
            "{} states {version}, the root package states {package}",
            manifest.display()
        );
        assert!(
            !text.contains("version.workspace = true"),
            "{} inherits the workspace version; this test only guards copies, so keep one shape",
            manifest.display()
        );
    }
}

#[test]
fn the_changelog_names_the_shipping_version_or_unreleased() {
    let manifest = read(&repo_root().join("Cargo.toml"));
    let package = table_version(&manifest, "[package]").expect("a root package version");
    let changelog = read(&repo_root().join("CHANGELOG.md"));
    let first = changelog
        .lines()
        .find(|line| line.starts_with("## ["))
        .expect("a changelog heading");
    assert!(
        first.contains("[Unreleased]") || first.contains(&package),
        "the newest changelog section is {first:?}, which names neither {package} nor Unreleased"
    );
}
