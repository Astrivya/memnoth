//! Goals and plans: durable per-session state under `$MEMNOTH_HOME/goals/`.
//!
//! A goal is a completion condition that outlives the turn that set it, and a
//! plan is the artifact plan mode works against. Both live in one file per
//! session (`goals/<session>.json`) so `/goal`, `/plan` and the two overlays
//! read the same rows instead of describing a state nothing stored.
//!
//! A goal is evaluated against actual state (a test-run marker, a file, a
//! vault belief or graph symbol) after turns and can also be marked manually.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::context::AppContext;
use crate::session::now_ms;

/// A stable scope key for a workspace root, shared across sessions.
pub fn project_scope(root: &Path) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    root.to_string_lossy().to_lowercase().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Result of evaluating one goal condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalEvaluation {
    /// Whether the condition is currently met.
    pub met: bool,
    /// Why it is met or what is still missing.
    pub detail: String,
}

/// Record the outcome of a test-like command so a "tests pass" goal can be
/// evaluated against a real run rather than guessed.
pub fn record_test_run(root: &Path, command: &str, exit_code: i32, at_ms: i64) {
    let path = test_result_path(root);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(
        path,
        serde_json::json!({
            "command": command,
            "exit": exit_code,
            "at_ms": at_ms,
        })
        .to_string(),
    );
}

fn test_result_path(root: &Path) -> PathBuf {
    crate::context::project_state_dir(root).join("last-test-result.json")
}

fn significant_words(condition: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "all",
        "the",
        "a",
        "an",
        "is",
        "are",
        "be",
        "to",
        "of",
        "for",
        "and",
        "or",
        "with",
        "that",
        "this",
        "it",
        "in",
        "on",
        "has",
        "have",
        "should",
        "must",
        "add",
        "create",
        "implement",
        "update",
        "fix",
        "make",
        "ensure",
        "new",
        "code",
        "file",
        "passes",
        "pass",
        "passing",
        "green",
    ];
    let mut words: Vec<String> = condition
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-')
        .map(|word| word.trim().to_ascii_lowercase())
        .filter(|word| word.len() >= 2 && !STOP.contains(&word.as_str()))
        .collect();
    words.sort();
    words.dedup();
    words
}

/// Evaluate a goal condition against the workspace, vault, graph and test
/// marker. Conservative: a condition is only met when the state actually
/// shows it.
pub fn evaluate(ctx: &AppContext, condition: &str) -> GoalEvaluation {
    let condition = condition.trim();
    if condition.is_empty() {
        return GoalEvaluation {
            met: false,
            detail: "the goal condition is empty".to_string(),
        };
    }
    let lower = condition.to_ascii_lowercase();

    // Explicit "exists <path>" / "file <path>" conditions are exact.
    for prefix in ["exists ", "file exists ", "file "] {
        if let Some(path) = lower.strip_prefix(prefix) {
            let candidate = ctx.root.join(path.trim());
            return GoalEvaluation {
                met: candidate.exists(),
                detail: if candidate.exists() {
                    format!("{} exists", candidate.display())
                } else {
                    format!("{} does not exist yet", candidate.display())
                },
            };
        }
    }

    if lower.contains("test") && (lower.contains("pass") || lower.contains("green")) {
        match std::fs::read_to_string(test_result_path(&ctx.root))
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        {
            Some(result) if result["exit"].as_i64() == Some(0) => {
                return GoalEvaluation {
                    met: true,
                    detail: format!(
                        "last test run exited 0 ({})",
                        result["command"].as_str().unwrap_or("test")
                    ),
                };
            }
            Some(result) => {
                return GoalEvaluation {
                    met: false,
                    detail: format!(
                        "last test run exited {}",
                        result["exit"].as_i64().unwrap_or(-1)
                    ),
                };
            }
            None => {
                return GoalEvaluation {
                    met: false,
                    detail: "no passing test run has been recorded yet".to_string(),
                };
            }
        }
    }

    let words = significant_words(condition);
    if words.is_empty() {
        return GoalEvaluation {
            met: false,
            detail: "no checkable words in the goal condition".to_string(),
        };
    }

    if let Ok(engine) = crate::vault::open_existing(ctx)
        && let Ok(mut statement) = engine.connection().prepare(
            "SELECT e.name, o.content FROM observations o
             JOIN entities e ON e.id = o.entity_id
             WHERE o.valid_to IS NULL AND e.valid_to IS NULL
             ORDER BY o.valid_from DESC, o.id DESC LIMIT 300",
        )
        && let Ok(rows) = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
    {
        for row in rows.flatten() {
            let text = format!("{} {}", row.0, row.1).to_ascii_lowercase();
            if words.iter().all(|word| text.contains(word.as_str())) {
                return GoalEvaluation {
                    met: true,
                    detail: format!("vault belief {} matches the condition", row.0),
                };
            }
        }
    }

    for word in &words {
        if let Ok(hits) = crate::kg::search(ctx, std::slice::from_ref(word), 20) {
            for hit in hits {
                let lower_name = hit.name.to_ascii_lowercase().replace(['_', '-'], " ");
                if words.iter().all(|word| lower_name.contains(word.as_str())) {
                    return GoalEvaluation {
                        met: true,
                        detail: format!("graph symbol {} matches the condition", hit.name),
                    };
                }
            }
        }
    }

    // Last check: does some workspace text file show every significant word?
    if workspace_contains(&ctx.root, &words, 0, &mut 0) {
        return GoalEvaluation {
            met: true,
            detail: "workspace files contain the condition terms".to_string(),
        };
    }
    GoalEvaluation {
        met: false,
        detail: format!(
            "no vault belief, graph symbol or file matches: {}",
            words.join(" ")
        ),
    }
}

