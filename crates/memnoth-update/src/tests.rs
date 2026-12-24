use super::*;
use tempfile::tempdir;

#[test]
fn test_channel_parsing() {
    assert_eq!(Channel::parse("stable").unwrap(), Channel::Stable);
    assert_eq!(Channel::parse("beta").unwrap(), Channel::Beta);
    assert_eq!(Channel::parse("nightly").unwrap(), Channel::Nightly);
    assert!(Channel::parse("unknown").is_err());
}

#[test]
fn test_channel_dist_subdir() {
    assert_eq!(Channel::Stable.dist_subdir(), "stable");
    assert_eq!(Channel::Beta.dist_subdir(), "beta");
    assert_eq!(Channel::Nightly.dist_subdir(), "nightly");
}

#[test]
fn test_semver_comparison() {
    let v1 = Version::parse("1.0.0").unwrap();
    let v2 = Version::parse("1.0.1").unwrap();
    let v3 = Version::parse("1.1.0").unwrap();
    let v4 = Version::parse("2.0.0").unwrap();
    let v5 = Version::parse("0.1.0-beta.1").unwrap();
    let v6 = Version::parse("0.1.0-beta.2").unwrap();

    assert!(v2 > v1);
    assert!(v3 > v2);
    assert!(v4 > v3);
    assert!(v6 > v5);
}

/// A fixture release directory, so the version comparison in
/// `check_for_update` is exercised against a real manifest read.
fn stage_manifest(dir: &tempfile::TempDir, version: &str) {
    fs::create_dir_all(dir.path().join("latest")).expect("latest dir");
    let manifest = Manifest {
        version: version.to_string(),
        channel: Channel::Stable,
        targets: Vec::new(),
        checksums: Checksums::default(),
        signatures: Signatures {
            minisign: None,
            cosign: None,
        },
        uninstall: None,
        previous_versions: Vec::new(),
        published_at: Utc::now(),
        notes: None,
    };
    fs::write(
        dir.path().join("latest").join("manifest.json"),
        serde_json::to_vec(&manifest).expect("serialize fixture manifest"),
    )
    .expect("write fixture manifest");
}

#[test]
fn a_fixture_manifest_0_2_4_is_not_mistaken_for_a_stale_0_2_0() {
    let dir = tempdir().unwrap();
    stage_manifest(&dir, "0.2.4");
    let config = UpdateConfig {
        dist_base_url: dir.path().to_string_lossy().to_string(),
        current_version: "0.2.3".to_string(),
        ..Default::default()
    };

    let found = check_for_update(&config).expect("read fixture manifest");
    assert_eq!(found.manifest.version, "0.2.4");
    assert!(
        found.update_available,
        "0.2.4 is newer than the running 0.2.3"
    );

    // Semver, not a string sort: 0.2.10 must sort above 0.2.9 and 0.2.4.
    let newer = UpdateConfig {
        current_version: "0.2.10".to_string(),
        ..config.clone()
    };
    let found = check_for_update(&newer).expect("read fixture manifest");
    assert!(!found.update_available, "0.2.10 is already installed");
    let manifest_10 = tempdir().unwrap();
    stage_manifest(&manifest_10, "0.2.10");
    let config_10 = UpdateConfig {
        dist_base_url: manifest_10.path().to_string_lossy().to_string(),
        current_version: "0.2.9".to_string(),
        ..Default::default()
    };
    assert!(
        check_for_update(&config_10)
            .expect("read 0.2.10 fixture")
            .update_available
    );
}

#[test]
fn npm_vendor_paths_are_recognized_on_both_platforms() {
    assert!(is_npm_package_path(Path::new(
        "/usr/local/lib/node_modules/@astrivya/memnoth/vendor/linux-x64/memnoth"
    )));
    assert!(is_npm_package_path(Path::new(
        r"C:\Users\me\AppData\Roaming\npm\node_modules\@astrivya\memnoth\vendor\win32-x64\memnoth.exe"
    )));
    assert!(is_npm_package_path(Path::new(
        "/home/me/.npm/_npx/abc123/node_modules/@astrivya/memnoth-mcp/vendor/darwin-arm64/memnoth-mcp"
    )));
}

#[test]
fn an_installer_binary_path_is_not_an_npm_package() {
    assert!(!is_npm_package_path(Path::new(
        "/home/me/.local/bin/memnoth"
    )));
    assert!(!is_npm_package_path(Path::new(
        r"C:\Users\me\AppData\Local\memnoth\bin\memnoth.exe"
    )));
}

