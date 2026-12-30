//! `/plan` — plan mode, brief-to-plan generation and verification against the
//! workspace, vault and code graph.
//!
//! Plans live in the project-shared [`crate::goals::GoalStore`] scope so a
//! plan set in one session is visible in the next, and a generated plan is
//! checked against what the workspace actually contains.

use anyhow::Result;
use serde_json::json;

use crate::checkpoint::latest_session;
use crate::context::AppContext;
use crate::design_brief;
use crate::goals::{GoalStore, evaluate, project_scope};
use crate::output::{ErrorOutcome, Outcome};

/// `/plan [--name NAME]`.
pub fn run(
    ctx: &AppContext,
    name: Option<&str>,
    step: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    plan(ctx, name, step).map_err(|error| ErrorOutcome::from_anyhow(&error))
}

fn session_name(ctx: &AppContext, name: Option<&str>) -> String {
    name.map(str::to_string).unwrap_or_else(|| {
        latest_session(&ctx.sessions_dir)
            .unwrap_or_else(|_| crate::session::DEFAULT_SESSION.to_string())
    })
}

fn plan(ctx: &AppContext, name: Option<&str>, step: Option<&str>) -> Result<Outcome> {
    let session = match name {
        Some(name) => name.to_string(),
        None => latest_session(&ctx.sessions_dir)?,
    };
    let scope = project_scope(&ctx.root);
    let store = GoalStore::new(&ctx.home);
    let record = match step.map(str::trim).filter(|step| !step.is_empty()) {
        Some(step) => store.add_step_scoped(&session, &scope, step)?,
        None => store.ensure_plan_scoped(&session, &scope)?,
    };
    let plan = record.plan.unwrap_or_default();

    let mut lines = vec![format!(
        "plan mode for {session} — read-only ({} steps recorded){}",
        plan.steps.len(),
        if step.is_some() { ", step added" } else { "" }
    )];
    if plan.task.is_empty() {
        lines.push("  task: none recorded".to_string());
    } else {
        lines.push(format!("  task: {}", plan.task));
    }
    for step in &plan.steps {
        lines.push(format!("  - {step}"));
    }
    lines.push(format!("  artifact: ~/.memnoth/goals/{session}.json"));

    Ok(Outcome::new(
        "plan",
        lines.join("\n"),
        json!({
            "verb": "plan",
            "available": true,
            "session": session,
            "task": plan.task,
            "steps": plan.steps,
            "mode": "read-only",
            "shared": true,
        }),
    ))
}

/// Deterministic structured steps derived from a prose design brief.
pub fn steps_from_brief(brief: &str) -> Vec<String> {
    let facts = design_brief::brief_facts(brief);
    let lower = brief.to_ascii_lowercase();
    let mut steps: Vec<String> = Vec::new();
    let push = |steps: &mut Vec<String>, step: String| {
        if !steps.iter().any(|existing| existing == &step) {
            steps.push(step);
        }
    };
    for fact in &facts {
        let (label, value) = fact.split_once(':').unwrap_or(("brief", fact));
        match label {
            "brand colors" => push(
                &mut steps,
                format!("Apply brand colors from the brief: {}", value.trim()),
            ),
            "typography" => push(
                &mut steps,
                format!("Apply typography from the brief: {}", value.trim()),
            ),
            "seo metadata" => push(
                &mut steps,
                format!("Add SEO metadata required by the brief: {}", value.trim()),
            ),
            _ => {}
        }
    }
    if !steps
        .iter()
        .any(|step| step.starts_with("Apply brand colors") || step.starts_with("Add SEO"))
    {
        push(
            &mut steps,
            format!("Implement the design brief: {}", brief.trim()),
        );
    }
    for sentence in brief.split(['.', ';', '\n']) {
        let sentence = sentence.trim();
        if sentence.is_empty() {
            continue;
        }
        let s = sentence.to_ascii_lowercase();
        if s.contains("page")
            || s.contains("feature")
            || s.contains("portfolio")
            || s.contains("contact")
        {
            push(&mut steps, format!("Implement page/feature: {sentence}"));
        }
    }
    if lower.contains("e-commerce")
        || lower.contains("ecommerce")
        || lower.contains("shop")
        || lower.contains("cart")
    {
        push(
            &mut steps,
            "Implement storefront, cart and checkout flow".to_string(),
        );
    }
    if steps.is_empty() {
        steps.push(format!("Implement the design brief: {}", brief.trim()));
    }
    steps
}

