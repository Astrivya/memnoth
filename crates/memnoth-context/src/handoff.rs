//! Portable handoff packets.
//!
//! One packet answers "what does the next agent need to know to continue this
//! task": cited context (from the unified context pack), the active goal/plan,
//! the recent session/checkpoint, and an explicit verify-next list. The
//! assembly is pure and deterministic so the CLI (`mn handoff <task>`) and the
//! MCP tool (`context_handoff`) produce the same bytes for the same inputs.
//!
//! This module owns formatting, token accounting and the optional local-state
//! readers (goals/plan/session/checkpoint under a memnoth home). Callers own
//! vault and code-graph access, and redact secrets before handing values in.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Schema identifier written into the JSON packet.
pub const HANDOFF_SCHEMA: &str = "mn-handoff-packet/1";

/// Smallest budget we accept, matching the context pack estimator floor.
pub const MIN_BUDGET: usize = 32;
/// Largest budget we accept (tokens).
pub const MAX_BUDGET: usize = 20_000;

/// Token estimator shared with the context pack: chars / 4, at least 1.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4).max(1)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", head.trim_end())
}

/// Everything the assembler needs, already gathered and redacted.
#[derive(Debug, Clone, Copy)]
pub struct HandoffInput<'a> {
    /// The task the handoff is for.
    pub task: &'a str,
    /// Requested token budget; clamped to [`MIN_BUDGET`, `MAX_BUDGET`].
    pub budget_tokens: usize,
    /// The `context_pack` payload (items, omitted, citations, sources).
    pub pack: &'a Value,
    /// Active goal `{condition, done, set_ms}` when one is recorded.
    pub goal: Option<&'a Value>,
    /// Active plan `{task, steps, created_ms}` when one is recorded.
    pub plan: Option<&'a Value>,
    /// Recent session summary (name, messages, modified_ms, checkpoint).
    pub session: Option<&'a Value>,
    /// Stale belief rows from `context stale`, used for verify-next.
    pub stale: &'a [Value],
}

