//! CLI contract for the two issue-77 verbs:
//! `mn agents run` and `mn delegate` fail with a provider hint (exit 3) before
//! recording a task or spawning a child when no model is configured.

use std::process::{Command, Output};

fn run(args: &[&str]) -> (Output, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("home");
    let out = Command::new(env!("CARGO_BIN_EXE_memnoth"))
        .arg("--trust-folder")
        .args(args)
        .current_dir(home.path())
        .env("MEMNOTH_HOME", home.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env_remove("MEMNOTH_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("KILO_API_KEY")
        .env_remove("KILOCODE_API_KEY")
        .env_remove("MEMNOTH_PROVIDER")
        .env_remove("MEMNOTH_MODEL")
        .env_remove("MEMNOTH_PROVIDER_BASE_URL")
        .output()
        .expect("run mn");
    (out, home)
}

#[test]
fn agents_run_fails_closed_and_records_nothing() {
    let (out, home) = run(&["agents", "run", "write hello.txt"]);
    assert_eq!(
        out.status.code(),
        Some(3),
        "agents run without a model must exit auth: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no model configured"), "{stderr}");

    let coord = home.path().join("coord.db");
    assert!(
        !coord.exists(),
        "a refused agents run must not create a coord database at {}",
        coord.display()
    );
    assert!(
        !home.path().join("agents").exists(),
        "a preflight failure must not start a worker"
    );
}

#[test]
fn delegate_without_a_provider_exits_auth_before_spawning() {
    let (out, home) = run(&["delegate", "explore", "map the entry points"]);
    assert_eq!(
        out.status.code(),
        Some(3),
        "delegate without a model must exit auth: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no model configured"), "{stderr}");
    assert!(
        stderr.contains("mn connect add") || stderr.contains("mn doctor"),
        "{stderr}"
    );
    assert!(
        !home.path().join("agents").exists(),
        "a preflight failure must not spawn or log a child"
    );
}
