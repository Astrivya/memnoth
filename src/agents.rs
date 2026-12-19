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

/// `mn agents run <task>` — run a headless agent task.
fn run_agent(ctx: &AppContext, args: &AgentRunArgs) -> Result<Outcome, ErrorOutcome> {
    let coord = Coord::open(&ctx.coord_path()).map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    // Create a session for this agent run.
    let session_id = coord
        .join(
            "agent",
            std::process::id() as i32,
            &ctx.root.display().to_string(),
        )
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    // Create a task on the shared board.
    let task_id = coord
        .task_create(&args.task, &args.task, None)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    // Create a worker bound to the session and task.
    let worker = coord
        .worker_create("agent", &session_id, &args.task)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    // The session was joined under this short-lived process's pid. Leaving it
    // now keeps `agents list` from showing an "in progress" session whose
    // process is already gone. The worker row keeps its `session_id`.
    coord
        .leave(&session_id)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;

    let data = json!({
        "session_id": session_id,
        "task_id": task_id,
        "worker_id": worker.id,
        "status": worker.status.as_str(),
        "started_at": worker.started_at,
    });

    // Nothing executes a headless worker yet: it is created `pending` and stays
    // there. Say exactly that, in the same word the JSON status carries, rather
    // than "running".
    Ok(Outcome::new(
        "agents.run",
        format!(
            "agent {id} {status}: {task}\n\
             no runner executes headless agents yet, so it stays {status}; \
             check it with `mn agents result {id}`",
            id = worker.id,
            status = worker.status.as_str(),
            task = args.task,
        ),
        data,
    ))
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
    fn run_reports_the_status_it_stored_and_leaves_no_ghost_session() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());

        let outcome = run_agent(&ctx, &run_args("write hello.txt")).unwrap();

        let status = outcome.data["status"].as_str().unwrap();
        assert_eq!(status, "pending");
        assert!(
            !outcome.text.contains("running"),
            "nothing runs the worker, so the text must not say it is running: {}",
            outcome.text
        );
        assert!(
            outcome.text.contains(status),
            "the text names the same status the JSON stores: {}",
            outcome.text
        );

        let coord = Coord::open(&ctx.coord_path()).unwrap();
        assert!(
            coord.status().unwrap().is_empty(),
            "the short-lived session must be left, not shown as in progress"
        );
        let workers = coord.worker_list(None).unwrap();
        assert_eq!(workers.len(), 1, "the queued worker is still recorded");
        assert_eq!(workers[0].id, outcome.data["worker_id"].as_str().unwrap());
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
