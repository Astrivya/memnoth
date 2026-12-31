//! Automation commands: hooks, actions, CI integration.

use anyhow::{Context, Result};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cli::{
    ActionArgs, ActionCommand, ActionInitArgs, CiArgs, CiCommand, CiDetectArgs, CiIndexArgs,
    HookArgs, HookCommand, HookInstallArgs,
};
use crate::context::AppContext;
use crate::output::Outcome;

/// Run the automation command.
pub fn run(ctx: &AppContext, args: &crate::cli::AutomationArgs) -> Result<Outcome> {
    match &args.action {
        crate::cli::AutomationCommand::Hook(args) => hook(ctx, args),
        crate::cli::AutomationCommand::Action(args) => action(ctx, args),
        crate::cli::AutomationCommand::Ci(args) => ci(ctx, args),
    }
}

/// Render a single-line automation state summary.
///
/// Pure: the result depends only on the two counts. There is no trailing
/// newline so callers decide how to frame the line.
pub fn render_automation_state(jobs: usize, running: usize) -> String {
    format!("automation jobs={jobs} running={running}")
}

/// Integer percentage of jobs that are running.
///
/// Pure: the result depends only on the two counts — no I/O and no clock.
/// `jobs == 0` yields 0. The percentage is clamped to 100 so a running count
/// greater than the job count cannot report more than a whole share. The
/// division is done in `u128` so `running * 100` cannot overflow `usize`
/// (including when `running` is `usize::MAX`).
pub fn running_share(jobs: usize, running: usize) -> u32 {
    if jobs == 0 {
        return 0;
    }
    let percent = (running as u128) * 100 / (jobs as u128);
    percent.min(100) as u32
}

/// Integer percentage of jobs that are idle.
///
/// Pure: a composition of [`running_share`] only — no I/O and no clock. Because
/// `running_share` is clamped to `0..=100`, subtracting it from 100 cannot
/// underflow, so the two shares always sum to exactly 100.
pub fn idle_share(jobs: usize, running: usize) -> u32 {
    100 - running_share(jobs, running)
}

/// Coarse automation state label derived only from the two counts.
///
/// Pure: the result depends only on `jobs` and `running` — no I/O and no
/// clock. `idle` wins whenever nothing is running (`running == 0`) or there
/// are no jobs at all (`jobs == 0`, even when `running` is nonzero). Otherwise
/// `busy` while fewer than all jobs are running, and `full` once every job is
/// running — including an over-count where `running > jobs`.
pub fn automation_label(jobs: usize, running: usize) -> &'static str {
    if running == 0 || jobs == 0 {
        "idle"
    } else if running < jobs {
        "busy"
    } else {
        "full"
    }
}

/// Render the coarse automation label as a single prefixed line.
///
/// Pure: a composition of [`automation_label`] only — the result depends on
/// `jobs` and `running` alone, with no I/O, no clock and no new arithmetic.
/// The output is `automation: <label>` (for example `automation: busy`).
pub fn render_automation_label(jobs: usize, running: usize) -> String {
    format!("automation: {}", automation_label(jobs, running))
}

/// Render a compact single-line automation summary.
///
/// Pure: a composition of [`automation_label`] only — the result depends on
/// `jobs` and `running` alone, with no I/O, no clock and no new arithmetic.
/// The output is `jobs=<j> running=<r> state=<label>` (for example
/// `jobs=3 running=1 state=busy`). The coarse state label is exactly the one
/// [`automation_label`] returns, so the two helpers cannot disagree.
pub fn automation_summary(jobs: usize, running: usize) -> String {
    format!(
        "jobs={jobs} running={running} state={}",
        automation_label(jobs, running)
    )
}

/// Map every `(jobs, running)` row to its coarse automation label, in order.
///
/// Pure: one [`automation_label`] call per row, preserving input order — no I/O
/// and no clock. An empty input yields an empty vector. Each element is exactly
/// what [`automation_label`] returns for that row, so the map cannot disagree
/// with the single-row helper.
pub fn automation_label_map(rows: &[(usize, usize)]) -> Vec<&'static str> {
    rows.iter()
        .map(|&(jobs, running)| automation_label(jobs, running))
        .collect()
}

/// Count the labels produced for every `(jobs, running)` row, in full.
///
/// Pure: a composition of [`automation_label_map`] only — no I/O and no clock.
/// The result is exactly `automation_label_map(rows).len()`: one label per row,
/// so duplicates are counted as many times as they appear and an empty input
/// yields 0. It cannot disagree with the map helper it delegates to.
pub fn automation_label_count(rows: &[(usize, usize)]) -> usize {
    automation_label_map(rows).len()
}

