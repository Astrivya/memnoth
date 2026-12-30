//! `/goal [condition | clear]` — the session's completion condition.
//!
//! The condition is stored under `$MEMNOTH_HOME/goals/<session>.json` by
//! [`crate::goals::GoalStore`], so it survives the turn that set it and the
//! overlay reads the same row this verb wrote. The evaluator that would check
//! it after each turn does not exist, and nothing here claims it ran.

use anyhow::Result;
use serde_json::json;

use crate::checkpoint::latest_session;
use crate::context::AppContext;
use crate::goals::{GoalStore, project_scope};
use crate::output::{ErrorOutcome, Outcome};

/// `/goal [condition | clear]`.
pub fn run(ctx: &AppContext, condition: Option<&str>) -> Result<Outcome, ErrorOutcome> {
    goal(ctx, condition).map_err(|error| ErrorOutcome::from_anyhow(&error))
}

fn goal(ctx: &AppContext, condition: Option<&str>) -> Result<Outcome> {
    let session = latest_session(&ctx.sessions_dir)
        .unwrap_or_else(|_| crate::session::DEFAULT_SESSION.to_string());
    let scope = project_scope(&ctx.root);
    let store = GoalStore::new(&ctx.home);

    let mut record = match condition.map(str::trim) {
        None | Some("") => store.record_scoped(&session, &scope)?,
        Some("clear") => store.clear_goal_scoped(&session, &scope)?,
        Some("done") => store.mark_goal_scoped(&session, &scope, true)?,
        Some("reopen") => store.mark_goal_scoped(&session, &scope, false)?,
        Some(condition) => store.set_goal_scoped(&session, &scope, condition)?,
    };
    let mut evaluation_detail = None;
    if record.goal.as_ref().is_some_and(|goal| !goal.done) {
        if let Some(evaluation) = store.evaluate_scoped(ctx, &session, &scope)? {
            evaluation_detail = Some(evaluation.detail.clone());
            if evaluation.met {
                record = store.record_scoped(&session, &scope)?;
            }
        }
    }

    let text = match &record.goal {
        Some(goal) if goal.done => format!(
            "goal for {session}: {} — done\n  evaluated: {}\n  stored in ~/.memnoth/goals/{session}.json\n  /goal reopen reopens it",
            goal.condition,
            evaluation_detail
                .as_deref()
                .unwrap_or("met by evaluation or marked manually")
        ),
        Some(goal) => format!(
            "goal for {session}: {}\n  evaluation: {}\n  stored in ~/.memnoth/goals/{session}.json\n  /goal done marks it met; evaluation also runs after each turn",
            goal.condition,
            evaluation_detail.as_deref().unwrap_or("not evaluated")
        ),
        None => format!("no goal set for {session} — /goal <condition> sets one"),
    };

    Ok(Outcome::new(
        "goal",
        text,
        json!({
            "verb": "goal",
            "available": true,
            "session": session,
            "condition": record.goal.as_ref().map(|goal| goal.condition.clone()),
            "done": record.goal.as_ref().map(|goal| goal.done).unwrap_or(false),
            "evaluator": true,
            "evaluation": evaluation_detail,
            "shared": true,
        }),
    ))
}
