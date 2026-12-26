//! `vault affected` lists work done while an old belief stood, and nothing
//! done before it, after it, or about something else.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};

const T0: i64 = 1_700_000_000_000;
const DAY: i64 = 86_400_000;

fn mn(args: &[&str], home: &Path, root: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_memnoth"))
        .args(args)
        .current_dir(root)
        .env("MEMNOTH_HOME", home)
        .env_remove("MEMNOTH_VAULT")
        .output()
        .expect("run memnoth")
}

fn git(root: &Path, at_ms: i64, args: &[&str]) {
    let date = format!("@{} +0000", at_ms / 1000);
    let out = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn commit(root: &Path, at_ms: i64, file: &str, text: &str, message: &str) {
    std::fs::write(root.join(file), text).unwrap();
    git(root, at_ms, &["add", file]);
    git(root, at_ms, &["commit", "-q", "-m", message]);
}

/// A vault where `auth` said 15 minutes for days 0 to 10, then 30 minutes.
fn corrected_vault(home: &Path, root: &Path) {
    assert!(mn(&["vault", "init"], home, root).status.success());
    let conn = rusqlite::Connection::open(home.join("vault.db")).unwrap();
    let insert = "INSERT INTO entities (kind, name, canonical_name, summary, valid_from, valid_to, metadata, created_at, generation)
         VALUES ('decision', 'auth', 'auth', ?1, ?2, ?3, ?4, ?2, ?5)";
    conn.execute(
        insert,
        rusqlite::params![
            "expires after 15 minutes",
            T0,
            T0 + 10 * DAY,
            r#"{"superseded_by":2}"#,
            0
        ],
    )
    .unwrap();
    conn.execute(
        insert,
        rusqlite::params![
            "expires after 30 minutes",
            T0 + 10 * DAY,
            None::<i64>,
            r#"{"supersedes":1}"#,
            1
        ],
    )
    .unwrap();
}

fn affected(home: &Path, root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["--json", "vault", "affected", "auth"];
    args.extend(extra);
    let out = mn(&args, home, root);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let envelope: Value = serde_json::from_slice(&out.stdout).expect("JSON envelope");
    envelope["data"].clone()
}

#[test]
fn only_mentions_inside_the_old_window_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let (home, root) = (dir.path().join("home"), dir.path().join("work"));
    std::fs::create_dir_all(&root).unwrap();
    corrected_vault(&home, &root);

    git(&root, T0, &["init", "-q"]);
    commit(&root, T0 - DAY, "auth.rs", "a", "auth before");
    commit(&root, T0 + DAY, "auth.rs", "b", "tune expiry");
    commit(&root, T0 + 2 * DAY, "web.rs", "check(auth);", "wire login");
    commit(
        &root,
        T0 + 3 * DAY,
        "authors.md",
        "author",
        "credit authors",
    );
    commit(
        &root,
        T0 + 4 * DAY,
        "conf.rs",
        "SESSION_TTL = 15",
        "add config",
    );
    commit(&root, T0 + 11 * DAY, "auth.rs", "c", "auth after");

    let sessions = home.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    for (name, at, text) in [
        ("inside", T0 + DAY, "how does auth work"),
        ("late", T0 + 12 * DAY, "how does auth work"),
        ("other", T0 + DAY, "who is the author"),
    ] {
        let header = json!({ "version": 7, "id": name, "model": "m", "created_ms": at });
        let row = json!({ "role": "user", "content": text, "at_ms": at });
        std::fs::write(
            sessions.join(format!("{name}.jsonl")),
            format!("{header}\n{row}\n"),
        )
        .unwrap();
    }

    let data = affected(&home, &root, &[]);
    assert_eq!(data["current"], "expires after 30 minutes");
    let versions = data["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 1, "{data}");
    let found: Vec<(&str, &Value)> = versions[0]["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["subject"].as_str().unwrap(), &row["mentioned_in"]))
        .collect();
    assert_eq!(
        found,
        [
            ("wire login", &json!(["code"])),
            ("tune expiry", &json!(["path"]))
        ]
    );
    assert_eq!(
        versions[0]["chats"],
        json!([{ "session": "inside", "mentions": 1 }])
    );

    // A constant the belief's name does not appear in needs its own term.
    let data = affected(&home, &root, &["--term", "session-ttl"]);
    let commits = data["versions"][0]["commits"].as_array().unwrap();
    assert_eq!(commits[0]["subject"], "add config");
    assert_eq!(commits.len(), 3);
}

#[test]
fn outside_a_repository_commits_are_unavailable_not_empty() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    corrected_vault(&home, dir.path());
    let data = affected(&home, dir.path(), &[]);
    assert!(data["versions"][0]["commits"].is_null(), "{data}");
    assert!(data["git_note"].is_string());

    let missing = mn(&["vault", "affected", "nobody"], &home, dir.path());
    assert!(!missing.status.success());
}