#[test]
fn the_npm_vendor_directory_holds_the_server_the_updater_swaps() {
    // The npm layout does not prevent self-replacement: the server is
    // beside the vendored CLI, which is where `apply_update_to` looks.
    let cli = Path::new("/usr/local/lib/node_modules/@astrivya/memnoth/vendor/linux-x64/memnoth");
    let expected = PathBuf::from(format!(
        "/usr/local/lib/node_modules/@astrivya/memnoth/vendor/linux-x64/memnoth-mcp{}",
        std::env::consts::EXE_SUFFIX
    ));
    assert_eq!(mcp_binary_path(cli), expected);
}

#[test]
fn test_verify_checksum() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("test.bin");
    fs::write(&file, b"hello world").unwrap();

    let mut hasher = Sha256::new();
    hasher.update(b"hello world");
    let expected = hex::encode(hasher.finalize());

    verify_checksum(&file, &expected).unwrap();

    // Wrong checksum should fail
    assert!(
        verify_checksum(
            &file,
            "0000000000000000000000000000000000000000000000000000000000000000"
        )
        .is_err()
    );
}

#[test]
fn test_resolve_dist_url() {
    // The layout `dist.sh` publishes: one manifest per release directory,
    // and `latest` is a real copy of the newest one.
    let config = UpdateConfig {
        dist_base_url: "https://example.test/dist".to_string(),
        ..Default::default()
    };
    assert_eq!(
        resolve_dist_url(&config, Channel::Stable),
        "https://example.test/dist/latest/manifest.json"
    );
    assert_eq!(
        resolve_dist_url(&config, Channel::Beta),
        "https://example.test/dist/latest/manifest.json"
    );
}

#[test]
fn the_target_triple_is_the_one_the_release_publishes() {
    // `x86_64-windows` is not a target triple and matched no artifact, so
    // every update failed with "no release artifact" on Windows.
    let triple = target_triple();
    assert!(
        !triple.contains("windows") || triple.ends_with("-msvc"),
        "{triple}"
    );
    assert!(triple.contains('-'), "{triple}");
    assert!(
        triple == "x86_64-pc-windows-msvc"
            || triple == "x86_64-unknown-linux-gnu"
            || triple == "aarch64-unknown-linux-gnu"
            || triple == "x86_64-apple-darwin"
            || triple == "aarch64-apple-darwin",
        "{triple}"
    );
}

#[test]
fn the_update_base_can_be_pointed_at_a_staging_host() {
    let config = UpdateConfig {
        dist_base_url: "http://127.0.0.1:8099/".to_string(),
        ..Default::default()
    };
    assert_eq!(
        resolve_dist_url(&config, Channel::Stable),
        "http://127.0.0.1:8099/latest/manifest.json"
    );
}

#[test]
fn test_manifest_serialization() {
    let manifest = Manifest {
        version: "1.0.0".to_string(),
        channel: Channel::Stable,
        targets: vec![Target {
            triple: "x86_64-linux".to_string(),
            filename: "memnoth-x86_64-linux.tar.gz".to_string(),
            sha256: String::new(),
        }],
        checksums: Checksums {
            sha256: "abc123".to_string(),
        },
        signatures: Signatures {
            minisign: Some("sig123".to_string()),
            cosign: None,
        },
        uninstall: None,
        previous_versions: Vec::new(),
        published_at: Utc::now(),
        notes: Some("Release notes".to_string()),
    };

    let json = serde_json::to_string(&manifest).unwrap();
    let parsed: Manifest = serde_json::from_str(&json).unwrap();
    assert_eq!(manifest.version, parsed.version);
    assert_eq!(manifest.channel, parsed.channel);
}

#[test]
fn test_cache_serialization() {
    let cache = UpdateCache {
        last_check: Utc::now(),
        latest_version: Some("1.0.0".to_string()),
        latest_channel: Some(Channel::Stable),
        notification_shown: true,
        installed_version: Some("0.9.0".to_string()),
    };

    let json = serde_json::to_string(&cache).unwrap();
    let parsed: UpdateCache = serde_json::from_str(&json).unwrap();
    assert_eq!(cache.latest_version, parsed.latest_version);
    assert_eq!(cache.notification_shown, parsed.notification_shown);
    assert_eq!(cache.installed_version, parsed.installed_version);

    // A cache written before this field existed must still load: an old
    // install has no record of what it last took, which is not an error.
    let old = r#"{"last_check":"2026-01-01T00:00:00Z","latest_version":null,"latest_channel":null,"notification_shown":false}"#;
    let parsed: UpdateCache = serde_json::from_str(old).unwrap();
    assert_eq!(parsed.installed_version, None);
}