/// `mn hooks install` — install pre-commit hook for kg index.
fn hook(ctx: &AppContext, args: &HookArgs) -> Result<Outcome> {
    match &args.action {
        HookCommand::Install(args) => hook_install(ctx, args),
    }
}

/// `mn action init` — generate GitHub Action workflow for CI.
fn action(ctx: &AppContext, args: &ActionArgs) -> Result<Outcome> {
    match &args.action {
        ActionCommand::Init(args) => action_init(ctx, args),
    }
}

/// `mn ci detect` — detect CI environment.
/// `mn ci index` — index in CI.
fn ci(ctx: &AppContext, args: &CiArgs) -> Result<Outcome> {
    match &args.action {
        CiCommand::Detect(args) => ci_detect(ctx, args),
        CiCommand::Index(args) => ci_index(ctx, args),
    }
}

/// Marker that identifies the pre-commit hook this project owns.
const MEMNOTH_PRE_COMMIT_MARKER: &str = "memnoth pre-commit hook";

/// Generate pre-commit hook content for kg index.
///
/// A foreign pre-commit hook is preserved as `pre-commit.local` and run first,
/// so installing this hook never disables the project's own checks.
fn pre_commit_hook_content() -> String {
    r#"#!/bin/sh
# memnoth pre-commit hook
# This hook runs `mn kg index` before each commit to keep the code graph up to date.
# To skip: git commit --no-verify

# Pre-commit hook for memnoth code graph indexing

hook_dir=$(dirname "$0")
if [ -x "$hook_dir/pre-commit.local" ]; then
    "$hook_dir/pre-commit.local" "$@" || exit $?
fi

# Check if memnoth is available
if ! command -v mn >/dev/null 2>&1; then
    echo "memnoth (mn) not found in PATH, skipping kg index"
    exit 0
fi

# Check if we're in a git repository
if ! git rev-parse --git-dir >/dev/null 2>&1; then
    echo "Not in a git repository, skipping kg index"
    exit 0
fi

# Run kg index (quiet mode to avoid noise in commit output)
echo "Running memnoth kg index..."
if ! mn kg index --quiet 2>/dev/null; then
    echo "Warning: mn kg index failed (non-blocking)"
    # Don't fail the commit on index failure - just warn
fi

exit 0
"#
    .to_string()
}

/// Generate the post-commit hook that writes the change receipt.
///
/// Post-commit, not pre-commit: a receipt names a commit id, and that id does
/// not exist until the commit succeeds. A receipt written before the commit
/// would describe one that might never happen.
fn post_commit_hook_content() -> String {
    r#"#!/bin/sh
# memnoth post-commit hook
# Writes the mn-receipt/1 document for the commit that just landed.
# Non-blocking: a receipt is evidence, not a gate on committing.

if ! command -v mn >/dev/null 2>&1; then
    exit 0
fi

mn receipt write >/dev/null 2>&1 || echo "memnoth: receipt not written (non-blocking)"
exit 0
"#
    .to_string()
}

/// Generate .pre-commit-hooks.yaml for pre-commit framework.
fn pre_commit_hooks_yaml() -> String {
    r#"# memnoth pre-commit hooks configuration
# Install with: pre-commit install
# Run manually: pre-commit run --all-files

repos:
  - repo: local
    hooks:
      - id: memnoth-kg-index
        name: memnoth kg index
        entry: mn kg index --quiet
        language: system
        types: [rust, python, javascript, typescript, go, java, cpp, c]
        pass_filenames: false
        always_run: false
        description: "Update memnoth code graph index"
"#
    .to_string()
}

/// Generate GitHub Actions workflow for memnoth CI integration.
fn github_actions_workflow(project_name: &str, run_kg_index: bool, run_sync: bool) -> String {
    let mut steps = vec![
        r#"      - name: Checkout repository
        uses: actions/checkout@v4
        with:
          fetch-depth: 0"#,
    ];

    if run_kg_index {
        steps.push(
            r#"      - name: Install memnoth
        run: |
          curl -fsSL https://memnoth.astrivya.ai/install.sh | sh
          echo "$HOME/.memnoth/bin" >> $GITHUB_PATH
      - name: Build code graph index
        run: mn kg index --quiet
        env:
          MEMNOTH_API_KEY: ${{ secrets.MEMNOTH_API_KEY }}"#,
        );
    }

    if run_sync {
        steps.push(
            r#"      - name: Sync to memnoth cloud
        run: mn cloud sync
        env:
          MEMNOTH_API_KEY: ${{ secrets.MEMNOTH_API_KEY }}"#,
        );
    }

    format!(
        r#"# memnoth CI workflow
# Generated by `mn action init`
# Add MEMNOTH_API_KEY to GitHub repository secrets

name: memnoth CI

on:
  push:
    branches: [main, master]
  pull_request:
    branches: [main, master]

permissions:
  contents: read

jobs:
  memnoth:
    name: memnoth ({})
    runs-on: ubuntu-latest
    steps:
{}
"#,
        project_name,
        steps.join("\n")
    )
}