fn workspace_contains(root: &Path, words: &[String], depth: usize, seen: &mut usize) -> bool {
    if depth > 4 || *seen >= 200 || words.is_empty() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                "node_modules" | "target" | ".git" | "dist" | "build"
            ) {
                continue;
            }
            if workspace_contains(&path, words, depth + 1, seen) {
                return true;
            }
            continue;
        }
        if *seen >= 200 {
            break;
        }
        if name.ends_with(".lock") || name.ends_with(".png") || name.ends_with(".jpg") {
            continue;
        }
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.len() > 512 * 1024 {
            continue;
        }
        *seen += 1;
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let lower = text.to_ascii_lowercase();
        if words.iter().all(|word| lower.contains(word.as_str())) {
            return true;
        }
    }
    false
}

/// Integer progress toward a completion condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalProgress {
    /// Whole percentage of steps done, saturated at 100.
    pub percent: u32,
    /// Whether the goal is complete; an empty goal is complete.
    pub complete: bool,
}

/// Compute progress from `done` out of `total` without floating point.
///
/// An empty goal (`total == 0`) reports 0% and complete: there is nothing
/// outstanding. `done >= total` saturates the percentage at 100 and marks the
/// goal complete, so an over-count can never report more than 100%.
pub fn goal_progress(done: usize, total: usize) -> GoalProgress {
    if total == 0 {
        return GoalProgress {
            percent: 0,
            complete: true,
        };
    }
    if done >= total {
        return GoalProgress {
            percent: 100,
            complete: true,
        };
    }
    GoalProgress {
        percent: ((done as u128 * 100) / total as u128) as u32,
        complete: false,
    }
}

/// One completion condition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    /// What has to be true for the session to be done.
    pub condition: String,
    /// When it was set (ms since the epoch).
    pub set_ms: i64,
    /// Whether a person marked the condition met.
    #[serde(default)]
    pub done: bool,
}

/// One plan artifact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// The task the plan is for; empty when plan mode was entered bare.
    pub task: String,
    /// Steps recorded against the task, in order.
    pub steps: Vec<String>,
    /// When the plan was created (ms since the epoch).
    pub created_ms: i64,
}

/// Everything stored for one session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The active completion condition.
    pub goal: Option<Goal>,
    /// The plan artifact.
    pub plan: Option<Plan>,
}

