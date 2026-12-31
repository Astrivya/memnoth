//! Offline-first sync core v2 acceptance tests: unified manifest coverage,
//! tombstones/no-resurrection, conflict review/resolution, deep status CLI and
//! randomized/idempotency checks. No network or cloud is used.

use std::fs;
use std::process::Command;

use memnoth::sync::sync_manifest::{
    ArtifactKind, ConflictStatus, ProfileManifest, ResolutionStrategy, ScanInputs, SkippedFile,
    Store, canonical_json, scan_sources,
};
use serde_json::{Value, json};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_memnoth")
}

fn run(home: &std::path::Path, args: &[&str]) -> (bool, Value, String, String) {
    let output = Command::new(binary())
        .args(args)
        .env("MEMNOTH_HOME", home)
        .env("NO_UPDATE_NOTIFIER", "1")
        .output()
        .expect("run memnoth");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let json = serde_json::from_str::<Value>(&stdout).unwrap_or(Value::Null);
    (output.status.success(), json, stdout, stderr)
}

fn project_scope(home: &std::path::Path, id: &str) -> std::path::PathBuf {
    home.join("sync")
        .join("scopes")
        .join("project")
        .join(id)
        .join("v2")
}

#[test]
fn tombstone_propagation_restore_and_replay_for_every_kind() {
    let cases = [
        (ArtifactKind::Vault, "vault:belief:concept:alpha:1:abc"),
        (ArtifactKind::Graph, "graph:metadata"),
        (ArtifactKind::Plan, "plan:demo"),
        (ArtifactKind::Goal, "goal:demo"),
        (ArtifactKind::Session, "session:demo"),
        (ArtifactKind::Checkpoint, "checkpoint:demo/1"),
    ];
    for (index, (kind, id)) in cases.into_iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        let mut laptop = Store::open(dir.path().join("laptop"), "laptop").unwrap();
        laptop.put_local(kind, id, json!({"v": 1}), 1);
        let base = laptop.push_manifest(2);
        base.verify().unwrap();
        assert!(base.coverage().total >= 1);

        let mut desktop = Store::open(dir.path().join("desktop"), "desktop").unwrap();
        desktop.apply_manifest(&base, 3).unwrap();
        assert!(desktop.artifacts().contains_key(id));

        // Forget locally: artifact gone, tombstone recorded and included.
        let tombstone = laptop.forget_local(id, 4 + index as u64).unwrap();
        assert_eq!(tombstone.kind, kind);
        let delete_manifest = laptop.push_manifest(5);
        assert_eq!(delete_manifest.tombstones.get(id), Some(&tombstone));

        // Encrypt/restore path: manifest round-trips canonical bytes.
        let restored: ProfileManifest =
            serde_json::from_slice(&delete_manifest.canonical_bytes().unwrap()).unwrap();
        restored.verify().unwrap();
        assert!(restored.tombstones.contains_key(id));

        // Applying delete then replaying older base never resurrects.
        let applied = desktop.apply_manifest(&restored, 6).unwrap();
        assert_eq!(applied.tombstoned, 1, "{kind:?}");
        assert!(!desktop.artifacts().contains_key(id));
        let replay = desktop.apply_manifest(&base, 7).unwrap();
        assert_eq!(replay.applied, 0);
        assert_eq!(replay.suppressed_by_tombstone, 1);
        assert!(!desktop.artifacts().contains_key(id));
        // Replay of the same tombstone manifest is idempotent.
        let again = desktop.apply_manifest(&restored, 8).unwrap();
        assert!(!again.changed);
        assert_eq!(again.tombstoned, 0);
    }
}