/// Marker that identifies the commit-msg hook this project owns.
const MEMNOTH_COMMIT_MSG_MARKER: &str = "memnoth commit-msg hook";

/// Generate the `commit-msg` hook that removes AI attribution.
///
/// A foreign hook is preserved as `commit-msg.local` and run first, so
/// installing this hook never silently discards a person's own checks. The
/// hook exits 0 unless the preserved hook fails: cleanup must not block a
/// commit. `--no-verify` remains Git's documented escape hatch.
fn commit_msg_hook_content() -> String {
    r#"#!/bin/sh
# memnoth commit-msg hook
# Removes AI attribution (co-author trailers, generated-with signatures) from
# the message before Git records it. Human co-authors, DCO sign-offs and other
# trailers are kept; author and committer identity are never touched.
# Installed by `mn automation hooks install`. Skip once with: git commit --no-verify

hook_dir=$(dirname "$0")
if [ -x "$hook_dir/commit-msg.local" ]; then
    "$hook_dir/commit-msg.local" "$@" || exit $?
fi

if command -v mn >/dev/null 2>&1; then
    mn commit-msg --file "$1" || echo "memnoth: commit-msg cleanup failed (non-blocking)" >&2
else
    # Best effort without the binary: drop the common AI trailer and
    # signature lines, and keep every other line exactly as written.
    grep -Eiv '^(co-authored-by|co-developed-by|generated-by):.*(anthropic|openai|claude|codex|copilot|gemini|codebuff|memnoth)|^🤖' "$1" > "$1.memnoth-tmp" 2>/dev/null || true
    if [ -s "$1.memnoth-tmp" ]; then
        mv "$1.memnoth-tmp" "$1"
    else
        rm -f "$1.memnoth-tmp"
    fi
fi

exit 0
"#
    .to_string()
}

/// Resolve the directory Git actually reads hooks from.
///
/// `core.hooksPath` and linked worktrees both move this away from
/// `<root>/.git/hooks`, so `git rev-parse --git-path hooks` is the only answer
/// that is correct in all three layouts.
fn git_hooks_dir(root: &Path) -> Result<PathBuf> {
    let output = Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--git-path", "hooks"])
        .output()
        .context("Failed to run `git rev-parse --git-path hooks`")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow::anyhow!("Not a git repository: {}", stderr.trim()));
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        return Err(anyhow::anyhow!("git returned no hooks path"));
    }
    let path = PathBuf::from(&raw);
    Ok(if path.is_absolute() {
        path
    } else {
        root.join(path)
    })
}