/// The per-session goal and plan directory.
#[derive(Debug, Clone)]
pub struct GoalStore {
    dir: PathBuf,
}

impl GoalStore {
    /// Point the store at `$MEMNOTH_HOME/goals`.
    pub fn new(home: &Path) -> Self {
        Self {
            dir: home.join("goals"),
        }
    }

    fn path(&self, session: &str) -> PathBuf {
        self.dir.join(format!("{session}.json"))
    }

    /// Read one session's record; a session nothing wrote has an empty one.
    pub fn record(&self, session: &str) -> Result<Record> {
        let path = self.path(session);
        if !path.is_file() {
            return Ok(Record::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("cannot parse {}", path.display()))
    }

    /// Set (or replace) the goal for `session`.
    pub fn set_goal(&self, session: &str, condition: &str) -> Result<Record> {
        let mut record = self.record(session)?;
        record.goal = Some(Goal {
            condition: condition.trim().to_string(),
            set_ms: now_ms(),
            done: false,
        });
        self.save(session, &record)?;
        Ok(record)
    }

    /// Clear the goal for `session`.
    pub fn clear_goal(&self, session: &str) -> Result<Record> {
        let mut record = self.record(session)?;
        record.goal = None;
        self.save(session, &record)?;
        Ok(record)
    }

    /// Mark the goal met (or reopen it). Refuses when no goal is set: a
    /// completion flag on nothing is a state nobody can explain later.
    pub fn mark_goal(&self, session: &str, done: bool) -> Result<Record> {
        let mut record = self.record(session)?;
        let goal = record.goal.as_mut().ok_or_else(|| {
            anyhow::anyhow!("no goal set for {session} — /goal <condition> sets one")
        })?;
        goal.done = done;
        self.save(session, &record)?;
        Ok(record)
    }

    /// Append one step to the plan, creating the plan on first use.
    pub fn add_step(&self, session: &str, step: &str) -> Result<Record> {
        let mut record = self.ensure_plan(session)?;
        let plan = record
            .plan
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("no plan for {session}"))?;
        plan.steps.push(step.trim().to_string());
        self.save(session, &record)?;
        Ok(record)
    }

    /// Read the plan, creating an empty one on first use.
    ///
    /// Plan mode is a place to work, so entering it has to leave a row behind;
    /// the task stays empty until something supplies one.
    pub fn ensure_plan(&self, session: &str) -> Result<Record> {
        let mut record = self.record(session)?;
        if record.plan.is_none() {
            record.plan = Some(Plan {
                task: String::new(),
                steps: Vec::new(),
                created_ms: now_ms(),
            });
            self.save(session, &record)?;
        }
        Ok(record)
    }

    fn shared_key(scope: &str) -> String {
        format!("_project-{scope}")
    }

    /// Read a session's record with the project-shared fallback: a goal or
    /// plan set in another session of the same project is visible here.
    pub fn record_scoped(&self, session: &str, scope: &str) -> Result<Record> {
        let mut record = self.record(session)?;
        let shared = self.record(&Self::shared_key(scope))?;
        if record.goal.is_none() {
            record.goal = shared.goal;
        }
        if record.plan.is_none() {
            record.plan = shared.plan;
        }
        Ok(record)
    }

    fn save_scoped(&self, session: &str, scope: &str, record: &Record) -> Result<()> {
        self.save(session, record)?;
        self.save(&Self::shared_key(scope), record)
    }

    pub fn set_goal_scoped(&self, session: &str, scope: &str, condition: &str) -> Result<Record> {
        let mut record = self.record_scoped(session, scope)?;
        record.goal = Some(Goal {
            condition: condition.trim().to_string(),
            set_ms: now_ms(),
            done: false,
        });
        self.save_scoped(session, scope, &record)?;
        Ok(record)
    }

    pub fn clear_goal_scoped(&self, session: &str, scope: &str) -> Result<Record> {
        let mut record = self.record_scoped(session, scope)?;
        record.goal = None;
        self.save_scoped(session, scope, &record)?;
        Ok(record)
    }