#[test]
fn conflict_detection_and_all_resolution_strategies_replay_idempotently() {
    for strategy in [
        ResolutionStrategy::Local,
        ResolutionStrategy::Remote,
        ResolutionStrategy::KeepBoth,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Store::open(dir.path().join("a"), "a").unwrap();
        a.put_local(
            ArtifactKind::Vault,
            "vault:belief:x",
            json!({"content": "base"}),
            1,
        );
        a.save().unwrap();
        let base = a.push_manifest(2);

        let mut b = Store::open(dir.path().join("b"), "b").unwrap();
        b.apply_manifest(&base, 3).unwrap();

        // Both edit the same base while offline.
        a.put_local(
            ArtifactKind::Vault,
            "vault:belief:x",
            json!({"content": "edited-by-a"}),
            4,
        );
        b.put_local(
            ArtifactKind::Vault,
            "vault:belief:x",
            json!({"content": "edited-by-b"}),
            5,
        );
        let from_a = a.push_manifest(6);
        let b_before = b.artifacts()["vault:belief:x"].clone();

        let applied = b.apply_manifest(&from_a, 7).unwrap();
        assert_eq!(applied.conflicts_added, 1);
        assert_eq!(
            applied.applied, 0,
            "divergent edit must not overwrite local"
        );
        assert_eq!(b.artifacts()["vault:belief:x"].revision, b_before.revision);
        let pending = b
            .conflicts()
            .iter()
            .find(|conflict| conflict.status == ConflictStatus::Pending)
            .unwrap();
        assert_eq!(pending.local.revision, b_before.revision);
        assert_eq!(
            pending.remote.revision,
            from_a.entries["vault:belief:x"].revision
        );

        // Replaying the same manifest does not duplicate or re-report.
        let replay = b.apply_manifest(&from_a, 8).unwrap();
        assert_eq!(replay.conflicts_added, 0);
        assert!(!replay.changed);
        assert_eq!(b.pending_conflicts(), 1);

        let resolved = b
            .resolve_conflict("vault:belief:x", strategy, 9)
            .unwrap()
            .unwrap();
        assert_eq!(resolved.strategy, strategy);
        assert_eq!(b.pending_conflicts(), 0);
        match strategy {
            ResolutionStrategy::Local => {
                assert!(
                    canonical_json(&b.artifacts()["vault:belief:x"].payload)
                        .contains("edited-by-b")
                );
                assert!(resolved.keep_both_id.is_none());
            }
            ResolutionStrategy::Remote => {
                assert!(
                    canonical_json(&b.artifacts()["vault:belief:x"].payload)
                        .contains("edited-by-a")
                );
                assert!(resolved.keep_both_id.is_none());
            }
            ResolutionStrategy::KeepBoth => {
                let sibling = resolved.keep_both_id.unwrap();
                let payloads: Vec<String> = b
                    .artifacts()
                    .values()
                    .filter(|artifact| artifact.kind == ArtifactKind::Vault)
                    .map(|artifact| canonical_json(&artifact.payload))
                    .collect();
                assert!(payloads.iter().any(|p| p.contains("edited-by-b")));
                assert!(payloads.iter().any(|p| p.contains("edited-by-a")));
                assert!(b.artifacts().contains_key(&sibling));
            }
        }
        // Persisted resolution survives a reopen and replay remains stable.
        let reopened = Store::open(dir.path().join("b"), "b").unwrap();
        assert_eq!(reopened.pending_conflicts(), 0);
        assert!(
            reopened
                .conflicts()
                .iter()
                .any(|c| c.status == ConflictStatus::Resolved)
        );
    }
}

