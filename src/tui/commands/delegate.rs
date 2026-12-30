//! `delegate <name> <task>` — run a scoped subagent headlessly.
//!
//! Uses the same provider loop, spec resolution, tool allowlist and approval
//! gate as the in-session `delegate` tool. The CLI has no interactive approver,
//! so read-only work runs and writes/actions that need a confirmation are
//! refused (the tool layer says so; nothing is silently widened). A configured
//! provider is required; without one this fails before spawning a child.

use serde_json::json;

use crate::context::AppContext;
use crate::output::{ErrorOutcome, Outcome};
use crate::provider;

/// `delegate <name> <task>` — run a scoped subagent to completion.
pub fn run(ctx: &AppContext, name: &str, task: &str) -> Result<Outcome, ErrorOutcome> {
    if name.trim().is_empty() || task.trim().is_empty() {
        return Err(ErrorOutcome::usage("delegate needs a name and a task")
            .with_cause("missing name or task")
            .with_fix("usage: mn delegate <name> <task>"));
    }

    let settings = provider::Settings::load(&ctx.config).map_err(|error| {
        ErrorOutcome::usage(format!("model config: {error:#}"))
            .with_fix("run `mn doctor` to see the provider settings")
    })?;
    if !settings.ready() {
        return Err(ErrorOutcome::auth("no model configured").with_fix(format!(
            "export {} or run `mn connect add`",
            settings.key_hint()
        )));
    }

    let mut toolbox = provider::Toolbox::new(ctx);
    let spec = toolbox.resolve_delegate_spec(name).map_err(|message| {
        ErrorOutcome::usage(message)
            .with_fix("use a built-in agent, or add a spec under .memnoth/agents")
    })?;
    let outcome = toolbox
        .run_delegate_prepared(&spec, task, Some(settings))
        .map_err(|error| crate::ask::provider_failure(&error, "mn delegate"))?;
    let estimated = if outcome.usage.estimated { "~" } else { "" };
    let worktree = outcome
        .worktree_diff
        .as_deref()
        .map(|diff| format!("\n\nworktree changes (not applied to this checkout):\n{diff}"))
        .unwrap_or_default();
    let text = format!(
        "{}\n\nagent: {} ({})\nmodel: {} · {}\nusage: {}{} tokens · {} tool call(s)\nlog: {}{}",
        outcome.text,
        outcome.name,
        outcome.run_id,
        outcome.model,
        outcome.provider,
        estimated,
        outcome.usage.tokens,
        outcome.tool_calls,
        outcome.log_path.display(),
        worktree
    );
    let data = json!({
        "agent": outcome.name,
        "run_id": outcome.run_id,
        "task": outcome.task,
        "result": outcome.text,
        "model": outcome.model,
        "provider": outcome.provider,
        "usage": {
            "tokens": outcome.usage.tokens,
            "usd": outcome.usage.usd,
            "turns": outcome.usage.turns,
            "tool_calls": outcome.tool_calls,
            "estimated": outcome.usage.estimated,
        },
        "log": outcome.log_path.display().to_string(),
        "worktree_diff": outcome.worktree_diff,
    });
    Ok(Outcome::new("delegate", text, data))
}