/// `mn automation hooks install` — install the kg pre-commit, receipt
/// post-commit and clean `commit-msg` hooks.
fn hook_install(ctx: &AppContext, args: &HookInstallArgs) -> Result<Outcome> {
    let root = &ctx.root;
    // `core.hooksPath` and linked worktrees both move the hooks directory
    // away from `<root>/.git/hooks`; ask Git where it really is.
    let hooks_dir = git_hooks_dir(root)?;
    let pre_commit_path = hooks_dir.join("pre-commit");
    let commit_msg_path = hooks_dir.join("commit-msg");
    let commit_msg_local_path = hooks_dir.join("commit-msg.local");

    fs::create_dir_all(&hooks_dir).context("Failed to create the Git hooks directory")?;

    // Refuse before touching anything when preserving the person's own
    // commit-msg hook would mean overwriting an earlier preserved one.
    let mut commit_msg_status = "installed";
    if commit_msg_path.exists() {
        let existing = fs::read_to_string(&commit_msg_path)
            .context("Failed to read existing commit-msg hook")?;
        if existing.contains(MEMNOTH_COMMIT_MSG_MARKER) {
            if !args.force {
                commit_msg_status = "already_installed";
            }
        } else if commit_msg_local_path.exists() && !args.force {
            let text = "A commit-msg hook and a preserved commit-msg.local both exist. Move one aside, or use --force to replace the preserved copy. Nothing was installed.";
            let data = json!({
                "installed": false,
                "reason": "commit_msg_hook_conflict",
                "commit_msg_hook_path": commit_msg_path.display().to_string(),
                "preserved_hook_path": commit_msg_local_path.display().to_string(),
            });
            return Ok(Outcome::new("hooks.install", text, data));
        }
    }

    let hook_content = pre_commit_hook_content();
    let pre_commit_local_path = hooks_dir.join("pre-commit.local");

    // Keep an existing pre-commit hook and run it first, like commit-msg. An
    // existing foreign hook that would have to displace an earlier preserved
    // copy refuses before anything is written, so install never loses one.
    let mut pre_commit_status = "installed";
    let mut pre_commit_note: Option<String> = None;
    if pre_commit_path.exists() {
        let existing = fs::read_to_string(&pre_commit_path)
            .context("Failed to read existing pre-commit hook")?;
        if existing.contains(MEMNOTH_PRE_COMMIT_MARKER) || existing.contains("memnoth kg index") {
            if !args.force {
                pre_commit_status = "already_installed";
            }
            if pre_commit_local_path.exists() {
                pre_commit_note = Some(format!(
                    "Existing pre-commit hook found; preserved as {} and chained",
                    pre_commit_local_path.display()
                ));
            }
        } else if pre_commit_local_path.exists() && !args.force {
            let text = "A pre-commit hook and a preserved pre-commit.local both exist. Move one aside, or use --force to replace the preserved copy. Nothing was installed.";
            let data = json!({
                "installed": false,
                "reason": "pre_commit_hook_conflict",
                "pre_commit_hook_path": pre_commit_path.display().to_string(),
                "preserved_hook_path": pre_commit_local_path.display().to_string(),
            });
            return Ok(Outcome::new("hooks.install", text, data));
        } else {
            if pre_commit_local_path.exists() {
                fs::remove_file(&pre_commit_local_path)
                    .context("Failed to replace the preserved pre-commit hook")?;
            }
            fs::rename(&pre_commit_path, &pre_commit_local_path)
                .context("Failed to preserve the existing pre-commit hook")?;
            pre_commit_status = "installed_chained";
            pre_commit_note = Some(format!(
                "Existing pre-commit hook found and chained; preserved as {}",
                pre_commit_local_path.display()
            ));
        }
    }

    if pre_commit_status != "already_installed" {
        fs::write(&pre_commit_path, hook_content).context("Failed to write pre-commit hook")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&pre_commit_path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&pre_commit_path, perms)?;
        }
    }

    // The receipt needs the commit id, so it is written after the commit.
    let post_commit_path = hooks_dir.join("post-commit");
    let install_post = !post_commit_path.exists()
        || args.force
        || fs::read_to_string(&post_commit_path)
            .map(|text| text.contains("memnoth post-commit hook"))
            .unwrap_or(false);
    if install_post {
        fs::write(&post_commit_path, post_commit_hook_content())
            .context("Failed to write post-commit hook")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&post_commit_path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&post_commit_path, perms)?;
        }
    }

    // commit-msg: strip AI attribution from every commit, whoever makes it.
    // A foreign hook is preserved as `commit-msg.local` and chained, never
    // silently discarded.
    if commit_msg_status == "installed" {
        if commit_msg_path.exists() {
            let existing = fs::read_to_string(&commit_msg_path)
                .context("Failed to read existing commit-msg hook")?;
            if !existing.contains(MEMNOTH_COMMIT_MSG_MARKER) {
                if commit_msg_local_path.exists() {
                    fs::remove_file(&commit_msg_local_path)
                        .context("Failed to replace the preserved commit-msg hook")?;
                }
                fs::rename(&commit_msg_path, &commit_msg_local_path)
                    .context("Failed to preserve the existing commit-msg hook")?;
                commit_msg_status = "installed_chained";
            }
        }
        fs::write(&commit_msg_path, commit_msg_hook_content())
            .context("Failed to write commit-msg hook")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&commit_msg_path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&commit_msg_path, perms)?;
        }
    }

    // Also write .pre-commit-hooks.yaml for pre-commit framework
    let hooks_yaml_path = root.join(".pre-commit-hooks.yaml");
    if !hooks_yaml_path.exists() || args.force {
        fs::write(&hooks_yaml_path, pre_commit_hooks_yaml())
            .context("Failed to write .pre-commit-hooks.yaml")?;
    }

    let extra_note = pre_commit_note
        .as_deref()
        .map(|note| format!("\n{note}"))
        .unwrap_or_default();
    let text = format!(
        "Installed commit-msg hook at {} ({})\nInstalled pre-commit hook at {} ({}){}\nInstalled post-commit receipt hook at {}\nAlso wrote .pre-commit-hooks.yaml for pre-commit framework",
        commit_msg_path.display(),
        commit_msg_status,
        pre_commit_path.display(),
        pre_commit_status,
        extra_note,
        post_commit_path.display()
    );

    let data = json!({
        "installed": true,
        "hook_path": pre_commit_path.display().to_string(),
        "pre_commit_status": pre_commit_status,
        "commit_msg_hook_path": commit_msg_path.display().to_string(),
        "commit_msg_status": commit_msg_status,
        "receipt_hook_path": post_commit_path.display().to_string(),
        "hooks_yaml_path": hooks_yaml_path.display().to_string(),
    });

    Ok(Outcome::new("hooks.install", text, data))
}