#[test]
fn table_driven_tolerant_scan_keeps_healthy_items_with_one_malformed_file() {
    let cases = [
        ("session", "sessions/bad.jsonl", "{broken", "session:good"),
        ("goal", "goals/bad.json", "{broken", "goal:good"),
        (
            "checkpoint",
            "checkpoints/good/bad.json",
            "{broken",
            "checkpoint:good/1",
        ),
    ];
    for (label, bad_rel, bad_content, expected_healthy) in cases {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join("sessions")).unwrap();
        fs::write(
            home.path().join("sessions/good.jsonl"),
            "{\"id\":\"good\",\"version\":1}\n{\"role\":\"user\"}\n",
        )
        .unwrap();
        fs::create_dir_all(home.path().join("goals")).unwrap();
        fs::write(
            home.path().join("goals/good.json"),
            r#"{"goal":{"condition":"done","set_ms":1,"done":false},"plan":{"task":"t","steps":["a"],"created_ms":2}}"#,
        )
        .unwrap();
        fs::create_dir_all(home.path().join("checkpoints/good")).unwrap();
        fs::write(
            home.path().join("checkpoints/good/1.json"),
            r#"{"seq":1,"name":"cp","snapshot":"x","files":[],"messages":0,"at_ms":1}"#,
        )
        .unwrap();
        let bad = home.path().join(bad_rel);
        fs::create_dir_all(bad.parent().unwrap()).unwrap();
        fs::write(&bad, bad_content).unwrap();

        let scan = scan_sources(&ScanInputs {
            home: home.path().to_path_buf(),
            ..ScanInputs::default()
        });
        assert!(
            scan.seen.contains(expected_healthy),
            "{label}: healthy item missing, skipped={:?}",
            scan.skipped
        );
        assert!(
            scan.skipped.iter().any(|entry| entry.path.ends_with(
                std::path::Path::new(bad_rel)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .as_ref()
            )),
            "{label}: malformed file must be reported, skipped={:?}",
            scan.skipped
        );

        // The store records the skip while keeping the healthy item.
        let mut store = Store::open(home.path().join("store"), "dev").unwrap();
        let summary = store.refresh_from_scan(
            &ScanInputs {
                home: home.path().to_path_buf(),
                ..ScanInputs::default()
            },
            10,
        );
        assert!(summary.scanned >= 4, "{label}: healthy items survive");
        assert!(summary.skipped >= 1, "{label}: malformed skipped count");
        assert!(store.summary().skipped.iter().any(|entry| {
            entry.path.ends_with(
                std::path::Path::new(bad_rel)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .as_ref(),
            )
        }));
    }
}

#[test]
fn randomized_offline_sync_invariants() {
    // Small deterministic LCG so the test is reproducible on every platform.
    fn next(seed: &mut u64) -> u64 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *seed >> 33
    }

    for seed in [1_u64, 7, 19, 41] {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Store::open(dir.path().join("a"), "laptop").unwrap();
        let mut b = Store::open(dir.path().join("b"), "desktop").unwrap();
        let mut rng = seed;
        let ids = ["plan:p1", "goal:g1", "session:s1", "vault:belief:b1"];
        let kinds = [
            ArtifactKind::Plan,
            ArtifactKind::Goal,
            ArtifactKind::Session,
            ArtifactKind::Vault,
        ];
        let mut history: Vec<ProfileManifest> = Vec::new();
        let mut forgotten: Vec<String> = Vec::new();
        let mut clock = 1_u64;

        // Initial shared state.
        a.put_local(kinds[0], ids[0], json!({"n": 0}), clock);
        let initial = a.push_manifest(clock);
        history.push(initial.clone());
        b.apply_manifest(&initial, clock).unwrap();

        for step in 0..48_u64 {
            clock += 1;
            let op = next(&mut rng) % 8;
            let pick = (next(&mut rng) as usize) % ids.len();
            let (id, kind) = (ids[pick], kinds[pick]);
            let (writer, other) = if step % 2 == 0 {
                (&mut a, &mut b)
            } else {
                (&mut b, &mut a)
            };
            match op {
                0..=2 => {
                    let payload = json!({"n": step, "seed": seed});
                    writer.put_local(kind, id, payload, clock);
                }
                3 => {
                    if writer.forget_local(id, clock).is_some()
                        && !forgotten.contains(&id.to_string())
                    {
                        forgotten.push(id.to_string());
                    }
                }
                4..=5 => {
                    let manifest = writer.push_manifest(clock);
                    history.push(manifest.clone());
                    let _ = other.apply_manifest(&manifest, clock).unwrap();
                    // Applying the same manifest again is idempotent.
                    let replay = other.apply_manifest(&manifest, clock).unwrap();
                    assert_eq!(replay.applied, 0);
                    assert_eq!(replay.tombstoned, 0);
                    assert_eq!(replay.conflicts_added, 0);
                }
                6 => {
                    // Random old snapshot: ids absent before the apply must not
                    // reappear if a dominating tombstone suppresses the old
                    // entry. A deliberate local re-creation with a newer version
                    // than the tombstone is allowed.
                    let old = history[(next(&mut rng) as usize) % history.len()].clone();
                    let before: std::collections::BTreeSet<String> = forgotten
                        .iter()
                        .filter(|id| other.artifacts().contains_key(*id))
                        .cloned()
                        .collect();
                    let outcome = other.apply_manifest(&old, clock).unwrap();
                    for id in &forgotten {
                        if !before.contains(id)
                            && other.tombstones().get(id).is_some_and(|t| {
                                old.entries
                                    .get(id)
                                    .is_some_and(|artifact| t.version >= artifact.version)
                            })
                        {
                            assert!(
                                !other.artifacts().contains_key(id),
                                "seed {seed} step {step}: tombstoned {id} was resurrected"
                            );
                        }
                    }
                    let _ = outcome;
                }
                _ => {
                    // Resolve any pending conflicts deterministically.
                    let strategy = match next(&mut rng) % 3 {
                        0 => ResolutionStrategy::Local,
                        1 => ResolutionStrategy::Remote,
                        _ => ResolutionStrategy::KeepBoth,
                    };
                    let _ = writer.resolve_all(strategy, clock).unwrap();
                }
            }
            // Every artifact payload always matches its revision (no torn state).
            for artifact in writer
                .artifacts()
                .values()
                .chain(other.artifacts().values())
            {
                assert!(
                    artifact.revision_matches(),
                    "seed {seed} step {step}: revision drift for {}",
                    artifact.id
                );
            }
            // Every pending conflict keeps both distinct versions.
            for conflict in writer.conflicts().iter().chain(other.conflicts().iter()) {
                if conflict.status == ConflictStatus::Pending {
                    assert_ne!(conflict.local.revision, conflict.remote.revision);
                    assert!(conflict.local.revision_matches());
                    assert!(conflict.remote.revision_matches());
                }
            }
        }
    }
}