/// Build the JSON packet and its deterministic Markdown rendering.
pub fn assemble(input: HandoffInput<'_>) -> (Value, String) {
    let budget = input.budget_tokens.clamp(MIN_BUDGET, MAX_BUDGET);
    let task = input.task.trim();

    let mut items: Vec<Value> = input
        .pack
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let base_omitted: Vec<Value> = input
        .pack
        .get("omitted")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut omitted = base_omitted.clone();
    let mut truncated = input
        .pack
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    // Open questions are deterministic: stale links first, then candidates
    // that did not fit, then the standing "is this still current" check.
    let mut questions: Vec<String> = Vec::new();
    for row in input.stale {
        let name = row["name"].as_str().unwrap_or("belief");
        let reason = row["reason"].as_str().unwrap_or("stale");
        let citation = row
            .get("citation")
            .and_then(Value::as_str)
            .or_else(|| {
                row.get("link")
                    .and_then(|link| link.get("value"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("");
        if citation.is_empty() {
            questions.push(format!("verify stale belief {name}: {reason}"));
        } else {
            questions.push(format!("verify stale belief {name}: {reason} ({citation})"));
        }
    }
    if items.is_empty() {
        questions.push(format!(
            "no cited context matched this task; search with different terms: {task}"
        ));
    }
    for item in &omitted {
        let title = item["title"].as_str().unwrap_or("candidate");
        questions.push(format!("verify omitted candidate: {title}"));
    }
    questions.push(format!("confirm the task outcome is still current: {task}"));
    // Stable dedupe preserving order.
    let mut deduped: Vec<String> = Vec::new();
    for question in questions {
        if !deduped.contains(&question) {
            deduped.push(question);
        }
    }
    let open_questions = deduped;

    // Items are packed in their existing deterministic order; the pack already
    // bounded them by its own budget. If the full Markdown exceeds the handoff
    // budget, drop trailing items (recorded as omitted) until it fits.
    let build_markdown = |included: &[Value], omitted_now: &[Value]| -> String {
        render_markdown(
            task,
            budget,
            input.goal,
            input.plan,
            input.session,
            included,
            omitted_now,
            &open_questions,
        )
    };

    let mut markdown = build_markdown(&items, &omitted);
    while estimate_tokens(&markdown) > budget && !items.is_empty() {
        let last = items.pop().expect("non-empty");
        omitted.push(json!({
            "id": last["id"],
            "source": last["source"],
            "title": last["title"],
            "reason": "handoff_budget",
            "tokens_required": last["tokens"],
        }));
        truncated = true;
        markdown = build_markdown(&items, &omitted);
    }
    if estimate_tokens(&markdown) > budget {
        let max_chars = budget.saturating_mul(4).saturating_sub(1);
        markdown = truncate_chars(&markdown, max_chars);
        truncated = true;
    }
    let used = estimate_tokens(&markdown);
    let used_clamped = used.min(budget);

    let mut citations: Vec<String> = Vec::new();
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for item in &items {
        if let Some(citation) = item["citation"].as_str()
            && seen.insert(citation.to_string())
        {
            citations.push(citation.to_string());
        }
        if let Some(list) = item["citations"].as_array() {
            for citation in list {
                if let Some(text) = citation.as_str()
                    && seen.insert(text.to_string())
                {
                    citations.push(text.to_string());
                }
            }
        }
    }
    if let Some(list) = input.pack.get("citations").and_then(Value::as_array) {
        for citation in list {
            if let Some(text) = citation.as_str()
                && seen.insert(text.to_string())
            {
                citations.push(text.to_string());
            }
        }
    }

    let items_out: Vec<Value> = items
        .iter()
        .map(|item| {
            json!({
                "id": item["id"],
                "source": item["source"],
                "type": item["type"],
                "kind": item["kind"],
                "title": item["title"],
                "text": item["text"],
                "citation": item["citation"],
                "citations": item["citations"],
                "provenance": item["provenance"],
                "tokens": item["tokens"],
                "truncated": item["truncated"],
            })
        })
        .collect();

    let data = json!({
        "tool": "context_handoff",
        "schema": HANDOFF_SCHEMA,
        "task": task,
        "budget_tokens": budget,
        "used_tokens": used_clamped,
        "estimated_tokens": used,
        "remaining_tokens": budget.saturating_sub(used_clamped),
        "estimator": "chars_div_4",
        "truncated": truncated,
        "markdown": markdown,
        "sections": {
            "goal": input.goal.cloned().unwrap_or(Value::Null),
            "plan": input.plan.cloned().unwrap_or(Value::Null),
            "session": input.session.cloned().unwrap_or(Value::Null),
        },
        "context": {
            "items": items_out,
            "item_count": items.len(),
            "omitted": omitted,
            "omitted_count": omitted.len(),
            "citations": citations,
            "sources": input.pack.get("sources").cloned().unwrap_or_else(|| json!({})),
            "pack_budget_tokens": input.pack.get("budget_tokens"),
            "pack_used_tokens": input.pack.get("used_tokens"),
        },
        "open_questions": open_questions,
        "citations": citations,
    });
    (data, markdown)
}

#[allow(clippy::too_many_arguments)]
fn render_markdown(
    task: &str,
    budget: usize,
    goal: Option<&Value>,
    plan: Option<&Value>,
    session: Option<&Value>,
    items: &[Value],
    omitted: &[Value],
    open_questions: &[String],
) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Handoff: {task}\n\n"));
    out.push_str(&format!("Token budget: {budget}\n\n"));

    out.push_str("## Active goal\n");
    match goal {
        Some(goal) if !goal.is_null() => {
            let condition = goal["condition"].as_str().unwrap_or("(unnamed)");
            let done = goal["done"].as_bool().unwrap_or(false);
            let set_ms = goal["set_ms"].as_i64();
            let state = if done { "done" } else { "active" };
            match set_ms {
                Some(at) => out.push_str(&format!("- [{state}] {condition} (set {at})\n")),
                None => out.push_str(&format!("- [{state}] {condition}\n")),
            }
        }
        _ => out.push_str("- none recorded\n"),
    }
    out.push('\n');

    out.push_str("## Active plan\n");
    match plan {
        Some(plan) if !plan.is_null() => {
            if let Some(task) = plan["task"].as_str().filter(|value| !value.is_empty()) {
                out.push_str(&format!("- task: {task}\n"));
            }
            let steps = plan["steps"].as_array().cloned().unwrap_or_default();
            if steps.is_empty() {
                out.push_str("- no steps recorded\n");
            } else {
                for (index, step) in steps.iter().enumerate() {
                    let step = step.as_str().unwrap_or("");
                    out.push_str(&format!("{}. {step}\n", index + 1));
                }
            }
        }
        _ => out.push_str("- none recorded\n"),
    }
    out.push('\n');

    out.push_str("## Session\n");
    match session {
        Some(session) if !session.is_null() => {
            let name = session["name"].as_str().unwrap_or("(unknown)");
            let messages = session["messages"].as_u64().unwrap_or(0);
            let modified = session["modified_ms"].as_i64();
            match modified {
                Some(at) => out.push_str(&format!(
                    "- {name}: {messages} messages (last activity {at})\n"
                )),
                None => out.push_str(&format!("- {name}: {messages} messages\n")),
            }
            if let Some(checkpoint) = session.get("checkpoint").filter(|value| !value.is_null()) {
                let label = checkpoint["name"].as_str().unwrap_or("checkpoint");
                let seq = checkpoint["seq"].as_u64();
                let created = checkpoint["created_ms"].as_i64();
                match (seq, created) {
                    (Some(seq), Some(at)) => {
                        out.push_str(&format!("- checkpoint #{seq} {label} (at {at})\n"))
                    }
                    _ => out.push_str(&format!("- checkpoint {label}\n")),
                }
            }
        }
        _ => out.push_str("- no session recorded\n"),
    }
    out.push('\n');

    out.push_str("## Cited context\n");
    if items.is_empty() {
        out.push_str("- no cited context fit the budget\n");
    } else {
        for item in items {
            let source = item["source"].as_str().unwrap_or("?");
            let title = item["title"].as_str().unwrap_or("?");
            let citation = item["citation"].as_str().unwrap_or("");
            let text = item["text"].as_str().unwrap_or("").trim();
            let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let excerpt = truncate_chars(&flat, 240);
            if citation.is_empty() {
                out.push_str(&format!("- [{source}] {title}: {excerpt}\n"));
            } else {
                out.push_str(&format!("- [{source}] {title} — {excerpt} ({citation})\n"));
            }
        }
    }
    if !omitted.is_empty() {
        out.push_str(&format!(
            "- {} candidate(s) omitted for budget\n",
            omitted.len()
        ));
    }
    out.push('\n');

    out.push_str("## Open questions / verify next\n");
    for question in open_questions {
        out.push_str(&format!("- {question}\n"));
    }
    out.trim_end().to_string()
}

/// Load the active goal and plan from `<home>/goals`.
///
/// Looks at `<session>.json` when a session is named, then every goal file,
/// preferring the newest by (mtime, name). The first record carrying a goal or
/// plan wins so the result is deterministic. A missing or malformed directory
/// yields `None` rather than an error: a handoff still has value without them.
pub fn load_goal_plan(home: &Path, session: Option<&str>) -> (Option<Value>, Option<Value>) {
    let dir = home.join("goals");
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(session) = session.filter(|name| !name.is_empty()) {
        let candidate = dir.join(format!("{session}.json"));
        if candidate.is_file() {
            paths.push(candidate);
        }
    }
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut others: Vec<(i64, String, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            if paths.contains(&path) {
                continue;
            }
            let mtime = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0);
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_string();
            others.push((mtime, name, path));
        }
        others.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        paths.extend(others.into_iter().map(|(_, _, path)| path));
    }
    let mut goal = None;
    let mut plan = None;
    for path in paths {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(record) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if goal.is_none() && record["goal"].is_object() {
            goal = Some(record["goal"].clone());
        }
        if plan.is_none() && record["plan"].is_object() {
            plan = Some(record["plan"].clone());
        }
        if goal.is_some() && plan.is_some() {
            break;
        }
    }
    (goal, plan)
}

/// Load a bounded session summary from `<home>/sessions` and the newest
/// checkpoint from `<home>/checkpoints/<name>`.
///
/// The transcript subset is deliberately small: header id/model, message count,
/// last write time, and the newest checkpoint metadata. Message bodies are not
/// copied into a handoff packet.
pub fn load_session_summary(home: &Path, session: Option<&str>) -> Option<Value> {
    let sessions = home.join("sessions");
    let mut chosen: Option<(String, PathBuf, i64)> = None;
    if let Some(name) = session.filter(|name| !name.is_empty()) {
        let path = sessions.join(format!("{name}.jsonl"));
        if !path.is_file() {
            return None;
        }
        let modified = file_mtime_ms(&path);
        chosen = Some((name.to_string(), path, modified));
    }
    if session.is_none()
        && let Ok(entries) = std::fs::read_dir(&sessions)
    {
        let mut rows: Vec<(i64, String, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() || name.ends_with("-rewind") {
                continue;
            }
            rows.push((file_mtime_ms(&path), name, path));
        }
        rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        if let Some((modified, name, path)) = rows.into_iter().next() {
            chosen = Some((name, path, modified));
        }
    }
    let (name, path, modified_ms) = chosen?;
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut model = Value::Null;
    let mut created_ms = Value::Null;
    let mut messages = 0u64;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if index == 0 && value.get("version").is_some() {
            model = value.get("model").cloned().unwrap_or(Value::Null);
            created_ms = value.get("created_ms").cloned().unwrap_or(Value::Null);
            continue;
        }
        if value.get("role").is_some() {
            messages += 1;
        }
    }
    let mut summary = json!({
        "name": name,
        "model": model,
        "created_ms": created_ms,
        "modified_ms": modified_ms,
        "messages": messages,
        "checkpoint": Value::Null,
    });
    if let Some(checkpoint) = latest_checkpoint(home, &name) {
        summary["checkpoint"] = checkpoint;
    }
    Some(summary)
}