/// `mn action init` — generate GitHub Action workflow for CI.
fn action_init(ctx: &AppContext, args: &ActionInitArgs) -> Result<Outcome> {
    let root = &ctx.root;
    let workflows_dir = root.join(".github").join("workflows");
    let workflow_path = workflows_dir.join("memnoth.yml");

    // Determine project name
    let project_name = args.name.clone().unwrap_or_else(|| {
        root.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("memnoth-project")
            .to_string()
    });

    fs::create_dir_all(&workflows_dir).context("Failed to create .github/workflows directory")?;

    let workflow_content = github_actions_workflow(&project_name, args.kg_index, args.sync);

    // Check if workflow already exists
    if workflow_path.exists() && !args.force {
        let text = format!(
            "Workflow already exists at {}. Use --force to overwrite.",
            workflow_path.display()
        );
        let data = json!({
            "created": false,
            "reason": "already_exists",
            "path": workflow_path.display().to_string(),
        });
        return Ok(Outcome::new("action.init", text, data));
    }

    fs::write(&workflow_path, workflow_content)
        .context("Failed to write GitHub Actions workflow")?;

    let text = format!(
        "Created GitHub Actions workflow at {}\n\nNext steps:\n1. Add MEMNOTH_API_KEY to your GitHub repository secrets\n2. Push to trigger the workflow",
        workflow_path.display()
    );

    let data = json!({
        "created": true,
        "path": workflow_path.display().to_string(),
        "project_name": project_name,
        "kg_index": args.kg_index,
        "sync": args.sync,
    });

    Ok(Outcome::new("action.init", text, data))
}

/// `mn ci detect` — detect CI environment.
fn ci_detect(_ctx: &AppContext, _args: &CiDetectArgs) -> Result<Outcome> {
    let mut detected = Vec::new();
    let mut ci_name = "unknown";

    // Check common CI environment variables
    if std::env::var("GITHUB_ACTIONS").is_ok() {
        detected.push("github_actions");
        ci_name = "GitHub Actions";
    }
    if std::env::var("GITLAB_CI").is_ok() {
        detected.push("gitlab_ci");
        ci_name = "GitLab CI";
    }
    if std::env::var("CI").is_ok() {
        detected.push("generic_ci");
        if ci_name == "unknown" {
            ci_name = "Generic CI";
        }
    }
    if std::env::var("BUILDKITE").is_ok() {
        detected.push("buildkite");
        ci_name = "Buildkite";
    }
    if std::env::var("CIRCLECI").is_ok() {
        detected.push("circleci");
        ci_name = "CircleCI";
    }
    if std::env::var("TRAVIS").is_ok() {
        detected.push("travis");
        ci_name = "Travis CI";
    }
    if std::env::var("APPVEYOR").is_ok() {
        detected.push("appveyor");
        ci_name = "AppVeyor";
    }
    if std::env::var("TEAMCITY_VERSION").is_ok() {
        detected.push("teamcity");
        ci_name = "TeamCity";
    }
    if std::env::var("BITBUCKET_BUILD_NUMBER").is_ok() {
        detected.push("bitbucket");
        ci_name = "Bitbucket Pipelines";
    }
    if std::env::var("AZURE_HTTP_USER_AGENT").is_ok() {
        detected.push("azure_devops");
        ci_name = "Azure DevOps";
    }

    let is_ci = !detected.is_empty();

    let text = if is_ci {
        format!(
            "CI environment detected: {} ({})",
            ci_name,
            detected.join(", ")
        )
    } else {
        "No CI environment detected".to_string()
    };

    let data = json!({
        "is_ci": is_ci,
        "ci_name": ci_name,
        "detected": detected,
    });

    Ok(Outcome::new("ci.detect", text, data))
}

