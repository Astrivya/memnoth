//! `mn handoff <task>` — portable handoff packet.
//!
//! Composes the unified context pack, active goal/plan, recent session and
//! checkpoint summary, and a verify-next list into one deterministic packet.
//! The formatting and token accounting live in `memnoth_context::handoff`, so
//! the CLI and the MCP `context_handoff` tool cannot drift; this module owns
//! the CLI's vault/workspace state collection, redaction and file output.

use std::path::Path;

use memnoth_context::handoff::{HandoffInput, assemble};
use serde_json::{Value, json};

use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome};

fn usage_error(message: &str, fix: &str) -> ErrorOutcome {
    ErrorOutcome::usage(message)
        .with_cause("handoff packet needs a task")
        .with_fix(fix)
        .with_docs_url(crate::context::docs_url("context/pack"))
}

/// `mn handoff <task...> [--budget N] [--output <path>]`
pub fn packet(
    ctx: &AppContext,
    task: &[String],
    budget: usize,
    output: Option<&str>,
    _json_output: bool,
) -> std::result::Result<Outcome, ErrorOutcome> {
    let task_text = task.join(" ");
    let task_text = task_text.trim();
    if task_text.is_empty() {
        return Err(usage_error(
            "the handoff task is empty",
            "run `memnoth handoff <task>`",
        ));
    }
    if output.is_some_and(|path| path.trim().is_empty()) {
        return Err(ErrorOutcome::usage("--output needs a file path")
            .with_fix("run `memnoth handoff <task> --output handoff.md`"));
    }

    let session_name = crate::checkpoint::latest_session(&ctx.sessions_dir).ok();
    let goal_record = crate::goals::GoalStore::new(&ctx.home)
        .record_scoped(
            session_name
                .as_deref()
                .unwrap_or(crate::session::DEFAULT_SESSION),
            &crate::goals::project_scope(&ctx.root),
        )
        .ok();
    let goal = goal_record
        .as_ref()
        .and_then(|record| record.goal.as_ref())
        .and_then(|goal| serde_json::to_value(goal).ok());
    let plan = goal_record
        .as_ref()
        .and_then(|record| record.plan.as_ref())
        .and_then(|plan| serde_json::to_value(plan).ok());
    let session =
        memnoth_context::handoff::load_session_summary(&ctx.home, session_name.as_deref());

    // Reuse the one context pack implementation. The pack is bounded by the
    // same budget; the shared assembler will drop items if the Markdown
    // envelope needs more room.
    let packed = super::unified::pack(ctx, task, budget, "all", None, None, 20, true)?;
    let stale_outcome = super::unified::stale(ctx, None, None, 100, true).ok();
    let stale: Vec<Value> = stale_outcome
        .as_ref()
        .and_then(|outcome| outcome.data.get("stale"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    // Redact task and pack before assembly so the same sanitized bytes reach
    // Markdown and the JSON envelope, including through `--output`.
    let redacted_task = memnoth_engine::redact(task_text);
    let redacted_pack = memnoth_engine::audit::redact_value(&packed.data);
    let (data, markdown) = assemble(HandoffInput {
        task: &redacted_task,
        budget_tokens: budget,
        pack: &redacted_pack,
        goal: goal.as_ref(),
        plan: plan.as_ref(),
        session: session.as_ref(),
        stale: &stale,
    });
    let data = memnoth_engine::audit::redact_value(&data);
    let markdown = data["markdown"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| memnoth_engine::redact(&markdown));

    let mut data = data;
    if let Some(path) = output {
        let path = Path::new(path);
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|error| {
                ErrorOutcome::new(
                    ExitCode::Unexpected,
                    "failed to create the handoff output directory",
                )
                .with_cause(error.to_string())
                .with_fix("choose a writable --output path")
            })?;
        }
        let tmp = path.with_extension(format!(
            "{}.tmp-{}",
            path.extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("md"),
            std::process::id()
        ));
        std::fs::write(&tmp, markdown.as_bytes()).map_err(|error| {
            ErrorOutcome::new(ExitCode::Unexpected, "failed to write the handoff packet")
                .with_cause(error.to_string())
                .with_fix("choose a writable --output path")
        })?;
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
        std::fs::rename(&tmp, path).map_err(|error| {
            let _ = std::fs::remove_file(&tmp);
            ErrorOutcome::new(
                ExitCode::Unexpected,
                "failed to move the handoff packet into place",
            )
            .with_cause(error.to_string())
            .with_fix("choose a writable --output path")
        })?;
        let path_text = path.display().to_string().replace('\\', "/");
        data["output_path"] = json!(path_text);
        data["output_bytes"] = json!(markdown.len());
        let used = data["used_tokens"].as_u64().unwrap_or(0);
        let budget_tokens = data["budget_tokens"].as_u64().unwrap_or(0);
        let items = data["context"]["item_count"].as_u64().unwrap_or(0);
        let citations = data["citations"].as_array().map(Vec::len).unwrap_or(0);
        let omitted = data["context"]["omitted_count"].as_u64().unwrap_or(0);
        let text = format!(
            "handoff packet written to {path_text} ({} bytes)\n  task: {task_text}\n  context: {items} item(s), {citations} citation(s), {omitted} omitted\n  budget: {used}/{budget_tokens} tokens",
            markdown.len()
        );
        Ok(Outcome::new("handoff", text, data))
    } else {
        Ok(Outcome::new("handoff", markdown, data))
    }
}