#[test]
fn test_fixture_dist_dir() {
    // Test that the update mechanism can work against a local fixture dist directory
    let dir = tempdir().unwrap();
    let dist_dir = dir.path().join("dist").join("stable");
    fs::create_dir_all(&dist_dir).unwrap();

    // Create a mock manifest
    let manifest = Manifest {
        version: "1.0.0".to_string(),
        channel: Channel::Stable,
        targets: vec![Target {
            triple: "x86_64-windows".to_string(),
            filename: "memnoth.exe".to_string(),
            sha256: String::new(),
        }],
        checksums: Checksums {
            sha256: "abc123".to_string(),
        },
        signatures: Signatures {
            minisign: None,
            cosign: None,
        },
        uninstall: None,
        previous_versions: Vec::new(),
        published_at: Utc::now(),
        notes: Some("Test release".to_string()),
    };

    let manifest_json = serde_json::to_string_pretty(&manifest).unwrap();
    fs::write(dist_dir.join("latest"), manifest_json).unwrap();

    // Create a mock binary
    let mock_binary = b"mock binary content";
    fs::write(dist_dir.join("memnoth.exe"), mock_binary).unwrap();

    // Create SHA256SUMS
    let mut hasher = Sha256::new();
    hasher.update(mock_binary);
    let sha256 = hex::encode(hasher.finalize());
    fs::write(
        dist_dir.join("SHA256SUMS"),
        format!("{}  memnoth.exe", sha256),
    )
    .unwrap();

    // Test that the fixture dist dir has the expected structure
    assert!(dist_dir.join("latest").exists());
    assert!(dist_dir.join("memnoth.exe").exists());
    assert!(dist_dir.join("SHA256SUMS").exists());

    // Verify we can parse the manifest
    let content = fs::read_to_string(dist_dir.join("latest")).unwrap();
    let parsed: Manifest = serde_json::from_str(&content).unwrap();
    assert_eq!(parsed.version, "1.0.0");
    assert_eq!(parsed.channel, Channel::Stable);
    assert_eq!(parsed.targets.len(), 1);

    // Verify checksum matches
    let sums_content = fs::read_to_string(dist_dir.join("SHA256SUMS")).unwrap();
    assert!(sums_content.contains(&sha256));
}

fn manifest_with(signatures: Signatures) -> Manifest {
    Manifest {
        version: "1.0.0".to_string(),
        channel: Channel::Stable,
        targets: vec![Target {
            triple: "x86_64-windows".to_string(),
            filename: "memnoth.exe".to_string(),
            sha256: String::new(),
        }],
        checksums: Checksums {
            sha256: "abc123".to_string(),
        },
        signatures,
        uninstall: None,
        previous_versions: Vec::new(),
        published_at: Utc::now(),
        notes: None,
    }
}

#[test]
fn an_unsigned_release_is_refused() {
    let dir = tempdir().unwrap();
    let sums = dir.path().join("SHA256SUMS");
    fs::write(&sums, b"abc123  memnoth.exe\n").unwrap();

    let manifest = manifest_with(Signatures {
        minisign: None,
        cosign: None,
    });
    let error = verify_signatures(&sums, &manifest, &UpdateConfig::default())
        .expect_err("an unsigned release must not install");
    assert!(error.to_string().contains("unsigned"), "{error}");
}

#[test]
fn a_signature_without_a_key_is_refused_rather_than_skipped() {
    let dir = tempdir().unwrap();
    let sums = dir.path().join("SHA256SUMS");
    fs::write(&sums, b"abc123  memnoth.exe\n").unwrap();

    let manifest = manifest_with(Signatures {
        minisign: Some("not-actually-a-signature".to_string()),
        cosign: None,
    });
    // `default()` may carry a key compiled into this build; the case under
    // test is a machine that has none.
    let config = UpdateConfig {
        minisign_pubkey: None,
        cosign_pubkey: None,
        ..Default::default()
    };
    let error = verify_signatures(&sums, &manifest, &config)
        .expect_err("a signature nobody can check is not a verified release");
    assert!(error.to_string().contains("no public key"), "{error}");
}