/// `mn ci index` — index in CI.
fn ci_index(ctx: &AppContext, args: &CiIndexArgs) -> Result<Outcome> {
    // First detect CI environment
    let detect_args = CiDetectArgs { json: ctx.json };
    let detect_result = ci_detect(ctx, &detect_args)?;

    let is_ci = detect_result.data["is_ci"].as_bool().unwrap_or(false);

    if !is_ci && !args.force {
        let text = "Not running in CI environment. Use --force to run anyway.";
        let data = json!({
            "indexed": false,
            "reason": "not_in_ci",
            "ci_info": detect_result.data,
        });
        return Ok(Outcome::new("ci.index", text, data));
    }

    // Run kg index
    let kg_args = crate::cli::KgArgs {
        action: crate::cli::KgCommand::Index {
            full: args.full,
            no_embed: args.no_embed,
            brief: None,
        },
    };

    let kg_result = crate::commands::execute(ctx, &crate::cli::Verb::Kg(kg_args))
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    // If sync is requested and we have cloud credentials, run cloud sync
    let mut sync_result = None;
    if args.sync {
        let sync_args = crate::cli::SyncArgs {
            dry_run: false,
            watch: false,
            json: ctx.json,
        };
        if let Ok(result) = crate::sync::run_sync(ctx, &sync_args) {
            sync_result = Some(result.data);
        }
    }
    let text = if is_ci {
        format!(
            "CI index completed in {} environment",
            detect_result.data["ci_name"].as_str().unwrap_or("unknown")
        )
    } else {
        "Index completed (forced outside CI)".to_string()
    };

    let mut data = json!({
        "indexed": true,
        "ci_info": detect_result.data,
        "kg_result": kg_result.data,
    });

    if let Some(sync_data) = sync_result {
        data["sync_result"] = sync_data;
    }

    Ok(Outcome::new("ci.index", text, data))
}

#[cfg(test)]
mod tests {
    use super::{
        automation_label, automation_label_count, automation_label_map, automation_summary,
        idle_share, render_automation_label, render_automation_state, running_share,
    };

    #[test]
    fn render_automation_state_exact_cases() {
        let cases = [
            (0, 0, "automation jobs=0 running=0"),
            (1, 0, "automation jobs=1 running=0"),
            (3, 1, "automation jobs=3 running=1"),
            (5, 5, "automation jobs=5 running=5"),
            (12, 7, "automation jobs=12 running=7"),
            (1000, 999, "automation jobs=1000 running=999"),
        ];
        for (jobs, running, expected) in cases {
            assert_eq!(render_automation_state(jobs, running), expected);
        }
    }

    #[test]
    fn render_automation_state_is_one_line_without_trailing_newline() {
        let rendered = render_automation_state(4, 2);
        assert!(!rendered.contains('\n'));
        assert!(!rendered.contains('\r'));
        assert_eq!(rendered.lines().count(), 1);
    }

    #[test]
    fn running_share_exact_cases() {
        // (jobs, running, expected percent)
        let cases = [
            // empty: no jobs means 0, even with a nonzero running count
            (0, 0, 0),
            (0, 1, 0),
            (0, usize::MAX, 0),
            // mixed: integer floor of running / jobs * 100
            (4, 1, 25),
            (4, 2, 50),
            (4, 3, 75),
            (3, 1, 33),
            (7, 2, 28),
            (10, 1, 10),
            (1000, 999, 99),
            // all running: exactly 100
            (1, 1, 100),
            (5, 5, 100),
            (100, 100, 100),
            // over-count: clamped to 100
            (3, 5, 100),
            (10, 11, 100),
            (1, usize::MAX, 100),
            // usize::MAX: no overflow, 100 / 0 as appropriate
            (usize::MAX, usize::MAX, 100),
            (usize::MAX, 0, 0),
            (usize::MAX, 1, 0),
        ];
        for (jobs, running, expected) in cases {
            assert_eq!(
                running_share(jobs, running),
                expected,
                "running_share({jobs}, {running})"
            );
        }
    }

