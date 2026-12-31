//! Headless agents: `mn agents list|run|result|unpack`.
//!
//! Runs agents outside the session TUI against the coordination room, with
//! `--json` output for scripts.

use anyhow::Result;
use memnoth_coord::{Coord, WorkerRow, WorkerStatus};
use serde_json::json;

use crate::cli::{
    AgentListArgs, AgentResultArgs, AgentRunArgs, AgentUnpackArgs, AgentsArgs, AgentsCommand,
};
use crate::context::AppContext;
use crate::output::{ErrorOutcome, Outcome};

/// One-line roll-up of the headless-agent board, built only from each worker's
/// `status`. Pure: no I/O, no clock, no state beyond the slice. Counts saturate.
fn worker_summary(workers: &[WorkerRow]) -> String {
    let mut pending = 0usize;
    let mut running = 0usize;
    let mut done = 0usize;
    let mut failed = 0usize;
    let mut cancelled = 0usize;
    for worker in workers {
        match worker.status {
            WorkerStatus::Pending => pending = pending.saturating_add(1),
            WorkerStatus::Running => running = running.saturating_add(1),
            WorkerStatus::Done => done = done.saturating_add(1),
            WorkerStatus::Failed => failed = failed.saturating_add(1),
            WorkerStatus::Cancelled => cancelled = cancelled.saturating_add(1),
        }
    }
    format!(
        "{} agents: {} {}, {} {}, {} {}, {} {}, {} {}",
        workers.len(),
        pending,
        WorkerStatus::Pending.as_str(),
        running,
        WorkerStatus::Running.as_str(),
        done,
        WorkerStatus::Done.as_str(),
        failed,
        WorkerStatus::Failed.as_str(),
        cancelled,
        WorkerStatus::Cancelled.as_str(),
    )
}

/// Run the agents command.
pub fn run(ctx: &AppContext, args: &AgentsArgs) -> Result<Outcome, ErrorOutcome> {
    match &args.action {
        AgentsCommand::List(args) => list(ctx, args),
        AgentsCommand::Run(args) => run_agent(ctx, args),
        AgentsCommand::Result(args) => result(ctx, args),
        AgentsCommand::Unpack(args) => unpack(ctx, args),
    }
}

/// `mn agents list` — list headless agents in the coordination room.
fn list(ctx: &AppContext, _args: &AgentListArgs) -> Result<Outcome, ErrorOutcome> {
    let coord = Coord::open(&ctx.coord_path()).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let workers = coord
        .worker_list(None)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let sessions = coord.status().map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    let data = json!({
        "workers": workers,
        "sessions": sessions,
    });

    let mut lines: Vec<String> = Vec::new();
    if !workers.is_empty() {
        lines.push(worker_summary(&workers));
    }
    for w in &workers {
        lines.push(format!(
            "{}  {}  {}  {}",
            w.id,
            w.name,
            w.status.as_str(),
            w.task
        ));
    }
    if lines.is_empty() {
        lines.push("No agents.".to_string());
    }

    Ok(Outcome::new("agents.list", lines.join("\n"), data))
}