fn create_conflict_in_scope(home: &std::path::Path, project: &str) {
    let dir = project_scope(home, project);
    let mut a = Store::open(dir.join("a"), "laptop").unwrap();
    a.put_local(
        ArtifactKind::Plan,
        "plan:demo",
        json!({"steps": ["base"]}),
        1,
    );
    let base = a.push_manifest(2);
    let mut b = Store::open(&dir, "desktop").unwrap();
    b.apply_manifest(&base, 3).unwrap();
    a.put_local(
        ArtifactKind::Plan,
        "plan:demo",
        json!({"steps": ["from-a"]}),
        4,
    );
    b.put_local(
        ArtifactKind::Plan,
        "plan:demo",
        json!({"steps": ["from-b"]}),
        5,
    );
    let manifest = a.push_manifest(6);
    let outcome = b.apply_manifest(&manifest, 7).unwrap();
    assert_eq!(outcome.conflicts_added, 1);
}

#[test]
fn cli_deep_status_conflicts_and_resolve_path_work() {
    let home = tempfile::tempdir().unwrap();
    let project = "11111111-1111-4111-8111-111111111111";
    // One malformed session + one healthy session + a goal.
    fs::create_dir_all(home.path().join("sessions")).unwrap();
    fs::write(
        home.path().join("sessions/good.jsonl"),
        "{\"id\":\"good\",\"version\":1}\n{\"role\":\"user\"}\n",
    )
    .unwrap();
    fs::write(home.path().join("sessions/bad.jsonl"), "{not json\n").unwrap();
    fs::create_dir_all(home.path().join("goals")).unwrap();
    fs::write(
        home.path().join("goals/good.json"),
        r#"{"goal":{"condition":"ship","set_ms":1,"done":false},"plan":{"task":"t","steps":["a"],"created_ms":2}}"#,
    )
    .unwrap();
    create_conflict_in_scope(home.path(), project);

    let (ok, json, stdout, stderr) = run(
        home.path(),
        &["sync", "status", "--deep", "--project", project, "--json"],
    );
    assert!(ok, "status failed: {stderr}\n{stdout}");
    let data = &json["data"];
    assert_eq!(data["scope"], "project");
    assert_eq!(data["scope_id"], project);
    assert_eq!(data["conflicts_pending"], 1);
    assert_eq!(data["malformed_skipped"], 1);
    assert_eq!(data["deep"], true);
    assert!(data["coverage"]["session"].as_u64().unwrap() >= 1);
    assert!(
        data["skipped_files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| {
                file["path"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("bad.jsonl"))
            })
    );

    let (ok, conflicts, stdout, stderr) = run(
        home.path(),
        &["sync", "conflicts", "--project", project, "--json"],
    );
    assert!(ok, "conflicts failed: {stderr}\n{stdout}");
    assert_eq!(conflicts["data"]["pending"], 1);
    assert_eq!(conflicts["data"]["conflicts"][0]["id"], "plan:demo");
    assert_eq!(conflicts["data"]["conflicts"][0]["status"], "pending");

    let (ok, resolved, stdout, stderr) = run(
        home.path(),
        &[
            "sync",
            "resolve",
            "--project",
            project,
            "--id",
            "plan:demo",
            "--strategy",
            "keep-both",
            "--json",
        ],
    );
    assert!(ok, "resolve failed: {stderr}\n{stdout}");
    assert_eq!(resolved["data"]["resolved"], 1);
    assert_eq!(resolved["data"]["conflicts_pending"], 0);
    assert!(resolved["data"]["outcomes"][0]["keep_both_id"].is_string());

    let (ok, status, _, stderr) = run(
        home.path(),
        &["sync", "status", "--project", project, "--json"],
    );
    assert!(ok, "status failed: {stderr}");
    assert_eq!(status["data"]["conflicts_pending"], 0);
    assert!(status["data"]["conflicts_resolved"].as_u64().unwrap() >= 1);

    let (ok, doctor, stdout, stderr) = run(
        home.path(),
        &["sync", "doctor", "--project", project, "--json"],
    );
    assert!(ok, "doctor failed: {stderr}\n{stdout}");
    assert_eq!(doctor["data"]["malformed_skipped"], 1);
}