#[test]
fn cosign_verification_fails_closed() {
    // This build has no sigstore verifier. The old implementation returned
    // Ok(()) after reading the file, so a signed-by-anyone release passed.
    let dir = tempdir().unwrap();
    let sums = dir.path().join("SHA256SUMS");
    fs::write(&sums, b"abc123  memnoth.exe\n").unwrap();
    assert!(verify_cosign(&sums, "c2ln", "/tmp/key").is_err());
}

#[test]
fn a_downgrade_needs_to_be_said_out_loud() {
    assert!(check_version_policy("1.2.0", "1.3.0", false).is_ok());
    assert!(check_version_policy("1.2.0", "1.2.0", false).is_ok());

    let error = check_version_policy("1.2.0", "1.0.0", false)
        .expect_err("an update must not walk the machine backwards");
    assert!(error.to_string().contains("downgrade"), "{error}");

    // Naming the version is what makes it deliberate.
    assert!(check_version_policy("1.2.0", "1.0.0", true).is_ok());
}

#[test]
fn a_release_archive_is_unpacked_to_the_binary_it_carries() {
    use std::io::Write;

    let dir = tempdir().unwrap();
    let archive = dir.path().join("release.zip");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("memnoth.exe", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"not really a binary\n").unwrap();
        writer.finish().unwrap();
    }

    let binary = extract_artifacts(&archive, &dir.path().join("unpack"))
        .unwrap()
        .cli;
    assert_eq!(binary.file_name().unwrap(), "memnoth.exe");
    assert_eq!(fs::read(&binary).unwrap(), b"not really a binary\n");

    // The artifact is executed next to prove it answers `--version`, and a
    // zip written without POSIX modes (as `zip` CLI-less tooling writes it)
    // unpacks at 0644. Without the execute bit the check failed with
    // `Permission denied` on every unix update.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&binary).unwrap().permissions().mode();
        assert!(
            mode & 0o111 != 0,
            "the unpacked artifact must be executable, got mode {mode:o}"
        );
    }
}

#[test]
fn a_release_archive_unpacks_the_cli_and_its_mcp_server() {
    use std::io::Write;

    let dir = tempdir().unwrap();
    let archive = dir.path().join("release.zip");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, bytes) in [
            ("README.md", "# a release\n".as_bytes()),
            ("memnoth.exe", b"cli bytes\n".as_slice()),
            ("memnoth-mcp.exe", b"server bytes\n".as_slice()),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    let unpack = dir.path().join("unpack");
    let artifacts = extract_artifacts(&archive, &unpack).unwrap();
    assert_eq!(artifacts.cli.file_name().unwrap(), "memnoth.exe");
    assert_eq!(fs::read(&artifacts.cli).unwrap(), b"cli bytes\n");
    let mcp = artifacts.mcp.expect("the server travels with the CLI");
    assert_eq!(mcp.file_name().unwrap(), "memnoth-mcp.exe");
    assert_eq!(fs::read(&mcp).unwrap(), b"server bytes\n");
}

#[test]
fn an_archive_without_a_binary_is_refused() {
    use std::io::Write;

    let dir = tempdir().unwrap();
    let archive = dir.path().join("empty.zip");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("README.md", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"# nothing here\n").unwrap();
        writer.finish().unwrap();
    }

    assert!(extract_artifacts(&archive, &dir.path().join("unpack")).is_err());
}