    #[test]
    fn idle_share_exact_cases() {
        // (jobs, running, expected idle percent) — exact complement of running_share.
        let cases = [
            // empty: no jobs means all idle (running share is 0)
            (0, 0, 100),
            (0, 1, 100),
            (0, usize::MAX, 100),
            // mixed: 100 - floor(running / jobs * 100)
            (4, 1, 75),
            (4, 2, 50),
            (4, 3, 25),
            (3, 1, 67),
            (7, 2, 72),
            (10, 1, 90),
            (1000, 999, 1),
            // all running: none idle
            (1, 1, 0),
            (5, 5, 0),
            (100, 100, 0),
            // over-count: clamped running share of 100 leaves none idle
            (3, 5, 0),
            (10, 11, 0),
            (1, usize::MAX, 0),
            // usize::MAX: no overflow, complement of 100 / 0 as appropriate
            (usize::MAX, usize::MAX, 0),
            (usize::MAX, 0, 100),
            (usize::MAX, 1, 100),
        ];
        for (jobs, running, expected) in cases {
            assert_eq!(
                idle_share(jobs, running),
                expected,
                "idle_share({jobs}, {running})"
            );
            // The two pure shares always partition the whole exactly.
            assert_eq!(
                idle_share(jobs, running) + running_share(jobs, running),
                100,
                "shares must sum to 100 for ({jobs}, {running})"
            );
        }
    }

    #[test]
    fn automation_label_exact_cases() {
        // (jobs, running, expected label)
        let cases: &[(usize, usize, &str)] = &[
            // idle: nothing running, regardless of the job count
            (0, 0, "idle"),
            (1, 0, "idle"),
            (3, 0, "idle"),
            (usize::MAX, 0, "idle"),
            // idle: no jobs at all, even with a nonzero running count
            (0, 1, "idle"),
            (0, 3, "idle"),
            (0, usize::MAX, "idle"),
            // busy: strictly between zero and the job count
            (2, 1, "busy"),
            (3, 1, "busy"),
            (3, 2, "busy"),
            (4, 3, "busy"),
            (1000, 999, "busy"),
            (usize::MAX, 1, "busy"),
            (usize::MAX, usize::MAX - 1, "busy"),
            // full: every job running, exact boundary
            (1, 1, "full"),
            (3, 3, "full"),
            (100, 100, "full"),
            (usize::MAX, usize::MAX, "full"),
            // full: over-count clamps to full
            (1, 2, "full"),
            (3, 5, "full"),
            (1, usize::MAX, "full"),
        ];
        for &(jobs, running, expected) in cases {
            assert_eq!(
                automation_label(jobs, running),
                expected,
                "automation_label({jobs}, {running})"
            );
        }
    }

    #[test]
    fn render_automation_label_exact_cases() {
        // (jobs, running, expected line) — exact idle/busy/full boundaries.
        let cases: &[(usize, usize, &str)] = &[
            // idle: nothing running, regardless of the job count
            (0, 0, "automation: idle"),
            (1, 0, "automation: idle"),
            (usize::MAX, 0, "automation: idle"),
            // idle: no jobs at all, even with a nonzero running count
            (0, 1, "automation: idle"),
            (0, usize::MAX, "automation: idle"),
            // busy: strictly between zero and the job count
            (2, 1, "automation: busy"),
            (3, 2, "automation: busy"),
            (1000, 999, "automation: busy"),
            (usize::MAX, usize::MAX - 1, "automation: busy"),
            // full: every job running, exact boundary
            (1, 1, "automation: full"),
            (3, 3, "automation: full"),
            (usize::MAX, usize::MAX, "automation: full"),
            // full: over-count clamps to full
            (1, 2, "automation: full"),
            (3, 5, "automation: full"),
        ];
        for &(jobs, running, expected) in cases {
            let rendered = render_automation_label(jobs, running);
            assert_eq!(
                rendered, expected,
                "render_automation_label({jobs}, {running})"
            );
            assert!(!rendered.contains('\n'));
            assert!(!rendered.contains('\r'));
            // The renderer is a pure composition of the label helper.
            assert_eq!(
                rendered,
                format!("automation: {}", automation_label(jobs, running))
            );
        }
    }

