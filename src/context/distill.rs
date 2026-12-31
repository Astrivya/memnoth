//! `mn context distill [--session <name>] [--apply]` — propose candidate
//! beliefs from a session transcript and workspace changes.
//!
//! Dry run by default: proposals are printed with evidence citations and
//! nothing is written. Only `--apply` stores the proposed items, through the
//! same `context remember` path as `mn context remember`, and every applied
//! item carries its observation citation back in the envelope.
//!
//! Bounded transcript subset (documented in the JSON `transcript_subset`):
//! message lines that begin with `decision:`, `lesson:`, `gotcha:`, `fact:` or
//! `remember:` (or `we decided`), session write receipts plus workspace git
//! changes, session approvals/tool mentions of tests, and denied approvals.
//! Free-form prose is not guessed into beliefs.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

use memnoth_session::{Role, Session};
use serde_json::{Value, json};

use crate::context::AppContext;
use crate::output::{ErrorOutcome, Outcome};
use crate::session::SessionStore;

const MAX_PROPOSALS: usize = 5;
const TRANSCRIPT_SUBSET: &str = "bounded: message lines starting with decision:/lesson:/gotcha:/fact:/remember: (or 'we decided'), session write receipts + workspace git changes, test approvals/tool mentions, denied approvals";

struct Draft {
    kind: &'static str,
    text: String,
    confidence: f64,
    evidence: Vec<Value>,
}

fn confidence_for(kind: &str) -> f64 {
    match kind {
        "decision" => 0.8,
        "lesson" => 0.75,
        "gotcha" => 0.7,
        _ => 0.6,
    }
}

fn clip(text: &str, max_chars: usize) -> String {
    let text = memnoth_engine::redact(text.trim());
    if text.chars().count() <= max_chars {
        return text;
    }
    let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", head.trim_end())
}

fn classify(line: &str) -> Option<(&'static str, String)> {
    let trimmed = line.trim().trim_start_matches(['-', '*', '>', '•']).trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    for (prefix, kind) in [
        ("decision:", "decision"),
        ("lesson:", "lesson"),
        ("gotcha:", "gotcha"),
        ("fact:", "fact"),
    ] {
        if lower.starts_with(prefix) {
            let text = trimmed[prefix.len()..].trim();
            if !text.is_empty() {
                return Some((kind, clip(text, 400)));
            }
            return None;
        }
    }
    if lower.starts_with("remember:") {
        let text = trimmed["remember:".len()..].trim();
        if text.is_empty() {
            return None;
        }
        let kind = if lower.contains("decid") {
            "decision"
        } else if lower.contains("gotcha") || lower.contains("beware") {
            "gotcha"
        } else if lower.contains("lesson") || lower.contains("learned") {
            "lesson"
        } else {
            "fact"
        };
        return Some((kind, clip(text, 400)));
    }
    if lower.starts_with("we decided") {
        return Some(("decision", clip(trimmed, 400)));
    }
    None
}

fn git_changed_paths(ctx: &AppContext) -> Vec<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(&ctx.root)
        .args(["diff", "--name-only", "HEAD", "--", "."])
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| line.replace('\\', "/"))
        .collect()
}

fn role_label(role: &Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::System => "system",
        Role::Tool => "tool",
    }
}

fn push_draft(
    drafts: &mut Vec<Draft>,
    seen: &mut BTreeSet<(String, String)>,
    draft: Draft,
) -> bool {
    if drafts.len() >= MAX_PROPOSALS {
        return false;
    }
    let key = (draft.kind.to_string(), draft.text.to_ascii_lowercase());
    if !seen.insert(key) {
        return false;
    }
    drafts.push(draft);
    true
}

fn test_signal(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("cargo test")
        || lower.contains("cargo nextest")
        || lower.contains("pytest")
        || lower.contains("npm test")
        || lower.contains("npm run test")
        || lower.contains("go test")
        || lower.contains("test result:")
}