/// `plan generate --brief <text>` — capture the brief in the vault, write a
/// structured plan, and verify it against the current workspace.
pub fn generate(
    ctx: &AppContext,
    name: Option<&str>,
    brief: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    let brief = brief
        .map(str::trim)
        .filter(|brief| !brief.is_empty())
        .ok_or_else(|| {
            ErrorOutcome::usage("plan generate needs a design brief")
                .with_fix("run `memnoth plan generate --brief \"<brief>\"`")
        })?;
    let facts = design_brief::store(ctx, brief).map_err(|message| ErrorOutcome::usage(message))?;
    let steps = steps_from_brief(brief);
    let session = session_name(ctx, name);
    let scope = project_scope(&ctx.root);
    let store = GoalStore::new(&ctx.home);
    store
        .set_plan_scoped(&session, &scope, brief, &steps)
        .map_err(|error| ErrorOutcome::from_anyhow(&error))?;
    let verification = verify_steps(ctx, &steps);

    let mut lines = vec![
        format!("generated plan for {session} — {} steps", steps.len()),
        format!("  brief: {}", brief.lines().next().unwrap_or(brief)),
        format!("  vault: {} design belief(s) recorded", facts.len()),
    ];
    for (index, step) in steps.iter().enumerate() {
        lines.push(format!("  {}. {step}", index + 1));
    }
    if !verification.is_empty() {
        lines.push("  verification: discrepancies found".to_string());
        for issue in &verification {
            lines.push(format!("    - {issue}"));
        }
    } else {
        lines.push(
            "  verification: every step is matched by current workspace/vault state".to_string(),
        );
    }
    Ok(Outcome::new(
        "plan.generate",
        lines.join("\n"),
        json!({
            "verb": "plan.generate",
            "available": true,
            "session": session,
            "task": brief,
            "steps": steps,
            "design_facts": facts,
            "verified": verification.is_empty(),
            "issues": verification,
        }),
    ))
}

fn verify_steps(ctx: &AppContext, steps: &[String]) -> Vec<String> {
    let mut issues = Vec::new();
    for step in steps {
        let evaluation = evaluate(ctx, step);
        if !evaluation.met {
            issues.push(format!(
                "plan requires \"{step}\", but {}",
                evaluation.detail
            ));
        }
    }
    issues
}

/// `plan verify` — check the active plan's steps against workspace state.
pub fn verify(ctx: &AppContext, name: Option<&str>) -> Result<Outcome, ErrorOutcome> {
    let session = session_name(ctx, name);
    let scope = project_scope(&ctx.root);
    let store = GoalStore::new(&ctx.home);
    let record = store
        .record_scoped(&session, &scope)
        .map_err(|error| ErrorOutcome::from_anyhow(&error))?;
    let plan = record.plan.unwrap_or_default();
    let issues = verify_steps(ctx, &plan.steps);
    let text = if plan.steps.is_empty() {
        format!("no plan steps recorded for {session} — /plan generate --brief ... writes one")
    } else if issues.is_empty() {
        format!(
            "plan verified for {session}: all {} step(s) have supporting workspace/vault state",
            plan.steps.len()
        )
    } else {
        let mut lines = vec![format!(
            "plan verification for {session}: {} discrepancy(ies)",
            issues.len()
        )];
        for issue in &issues {
            lines.push(format!("  - {issue}"));
        }
        lines.join("\n")
    };
    Ok(Outcome::new(
        "plan.verify",
        text,
        json!({
            "verb": "plan.verify",
            "session": session,
            "task": plan.task,
            "steps": plan.steps,
            "verified": issues.is_empty(),
            "issues": issues,
        }),
    ))
}

/// Dispatch the `plan` CLI/TUI arguments to show/edit, generate or verify.
pub fn run_args(ctx: &AppContext, args: &crate::cli::PlanArgs) -> Result<Outcome, ErrorOutcome> {
    match args.action.as_deref() {
        Some("generate") => generate(ctx, args.name.as_deref(), args.brief.as_deref()),
        Some("verify") => verify(ctx, args.name.as_deref()),
        _ => run(ctx, args.name.as_deref(), args.step.as_deref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_steps_cover_colors_typography_and_seo() {
        let steps = steps_from_brief(
            "Bold portfolio with black/green/red palette and #22c55e. Use Inter typography. Add SEO metadata for every page.",
        );
        let joined = steps.join("\n");
        assert!(joined.contains("brand colors"), "{joined}");
        assert!(joined.contains("typography"), "{joined}");
        assert!(joined.contains("SEO metadata"), "{joined}");
    }

    #[test]
    fn verify_flags_a_missing_form_implementation() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("contact.tsx"),
            "export default function Contact(){ return <p>info@example.com</p> }",
        )
        .unwrap();
        let ctx = AppContext {
            root: dir.path().to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: true,
            home: dir.path().join(".memnoth"),
            vault_path: dir.path().join(".memnoth/vault.db"),
            namespace: "default".into(),
            graph_path: dir.path().join(".memnoth/graph.db"),
            sessions_dir: dir.path().join("sessions"),
            config_path: dir.path().join("config.toml"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        };
        let issues = verify_steps(&ctx, &["add contact form".to_string()]);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].contains("contact form"), "{issues:?}");
    }
}
