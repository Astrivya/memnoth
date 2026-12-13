//! `mn sandbox` — test and configure the enforced sandbox.
//!
//! Two subcommands:
//!
//! - `mn sandbox test <cmd>` — predict what would happen to `<cmd>` under the
//!   sandbox policy on this machine: rule decision, enforcement mode, fail-closed
//!   verdict, and the same status rows `doctor` prints.
//! - `mn sandbox setup` — install the elevated sandbox helper (Windows only;
//!   D15). On other platforms this reports that no setup is needed.

use anyhow::Context;

use memnoth_sandbox::{
    backend::{BackendPlan, OsBackend},
    profiles::{ProfileName, SandboxConfig},
    rules::RuleSet,
    selftest::sandbox_test,
    status::status,
};

use crate::output::{ExitCode, Outcome};

/// Render the one-line sandbox status used in statuslines and reports.
///
/// Pure formatting only: no machine access, no policy lookup. `level` is
/// trimmed so a blank (empty or whitespace-only) value reads as `none`, and
/// the bool is Rust's lowercase `true`/`false`. Callers that want the real
/// enforcement state read it from the status model instead; this is only the
/// renderer for a state they already have.
#[cfg(test)]
fn render_sandbox_status(active: bool, level: &str) -> String {
    let level = level.trim();
    let level = if level.is_empty() { "none" } else { level };
    format!("sandbox active={active} level={level}")
}

/// Render the one-line sandbox policy summary used in statuslines and reports.
///
/// Pure formatting only: no machine access and no policy lookup. `rules` are
/// exactly the caller-supplied names, in input order with no dedup or sorting,
/// so nothing beyond those names (no secret patterns, no resolved paths) can
/// appear in the output. `entries` is the number of names supplied; an empty
/// list renders `rules=none`. The bool is Rust's lowercase `true`/`false`.
#[cfg(test)]
fn render_sandbox_policy(allowlist: &[String], deny_by_default: bool) -> String {
    let rules = if allowlist.is_empty() {
        "none".to_string()
    } else {
        allowlist.join(",")
    };
    format!(
        "sandbox_policy entries={} deny_by_default={} rules={}",
        allowlist.len(),
        deny_by_default,
        rules
    )
}

/// Run the `mn sandbox` verb.
pub fn run(ctx: &crate::AppContext, args: &crate::cli::SandboxArgs) -> anyhow::Result<Outcome> {
    match &args.command {
        crate::cli::SandboxCommand::Test { command } => run_test(ctx, command.as_str()),
        crate::cli::SandboxCommand::Setup => run_setup(ctx),
    }
}

/// `mn sandbox test <cmd>`: run `selftest::sandbox_test` and render the report.
///
/// The prediction prints the same enforcement rows `doctor` does: the summary
/// says what would happen to this command, and the rows say what the machine
/// can actually enforce. A one-line verdict without the split is how a
/// `policy-checked` machine gets read as a sandboxed one.
fn run_test(ctx: &crate::AppContext, command: &str) -> anyhow::Result<Outcome> {
    // Load the sandbox policy for this workspace (same loader as `!cmd` and
    // `session exec`, so all three entry points agree).
    let config = memnoth_sandbox::profiles::load_sandbox_config(&ctx.root)
        .with_context(|| format!("cannot read sandbox policy in {}", ctx.root.display()))?;

    // Build the plan for the compiling host, same as `shell_plan`/`exec`.
    let plan = BackendPlan::build(
        OsBackend::host(),
        &ProfileName::Workspace,
        &ctx.root,
        &config,
    )
    .with_context(|| "cannot build sandbox plan")?;

    // Load user rules from ~/.memnoth/rules.txt; an unparseable file is a
    // refusal, not an empty policy.
    let rules_path = memnoth_sandbox::paths::memnoth_home().join("rules.txt");
    let user_rules = match std::fs::read_to_string(&rules_path) {
        Ok(text) => memnoth_sandbox::rules::parse_rules(&text)
            .with_context(|| format!("{}: unparseable rule file", rules_path.display()))?,
        Err(_) => Vec::new(),
    };
    let rule_set = RuleSet::with_user_rules(user_rules);

    // The same prediction the tool layer uses.
    let report = sandbox_test(&plan, &rule_set, &ctx.root, command);

    let data = serde_json::json!({
        "command": report.command,
        "decision": format!("{:?}", report.decision),
        "allowed": report.allowed(),
        "refused": report.refused(),
        "refusal": report.refusal(),
        "summary": report.summary(),
        "enforcement": report.enforcement,
        "execution": format!("{:?}", report.execution),
        "status": report.status.to_json(),
        "notes": report.notes,
    });

    // The rows are the status model's own, not a second rendering: `doctor`
    // and this verb cannot drift apart about what is enforced.
    let mut text = report.summary();
    text.push_str("\nenforcement");
    for line in report.status.lines() {
        text.push('\n');
        text.push_str(&line);
    }
    Ok(Outcome::new("sandbox.test", text, data))
}