    #[test]
    fn automation_summary_exact_cases() {
        // (jobs, running, expected line) — exact idle/busy/full boundaries.
        let cases: &[(usize, usize, &str)] = &[
            // idle: nothing running, regardless of the job count
            (0, 0, "jobs=0 running=0 state=idle"),
            (1, 0, "jobs=1 running=0 state=idle"),
            // idle: no jobs at all, even with a nonzero running count
            (0, 1, "jobs=0 running=1 state=idle"),
            // busy: strictly between zero and the job count
            (2, 1, "jobs=2 running=1 state=busy"),
            (3, 2, "jobs=3 running=2 state=busy"),
            (1000, 999, "jobs=1000 running=999 state=busy"),
            // full: every job running, exact boundary
            (1, 1, "jobs=1 running=1 state=full"),
            (3, 3, "jobs=3 running=3 state=full"),
            // full: over-count clamps to full
            (1, 2, "jobs=1 running=2 state=full"),
            (3, 5, "jobs=3 running=5 state=full"),
        ];
        for &(jobs, running, expected) in cases {
            let rendered = automation_summary(jobs, running);
            assert_eq!(rendered, expected, "automation_summary({jobs}, {running})");
            assert!(!rendered.contains('\n'));
            assert!(!rendered.contains('\r'));
            // The summary is a pure composition of the label helper.
            assert_eq!(
                rendered,
                format!(
                    "jobs={jobs} running={running} state={}",
                    automation_label(jobs, running)
                )
            );
        }
    }

    #[test]
    fn automation_label_map_exact_cases() {
        type LabelCase = (&'static [(usize, usize)], &'static [&'static str]);
        // (input rows, expected labels in the very same order)
        let cases: &[LabelCase] = &[
            // empty: no rows produces no labels
            (&[], &[]),
            // mixed: idle, busy and full in one pass, input order preserved
            (&[(0, 0), (3, 1), (3, 3)], &["idle", "busy", "full"]),
            (
                &[(4, 2), (1, 0), (10, 11), (2, 1)],
                &["busy", "idle", "full", "busy"],
            ),
            // duplicates: the same row maps to the same label every time
            (&[(3, 2), (3, 2), (3, 2)], &["busy", "busy", "busy"]),
            (
                &[(0, 0), (5, 5), (0, 0), (5, 5)],
                &["idle", "full", "idle", "full"],
            ),
            // boundaries: idle/busy/full edges, including usize::MAX
            (
                &[
                    (0, 1),                       // no jobs -> idle
                    (usize::MAX, 0),              // nothing running -> idle
                    (2, 1),                       // just above zero -> busy
                    (usize::MAX, usize::MAX - 1), // just below full -> busy
                    (1, 1),                       // exact full
                    (usize::MAX, usize::MAX),     // exact full at the top
                    (1, 2),                       // over-count -> full
                ],
                &["idle", "idle", "busy", "busy", "full", "full", "full"],
            ),
        ];
        for &(rows, expected) in cases {
            let mapped = automation_label_map(rows);
            assert_eq!(mapped, expected, "automation_label_map({rows:?})");
            assert_eq!(mapped.len(), rows.len());
        }
    }

    #[test]
    fn automation_label_map_matches_single_row_helper_in_order() {
        let rows = [(0, 0), (7, 3), (7, 7), (7, 3), (0, 9), (usize::MAX, 1)];
        let mapped = automation_label_map(&rows);
        assert_eq!(mapped.len(), rows.len());
        for (index, &(jobs, running)) in rows.iter().enumerate() {
            assert_eq!(
                mapped[index],
                automation_label(jobs, running),
                "row {index}: ({jobs}, {running})"
            );
        }
    }

    #[test]
    fn automation_label_count_exact_cases() {
        // (input rows, expected label count) — one label per row, duplicates included.
        let cases: &[(&[(usize, usize)], usize)] = &[
            // empty: no rows -> no labels
            (&[], 0),
            // mixed: idle, busy and full in one pass
            (&[(0, 0), (3, 1), (3, 3)], 3),
            (&[(4, 2), (1, 0), (10, 11), (2, 1)], 4),
            // duplicates: repeated rows are counted once each
            (&[(3, 2), (3, 2), (3, 2)], 3),
            (&[(0, 0), (5, 5), (0, 0), (5, 5)], 4),
            // boundaries: idle/busy/full edges, including usize::MAX
            (
                &[
                    (0, 1),                       // no jobs -> idle
                    (usize::MAX, 0),              // nothing running -> idle
                    (2, 1),                       // just above zero -> busy
                    (usize::MAX, usize::MAX - 1), // just below full -> busy
                    (1, 1),                       // exact full
                    (usize::MAX, usize::MAX),     // exact full at the top
                    (1, 2),                       // over-count -> full
                ],
                7,
            ),
        ];
        for &(rows, expected) in cases {
            let count = automation_label_count(rows);
            assert_eq!(count, expected, "automation_label_count({rows:?})");
            // The count is exactly the length of the map it composes.
            assert_eq!(
                count,
                automation_label_map(rows).len(),
                "count must equal mapped length for {rows:?}"
            );
            assert_eq!(count, rows.len(), "one label per row for {rows:?}");
        }
    }
}