fn collect_drafts(ctx: &AppContext, session: &Session, name: &str) -> (Vec<Draft>, Value) {
    let mut drafts: Vec<Draft> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut user_messages = 0usize;
    let mut assistant_messages = 0usize;
    let mut tool_messages = 0usize;

    // 1. Explicit marker lines in the transcript, in message order.
    for (index, message) in session.messages.iter().enumerate() {
        match message.role {
            Role::User => user_messages += 1,
            Role::Assistant => assistant_messages += 1,
            Role::Tool => tool_messages += 1,
            Role::System => {}
        }
        if matches!(message.role, Role::Tool | Role::System) {
            continue;
        }
        for line in message.content.lines() {
            let Some((kind, text)) = classify(line) else {
                continue;
            };
            if drafts.len() >= MAX_PROPOSALS {
                break;
            }
            let evidence = json!({
                "citation": format!("session://{name}#msg-{index}"),
                "source": "message",
                "role": role_label(&message.role),
                "at_ms": message.at_ms,
            });
            push_draft(
                &mut drafts,
                &mut seen,
                Draft {
                    kind,
                    text,
                    confidence: confidence_for(kind),
                    evidence: vec![evidence],
                },
            );
        }
    }

    // 2. Test approvals / tool mentions; denied approvals become gotchas.
    let mut test_evidence: Vec<Value> = Vec::new();
    let mut denied_drafts: Vec<Draft> = Vec::new();
    for (index, approval) in session.approvals.iter().enumerate() {
        let evidence = json!({
            "citation": format!("session://{name}#approval-{index}"),
            "source": "approval",
            "tool": approval.tool,
            "subject": memnoth_engine::redact(&approval.subject),
            "rule": approval.rule,
            "approved": approval.approved,
            "at_ms": approval.at_ms,
        });
        if test_signal(&approval.subject) || test_signal(&approval.tool) {
            test_evidence.push(evidence.clone());
        }
        if !approval.approved {
            denied_drafts.push(Draft {
                kind: "gotcha",
                text: clip(
                    &format!(
                        "Approval denied for {}: {} (rule {})",
                        approval.tool, approval.subject, approval.rule
                    ),
                    300,
                ),
                confidence: confidence_for("gotcha"),
                evidence: vec![evidence],
            });
        }
    }
    for (index, message) in session.messages.iter().enumerate() {
        if message.role == Role::Tool && test_signal(&message.content) {
            test_evidence.push(json!({
                "citation": format!("session://{name}#msg-{index}"),
                "source": "tool",
                "role": "tool",
                "at_ms": message.at_ms,
            }));
        }
    }
    for draft in denied_drafts {
        if drafts.len() >= MAX_PROPOSALS {
            break;
        }
        push_draft(&mut drafts, &mut seen, draft);
    }
    if !test_evidence.is_empty() && drafts.len() < MAX_PROPOSALS {
        let evidence = test_evidence[0].clone();
        let subject = evidence["subject"]
            .as_str()
            .or_else(|| evidence["tool"].as_str())
            .unwrap_or("tests");
        let text = clip(&format!("Session {name} ran tests: {subject}"), 300);
        push_draft(
            &mut drafts,
            &mut seen,
            Draft {
                kind: "fact",
                text,
                confidence: confidence_for("fact"),
                evidence: test_evidence.into_iter().take(3).collect(),
            },
        );
    }

    // 3. Changed files: write receipts plus workspace git diff, sorted.
    let mut changed: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for (index, write) in session.writes.iter().enumerate() {
        let path = write.path.replace('\\', "/");
        if path.is_empty() {
            continue;
        }
        let evidence = changed.entry(path.clone()).or_default();
        evidence.push(json!({
            "citation": format!("session://{name}#write-{index}"),
            "source": "write_receipt",
            "path": path,
            "at_ms": write.at_ms,
        }));
        evidence.push(json!({
            "citation": format!("file://{path}"),
            "source": "changed_file",
            "path": path,
        }));
    }
    for path in git_changed_paths(ctx) {
        let evidence = changed.entry(path.clone()).or_default();
        if !evidence
            .iter()
            .any(|row| row["citation"] == json!(format!("file://{path}")))
        {
            evidence.push(json!({
                "citation": format!("file://{path}"),
                "source": "changed_file",
                "path": path,
            }));
        }
    }
    for (path, evidence) in changed {
        if drafts.len() >= MAX_PROPOSALS {
            break;
        }
        let text = clip(&format!("Session {name} changed {path}"), 240);
        push_draft(
            &mut drafts,
            &mut seen,
            Draft {
                kind: "fact",
                text,
                confidence: confidence_for("fact"),
                evidence,
            },
        );
    }

    let tool_calls: u64 = session
        .receipts
        .iter()
        .filter_map(|receipt| receipt.tool_calls)
        .map(u64::from)
        .sum();
    let signals = json!({
        "messages": session.messages.len(),
        "user_messages": user_messages,
        "assistant_messages": assistant_messages,
        "tool_messages": tool_messages,
        "writes": session.writes.len(),
        "approvals": session.approvals.len(),
        "receipts": session.receipts.len(),
        "tool_calls": tool_calls,
        "changed_files": session.writes.len(),
    });
    (drafts, signals)
}