    pub fn mark_goal_scoped(&self, session: &str, scope: &str, done: bool) -> Result<Record> {
        let mut record = self.record_scoped(session, scope)?;
        let goal = record.goal.as_mut().ok_or_else(|| {
            anyhow::anyhow!("no goal set for {session} - /goal <condition> sets one")
        })?;
        goal.done = done;
        self.save_scoped(session, scope, &record)?;
        Ok(record)
    }

    pub fn ensure_plan_scoped(&self, session: &str, scope: &str) -> Result<Record> {
        let mut record = self.record_scoped(session, scope)?;
        if record.plan.is_none() {
            record.plan = Some(Plan {
                task: String::new(),
                steps: Vec::new(),
                created_ms: now_ms(),
            });
            self.save_scoped(session, scope, &record)?;
        }
        Ok(record)
    }

    pub fn add_step_scoped(&self, session: &str, scope: &str, step: &str) -> Result<Record> {
        let mut record = self.ensure_plan_scoped(session, scope)?;
        let plan = record
            .plan
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("no plan for {session}"))?;
        plan.steps.push(step.trim().to_string());
        self.save_scoped(session, scope, &record)?;
        Ok(record)
    }

    /// Replace the plan artifact with a generated task and ordered steps.
    pub fn set_plan_scoped(
        &self,
        session: &str,
        scope: &str,
        task: &str,
        steps: &[String],
    ) -> Result<Record> {
        let mut record = self.record_scoped(session, scope)?;
        record.plan = Some(Plan {
            task: task.trim().to_string(),
            steps: steps.to_vec(),
            created_ms: record
                .plan
                .as_ref()
                .map(|plan| plan.created_ms)
                .filter(|created| *created > 0)
                .unwrap_or_else(now_ms),
        });
        self.save_scoped(session, scope, &record)?;
        Ok(record)
    }

    /// Evaluate the active goal for `session` and mark it done when met.
    /// Returns `None` when no goal is set.
    pub fn evaluate_scoped(
        &self,
        ctx: &AppContext,
        session: &str,
        scope: &str,
    ) -> Result<Option<GoalEvaluation>> {
        let record = self.record_scoped(session, scope)?;
        let Some(goal) = record.goal else {
            return Ok(None);
        };
        if goal.done {
            return Ok(Some(GoalEvaluation {
                met: true,
                detail: "already marked done".to_string(),
            }));
        }
        let evaluation = evaluate(ctx, &goal.condition);
        if evaluation.met {
            self.mark_goal_scoped(session, scope, true)?;
        }
        Ok(Some(evaluation))
    }

    fn save(&self, session: &str, record: &Record) -> Result<()> {
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("cannot create {}", self.dir.display()))?;
        std::fs::write(self.path(session), serde_json::to_string_pretty(record)?)
            .with_context(|| format!("cannot write {}", self.path(session).display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_progress_empty_is_zero_and_complete() {
        assert_eq!(
            goal_progress(0, 0),
            GoalProgress {
                percent: 0,
                complete: true
            }
        );
    }

    #[test]
    fn goal_progress_partial_is_integer_and_incomplete() {
        assert_eq!(
            goal_progress(1, 4),
            GoalProgress {
                percent: 25,
                complete: false
            }
        );
        assert_eq!(
            goal_progress(1, 3),
            GoalProgress {
                percent: 33,
                complete: false
            }
        );
    }

    #[test]
    fn goal_progress_full_is_100_and_complete() {
        assert_eq!(
            goal_progress(4, 4),
            GoalProgress {
                percent: 100,
                complete: true
            }
        );
    }

    #[test]
    fn goal_progress_over_saturates_at_100() {
        assert_eq!(
            goal_progress(7, 4),
            GoalProgress {
                percent: 100,
                complete: true
            }
        );
    }

    #[test]
    fn a_goal_survives_a_new_store_instance() {
        let home = tempfile::tempdir().unwrap();
        GoalStore::new(home.path())
            .set_goal("payments", "all tests pass")
            .unwrap();

        let record = GoalStore::new(home.path()).record("payments").unwrap();
        assert_eq!(
            record.goal.as_ref().map(|goal| goal.condition.as_str()),
            Some("all tests pass")
        );
    }

    #[test]
    fn clearing_removes_only_the_goal() {
        let home = tempfile::tempdir().unwrap();
        let store = GoalStore::new(home.path());
        store.set_goal("payments", "green build").unwrap();
        store.clear_goal("payments").unwrap();
        assert!(store.record("payments").unwrap().goal.is_none());
    }

    #[test]
    fn entering_plan_mode_leaves_a_row_and_is_idempotent() {
        let home = tempfile::tempdir().unwrap();
        let store = GoalStore::new(home.path());
        let first = store.ensure_plan("payments").unwrap();
        let second = store.ensure_plan("payments").unwrap();
        assert!(first.plan.is_some());
        assert_eq!(first.plan, second.plan, "a second visit keeps the plan");
        assert_eq!(second.plan.unwrap().steps.len(), 0);
    }

    #[test]
    fn steps_append_in_order_and_persist() {
        let home = tempfile::tempdir().unwrap();
        let store = GoalStore::new(home.path());
        store.add_step("payments", "  read login.rs  ").unwrap();
        store.add_step("payments", "add the test").unwrap();
        let record = GoalStore::new(home.path()).record("payments").unwrap();
        assert_eq!(
            record.plan.unwrap().steps,
            vec!["read login.rs".to_string(), "add the test".to_string()]
        );
    }

    #[test]
    fn marking_done_requires_a_goal_and_sticks() {
        let home = tempfile::tempdir().unwrap();
        let store = GoalStore::new(home.path());
        assert!(store.mark_goal("payments", true).is_err());
        store.set_goal("payments", "green build").unwrap();
        store.mark_goal("payments", true).unwrap();
        assert!(
            GoalStore::new(home.path())
                .record("payments")
                .unwrap()
                .goal
                .unwrap()
                .done
        );
    }

    #[test]
    fn sessions_keep_separate_records() {
        let home = tempfile::tempdir().unwrap();
        let store = GoalStore::new(home.path());
        store.set_goal("payments", "green").unwrap();
        assert!(store.record("other").unwrap().goal.is_none());
    }

    #[test]
    fn scoped_goals_and_plans_are_visible_from_another_session() {
        let home = tempfile::tempdir().unwrap();
        let store = GoalStore::new(home.path());
        store
            .set_goal_scoped("payments", "scope-a", "all tests pass")
            .unwrap();
        let seen = store.record_scoped("other", "scope-a").unwrap();
        assert_eq!(
            seen.goal.as_ref().map(|goal| goal.condition.as_str()),
            Some("all tests pass")
        );
        assert!(
            store
                .record_scoped("other", "scope-b")
                .unwrap()
                .goal
                .is_none()
        );
        store
            .set_plan_scoped("payments", "scope-a", "brief", &["step one".into()])
            .unwrap();
        assert_eq!(
            store
                .record_scoped("other", "scope-a")
                .unwrap()
                .plan
                .unwrap()
                .steps,
            vec!["step one".to_string()]
        );
    }

    #[test]
    fn evaluator_checks_files_vault_and_test_marker() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join(".memnoth");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = AppContext {
            root: dir.path().to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: true,
            home: home.clone(),
            vault_path: home.join("vault.db"),
            namespace: "default".into(),
            graph_path: home.join("graph.db"),
            sessions_dir: dir.path().join("sessions"),
            config_path: dir.path().join("config.toml"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        };
        let missing = evaluate(&ctx, "exists ready.txt");
        assert!(!missing.met);
        std::fs::write(dir.path().join("ready.txt"), "ok").unwrap();
        assert!(evaluate(&ctx, "exists ready.txt").met);

        assert!(!evaluate(&ctx, "all tests pass").met);
        record_test_run(dir.path(), "cargo test", 0, now_ms());
        let passed = evaluate(&ctx, "all tests pass");
        assert!(passed.met, "{passed:?}");
        record_test_run(dir.path(), "cargo test", 1, now_ms());
        assert!(!evaluate(&ctx, "all tests pass").met);
    }
}