/// `mn agents run <task>` — run one headless worker and record it on the
/// coordination board so `agents list` / `agents result` can see it.
fn run_agent(ctx: &AppContext, args: &AgentRunArgs) -> Result<Outcome, ErrorOutcome> {
    if args.task.trim().is_empty() {
        return Err(ErrorOutcome::usage("agents run needs a task")
            .with_fix("usage: mn agents run \"<task>\""));
    }
    let settings = crate::provider::Settings::load(&ctx.config).map_err(|error| {
        ErrorOutcome::usage(format!("model config: {error:#}"))
            .with_fix("run `mn doctor` to see the provider settings")
    })?;
    if !settings.ready() {
        return Err(ErrorOutcome::auth("no model configured").with_fix(format!(
            "export {} or run `mn connect add`",
            settings.key_hint()
        )));
    }

    let coord = Coord::open(&ctx.coord_path()).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let session_id = format!("agents-run-{}", std::process::id());
    let worker = coord
        .worker_create("general-purpose", &session_id, &args.task)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    coord
        .worker_start(&worker.id)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    let mut toolbox = crate::provider::Toolbox::new(ctx);
    let spec = toolbox
        .resolve_delegate_spec("general-purpose")
        .map_err(|message| {
            ErrorOutcome::usage(message)
                .with_fix("use a built-in agent, or add a spec under .memnoth/agents")
        })?;
    let outcome = match toolbox.run_delegate_prepared(&spec, &args.task, Some(settings)) {
        Ok(outcome) => outcome,
        Err(error) => {
            let message = format!("{error:#}");
            let _ = coord.worker_fail(&worker.id, &message);
            return Err(crate::ask::provider_failure(
                &error,
                &format!("mn agents run {:?}", args.task),
            ));
        }
    };
    coord
        .worker_complete(&worker.id, &outcome.text)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    let text = format!(
        "{}\n\nagent: {} ({})\nmodel: {} — {}\nusage: {} tool call(s)\nlog: {}",
        outcome.text,
        outcome.name,
        worker.id,
        outcome.model,
        outcome.provider,
        outcome.tool_calls,
        outcome.log_path.display(),
    );
    let data = json!({
        "agent_id": worker.id,
        "agent": outcome.name,
        "task": outcome.task,
        "status": "done",
        "result": outcome.text,
        "model": outcome.model,
        "provider": outcome.provider,
        "tool_calls": outcome.tool_calls,
        "log": outcome.log_path.display().to_string(),
    });
    Ok(Outcome::new("agents.run", text, data))
}

/// The refusal for an id no agent in the coordination room carries.
fn unknown_agent(id: &str) -> ErrorOutcome {
    ErrorOutcome::not_found(format!("agent {id} not found"))
        .with_fix("list agent ids with `mn agents list`")
}

/// `mn agents result <id>` — show an agent's result.
fn result(ctx: &AppContext, args: &AgentResultArgs) -> Result<Outcome, ErrorOutcome> {
    let coord = Coord::open(&ctx.coord_path()).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let workers = coord
        .worker_list(None)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    let worker = workers
        .into_iter()
        .find(|w| w.id == args.id)
        .ok_or_else(|| unknown_agent(&args.id))?;

    let data = json!({
        "worker_id": worker.id,
        "task": worker.task,
        "status": worker.status.as_str(),
        "result": worker.result,
        "error": worker.error,
        "completed_at": worker.completed_at,
    });

    let text = match worker.status {
        memnoth_coord::WorkerStatus::Done => format!(
            "agent {} ({}): done\n{}",
            worker.id,
            worker.task,
            worker.result.as_deref().unwrap_or("(no result)")
        ),
        memnoth_coord::WorkerStatus::Failed => format!(
            "agent {} ({}): failed\n{}",
            worker.id,
            worker.task,
            worker.error.as_deref().unwrap_or("(no error)")
        ),
        status => format!("agent {} ({}): {}", worker.id, worker.task, status.as_str()),
    };

    Ok(Outcome::new("agents.result", text, data))
}

/// `mn agents unpack <id>` — unpack an agent's result artifacts.
fn unpack(ctx: &AppContext, args: &AgentUnpackArgs) -> Result<Outcome, ErrorOutcome> {
    let coord = Coord::open(&ctx.coord_path()).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let workers = coord
        .worker_list(None)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    let worker = workers
        .into_iter()
        .find(|w| w.id == args.id)
        .ok_or_else(|| unknown_agent(&args.id))?;

    unpack_worker(&worker)
}

