//! Regression tests for the clean commit policy.
//!
//! Two things must stay true together: a commit message never carries AI
//! attribution, and the person's Git identity and legitimate trailers are
//! untouched. These tests install the real hooks into a temporary repository
//! and let real `git commit` run them, because a sanitizer that is only called
//! in a unit test proves nothing about the boundary that matters.

// Every test here runs a real POSIX shell hook, so the whole target is
// Unix-only; on Windows there is nothing to compile rather than a set of
// helpers with no callers.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn mn_binary() -> &'static str {
    env!("CARGO_BIN_EXE_mn")
}

/// A temporary machine: a home for Memnoth state, a repo, and a `mn` shim on
/// PATH so the installed Git hook can call the real binary.
struct Sandbox {
    dir: tempfile::TempDir,
    home: PathBuf,
    path_env: String,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).expect("home");

        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&bin_dir).expect("bin dir");
        let shim = bin_dir.join("mn");
        std::fs::write(&shim, format!("#!/bin/sh\nexec '{}' \"$@\"\n", mn_binary()))
            .expect("write mn shim");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&shim)
                .expect("shim metadata")
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&shim, perms).expect("chmod shim");
        }

        let path_env = format!(
            "{}:{}",
            bin_dir.display(),
            std::env::var("PATH").unwrap_or_default()
        );

        Self {
            dir,
            home,
            path_env,
        }
    }

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }
}

fn git(dir: &Path, args: &[&str]) -> Output {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&git(dir, args).stdout)
        .trim()
        .to_string()
}

fn init_repo(repo: &Path) {
    std::fs::create_dir_all(repo).expect("repo dir");
    git(repo, &["init", "-q"]);
    git(repo, &["config", "user.email", "ada@example.com"]);
    git(repo, &["config", "user.name", "Ada Human"]);
    git(repo, &["config", "commit.gpgsign", "false"]);
    git(repo, &["config", "tag.gpgsign", "false"]);
}

fn mn(sandbox: &Sandbox, repo: &Path, args: &[&str]) -> Output {
    Command::new(mn_binary())
        .args(args)
        .arg("--root")
        .arg(repo)
        .arg("--trust-folder")
        .env("MEMNOTH_HOME", &sandbox.home)
        .env_remove("MEMNOTH_VAULT")
        .output()
        .expect("run mn")
}

fn install_hooks(sandbox: &Sandbox, repo: &Path) -> Output {
    mn(sandbox, repo, &["automation", "hooks", "install"])
}

fn commit_with_message(sandbox: &Sandbox, repo: &Path, message: &str) -> Output {
    let message_path = sandbox.dir.path().join("COMMIT_MSG");
    std::fs::write(&message_path, message).expect("commit message file");
    Command::new("git")
        .current_dir(repo)
        .args(["commit", "-q", "-F"])
        .arg(&message_path)
        .env("PATH", &sandbox.path_env)
        .env("MEMNOTH_HOME", &sandbox.home)
        .output()
        .expect("git commit")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read file")
}

#[cfg(unix)]
#[test]
fn install_is_idempotent_and_writes_an_executable_commit_msg_hook() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);

    let first = install_hooks(&sandbox, &repo);
    assert!(
        first.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&first.stderr)
    );

    let hook = repo.join(".git").join("hooks").join("commit-msg");
    assert!(hook.exists(), "commit-msg hook was not written");
    let content = read(&hook);
    assert!(content.contains("memnoth commit-msg hook"));
    assert!(content.contains("mn commit-msg --file"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&hook)
            .expect("hook metadata")
            .permissions()
            .mode();
        assert!(mode & 0o111 != 0, "commit-msg hook is not executable");
    }

    let second = install_hooks(&sandbox, &repo);
    assert!(
        second.status.success(),
        "second install failed: {}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(read(&hook), content, "idempotent install rewrote the hook");
}

#[cfg(unix)]
#[test]
fn install_follows_core_hooks_path() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);
    git(&repo, &["config", "core.hooksPath", ".githooks"]);

    let installed = install_hooks(&sandbox, &repo);
    assert!(
        installed.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&installed.stderr)
    );

    assert!(
        repo.join(".githooks").join("commit-msg").exists(),
        "hooks were not written to core.hooksPath"
    );
    assert!(
        !repo.join(".git").join("hooks").join("commit-msg").exists(),
        "hooks were written to .git/hooks despite core.hooksPath"
    );
}

