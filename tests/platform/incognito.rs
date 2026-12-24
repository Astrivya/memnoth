//! F103 receipts: an incognito run leaves no residue on any surface.
//!
//! These exercise the production path, not a mock: the guard fingerprints the
//! real vault, audit, transcript and prompt-history paths under a scratch home,
//! the in-memory session runs, and the same paths are probed again. `run` reads
//! `MEMNOTH_INCOGNITO` through the normal resolver, so CI must leave that
//! variable unset for these three cases.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use memnoth::context::SessionMode;
use memnoth::incognito::{Fingerprint, IncognitoArgs, IncognitoGuard, IncognitoPaths};
use sha2::{Digest, Sha256};

fn home(dir: &Path) -> PathBuf {
    dir.join("home")
}

fn args_at(dir: &Path, name: &str, prompts: &[&str]) -> IncognitoArgs {
    IncognitoArgs {
        name: Some(name.to_string()),
        words: prompts.iter().map(|word| word.to_string()).collect(),
        strict: false,
        tools: Vec::new(),
        home: Some(home(dir)),
        vault: None,
        namespace: "default".to_string(),
    }
}

/// Every file under `root`, so a create-then-delete or an unrelated sidecar
/// still fails the receipt. The root itself may not exist yet.
fn list_files(root: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    if !root.exists() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read state directory") {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.insert(path);
            }
        }
    }
    out
}

fn sha256(path: &Path) -> String {
    hex::encode(Sha256::digest(std::fs::read(path).expect("read surface")))
}

#[test]
fn run_leaves_no_residue_on_any_surface() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = home(dir.path());
    let args = args_at(
        dir.path(),
        "whisper",
        &["remember the code", "second prompt"],
    );
    let before = list_files(&home);

    let receipt = memnoth::incognito::run(&args).expect("incognito run succeeds");
    assert_eq!(receipt["schema"], "mn-incognito/1");
    assert_eq!(receipt["ok"], true);
    assert_eq!(receipt["residue"], "none");
    assert_eq!(receipt["persisted"], false);
    assert_eq!(receipt["prompts"], 2);

    let surfaces = receipt["surfaces"].as_object().expect("surfaces object");
    assert_eq!(surfaces.len(), 4, "exactly the four controlled surfaces");
    for key in ["vault", "audit", "transcript", "prompt_history"] {
        assert_eq!(surfaces[key]["residue"], "none", "{key} residue");
        assert_eq!(
            surfaces[key]["before"], surfaces[key]["after"],
            "{key} fingerprint changed"
        );
    }

    assert_eq!(
        list_files(&home),
        before,
        "no file may appear in the state home"
    );
    let paths = IncognitoPaths::resolve(Some(home), None, "default").expect("paths");
    assert!(!paths.vault.exists(), "no vault may be created");
    assert!(!paths.audit_path().exists(), "no audit line may be created");
    assert!(
        !paths.transcript_path("whisper").expect("name").exists(),
        "no transcript may be created"
    );
    assert!(
        !paths.prompt_history_path().exists(),
        "no prompt history may be created"
    );
}

#[test]
fn preexisting_vault_keeps_its_hash_and_every_other_surface_is_unchanged() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = home(dir.path());
    let paths = IncognitoPaths::resolve(Some(home.clone()), None, "default").expect("paths");

    std::fs::create_dir_all(paths.home.join("audit")).expect("audit dir");
    std::fs::create_dir_all(paths.sessions_dir()).expect("sessions dir");
    std::fs::write(&paths.vault, b"sqlite fixture bytes that must not change").expect("vault");
    std::fs::write(paths.audit_path(), "{\"seq\":1}\n").expect("audit");
    std::fs::write(paths.prompt_history_path(), "{\"counts\":{}}\n").expect("history");
    let other = paths.transcript_path("main").expect("other name");
    std::fs::write(&other, "header\nmessage\n").expect("existing transcript");

    let vault_before = sha256(&paths.vault);
    let audit_before = sha256(&paths.audit_path());
    let history_before = sha256(&paths.prompt_history_path());
    let other_before = sha256(&other);

    let receipt = memnoth::incognito::run(&args_at(dir.path(), "private", &["one prompt"]))
        .expect("incognito run succeeds");
    assert_eq!(receipt["residue"], "none");
    let surfaces = receipt["surfaces"].as_object().expect("surfaces object");
    assert_eq!(
        surfaces["vault"]["before"]["sha256"], surfaces["vault"]["after"]["sha256"],
        "the vault fingerprint is the same before and after"
    );
    assert_eq!(surfaces["vault"]["after"]["sha256"], vault_before);

    assert_eq!(sha256(&paths.vault), vault_before, "vault bytes unchanged");
    assert_eq!(
        sha256(&paths.audit_path()),
        audit_before,
        "audit bytes unchanged"
    );
    assert_eq!(
        sha256(&paths.prompt_history_path()),
        history_before,
        "prompt history unchanged"
    );
    assert_eq!(
        sha256(&other),
        other_before,
        "another session's transcript unchanged"
    );

    let fresh = paths.transcript_path("private").expect("incognito name");
    assert!(
        !fresh.exists(),
        "the incognito name still has no transcript"
    );
    let absent = Fingerprint::capture(&fresh).expect("capture absent surface");
    assert!(!absent.exists);
    assert!(absent.sha256.is_empty());
}

#[test]
fn guard_refuses_write_tools_before_any_turn_runs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = home(dir.path());
    let paths = IncognitoPaths::resolve(Some(home.clone()), None, "default").expect("paths");
    let guard = IncognitoGuard::new("quiet", SessionMode::Incognito, &paths).expect("guard");

    for tool in [
        "vault.remember",
        "vault.forget",
        "kg.index",
        "config.set",
        "fs.write",
        "mcp__memnoth__vault.remember",
    ] {
        let error = guard
            .authorize_tool(tool)
            .expect_err("write tool must be refused");
        assert!(
            error.to_string().contains("refuses write tool"),
            "{tool}: {error}"
        );
        assert!(
            !IncognitoGuard::allows_tool(tool),
            "{tool} must not be allowed"
        );
    }
    for tool in ["vault.recall", "vault.asof", "kg.search", "doctor"] {
        guard
            .authorize_tool(tool)
            .expect("read tool must be allowed");
        assert!(IncognitoGuard::allows_tool(tool), "{tool} must be allowed");
    }

    let checks = guard.probe().expect("probe");
    assert_eq!(checks.len(), 4);
    assert_eq!(
        checks
            .iter()
            .map(|check| check.surface.as_str())
            .collect::<Vec<_>>(),
        ["vault", "audit", "transcript", "prompt_history"]
    );
    assert!(checks.iter().all(|check| check.residue() == "none"));

    // The same gate is on the run path: a declared write tool aborts before a
    // turn is recorded, and the refused run writes nothing.
    let mut args = args_at(dir.path(), "quiet", &["a prompt"]);
    args.tools = vec!["vault.remember".to_string()];
    let error = memnoth::incognito::run(&args).expect_err("run refuses the write tool");
    assert!(error.to_string().contains("refuses write tool"), "{error}");
    assert_eq!(
        list_files(&home),
        BTreeSet::new(),
        "a refused run writes nothing"
    );
}