/// What `unpack` answers for one existing worker. Pure, so every state can be
/// tested without a coordination database.
fn unpack_worker(worker: &WorkerRow) -> Result<Outcome, ErrorOutcome> {
    // The agent exists, so "not found" (exit 4) would tell a script the id is
    // wrong. An agent that has not finished is a state conflict (exit 6) and
    // says which state it is in; a failed one carries its error.
    let result = match (&worker.status, worker.result.as_deref()) {
        (WorkerStatus::Done, Some(result)) => result,
        (WorkerStatus::Failed, _) => {
            let error = ErrorOutcome::conflict(format!(
                "agent {id} failed, so it has no result to unpack",
                id = worker.id
            ))
            .with_fix(format!("see why with `mn agents result {}`", worker.id));
            return Err(match worker.error.as_deref() {
                Some(cause) => error.with_cause(cause),
                None => error,
            });
        }
        (WorkerStatus::Done, None) => {
            return Err(ErrorOutcome::conflict(format!(
                "agent {id} finished without recording a result",
                id = worker.id
            ))
            .with_fix(format!("inspect it with `mn agents result {}`", worker.id)));
        }
        (status, _) => {
            return Err(ErrorOutcome::conflict(format!(
                "agent {id} is {status}, so it has no result to unpack yet",
                id = worker.id,
                status = status.as_str()
            ))
            .with_fix(format!(
                "check its status with `mn agents result {}`",
                worker.id
            )));
        }
    };

    let data = json!({
        "worker_id": worker.id,
        "task": worker.task,
        "result": result,
    });

    Ok(Outcome::new(
        "agents.unpack",
        format!("agent {} result: {}\n", worker.id, result),
        data,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use memnoth_coord::WorkerStatus::{Cancelled, Done, Failed, Pending, Running};

    fn row(status: WorkerStatus) -> WorkerRow {
        WorkerRow {
            id: "w".to_string(),
            name: "agent".to_string(),
            session_id: "s".to_string(),
            task: "task".to_string(),
            status,
            started_at: 0,
            completed_at: None,
            result: None,
            error: None,
        }
    }

    fn scratch_context(dir: &std::path::Path) -> AppContext {
        let home = dir.join(".memnoth");
        std::fs::create_dir_all(&home).unwrap();
        AppContext {
            root: dir.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: true,
            home: home.clone(),
            vault_path: home.join("vault.db"),
            namespace: "default".into(),
            graph_path: home.join("graph.db"),
            sessions_dir: dir.join("sessions"),
            config_path: dir.join("config.toml"),
            exe_path: std::path::PathBuf::from("memnoth"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
        }
    }

    fn run_args(task: &str) -> AgentRunArgs {
        AgentRunArgs {
            task: task.to_string(),
            json: false,
        }
    }

    #[test]
    fn run_rejects_an_empty_task() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());
        let error = run_agent(&ctx, &run_args("   ")).unwrap_err();
        assert_eq!(error.code, crate::output::ExitCode::Usage as u8);
    }

    #[test]
    fn unpack_tells_an_unfinished_agent_apart_from_an_unknown_id() {
        let not_found = crate::output::ExitCode::NotFound as u8;
        let conflict = crate::output::ExitCode::Conflict as u8;

        // An unknown id is the only "not found", and it says where ids live.
        let unknown = unknown_agent("nope");
        assert_eq!(unknown.code, not_found);
        assert!(unknown.fix.as_deref().unwrap().contains("mn agents list"));

        // An agent that exists but has not finished is a conflict naming its
        // state, never exit 4.
        for status in [Pending, Running, Cancelled] {
            let error = unpack_worker(&row(status)).unwrap_err();
            assert_eq!(error.code, conflict, "{status:?}");
            assert!(error.message.contains(status.as_str()), "{}", error.message);
            assert!(
                error.fix.as_deref().unwrap().contains("mn agents result w"),
                "{status:?}"
            );
        }

        // A failed agent carries its error instead of hiding it.
        let mut failed = row(Failed);
        failed.error = Some("provider returned 402".to_string());
        let error = unpack_worker(&failed).unwrap_err();
        assert_eq!(error.code, conflict);
        assert_eq!(error.cause.as_deref(), Some("provider returned 402"));

        // Done without a result is still not "not found".
        assert_eq!(unpack_worker(&row(Done)).unwrap_err().code, conflict);

        // Done with a result unpacks it.
        let mut done = row(Done);
        done.result = Some("hello.txt written".to_string());
        let outcome = unpack_worker(&done).unwrap();
        assert_eq!(outcome.data["result"], "hello.txt written");
    }

    #[test]
    fn worker_summary_counts_zero_mixed_and_terminal_states() {
        for (case, statuses, expected) in [
            (
                "zero",
                vec![],
                "0 agents: 0 pending, 0 running, 0 done, 0 failed, 0 cancelled",
            ),
            (
                "mixed",
                vec![Pending, Running, Done, Running, Failed],
                "5 agents: 1 pending, 2 running, 1 done, 1 failed, 0 cancelled",
            ),
            (
                "terminal",
                vec![Done, Done, Failed, Cancelled],
                "4 agents: 0 pending, 0 running, 2 done, 1 failed, 1 cancelled",
            ),
        ] {
            let workers: Vec<WorkerRow> = statuses.into_iter().map(row).collect();
            assert_eq!(worker_summary(&workers), expected, "{case}");
        }
    }
}