fn render_distill_text(data: &Value) -> String {
    let session = data["session"].as_str().unwrap_or("(none)");
    let mode = if data["dry_run"].as_bool() == Some(true) {
        "dry run — pass --apply to store proposals"
    } else {
        "applied"
    };
    let mut text = format!(
        "context distill {session} ({mode})\n  proposals: {}  applied: {}\n",
        data["count"].as_u64().unwrap_or(0),
        data["applied_count"].as_u64().unwrap_or(0)
    );
    let proposals = data["proposals"].as_array().cloned().unwrap_or_default();
    if proposals.is_empty() {
        text.push_str("  no candidate beliefs found\n");
    }
    for (index, proposal) in proposals.iter().enumerate() {
        text.push_str(&format!(
            "\n  {}. [{}] {}\n     confidence: {:.2}\n",
            index + 1,
            proposal["kind"].as_str().unwrap_or("fact"),
            proposal["text"].as_str().unwrap_or(""),
            proposal["confidence"].as_f64().unwrap_or(0.0)
        ));
        if let Some(evidence) = proposal["evidence"].as_array() {
            for item in evidence {
                if let Some(citation) = item["citation"].as_str() {
                    text.push_str(&format!("     evidence: {citation}\n"));
                }
            }
        }
        if let Some(citation) = proposal["citation"].as_str() {
            text.push_str(&format!("     stored: {citation}\n"));
        }
    }
    if let Some(notes) = data["notes"].as_array() {
        for note in notes {
            if let Some(note) = note.as_str() {
                text.push_str(&format!("  note: {note}\n"));
            }
        }
    }
    text.trim_end().to_string()
}

/// `mn context distill [--session <name>] [--apply]`
pub fn distill(
    ctx: &AppContext,
    session: Option<&str>,
    apply: bool,
    _json_output: bool,
) -> Result<Outcome, ErrorOutcome> {
    let store = SessionStore::new(&ctx.sessions_dir);
    let requested = session.map(str::trim).filter(|name| !name.is_empty());
    let loaded: Option<(String, Session)> = match requested {
        Some(name) => match store.load(name) {
            Ok(session) => Some((name.to_string(), session)),
            Err(error) => {
                let message = error.to_string();
                if message.contains("no session named") {
                    return Err(
                        ErrorOutcome::not_found(format!("no session named \"{name}\""))
                            .with_fix("run `memnoth session list` to see available sessions"),
                    );
                }
                return Err(
                    ErrorOutcome::usage(format!("invalid session name \"{name}\""))
                        .with_cause(message),
                );
            }
        },
        None => crate::checkpoint::latest_session(&ctx.sessions_dir)
            .ok()
            .and_then(|name| store.load(&name).ok().map(|session| (name, session))),
    };

    let mut notes: Vec<String> = Vec::new();
    let (name, drafts, signals, session_found) = match loaded {
        Some((name, session)) => {
            if apply && session.incognito {
                return Err(ErrorOutcome::usage(
                    "refusing to distill an incognito session into the vault",
                )
                .with_fix("export or resume the session normally before applying proposals"));
            }
            let (drafts, signals) = collect_drafts(ctx, &session, &name);
            (Some(name), drafts, signals, true)
        }
        None => {
            notes.push(
                "no session transcript found; run a session or pass --session <name>".to_string(),
            );
            (None, Vec::new(), json!({}), false)
        }
    };

    let mut applied_count = 0usize;
    let mut proposals: Vec<Value> = Vec::new();
    for (index, draft) in drafts.into_iter().enumerate() {
        let citations: Vec<String> = draft
            .evidence
            .iter()
            .filter_map(|item| item["citation"].as_str().map(str::to_owned))
            .collect();
        let mut proposal = json!({
            "id": format!("p{}", index + 1),
            "kind": draft.kind,
            "text": draft.text,
            "confidence": draft.confidence,
            "scope": "session",
            "evidence": draft.evidence,
            "citations": citations,
            "applied": false,
            "entity_id": null,
            "observation_id": null,
            "citation": null,
        });
        if apply {
            let text = proposal["text"].as_str().unwrap_or_default().to_string();
            let kind = proposal["kind"].as_str().unwrap_or("fact");
            let confidence = proposal["confidence"].as_f64().unwrap_or(0.6);
            let remembered = crate::context::unified::remember(
                ctx,
                kind,
                &[text],
                None,
                Some("session"),
                Some(confidence),
                true,
            )?;
            proposal["applied"] = json!(true);
            proposal["entity_id"] = remembered.data["entity_id"].clone();
            proposal["observation_id"] = remembered.data["observation_id"].clone();
            proposal["citation"] = remembered.data["citation"].clone();
            applied_count += 1;
        }
        proposals.push(proposal);
    }
    if proposals.is_empty() && session_found && apply {
        notes.push(
            "nothing was written; no candidate beliefs met the bounded transcript subset"
                .to_string(),
        );
    }
    notes.push(format!("transcript subset: {TRANSCRIPT_SUBSET}"));

    let data = json!({
        "tool": "context_distill",
        "session": name,
        "session_found": session_found,
        "dry_run": !apply,
        "apply_requested": apply,
        "applied": applied_count > 0,
        "transcript_subset": TRANSCRIPT_SUBSET,
        "signals": signals,
        "proposals": proposals,
        "count": proposals.len(),
        "applied_count": applied_count,
        "notes": notes,
    });
    let text = render_distill_text(&data);
    Ok(Outcome::new("context.distill", text, data))
}
