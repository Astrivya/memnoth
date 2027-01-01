//! Export/import must round-trip *time*, not just text. A correction is two
//! beliefs with different windows, a reason and an author; a document that
//! replays both as open, anonymous facts answers the same thing at every
//! `asof` and loses the reason the vault changed its mind.

use std::process::Command;

use serde_json::{Value, json};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_memnoth")
}

fn run(args: &[&str], home: &std::path::Path) -> std::process::Output {
    Command::new(binary())
        .args(args)
        .env("MEMNOTH_HOME", home)
        .env_remove("MEMNOTH_VAULT")
        .output()
        .expect("run memnoth")
}

fn answer(args: &[&str], home: &std::path::Path) -> Value {
    let out = run(args, home);
    assert!(
        out.status.success(),
        "command failed: {}\n{}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("JSON envelope")
}

fn fact_texts(report: &Value) -> Vec<String> {
    report["data"]["facts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["content"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn remember_correct_export_import_preserves_windows_reason_and_author() {
    const T0: i64 = 1_700_000_000_000;
    const T1: i64 = T0 + 86_400_000;
    const MID0: i64 = T0 + 1_000;
    const MID1: i64 = T1 + 1_000;

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let dest = dir.path().join("dest");
    assert!(run(&["vault", "init"], &source).status.success());
    assert!(run(&["vault", "init"], &dest).status.success());

    // Two generations of one belief, each carrying who recorded it, plus the
    // journal reason that closed the first — the exact record `vault correct`
    // writes, made explicit so the fixture is deterministic.
    let conn = rusqlite::Connection::open(source.join("vault.db")).unwrap();
    conn.execute(
        "INSERT INTO entities (kind, name, summary, confidence, valid_from, valid_to, metadata, created_at, generation)
         VALUES ('concept', 'svc', 'port 8080', 0.9, ?1, ?2, ?3, ?1, 0)",
        rusqlite::params![T0, T1, r#"{"superseded_by":2}"#],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO entities (kind, name, summary, confidence, valid_from, valid_to, metadata, created_at, generation)
         VALUES ('concept', 'svc', 'port 9090', 0.95, ?1, NULL, ?2, ?1, 1)",
        rusqlite::params![T1, r#"{"supersedes":1}"#],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO entity_versions (entity_id, snapshot, valid_from, valid_to, change_reason)
         VALUES (1, ?1, ?2, ?3, 'port changed')",
        rusqlite::params![r#"{"name":"svc","summary":"port 8080"}"#, T0, T1],
    )
    .unwrap();
    for (entity, content, from, to, author) in [
        (1, "listens on 8080", T0, Some(T1), "asha"),
        (2, "listens on 9090", T1, None, "ravi"),
    ] {
        conn.execute(
            "INSERT INTO observations (entity_id, content, kind, confidence, valid_from, valid_to, recorded_at, provenance)
             VALUES (?1, ?2, 'fact', 0.9, ?3, ?4, ?3, ?5)",
            rusqlite::params![entity, content, from, to, format!(r#"{{"user":"{author}"}}"#)],
        )
        .unwrap();
    }
    drop(conn);

    let file = dir.path().join("export.json");
    let file_arg = file.to_string_lossy().to_string();
    assert!(
        run(
            &[
                "vault",
                "export",
                "--format",
                "json",
                "--include-history",
                "--output",
                &file_arg,
            ],
            &source,
        )
        .status
        .success()
    );
    let document: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(document["entities"].as_array().unwrap().len(), 2);
    assert_eq!(
        document["entities"][0]["change_reason"],
        json!("port changed")
    );
    assert_eq!(
        document["entities"][0]["observations"][0]["recorded_at"],
        json!(T0)
    );

    assert!(
        run(
            &["vault", "import", "--format", "json", "--input", &file_arg],
            &dest,
        )
        .status
        .success()
    );

    let before = answer(
        &[
            "--json",
            "vault",
            "asof",
            "--name",
            "svc",
            "--at",
            &MID0.to_string(),
        ],
        &dest,
    );
    assert_eq!(
        fact_texts(&before),
        vec!["listens on 8080"],
        "before: {before}"
    );
    let after = answer(
        &[
            "--json",
            "vault",
            "asof",
            "--name",
            "svc",
            "--at",
            &MID1.to_string(),
        ],
        &dest,
    );
    assert_eq!(
        fact_texts(&after),
        vec!["listens on 9090"],
        "after: {after}"
    );

    let history = answer(&["--json", "vault", "history", "svc"], &dest);
    let versions = history["data"]["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 2, "both generations survive: {history}");
    let reasons: Vec<&str> = versions
        .iter()
        .filter_map(|v| v["change_reason"].as_str())
        .collect();
    assert_eq!(reasons, vec!["port changed"], "reason survived: {history}");
    let authors: Vec<&str> = versions
        .iter()
        .flat_map(|v| v["chain"].as_array().unwrap().iter())
        .filter_map(|f| f["author"].as_str())
        .collect();
    assert_eq!(
        authors,
        vec!["asha", "ravi"],
        "each fact kept its original author: {history}"
    );
}

/// Lineage links name rows by id, and ids are local to a vault. Imported into
/// a vault that already holds a belief, the exported links pointed at the
/// wrong rows: a revision claimed to supersede itself, its predecessor named a
/// row that did not exist, and `vault invariants` failed on the import alone.
#[test]
fn import_translates_lineage_links_into_the_destination_vaults_ids() {
    const T0: i64 = 1_700_000_000_000;
    const T1: i64 = T0 + 86_400_000;

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let dest = dir.path().join("dest");
    assert!(run(&["vault", "init"], &source).status.success());
    // The destination already holds a belief, so the imported rows cannot
    // land on the ids they had in the source vault.
    assert!(
        run(
            &["vault", "remember", "billing", "--", "invoices monthly"],
            &dest,
        )
        .status
        .success()
    );

    let conn = rusqlite::Connection::open(source.join("vault.db")).unwrap();
    conn.execute(
        "INSERT INTO entities (kind, name, summary, confidence, valid_from, valid_to, metadata, created_at, generation)
         VALUES ('concept', 'payments', 'uses Stripe', 0.9, ?1, ?2, ?3, ?1, 0)",
        rusqlite::params![T0, T1, r#"{"superseded_by":2}"#],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO entities (kind, name, summary, confidence, valid_from, valid_to, metadata, created_at, generation)
         VALUES ('concept', 'payments', 'uses Adyen', 0.95, ?1, NULL, ?2, ?1, 1)",
        rusqlite::params![T1, r#"{"supersedes":1}"#],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO entity_versions (entity_id, snapshot, valid_from, valid_to, change_reason)
         VALUES (1, ?1, ?2, ?3, 'moved to Adyen')",
        rusqlite::params![r#"{"name":"payments","summary":"uses Stripe"}"#, T0, T1],
    )
    .unwrap();
    for (entity, content, from, to) in [
        (1, "charges through Stripe", T0, Some(T1)),
        (2, "charges through Adyen", T1, None),
    ] {
        conn.execute(
            "INSERT INTO observations (entity_id, content, kind, confidence, valid_from, valid_to, recorded_at, provenance)
             VALUES (?1, ?2, 'fact', 0.9, ?3, ?4, ?3, '{\"user\":\"asha\"}')",
            rusqlite::params![entity, content, from, to],
        )
        .unwrap();
    }
    drop(conn);

    let file = dir.path().join("export.json");
    let file_arg = file.to_string_lossy().to_string();
    assert!(
        run(
            &[
                "vault",
                "export",
                "--format",
                "json",
                "--include-history",
                "--output",
                &file_arg,
            ],
            &source,
        )
        .status
        .success()
    );
    assert!(
        run(
            &["vault", "import", "--format", "json", "--input", &file_arg],
            &dest,
        )
        .status
        .success()
    );

    let conn = rusqlite::Connection::open(dest.join("vault.db")).unwrap();
    let rows: Vec<(i64, Option<i64>, Value)> = conn
        .prepare("SELECT id, valid_to, metadata FROM entities WHERE name = 'payments' ORDER BY valid_from")
        .unwrap()
        .query_map([], |row| {
            let metadata: String = row.get(2)?;
            Ok((
                row.get(0)?,
                row.get(1)?,
                serde_json::from_str(&metadata).unwrap_or(Value::Null),
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let (old_id, old_to, old_meta) = &rows[0];
    let (new_id, new_to, new_meta) = &rows[1];
    assert_eq!((*old_to, *new_to), (Some(T1), None), "{rows:?}");
    assert_eq!(old_meta["superseded_by"], json!(new_id), "{rows:?}");
    assert_eq!(new_meta["supersedes"], json!(old_id), "{rows:?}");
    drop(conn);

    // The gate exits non-zero on a violation; its report says which.
    let gate = run(&["--json", "vault", "invariants"], &dest);
    assert!(
        gate.status.success(),
        "the import alone must keep every memory invariant: {}",
        String::from_utf8_lossy(&gate.stdout)
    );
}

#[test]
fn importing_a_forgotten_entry_twice_creates_nothing_the_second_time() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let dest = dir.path().join("dest");
    assert!(run(&["vault", "init"], &source).status.success());
    assert!(run(&["vault", "init"], &dest).status.success());

    assert!(
        run(&["vault", "remember", "Old API", "--", "legacydb"], &source)
            .status
            .success()
    );
    assert!(
        run(
            &["vault", "forget", "Old API", "--reason", "gone", "--apply"],
            &source
        )
        .status
        .success()
    );

    for format in ["json", "markdown"] {
        let file = dir.path().join(format!("backup.{format}"));
        let file_arg = file.to_string_lossy().to_string();
        assert!(
            run(
                &[
                    "vault",
                    "export",
                    "--format",
                    format,
                    "--include-history",
                    "--output",
                    &file_arg,
                ],
                &source,
            )
            .status
            .success()
        );
        let fresh = dir.path().join(format!("dest-{format}"));
        assert!(run(&["vault", "init"], &fresh).status.success());
        let first = answer(
            &[
                "--json", "vault", "import", "--format", format, "--input", &file_arg,
            ],
            &fresh,
        );
        assert_eq!(first["data"]["created"], 1, "{first}");
        let second = answer(
            &[
                "--json", "vault", "import", "--format", format, "--input", &file_arg,
            ],
            &fresh,
        );
        assert_eq!(second["data"]["created"], 0, "{second}");
        assert_eq!(second["data"]["skipped"], 1, "{second}");
        let history = answer(&["--json", "vault", "history", "Old API"], &fresh);
        assert_eq!(
            history["data"]["versions"].as_array().unwrap().len(),
            1,
            "{history}"
        );
    }
}

#[test]
fn vault_gc_closes_stale_observations_without_sql_errors() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    assert!(run(&["vault", "init"], &vault).status.success());
    let conn = rusqlite::Connection::open(vault.join("vault.db")).unwrap();
    conn.execute(
        "INSERT INTO entities (kind, name, summary, confidence, valid_from, valid_to, metadata, created_at, generation)
         VALUES ('concept', 'Cache', 'ttl', 0.9, 1, NULL, '{}', 1, 0)",
        [],
    )
    .unwrap();
    for (content, at) in [("old fact", 1000i64), ("new fact", 2000i64)] {
        conn.execute(
            "INSERT INTO observations (entity_id, content, kind, confidence, valid_from, valid_to, recorded_at, provenance)
             VALUES (1, ?1, 'fact', 0.9, ?2, NULL, ?2, '{}')",
            rusqlite::params![content, at],
        )
        .unwrap();
    }
    drop(conn);

    let dry = answer(&["--json", "vault", "gc", "--keep", "1"], &vault);
    assert_eq!(dry["data"]["would_close"], 1, "{dry}");
    let applied = answer(&["--json", "vault", "gc", "--keep", "1", "--apply"], &vault);
    assert_eq!(applied["data"]["closed"], 1, "{applied}");
    let conn = rusqlite::Connection::open(vault.join("vault.db")).unwrap();
    let open: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM observations WHERE valid_to IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(open, 1);
}