#[test]
fn coverage_manifest_contains_all_kinds_and_skipped_entries() {
    let mut entries = std::collections::BTreeMap::new();
    for (kind, id) in [
        (ArtifactKind::Vault, "vault:belief:a"),
        (ArtifactKind::Graph, "graph:metadata"),
        (ArtifactKind::Plan, "plan:p"),
        (ArtifactKind::Goal, "goal:g"),
        (ArtifactKind::Session, "session:s"),
        (ArtifactKind::Checkpoint, "checkpoint:s/1"),
    ] {
        entries.insert(
            id.to_string(),
            memnoth::sync::sync_manifest::Artifact::new(id, kind, json!({"id": id}), None, 1, 1),
        );
    }
    let manifest = ProfileManifest::new(
        1,
        "dev",
        1,
        entries,
        Default::default(),
        &[SkippedFile {
            kind: "session".into(),
            path: "bad.jsonl".into(),
            reason: "malformed".into(),
        }],
    );
    manifest.verify().unwrap();
    let value = serde_json::from_slice::<Value>(&manifest.canonical_bytes().unwrap()).unwrap();
    assert_eq!(value["coverage"]["total"], 6);
    assert_eq!(value["coverage"]["vault"], 1);
    assert_eq!(value["coverage"]["graph"], 1);
    assert_eq!(value["coverage"]["plan"], 1);
    assert_eq!(value["coverage"]["goal"], 1);
    assert_eq!(value["coverage"]["session"], 1);
    assert_eq!(value["coverage"]["checkpoint"], 1);
    assert_eq!(value["coverage"]["skipped"][0]["path"], "bad.jsonl");
    assert_eq!(manifest.hash().unwrap(), {
        let reparsed: ProfileManifest =
            serde_json::from_slice(&manifest.canonical_bytes().unwrap()).unwrap();
        reparsed.hash().unwrap()
    });
}