#[cfg(unix)]
fn version_script(path: &Path, name: &str, version: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, format!("#!/bin/sh\necho '{name} {version}'\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn one_update_replaces_the_cli_and_the_server_beside_it() {
    let dir = tempdir().unwrap();
    let cli = dir.path().join("memnoth");
    let mcp = dir.path().join("memnoth-mcp");
    fs::write(&cli, b"old cli").unwrap();
    fs::write(&mcp, b"old server").unwrap();
    let new_cli = dir.path().join("new-cli");
    let new_mcp = dir.path().join("new-server");
    version_script(&new_cli, "memnoth", "1.2.3");
    version_script(&new_mcp, "memnoth-mcp", "1.2.3");

    let applied = install_verified_components(&cli, &new_cli, Some(&new_mcp), "v1.2.3")
        .expect("both components verify and swap");
    assert_eq!(applied.version, "1.2.3");
    assert!(applied.mcp_updated);
    assert_eq!(
        fs::read(&cli).unwrap(),
        b"#!/bin/sh\necho 'memnoth 1.2.3'\n"
    );
    assert_eq!(
        fs::read(&mcp).unwrap(),
        b"#!/bin/sh\necho 'memnoth-mcp 1.2.3'\n"
    );
    assert_eq!(fs::read(backup_path(&cli)).unwrap(), b"old cli");
    assert_eq!(fs::read(backup_path(&mcp)).unwrap(), b"old server");
    assert_eq!(applied.components(), ["cli", "kg", "vault", "mcp"]);
}

#[cfg(unix)]
#[test]
fn a_server_missing_from_the_install_is_placed_beside_the_new_cli() {
    let dir = tempdir().unwrap();
    let cli = dir.path().join("memnoth");
    fs::write(&cli, b"old cli").unwrap();
    let new_cli = dir.path().join("new-cli");
    let new_mcp = dir.path().join("new-server");
    version_script(&new_cli, "memnoth", "1.2.3");
    version_script(&new_mcp, "memnoth-mcp", "1.2.3");

    let applied = install_verified_components(&cli, &new_cli, Some(&new_mcp), "1.2.3")
        .expect("a missing server is installed, not skipped");
    assert!(applied.mcp_updated);
    assert!(dir.path().join("memnoth-mcp").is_file());
    assert!(!backup_path(&dir.path().join("memnoth-mcp")).exists());
}

#[test]
fn an_artifact_that_does_not_run_is_refused() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("not-a-binary");
    assert!(verify_new_binary(&missing, "1.0.0").is_err());
}

#[test]
fn a_broken_binary_never_replaces_the_installed_one() {
    let dir = tempdir().unwrap();
    let installed = dir.path().join("memnoth-installed");
    let broken = dir.path().join("memnoth-downloaded");
    fs::write(&installed, b"previous build").unwrap();
    fs::write(&broken, b"this is not an executable").unwrap();

    let error = install_verified_binary(&installed, &broken, "1.0.0")
        .expect_err("a download that does not run must not be installed");
    assert!(!error.to_string().is_empty());

    // The previous build is untouched, and the rejected download is still
    // available for the caller to remove.
    assert_eq!(fs::read(&installed).unwrap(), b"previous build");
    assert!(broken.exists());
}

#[test]
fn test_managed_install_detection() {
    // Test that the managed install detection logic works
    // We can't easily test the actual argv[0] but we can test the function doesn't panic
    let _ = detect_managed_install();
}

fn cache_checked(days_ago: i64) -> UpdateCache {
    UpdateCache {
        last_check: Utc::now() - Duration::days(days_ago),
        latest_version: Some("9.9.9".to_string()),
        latest_channel: Some(Channel::Stable),
        notification_shown: true,
        installed_version: None,
    }
}

#[test]
fn taking_a_release_clears_the_notice_that_announced_it() {
    let mut cache = cache_checked(2);
    mark_installed(&mut cache, "v9.9.9");
    assert_eq!(cache.installed_version.as_deref(), Some("9.9.9"));
    assert_eq!(cache.latest_version, None);
    assert!(!cache.notification_shown);
    assert!(!wants_notification(&UpdateConfig::default(), &cache, false));
}

#[test]
fn a_check_that_has_not_had_its_day_says_nothing() {
    let config = UpdateConfig {
        current_version: "0.0.0".to_string(),
        ..UpdateConfig::default()
    };
    assert!(!wants_notification(&config, &cache_checked(0), false));
    assert!(wants_notification(&config, &cache_checked(2), false));
}

#[test]
fn an_opt_out_outranks_an_available_release() {
    let config = UpdateConfig {
        current_version: "0.0.0".to_string(),
        ..UpdateConfig::default()
    };
    // `NO_UPDATE_NOTIFIER` and `CI` both arrive as this flag.
    assert!(!wants_notification(&config, &cache_checked(30), true));
}

#[test]
fn quiet_and_disabled_are_not_the_same_as_interested() {
    let cache = cache_checked(30);
    let quiet = UpdateConfig {
        quiet: true,
        ..UpdateConfig::default()
    };
    let disabled = UpdateConfig {
        passive_disabled: true,
        ..UpdateConfig::default()
    };
    assert!(!wants_notification(&quiet, &cache, false));
    assert!(!wants_notification(&disabled, &cache, false));
}

