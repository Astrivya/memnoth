//! The release manifest is the single description of the five published
//! targets. The installers must not grow a second list.

use std::collections::BTreeSet;
#[cfg(not(windows))]
use std::path::PathBuf;
#[cfg(not(windows))]
use std::process::Command;

const MANIFEST: &str = r#"
{
  "version": "9.9.9",
  "channel": "stable",
  "targets": [
    {"triple": "aarch64-apple-darwin", "filename": "memnoth-aarch64-apple-darwin.tar.gz", "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
    {"triple": "aarch64-unknown-linux-gnu", "filename": "memnoth-aarch64-unknown-linux-gnu.tar.gz", "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},
    {"triple": "x86_64-apple-darwin", "filename": "memnoth-x86_64-apple-darwin.tar.gz", "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"},
    {"triple": "x86_64-pc-windows-msvc", "filename": "memnoth-x86_64-pc-windows-msvc.zip", "sha256": "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"},
    {"triple": "x86_64-unknown-linux-gnu", "filename": "memnoth-x86_64-unknown-linux-gnu.tar.gz", "sha256": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"}
  ],
  "checksums": {"sha256": ""},
  "signatures": {"minisign": null, "cosign": null},
  "published_at": "2026-11-09T00:00:00Z",
  "notes": null
}
"#;

#[test]
fn release_manifest_and_consumers_agree_on_five_targets() {
    let manifest: memnoth_update::Manifest =
        serde_json::from_str(MANIFEST).expect("the release manifest must parse");
    let manifest_targets: BTreeSet<String> =
        manifest.targets.iter().map(|t| t.triple.clone()).collect();

    let expected: BTreeSet<String> = [
        "aarch64-apple-darwin",
        "aarch64-unknown-linux-gnu",
        "x86_64-apple-darwin",
        "x86_64-pc-windows-msvc",
        "x86_64-unknown-linux-gnu",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    assert_eq!(manifest_targets, expected);

    for target in &manifest.targets {
        assert!(
            !target.filename.is_empty(),
            "{} has no artifact filename",
            target.triple
        );
        assert_eq!(
            target.sha256.len(),
            64,
            "{} does not carry a full digest",
            target.triple
        );
    }

    let install_sh = include_str!("../../scripts/install.sh");
    for target in &expected {
        assert!(
            install_sh.contains(target),
            "install.sh does not support {target}"
        );
    }

    let install_ps1 = include_str!("../../scripts/install.ps1");
    assert!(
        install_ps1.contains("x86_64-pc-windows-msvc"),
        "install.ps1 does not support the Windows target"
    );

    assert!(
        expected.contains(&memnoth_update::target_triple()),
        "the updater asks for a target the release does not publish"
    );

    let dist = include_str!("../../scripts/release/dist.sh");
    for field in ["\"targets\"", "\"filename\"", "\"sha256\""] {
        assert!(dist.contains(field), "dist.sh no longer writes {field}");
    }
}

#[cfg(not(windows))]
fn find_sh() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("/bin/sh"),
        PathBuf::from(r"C:\Program Files\Git\bin\sh.exe"),
        PathBuf::from(r"C:\Program Files\Git\usr\bin\sh.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Git\bin\sh.exe"),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

/// The minisign signature in a published manifest is multi-line and its
/// trusted comment contains real TABs. If `json_string()` leaves either a
/// control byte or a double-escaped newline behind, the manifest cannot be
/// parsed (or `mn update` cannot decode the signature).
#[cfg(not(windows))]
#[test]
fn dist_json_string_escapes_minisign_signature() {
    let Some(sh) = find_sh() else {
        panic!("no POSIX sh found to exercise scripts/release/dist.sh");
    };

    // Git checks this file out with CRLF on Windows; normalise before the scan.
    let dist = include_str!("../../scripts/release/dist.sh").replace("\r\n", "\n");
    let start = dist
        .find("json_string() {")
        .expect("dist.sh must define json_string()");
    let end = dist[start..]
        .find("\n}\n")
        .expect("dist.sh json_string() must have a closing brace");
    let function = &dist[start..start + end + 2];

    // Mirrors the four lines of a real `.minisig` file, including the TABs
    // in the trusted comment. Write the bytes from Rust instead of relying on
    // the shell's printf %b, which differs between MSYS and POSIX shells.
    let fixture = "untrusted comment: memnoth v0.1.3\n\
                   RUSDhmQUkjBxUYq1DlNa3BJFOxAvo1X9S2lg2IGwLiIh/x7Dbc\n\
                   trusted comment: timestamp:1796191040\tfile:SHA256SUMS\thashed\n\
                   dclcsIvk30bIedXdbPcHcpsTmFTJdpHxEt1gbvBhgEhmuqc2/eNC+6S+x6NJDMIdSd5p+MaHMI";
    let fixture_file =
        std::env::temp_dir().join(format!("memnoth-dist-json-{}.txt", std::process::id()));
    std::fs::write(&fixture_file, fixture).expect("write minisign fixture");
    let fixture_path = fixture_file.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"{function}
input=$(cat '{fixture_path}')
json_string "$input"
"#
    );
    let output = Command::new(&sh)
        .arg("-c")
        .arg(&script)
        .output()
        .expect("run json_string() in sh");
    assert!(
        output.status.success(),
        "json_string failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let json = String::from_utf8(output.stdout).expect("json_string output is UTF-8");
    let decoded: String =
        serde_json::from_str(json.trim()).expect("manifest signature string must be valid JSON");
    let expected = "untrusted comment: memnoth v0.1.3\n\
                    RUSDhmQUkjBxUYq1DlNa3BJFOxAvo1X9S2lg2IGwLiIh/x7Dbc\n\
                    trusted comment: timestamp:1796191040\tfile:SHA256SUMS\thashed\n\
                    dclcsIvk30bIedXdbPcHcpsTmFTJdpHxEt1gbvBhgEhmuqc2/eNC+6S+x6NJDMIdSd5p+MaHMI";
    assert_eq!(decoded, expected);
    let _ = std::fs::remove_file(&fixture_file);
}

/// dist.sh end-to-end (R-05/R-20): predecessors already serving from --out
/// must be snapshotted BEFORE --force empties the tree, emitted in previous_versions
/// sorted by version (0.2.0 before 0.10.0 — numeric, not lexicographic),
/// de-duplicated, with latest/ excluded. And the bundle must be exactly the
/// five published artifacts: a four-artifact input fails.
#[cfg(not(windows))]
#[test]
fn dist_sh_snapshots_sorted_predecessors_and_requires_five_targets() {
    use sha2::Digest;
    use std::process::Command;

    let Some(sh) = find_sh() else {
        panic!("no POSIX sh found to exercise scripts/release/dist.sh");
    };
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root =
        std::env::temp_dir().join(format!("memnoth-dist-snapshot-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let packaged = root.join("packaged");
    std::fs::create_dir_all(&packaged).expect("packaged dir");

    let artifacts = [
        "memnoth-x86_64-unknown-linux-gnu.tar.gz",
        "memnoth-aarch64-unknown-linux-gnu.tar.gz",
        "memnoth-x86_64-apple-darwin.tar.gz",
        "memnoth-aarch64-apple-darwin.tar.gz",
        "memnoth-x86_64-pc-windows-msvc.zip",
    ];
    for name in artifacts {
        let bytes = format!("artifact {name}\n");
        std::fs::write(packaged.join(name), &bytes).expect("write artifact");
        let digest = format!("{:x}", sha2::Sha256::digest(bytes.as_bytes()));
        std::fs::write(
            packaged.join(format!("{name}.sha256")),
            format!("{digest}  {name}\n"),
        )
        .expect("write sidecar");
    }

    // Predecessors in the tree being replaced: created out of order on
    // purpose, plus a duplicate version and a latest/ that must be excluded.
    let out = root.join("dist");
    for (dir, version) in [
        ("v0.10.0", "0.10.0"),
        ("v0.2.0", "0.2.0"),
        ("v0.2.0-alt", "0.2.0"),
        ("latest", "9.9.9"),
    ] {
        let dir_path = out.join(dir);
        std::fs::create_dir_all(&dir_path).expect("predecessor dir");
        std::fs::write(
            dir_path.join("manifest.json"),
            format!("{{\n  \"version\": \"{version}\"\n}}\n"),
        )
        .expect("predecessor manifest");
    }

    let run_dist = |from: &std::path::Path, out_dir: &std::path::Path, force: bool| {
        let mut cmd = Command::new(&sh);
        cmd.current_dir(&repo)
            .env("MEMNOTH_ALLOW_UNSIGNED", "1")
            .arg("scripts/release/dist.sh")
            .arg("--from")
            .arg(from)
            .arg("--version")
            .arg("v0.3.0")
            .arg("--out")
            .arg(out_dir);
        if force {
            cmd.arg("--force");
        }
        cmd.output().expect("run dist.sh")
    };

    let output = run_dist(&packaged, &out, true);
    assert!(
        output.status.success(),
        "dist.sh failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest_text =
        std::fs::read_to_string(out.join("v0.3.0").join("manifest.json")).expect("manifest");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_text).expect("manifest must parse");
    let previous: Vec<String> = manifest["previous_versions"]
        .as_array()
        .expect("previous_versions array")
        .iter()
        .filter_map(|entry| entry["version"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        previous,
        ["0.2.0", "0.10.0"],
        "predecessors must survive --force, de-duplicated, sorted by version:\n{manifest_text}"
    );
    assert_eq!(
        manifest["targets"].as_array().expect("targets").len(),
        5,
        "manifest must name exactly the five targets"
    );

    // Four artifacts is not a release bundle.
    let packaged4 = root.join("packaged4");
    std::fs::create_dir_all(&packaged4).expect("packaged4 dir");
    for name in artifacts.iter().take(4) {
        std::fs::copy(packaged.join(name), packaged4.join(name)).expect("copy artifact");
        std::fs::copy(
            packaged.join(format!("{name}.sha256")),
            packaged4.join(format!("{name}.sha256")),
        )
        .expect("copy sidecar");
    }
    let output = run_dist(&packaged4, &root.join("dist4"), false);
    assert!(
        !output.status.success(),
        "dist.sh accepted a four-artifact bundle"
    );

    let _ = std::fs::remove_dir_all(&root);
}