/// `mn sandbox setup`: report the helper installation state.
///
/// Windows (D15): write the helper marker and report what was installed.
/// Other platforms: report that no elevated helper exists yet.
///
/// This process exits non-zero whenever nothing was installed. The verb is
/// named `setup`, so a zero exit is a promise a script reads as "the sandbox
/// helper is on this machine"; this build has no installer for it, and that
/// has to be visible in `$?` and not only in prose.
fn run_setup(ctx: &crate::AppContext) -> anyhow::Result<Outcome> {
    if cfg!(target_os = "windows") {
        let marker_path = memnoth_sandbox::windows::helper_marker_path();
        let state = memnoth_sandbox::windows::helper_state();

        match &state {
            memnoth_sandbox::windows::HelperState::Installed { .. } => {
                let text = format!(
                    "sandbox helper already installed at {}\n{}\n",
                    marker_path.display(),
                    state.label()
                );
                let data = serde_json::json!({
                    "installed": true,
                    "marker_path": marker_path.display().to_string(),
                    "state": state.label(),
                });
                return Ok(Outcome::new("sandbox.setup", text, data));
            }
            memnoth_sandbox::windows::HelperState::NotInstalled => {
                // In a full build the elevated helper would be installed here.
                // For v1 this is plan-as-data: we write nothing, and report
                // what `doctor` will show until a helper exists.
                let text = format!(
                    "Windows sandbox helper not installed at {}\nthis build does not include its installer or launcher; run `mn doctor` for enforcement details\n",
                    marker_path.display()
                );
                let data = serde_json::json!({
                    "installed": false,
                    "marker_path": marker_path.display().to_string(),
                    "state": state.label(),
                    "reason": "this build has no installer for the Windows helper",
                });
                let mut outcome = Outcome::new("sandbox.setup", text, data);
                // 8 is `Unsupported`: the build cannot do this, and retrying
                // will not change that. A zero here would be the same dead end
                // with a success code, which is worse than the dead end.
                outcome.exit_code = ExitCode::Unsupported as u8;
                return Ok(outcome);
            }
            memnoth_sandbox::windows::HelperState::Unreadable { reason } => {
                let text = format!("sandbox helper marker unreadable: {reason}\n",);
                let data = serde_json::json!({
                    "installed": false,
                    "marker_path": marker_path.display().to_string(),
                    "state": format!("unreadable: {reason}"),
                });
                // A corrupt marker is not evidence of an install: the state is
                // unknown, so the exit is a failure rather than a success.
                let mut outcome = Outcome::new("sandbox.setup", text, data);
                outcome.exit_code = ExitCode::Unexpected as u8;
                return Ok(outcome);
            }
        }
    }

    let status = status(&BackendPlan::build(
        OsBackend::host(),
        &ProfileName::Workspace,
        &ctx.root,
        &SandboxConfig::default(),
    )?);
    let text = format!(
        "sandbox setup: {}\n{}\n",
        status.statusline(),
        if cfg!(target_os = "windows") {
            "Windows sandbox helper installer not available on this build"
        } else {
            "no elevated helper required on this platform"
        }
    );
    let data = serde_json::json!({
        "statusline": status.statusline(),
        "platform": std::env::consts::OS,
    });
    Ok(Outcome::new("sandbox.setup", text, data))
}

#[cfg(test)]
mod tests {
    use super::{render_sandbox_policy, render_sandbox_status};

    #[test]
    fn renders_active_level_on_one_line() {
        assert_eq!(
            render_sandbox_status(true, "strict"),
            "sandbox active=true level=strict"
        );
        assert_eq!(
            render_sandbox_status(false, "permissive"),
            "sandbox active=false level=permissive"
        );
    }

    #[test]
    fn blank_level_reads_as_none() {
        assert_eq!(
            render_sandbox_status(true, ""),
            "sandbox active=true level=none"
        );
        assert_eq!(
            render_sandbox_status(false, ""),
            "sandbox active=false level=none"
        );
        assert_eq!(
            render_sandbox_status(true, "   "),
            "sandbox active=true level=none"
        );
    }

    #[test]
    fn bool_is_lowercase_and_level_is_trimmed() {
        let line = render_sandbox_status(false, "  basic\t");
        assert_eq!(line, "sandbox active=false level=basic");
        assert!(!line.contains("True") && !line.contains("False"));
        assert!(!line.contains('\n') && !line.contains('\r'));
    }

    #[test]
    fn renders_policy_table_driven() {
        let cases: &[(&[&str], bool, &str)] = &[
            (
                &[],
                false,
                "sandbox_policy entries=0 deny_by_default=false rules=none",
            ),
            (
                &["read"],
                true,
                "sandbox_policy entries=1 deny_by_default=true rules=read",
            ),
            (
                &["net", "fs", "env"],
                false,
                "sandbox_policy entries=3 deny_by_default=false rules=net,fs,env",
            ),
            (
                &["dup", "dup"],
                true,
                "sandbox_policy entries=2 deny_by_default=true rules=dup,dup",
            ),
        ];
        for (names, deny_by_default, expected) in cases {
            let allowlist: Vec<String> = names.iter().map(|name| name.to_string()).collect();
            assert_eq!(
                render_sandbox_policy(&allowlist, *deny_by_default),
                *expected
            );
        }
    }

    #[test]
    fn policy_is_one_line_with_lowercase_bool() {
        let allowlist: Vec<String> = vec!["alpha".into(), "beta".into()];
        let line = render_sandbox_policy(&allowlist, false);
        assert!(!line.contains('\n') && !line.contains('\r'));
        assert!(!line.contains("True") && !line.contains("False"));
        assert_eq!(line.matches("sandbox_policy").count(), 1);
    }
}