#[cfg(unix)]
#[test]
fn an_existing_commit_msg_hook_is_preserved_and_chained() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);

    let hooks = repo.join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).expect("hooks dir");
    let existing = hooks.join("commit-msg");
    std::fs::write(&existing, "#!/bin/sh\necho user-hook\n").expect("existing hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&existing)
            .expect("metadata")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&existing, perms).expect("chmod existing hook");
    }

    let installed = install_hooks(&sandbox, &repo);
    assert!(
        installed.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&installed.stderr)
    );

    let preserved = hooks.join("commit-msg.local");
    assert!(preserved.exists(), "the person's hook was not preserved");
    assert!(read(&preserved).contains("user-hook"));
    assert!(read(&existing).contains("commit-msg.local"));
}

#[cfg(unix)]
#[test]
fn a_second_foreign_hook_conflict_installs_nothing_and_destroys_nothing() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);

    let hooks = repo.join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).expect("hooks dir");
    let existing = hooks.join("commit-msg");
    let preserved = hooks.join("commit-msg.local");
    std::fs::write(&existing, "#!/bin/sh\necho first\n").expect("existing hook");
    std::fs::write(&preserved, "#!/bin/sh\necho preserved\n").expect("preserved hook");

    let installed = install_hooks(&sandbox, &repo);
    assert!(installed.status.success());
    assert_eq!(read(&existing), "#!/bin/sh\necho first\n");
    assert_eq!(read(&preserved), "#!/bin/sh\necho preserved\n");
}

#[cfg(unix)]
#[test]
fn agent_commit_is_cleaned_and_identity_is_preserved() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);
    assert!(install_hooks(&sandbox, &repo).status.success());

    std::fs::write(repo.join("tracked.txt"), "content\n").expect("tracked file");
    git(&repo, &["add", "tracked.txt"]);

    let message = "feat(policy): add the clean commit sanitizer\n\n\
                   The footer was appended by a tool, not a person.\n\n\
                   Co-Authored-By: Claude <noreply@anthropic.com>\n\
                   🤖 Generated with [Codebuff](https://example.invalid)\n";
    let committed = commit_with_message(&sandbox, &repo, message);
    assert!(
        committed.status.success(),
        "commit failed: {}",
        String::from_utf8_lossy(&committed.stderr)
    );

    let body = git_stdout(&repo, &["log", "-1", "--format=%B"]);
    let lower = body.to_ascii_lowercase();
    assert!(
        !lower.contains("co-authored-by"),
        "trailer survived: {body}"
    );
    assert!(
        !body.contains("Generated with"),
        "signature survived: {body}"
    );
    assert!(
        !body.contains('\u{1F916}'),
        "emoji signature survived: {body}"
    );
    assert!(body.contains("feat(policy): add the clean commit sanitizer"));
    assert!(body.contains("The footer was appended by a tool, not a person."));

    assert_eq!(
        git_stdout(&repo, &["log", "-1", "--format=%an|%ae|%cn|%ce"]),
        "Ada Human|ada@example.com|Ada Human|ada@example.com",
        "author or committer identity changed"
    );
}

#[cfg(unix)]
#[test]
fn human_coauthor_and_dco_signoff_survive() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);
    assert!(install_hooks(&sandbox, &repo).status.success());

    std::fs::write(repo.join("tracked.txt"), "content\n").expect("tracked file");
    git(&repo, &["add", "tracked.txt"]);

    let message = "feat(kg): resolve cross-file references\n\n\
                   Co-authored-by: Grace Hopper <grace@example.com>\n\
                   Signed-off-by: Ada Human <ada@example.com>\n\
                   Reviewed-by: Alan Turing <alan@example.com>\n\
                   Fixes: #42\n";
    let committed = commit_with_message(&sandbox, &repo, message);
    assert!(committed.status.success());

    let body = git_stdout(&repo, &["log", "-1", "--format=%B"]);
    assert!(body.contains("Co-authored-by: Grace Hopper <grace@example.com>"));
    assert!(body.contains("Signed-off-by: Ada Human <ada@example.com>"));
    assert!(body.contains("Reviewed-by: Alan Turing <alan@example.com>"));
    assert!(body.contains("Fixes: #42"));
}

#[cfg(unix)]
#[test]
fn a_non_conventional_subject_is_advisory_not_a_refusal() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);
    assert!(install_hooks(&sandbox, &repo).status.success());

    std::fs::write(repo.join("tracked.txt"), "content\n").expect("tracked file");
    git(&repo, &["add", "tracked.txt"]);

    let committed = commit_with_message(&sandbox, &repo, "update the thing\n\nWhy it changed.\n");
    assert!(
        committed.status.success(),
        "advisory became a refusal: {}",
        String::from_utf8_lossy(&committed.stderr)
    );
    assert_eq!(
        git_stdout(&repo, &["log", "-1", "--format=%s"]),
        "update the thing"
    );
}