fn latest_checkpoint(home: &Path, session: &str) -> Option<Value> {
    let dir = home.join("checkpoints").join(session);
    let entries = std::fs::read_dir(dir).ok()?;
    let mut rows: Vec<(u64, i64, String, Value)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some("cursor.json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let seq = value["seq"].as_u64().unwrap_or(0);
        let created = value["created_ms"].as_i64().unwrap_or(0);
        rows.push((seq, created, path.display().to_string(), value));
    }
    rows.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    rows.into_iter().next().map(|(_, _, _, value)| value)
}

fn file_mtime_ms(path: &Path) -> i64 {
    std::fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_with(items: Vec<Value>) -> Value {
        json!({
            "tool": "context_pack",
            "task": "retry policy",
            "budget_tokens": 400,
            "used_tokens": 120,
            "items": items,
            "citations": ["vault://entity/1"],
            "omitted": [],
            "truncated": false,
            "sources": {"vault": 1, "code": 0},
        })
    }

    fn item(index: usize, tokens: usize) -> Value {
        json!({
            "id": format!("vault:entity:{index}"),
            "source": "vault",
            "type": "belief",
            "kind": "decision",
            "title": format!("RetryPolicy {index}"),
            "text": "Retries are capped at 3 in src/retry.rs.",
            "citation": format!("vault://entity/{index}"),
            "citations": [format!("vault://observation/{}", index * 10)],
            "provenance": {"author": "test-user"},
            "tokens": tokens,
            "truncated": false,
        })
    }

    #[test]
    fn empty_context_still_produces_a_deterministic_packet() {
        let pack = json!({"items": [], "omitted": [], "citations": []});
        let input = HandoffInput {
            task: "finish the retry work",
            budget_tokens: 400,
            pack: &pack,
            goal: None,
            plan: None,
            session: None,
            stale: &[],
        };
        let (first, markdown) = assemble(input);
        let (second, markdown2) = assemble(input);
        assert_eq!(first, second);
        assert_eq!(markdown, markdown2);
        assert_eq!(first["schema"], HANDOFF_SCHEMA);
        assert_eq!(first["tool"], "context_handoff");
        assert_eq!(first["sections"]["goal"], Value::Null);
        assert!(markdown.contains("## Open questions / verify next"));
        assert!(markdown.contains("no cited context fit the budget"));
        assert!(
            first["open_questions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|q| q.as_str().unwrap().contains("finish the retry work"))
        );
    }

    #[test]
    fn goal_plan_session_and_citations_are_rendered_in_order() {
        let pack = pack_with(vec![item(1, 40), item(2, 40)]);
        let goal = json!({"condition": "tests pass", "done": false, "set_ms": 10});
        let plan = json!({"task": "retry", "steps": ["write test", "fix code"], "created_ms": 5});
        let session = json!({"name": "main", "messages": 4, "modified_ms": 99, "checkpoint": {"seq": 1, "name": "before-fix", "created_ms": 90}});
        let stale = vec![
            json!({"name": "OldPath", "reason": "file_missing", "citation": "vault://entity/9"}),
        ];
        let (data, markdown) = assemble(HandoffInput {
            task: "retry policy",
            budget_tokens: 600,
            pack: &pack,
            goal: Some(&goal),
            plan: Some(&plan),
            session: Some(&session),
            stale: &stale,
        });
        assert_eq!(data["context"]["item_count"], 2);
        assert!(
            markdown.find("## Active goal").unwrap() < markdown.find("## Active plan").unwrap()
        );
        assert!(markdown.find("## Active plan").unwrap() < markdown.find("## Session").unwrap());
        assert!(markdown.contains("[active] tests pass"));
        assert!(markdown.contains("1. write test"));
        assert!(markdown.contains("checkpoint #1 before-fix"));
        assert!(markdown.contains("vault://entity/1"));
        assert!(data["open_questions"].as_array().unwrap().iter().any(|q| {
            q.as_str()
                .unwrap()
                .contains("verify stale belief OldPath: file_missing (vault://entity/9)")
        }));
    }

    #[test]
    fn budget_drops_items_and_reports_omitted_when_markdown_does_not_fit() {
        let items: Vec<Value> = (0..8).map(|index| item(index, 40)).collect();
        let pack = pack_with(items);
        let (data, markdown) = assemble(HandoffInput {
            task: "retry policy",
            budget_tokens: 160,
            pack: &pack,
            goal: None,
            plan: None,
            session: None,
            stale: &[],
        });
        assert!(data["used_tokens"].as_u64().unwrap() <= 160, "{data}");
        assert!(data["estimated_tokens"].as_u64().unwrap() <= 160, "{data}");
        assert_eq!(data["truncated"], true);
        assert!(data["context"]["omitted_count"].as_u64().unwrap() >= 1);
        assert!(estimate_tokens(&markdown) <= 160, "{markdown}");
    }

    #[test]
    fn tiny_budget_is_clamped_and_still_bounded() {
        let pack = pack_with(vec![item(1, 40)]);
        let (data, markdown) = assemble(HandoffInput {
            task: "retry policy",
            budget_tokens: 1,
            pack: &pack,
            goal: None,
            plan: None,
            session: None,
            stale: &[],
        });
        assert_eq!(data["budget_tokens"], MIN_BUDGET);
        assert!(data["used_tokens"].as_u64().unwrap() <= MIN_BUDGET as u64);
        assert!(markdown.chars().count() <= MIN_BUDGET * 4);
    }

    #[test]
    fn optional_state_loaders_read_goal_plan_session_and_checkpoint() {
        let dir = std::env::temp_dir().join(format!("memnoth-handoff-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let home = dir.as_path();
        std::fs::create_dir_all(home.join("goals")).unwrap();
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        std::fs::create_dir_all(home.join("checkpoints/main")).unwrap();
        std::fs::write(
            home.join("goals/main.json"),
            r#"{"goal":{"condition":"tests pass","set_ms":1,"done":false},"plan":{"task":"retry","steps":["a"],"created_ms":2}}"#,
        )
        .unwrap();
        std::fs::write(
            home.join("sessions/main.jsonl"),
            "{\"version\":1,\"id\":\"main\",\"model\":\"m\",\"created_ms\":3}\n{\"role\":\"user\",\"content\":\"hi\"}\n{\"role\":\"assistant\",\"content\":\"yo\"}\n",
        )
        .unwrap();
        std::fs::write(
            home.join("checkpoints/main/0001.json"),
            r#"{"seq":1,"name":"before-fix","created_ms":4,"messages":2,"snapshot":"x","git_head":null}"#,
        )
        .unwrap();
        let (goal, plan) = load_goal_plan(home, Some("main"));
        assert_eq!(goal.unwrap()["condition"], "tests pass");
        assert_eq!(plan.unwrap()["task"], "retry");
        let summary = load_session_summary(home, Some("main")).unwrap();
        assert_eq!(summary["name"], "main");
        assert_eq!(summary["messages"], 2);
        assert_eq!(summary["checkpoint"]["name"], "before-fix");
        assert!(load_session_summary(home, Some("does-not-exist")).is_none());
        assert_eq!(
            load_goal_plan(home, None).0.unwrap()["condition"],
            "tests pass"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