#[test]
fn a_digest_is_matched_by_filename_not_by_position() {
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let sums = format!(
        "{a}  memnoth-x86_64-windows.zip\n{B} *memnoth-other.zip\n",
        B = b.to_uppercase()
    );
    assert_eq!(
        parse_sha256sums(&sums, "memnoth-x86_64-windows.zip").as_deref(),
        Some(a.as_str())
    );
    // Directory-qualified artifact paths match by basename.
    assert_eq!(
        parse_sha256sums(&sums, "latest/memnoth-other.zip").as_deref(),
        Some(b.as_str())
    );
    assert_eq!(parse_sha256sums(&sums, "memnoth-missing.zip"), None);
    assert_eq!(parse_sha256sums("test", "memnoth-x.zip"), None);
    assert!(sha256sums_has_digest_lines(&sums));
    assert!(!sha256sums_has_digest_lines("test"));
}

#[test]
fn the_reported_version_must_be_a_whole_token() {
    assert!(reported_version_matches("memnoth 1.2.3", "v1.2.3"));
    assert!(reported_version_matches("memnoth 1.2.3\n", "1.2.3"));
    assert!(reported_version_matches(
        "memnoth-mcp 1.2.3 (build 9)",
        "1.2.3"
    ));
    // The substring trap: 1.2.30 contains 1.2.3, and is not 1.2.3.
    assert!(!reported_version_matches("memnoth 1.2.30", "1.2.3"));
    assert!(!reported_version_matches("memnoth 11.2.3", "1.2.3"));
    assert!(!reported_version_matches("memnoth 1.2.3rc1", "1.2.3"));
    assert!(!reported_version_matches("memnoth", "1.2.3"));
}

#[test]
fn a_remote_base_must_be_https_or_literal_loopback() {
    assert!(validate_remote_base("https://releases.example/dist").is_ok());
    assert!(validate_remote_base("http://127.0.0.1:8099/dist").is_ok());
    assert!(validate_remote_base("http://localhost:8099/dist").is_ok());
    assert!(validate_remote_base("http://[::1]:8099/dist").is_ok());
    assert!(validate_remote_base("http://releases.example/dist").is_err());
    assert!(validate_remote_base("http://192.168.1.5/dist").is_err());
    assert!(validate_remote_base("https://user:secret@releases.example/dist").is_err());
    assert!(validate_remote_base("ftp://releases.example/dist").is_err());
}

#[test]
fn a_bounded_copy_refuses_past_the_cap() {
    let mut source = std::io::Cursor::new(vec![7u8; 64]);
    let mut sink = Vec::new();
    assert!(copy_bounded(&mut source, &mut sink, 32).is_err());
    let mut source = std::io::Cursor::new(vec![7u8; 32]);
    let mut sink = Vec::new();
    assert_eq!(copy_bounded(&mut source, &mut sink, 32).unwrap(), 32);
}

#[test]
fn private_temp_files_are_unique_and_exclusive() {
    let dir = tempdir().unwrap();
    let (first, _f1) = private_temp_file(dir.path(), "memnoth-update", "zip").unwrap();
    let (second, _f2) = private_temp_file(dir.path(), "memnoth-update", "zip").unwrap();
    assert_ne!(first, second);
    // The reserved name cannot be re-created underneath us.
    assert!(create_new_file(&first).is_err());
    let unpack = private_temp_dir(dir.path(), "memnoth-update-unpack").unwrap();
    assert!(unpack.is_dir());
    assert_ne!(unpack, *dir.path());
}

#[test]
fn a_base_is_remote_only_when_it_names_a_scheme() {
    assert_eq!(
        Source::parse("https://releases.example/dist"),
        Source::Remote("https://releases.example/dist".to_string())
    );
    // A Windows path has a colon too, so "contains a colon" would read this
    // as a protocol and then try to fetch `E:/dist/latest/manifest.json`
    // over the network.
    assert_eq!(
        Source::parse("E:/dist"),
        Source::Local(PathBuf::from("E:/dist"))
    );
    assert_eq!(
        Source::parse("file:///tmp/dist"),
        Source::Local(PathBuf::from("/tmp/dist"))
    );
}

#[test]
fn the_default_config_is_this_build() {
    // A literal version here would make every release a beta behind itself.
    assert_eq!(
        UpdateConfig::default().current_version,
        env!("CARGO_PKG_VERSION")
    );
}