#[cfg(unix)]
#[test]
fn strict_mode_refuses_and_leaves_the_message_untouched() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);

    let message_path = repo.join("msg.txt");
    let message = "feat: something\n\n🤖 Generated with Codebuff\n";
    std::fs::write(&message_path, message).expect("message file");

    let refused = mn(
        &sandbox,
        &repo,
        &[
            "commit-msg",
            "--file",
            message_path.to_str().expect("utf-8 path"),
            "--strict",
        ],
    );
    assert!(
        !refused.status.success(),
        "strict mode accepted attribution"
    );
    assert_eq!(read(&message_path), message);
}

#[cfg(unix)]
#[test]
fn an_existing_pre_commit_hook_is_preserved_and_chained() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);

    let hooks = repo.join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).expect("hooks dir");
    let original = "#!/bin/sh\necho mine\nexit 1\n";
    std::fs::write(hooks.join("pre-commit"), original).expect("pre-commit");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            hooks.join("pre-commit"),
            std::fs::Permissions::from_mode(0o755),
        )
        .expect("chmod");
    }

    let installed = install_hooks(&sandbox, &repo);
    assert!(installed.status.success());
    let output = String::from_utf8_lossy(&installed.stdout);
    assert!(
        output.contains("pre-commit.local") || output.contains("chained"),
        "{output}"
    );

    let preserved = hooks.join("pre-commit.local");
    assert!(preserved.exists(), "pre-commit.local was not written");
    assert!(read(&preserved).contains("echo mine"));

    // The project's own hook still stops commits.
    std::fs::write(repo.join("a.txt"), "x").expect("write file");
    git(&repo, &["add", "a.txt"]);
    let outcome = commit_with_message(&sandbox, &repo, "feat: should stop");
    assert!(
        !outcome.status.success(),
        "the preserved pre-commit hook no longer blocks the commit"
    );

    // Installing again keeps the original preserved hook.
    assert!(install_hooks(&sandbox, &repo).status.success());
    assert!(read(&preserved).contains("echo mine"));
}

#[cfg(unix)]
#[test]
fn rewriting_preserves_the_message_file_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);

    let message_path = repo.join("msg.txt");
    std::fs::write(
        &message_path,
        "feat: x\n\nCo-Authored-By: Codex <codex@openai.com>\n",
    )
    .expect("message file");
    std::fs::set_permissions(&message_path, std::fs::Permissions::from_mode(0o600))
        .expect("chmod 600");

    let cleaned = mn(
        &sandbox,
        &repo,
        &[
            "commit-msg",
            "--file",
            message_path.to_str().expect("utf-8 path"),
        ],
    );
    assert!(cleaned.status.success());

    let mode = std::fs::metadata(&message_path)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "rewrite changed the file permissions");
}

#[cfg(unix)]
#[test]
fn a_linked_worktree_installs_into_the_shared_hooks_directory() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    init_repo(&repo);
    std::fs::write(repo.join("base.txt"), "base\n").expect("base file");
    git(&repo, &["add", "base.txt"]);
    git(&repo, &["commit", "-q", "-m", "chore: base"]);

    let worktree = sandbox.dir.path().join("wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            worktree.to_str().expect("utf-8 path"),
        ],
    );

    let installed = install_hooks(&sandbox, &worktree);
    assert!(
        installed.status.success(),
        "install from a worktree failed: {}",
        String::from_utf8_lossy(&installed.stderr)
    );
    assert!(
        repo.join(".git").join("hooks").join("commit-msg").exists(),
        "hooks did not land in the shared hooks directory"
    );

    std::fs::write(worktree.join("feature.txt"), "feature\n").expect("feature file");
    git(&worktree, &["add", "feature.txt"]);
    let committed = commit_with_message(
        &sandbox,
        &worktree,
        "feat: add feature\n\nCo-Authored-By: Codex <codex@openai.com>\n",
    );
    assert!(
        committed.status.success(),
        "worktree commit failed: {}",
        String::from_utf8_lossy(&committed.stderr)
    );
    let body = git_stdout(&worktree, &["log", "-1", "--format=%B"]);
    assert!(
        !body.to_ascii_lowercase().contains("co-authored-by"),
        "{body}"
    );
}
