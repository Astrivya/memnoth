//! `mn context diff [--base <git-ref>] [--since-ms <ms>]` — change summary
//! across the code graph and the vault since a git base or watermark.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use memnoth_engine::{MemoryEngine, all_belief_events};
use serde_json::{Value, json};

use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome, rfc3339};

const MAX_FILES: usize = 500;
const MAX_ROWS: usize = 200;

fn unexpected(message: &'static str, error: impl std::fmt::Display) -> ErrorOutcome {
    ErrorOutcome::new(ExitCode::Unexpected, message).with_cause(error.to_string())
}

fn strip_prefix(path: &str, prefix: &str) -> String {
    let path = path.replace('\\', "/");
    if prefix.is_empty() {
        return path;
    }
    path.strip_prefix(prefix).unwrap_or(&path).to_string()
}

fn git(root: &Path, args: &[&str]) -> Option<std::process::Output> {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()
}

fn git_repo_prefix(root: &Path) -> Option<String> {
    let out = git(root, &["rev-parse", "--show-prefix"])?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn git_head(root: &Path) -> Option<String> {
    let out = git(root, &["rev-parse", "HEAD"])?;
    if !out.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!value.is_empty()).then_some(value)
}

fn status_label(raw: &str) -> &'static str {
    match raw.chars().next().unwrap_or('M') {
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        'T' => "typechange",
        'U' => "unmerged",
        '?' => "untracked",
        _ => "modified",
    }
}

fn git_changes(root: &Path, base: &str) -> Result<Vec<Value>, String> {
    let prefix =
        git_repo_prefix(root).ok_or_else(|| format!("not a git repository: {}", root.display()))?;
    let diff = git(
        root,
        &["diff", "--name-status", "--find-renames", base, "--", "."],
    )
    .ok_or_else(|| "git is not available on PATH".to_string())?;
    if !diff.status.success() {
        let stderr = String::from_utf8_lossy(&diff.stderr);
        let first = stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("git diff failed");
        return Err(format!("git diff against {base:?} failed: {first}"));
    }
    let mut files: Vec<(String, String, Option<String>)> = Vec::new();
    for line in String::from_utf8_lossy(&diff.stdout).lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 2 {
            continue;
        }
        let label = status_label(parts[0]);
        if matches!(label, "renamed" | "copied") && parts.len() >= 3 {
            let previous = strip_prefix(parts[1].trim(), &prefix);
            let path = strip_prefix(parts[2].trim(), &prefix);
            files.push((path, label.to_string(), Some(previous)));
        } else {
            let path = strip_prefix(parts[1].trim(), &prefix);
            files.push((path, label.to_string(), None));
        }
    }
    let untracked = git(
        root,
        &["ls-files", "--others", "--exclude-standard", "--", "."],
    );
    if let Some(untracked) = untracked
        && untracked.status.success()
    {
        for line in String::from_utf8_lossy(&untracked.stdout).lines() {
            let path = line.trim();
            if path.is_empty() {
                continue;
            }
            files.push((strip_prefix(path, &prefix), "untracked".to_string(), None));
        }
    }
    let mut by_path: std::collections::BTreeMap<String, (String, Option<String>)> =
        std::collections::BTreeMap::new();
    for (path, label, previous) in files {
        if path.is_empty() {
            continue;
        }
        // A path present in both diff and untracked keeps the git status.
        by_path.entry(path).or_insert((label, previous));
    }
    let mut out: Vec<Value> = by_path
        .into_iter()
        .map(|(path, (status, previous))| {
            json!({
                "path": path,
                "status": status,
                "previous_path": previous,
                "citation": format!("file://{path}"),
            })
        })
        .collect();
    if out.len() > MAX_FILES {
        out.truncate(MAX_FILES);
    }
    Ok(out)
}

fn scan_since(root: &Path, since_ms: i64) -> Vec<Value> {
    fn walk(root: &Path, dir: &Path, since_ms: i64, out: &mut Vec<(String, i64)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir() {
                if matches!(
                    name.as_str(),
                    ".git" | ".memnoth" | "target" | "node_modules" | ".next" | "dist"
                ) {
                    continue;
                }
                walk(root, &path, since_ms, out);
                continue;
            }
            let mtime = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0);
            if mtime < since_ms {
                continue;
            }
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            out.push((relative.to_string_lossy().replace('\\', "/"), mtime));
        }
    }
    let mut rows = Vec::new();
    walk(root, root, since_ms, &mut rows);
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.truncate(MAX_FILES);
    rows.into_iter()
        .map(|(path, mtime)| {
            json!({
                "path": path,
                "status": "modified",
                "previous_path": null,
                "mtime_ms": mtime,
                "citation": format!("file://{path}"),
            })
        })
        .collect()
}

/// Recorded sync watermark (seconds in `state.json`) converted to epoch ms.
fn sync_watermark_ms(home: &Path) -> Option<i64> {
    let mut candidates: Vec<PathBuf> = vec![home.join("sync").join("state.json")];
    let scopes = home.join("sync").join("scopes");
    for kind in ["project", "team"] {
        if let Ok(entries) = std::fs::read_dir(scopes.join(kind)) {
            for entry in entries.flatten() {
                let path = entry.path().join("state.json");
                if path.is_file() {
                    candidates.push(path);
                }
            }
        }
    }
    let mut latest: Option<i64> = None;
    for path in candidates {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if let Some(seconds) = value["last_sync_at"]
            .as_u64()
            .or_else(|| value["last_sync_at"].as_i64().map(|v| v as u64))
        {
            let ms = (seconds as i64).saturating_mul(1000);
            latest = Some(latest.map_or(ms, |current| current.max(ms)));
        }
    }
    latest
}

fn open_vault_if_present(ctx: &AppContext) -> Option<MemoryEngine> {
    if !ctx.vault_path.is_file() {
        return None;
    }
    ctx.open_vault().ok()
}

fn vault_changes(
    ctx: &AppContext,
    engine: &MemoryEngine,
    since_ms: i64,
) -> Result<Value, ErrorOutcome> {
    let conn = engine.connection();
    let now = memnoth_engine::now_ms();

    // Added: observations recorded or valid in the window.
    let mut added: Vec<Value> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT o.id, o.entity_id, e.name, o.content, o.kind, o.valid_from,
                        o.recorded_at, o.confidence
                   FROM observations o JOIN entities e ON e.id = o.entity_id
                  WHERE (o.valid_from >= ?1 OR COALESCE(o.recorded_at, 0) >= ?1)
                    AND (o.invalid_at IS NULL OR o.invalid_at > ?2)
                  ORDER BY COALESCE(o.recorded_at, o.valid_from), o.id
                  LIMIT ?3",
            )
            .map_err(|error| unexpected("failed to prepare the vault added query", error))?;
        let rows = stmt
            .query_map(rusqlite::params![since_ms, now, MAX_ROWS as i64], |row| {
                let id: i64 = row.get(0)?;
                let entity_id: i64 = row.get(1)?;
                let entity: String = row.get(2)?;
                let content: String = row.get(3)?;
                let kind: String = row.get(4)?;
                let valid_from: i64 = row.get(5)?;
                let recorded_at: Option<i64> = row.get(6)?;
                let confidence: f64 = row.get(7)?;
                Ok(json!({
                    "target": "observation",
                    "entity_id": entity_id,
                    "entity": entity,
                    "observation_id": id,
                    "content": content,
                    "kind": kind,
                    "confidence": confidence,
                    "at_ms": recorded_at.unwrap_or(valid_from),
                    "citation": format!("vault://observation/{id}"),
                }))
            })
            .map_err(|error| unexpected("failed to query vault additions", error))?;
        for row in rows {
            added.push(row.map_err(|error| unexpected("failed to read vault additions", error))?);
        }
    }
    added.sort_by(|a, b| {
        a["at_ms"].as_i64().cmp(&b["at_ms"].as_i64()).then_with(|| {
            a["observation_id"]
                .as_i64()
                .cmp(&b["observation_id"].as_i64())
        })
    });
    added.truncate(MAX_ROWS);

    // Corrected: observations closed normally in the window plus journaled
    // entity revisions that are not revocations.
    let mut corrected: Vec<Value> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT o.id, o.entity_id, e.name, o.content, o.kind, o.valid_to, o.confidence
                   FROM observations o JOIN entities e ON e.id = o.entity_id
                  WHERE o.valid_to IS NOT NULL AND o.valid_to >= ?1
                    AND o.forgotten_at IS NULL AND o.invalid_at IS NULL
                  ORDER BY o.valid_to, o.id
                  LIMIT ?2",
            )
            .map_err(|error| unexpected("failed to prepare the vault corrected query", error))?;
        let rows = stmt
            .query_map(rusqlite::params![since_ms, MAX_ROWS as i64], |row| {
                let id: i64 = row.get(0)?;
                let entity_id: i64 = row.get(1)?;
                let entity: String = row.get(2)?;
                let content: String = row.get(3)?;
                let kind: String = row.get(4)?;
                let at_ms: i64 = row.get(5)?;
                let confidence: f64 = row.get(6)?;
                Ok(json!({
                    "target": "observation",
                    "entity_id": entity_id,
                    "entity": entity,
                    "observation_id": id,
                    "content": content,
                    "kind": kind,
                    "confidence": confidence,
                    "at_ms": at_ms,
                    "citation": format!("vault://observation/{id}"),
                }))
            })
            .map_err(|error| unexpected("failed to query vault corrections", error))?;
        for row in rows {
            corrected
                .push(row.map_err(|error| unexpected("failed to read vault corrections", error))?);
        }
    }
    {
        let mut stmt = conn
            .prepare(
                "SELECT ev.entity_id, e.name, ev.snapshot, ev.valid_to, ev.change_reason
                   FROM entity_versions ev JOIN entities e ON e.id = ev.entity_id
                  WHERE ev.valid_to IS NOT NULL AND ev.valid_to >= ?1
                    AND ev.change_reason IS NOT NULL
                    AND lower(ev.change_reason) NOT LIKE 'revoked%'
                    AND lower(ev.change_reason) NOT LIKE 'forgotten%'
                  ORDER BY ev.valid_to, ev.entity_id
                  LIMIT ?2",
            )
            .map_err(|error| unexpected("failed to prepare the entity revision query", error))?;
        let rows = stmt
            .query_map(rusqlite::params![since_ms, MAX_ROWS as i64], |row| {
                let entity_id: i64 = row.get(0)?;
                let entity: String = row.get(1)?;
                let snapshot: String = row.get(2)?;
                let at_ms: i64 = row.get(3)?;
                let reason: Option<String> = row.get(4)?;
                let parsed: Value = serde_json::from_str(&snapshot).unwrap_or(Value::Null);
                Ok(json!({
                    "target": "entity",
                    "entity_id": entity_id,
                    "entity": entity,
                    "previous_name": parsed["name"],
                    "previous_summary": parsed["summary"],
                    "previous_confidence": parsed["confidence"],
                    "reason": reason,
                    "at_ms": at_ms,
                    "citation": format!("vault://entity/{entity_id}"),
                }))
            })
            .map_err(|error| unexpected("failed to query entity revisions", error))?;
        for row in rows {
            corrected
                .push(row.map_err(|error| unexpected("failed to read entity revisions", error))?);
        }
    }
    corrected.sort_by(|a, b| {
        a["at_ms"].as_i64().cmp(&b["at_ms"].as_i64()).then_with(|| {
            a["citation"]
                .as_str()
                .unwrap_or("")
                .cmp(b["citation"].as_str().unwrap_or(""))
        })
    });
    corrected.truncate(MAX_ROWS);

    // Forgotten: revocation events in the ledger plus revoked journal rows.
    let mut forgotten: Vec<Value> = Vec::new();
    let mut seen: BTreeSet<(i64, String)> = BTreeSet::new();
    let events = all_belief_events(conn, 0)
        .map_err(|error| unexpected("failed to read belief events", error))?;
    for event in events {
        if event.at < since_ms {
            continue;
        }
        let lower = event.action.to_ascii_lowercase();
        if !lower.contains("revok") && !lower.contains("forget") {
            continue;
        }
        let citation = event
            .entity_id
            .map(|id| format!("vault://entity/{id}"))
            .unwrap_or_else(|| "vault://events".to_string());
        if !seen.insert((event.at, citation.clone())) {
            continue;
        }
        forgotten.push(json!({
            "target": "entity",
            "event_seq": event.seq,
            "action": event.action,
            "entity_id": event.entity_id,
            "entity": event.target,
            "reason": event.reason,
            "actor": event.author,
            "at_ms": event.at,
            "citation": citation,
        }));
    }
    if let Ok(mut stmt) = conn.prepare(
        "SELECT ev.entity_id, e.name, ev.valid_to, ev.change_reason
           FROM entity_versions ev JOIN entities e ON e.id = ev.entity_id
          WHERE ev.valid_to IS NOT NULL AND ev.valid_to >= ?1
            AND ev.change_reason IS NOT NULL
            AND (lower(ev.change_reason) LIKE 'revoked%' OR lower(ev.change_reason) LIKE 'forgotten%')
          ORDER BY ev.valid_to, ev.entity_id
          LIMIT ?2",
    ) && let Ok(rows) = stmt.query_map(rusqlite::params![since_ms, MAX_ROWS as i64], |row| {
        let entity_id: i64 = row.get(0)?;
        let entity: String = row.get(1)?;
        let at_ms: i64 = row.get(2)?;
        let reason: Option<String> = row.get(3)?;
        Ok(json!({
            "target": "entity",
            "entity_id": entity_id,
            "entity": entity,
            "reason": reason,
            "at_ms": at_ms,
            "citation": format!("vault://entity/{entity_id}"),
        }))
    }) {
        for row in rows.flatten() {
            let citation = row["citation"].as_str().unwrap_or("").to_string();
            let at = row["at_ms"].as_i64().unwrap_or(0);
            if seen.insert((at, citation)) {
                forgotten.push(row);
            }
        }
    }
    forgotten.sort_by(|a, b| {
        a["at_ms"].as_i64().cmp(&b["at_ms"].as_i64()).then_with(|| {
            a["citation"]
                .as_str()
                .unwrap_or("")
                .cmp(b["citation"].as_str().unwrap_or(""))
        })
    });
    forgotten.truncate(MAX_ROWS);

    let stale = crate::context::unified::stale(ctx, None, None, 100, true)
        .ok()
        .and_then(|outcome| outcome.data.get("stale").cloned())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();

    Ok(json!({
        "available": true,
        "added": added,
        "corrected": corrected,
        "forgotten": forgotten,
        "stale": stale,
        "counts": {
            "added": added.len(),
            "corrected": corrected.len(),
            "forgotten": forgotten.len(),
            "stale": stale.len(),
        },
    }))
}

fn render_diff_text(data: &Value) -> String {
    let mut text = String::new();
    let mode = data["mode"].as_str().unwrap_or("git");
    let base = data["base"].as_str().unwrap_or("");
    let files = data["changed_files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let since = data["since_ms"].as_i64();
    let header = match (mode, base.is_empty(), since) {
        ("git", false, _) => format!("context diff since git {base}"),
        ("git", true, _) => "context diff since git HEAD".to_string(),
        (_, _, Some(ms)) => format!("context diff since {ms} ({})", rfc3339(ms)),
        _ => "context diff".to_string(),
    };
    text.push_str(&format!(
        "{header}\n  files: {}  symbols: {}  call_edges: {}  references: {}\n",
        files.len(),
        data["code"]["symbols"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0),
        data["code"]["call_edges"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0),
        data["code"]["references"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0),
    ));
    if let Some(reason) = data["git"]["reason"]
        .as_str()
        .filter(|value| !value.is_empty())
    {
        text.push_str(&format!("  git: unavailable — {reason}\n"));
    }
    if files.is_empty() {
        text.push_str("  no changed files detected\n");
    } else {
        for file in &files {
            let path = file["path"].as_str().unwrap_or("?");
            let status = file["status"].as_str().unwrap_or("modified");
            text.push_str(&format!("  {status:<10} {path}\n"));
        }
    }
    if let Some(symbols) = data["code"]["symbols"]
        .as_array()
        .filter(|items| !items.is_empty())
    {
        text.push_str("  symbols:\n");
        for symbol in symbols.iter().take(30) {
            text.push_str(&format!(
                "    {} {} at {}:{} ({})\n",
                symbol["kind"].as_str().unwrap_or("symbol"),
                symbol["name"].as_str().unwrap_or("?"),
                symbol["path"].as_str().unwrap_or("?"),
                symbol["line"].as_u64().unwrap_or(0),
                symbol["citation"].as_str().unwrap_or("")
            ));
        }
    }
    if let Some(edges) = data["code"]["call_edges"]
        .as_array()
        .filter(|items| !items.is_empty())
    {
        text.push_str("  call edges:\n");
        for edge in edges.iter().take(30) {
            text.push_str(&format!(
                "    {} -> {} at {}:{} ({})\n",
                edge["caller"].as_str().unwrap_or("?"),
                edge["callee"].as_str().unwrap_or("?"),
                edge["caller_path"].as_str().unwrap_or("?"),
                edge["line"].as_u64().unwrap_or(0),
                edge["citation"].as_str().unwrap_or("")
            ));
        }
    }
    let vault = &data["vault"];
    if vault["available"].as_bool() == Some(true) {
        text.push_str(&format!(
            "  vault: added {}  corrected {}  forgotten {}  stale {}\n",
            vault["counts"]["added"].as_u64().unwrap_or(0),
            vault["counts"]["corrected"].as_u64().unwrap_or(0),
            vault["counts"]["forgotten"].as_u64().unwrap_or(0),
            vault["counts"]["stale"].as_u64().unwrap_or(0),
        ));
        for label in ["added", "corrected", "forgotten"] {
            if let Some(rows) = vault[label].as_array().filter(|items| !items.is_empty()) {
                for row in rows.iter().take(10) {
                    let detail = row["content"]
                        .as_str()
                        .or_else(|| row["reason"].as_str())
                        .or_else(|| row["entity"].as_str())
                        .unwrap_or("");
                    text.push_str(&format!(
                        "    {label}: {} ({}) {}\n",
                        row["entity"].as_str().unwrap_or("?"),
                        row["citation"].as_str().unwrap_or(""),
                        detail.lines().next().unwrap_or("")
                    ));
                }
            }
        }
        if let Some(stale) = vault["stale"].as_array().filter(|items| !items.is_empty()) {
            for row in stale.iter().take(10) {
                text.push_str(&format!(
                    "    stale: {} ({}) {}\n",
                    row["name"].as_str().unwrap_or("?"),
                    row["reason"].as_str().unwrap_or("stale"),
                    row["citation"].as_str().unwrap_or("")
                ));
            }
        }
    } else if vault["available"].as_bool() == Some(false) {
        text.push_str("  vault: no vault file at this workspace namespace\n");
    }
    let citations = data["citations"].as_array().cloned().unwrap_or_default();
    if !citations.is_empty() {
        text.push_str(&format!("  citations: {}\n", citations.len()));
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

/// `mn context diff [--base <git-ref>] [--since-ms <ms>]`
pub fn diff(
    ctx: &AppContext,
    base: Option<&str>,
    since_ms: Option<i64>,
    _json_output: bool,
) -> Result<Outcome, ErrorOutcome> {
    if since_ms.is_some_and(|value| value < 0) {
        return Err(
            ErrorOutcome::usage("--since-ms must be a non-negative epoch timestamp")
                .with_fix("pass --since-ms <epoch-ms>"),
        );
    }
    let base = base.map(str::trim).filter(|value| !value.is_empty());

    let mut notes: Vec<String> = Vec::new();
    let mut git_available = false;
    let mut git_reason: Option<String> = None;
    let mut mode = "git";
    let mut resolved_base: Option<String> = None;
    let mut effective_since = since_ms;
    let mut since_source = if since_ms.is_some() { "explicit" } else { "" };

    let changed_files: Vec<Value>;
    if let Some(since) = since_ms {
        // Explicit timestamp mode: mtime scan, never needs git.
        if git_repo_prefix(&ctx.root).is_some() {
            git_available = true;
        } else if let Some(error) = git(&ctx.root, &["rev-parse", "--is-inside-work-tree"])
            .filter(|out| !out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stderr).trim().to_string())
        {
            git_reason = Some(if error.is_empty() {
                "not a git repository".to_string()
            } else {
                error
            });
        } else {
            git_reason = Some("git is not available".to_string());
        }
        mode = "since_ms";
        changed_files = scan_since(&ctx.root, since);
    } else {
        match git_changes(&ctx.root, base.unwrap_or("HEAD")) {
            Ok(files) => {
                git_available = true;
                resolved_base = Some(base.unwrap_or("HEAD").to_string());
                changed_files = files;
            }
            Err(reason) => {
                git_reason = Some(reason.clone());
                if base.is_some() {
                    return Err(ErrorOutcome::usage("git diff failed")
                        .with_cause(reason)
                        .with_fix("check --base is a valid git ref in this workspace"));
                }
                if let Some(watermark) = sync_watermark_ms(&ctx.home) {
                    effective_since = Some(watermark);
                    since_source = "sync_watermark";
                    mode = "sync_watermark";
                    changed_files = scan_since(&ctx.root, watermark);
                    notes.push(format!(
                        "git unavailable ({reason}); used the recorded sync watermark ({})",
                        rfc3339(watermark)
                    ));
                } else {
                    return Err(ErrorOutcome::usage("cannot determine what changed")
                        .with_cause(reason)
                        .with_fix(
                            "run inside a git repository, or pass --since-ms <epoch-ms> (or sync once to record a watermark)",
                        ));
                }
            }
        }
    }

    let paths: Vec<String> = changed_files
        .iter()
        .filter_map(|file| file["path"].as_str().map(str::to_owned))
        .collect();
    let code = crate::kg::change_excerpt(ctx, &paths, 200);
    if !code.graph_available
        && let Some(reason) = &code.reason
    {
        notes.push(reason.clone());
    }

    let since_boundary = effective_since.unwrap_or(0).max(0);
    let vault = match open_vault_if_present(ctx) {
        Some(engine) => vault_changes(ctx, &engine, since_boundary)?,
        None => json!({
            "available": false,
            "added": [],
            "corrected": [],
            "forgotten": [],
            "stale": [],
            "counts": {"added": 0, "corrected": 0, "forgotten": 0, "stale": 0},
        }),
    };
    if effective_since.is_none() && vault["available"].as_bool() == Some(true) {
        notes.push(
            "vault changes are compared from epoch 0 because no explicit --since-ms or sync watermark was recorded"
                .to_string(),
        );
    }

    let code_value = serde_json::to_value(&code).unwrap_or(Value::Null);
    let mut citations: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut add_citation = |value: &str| {
        if !value.is_empty() && seen.insert(value.to_string()) {
            citations.push(value.to_string());
        }
    };
    for file in &changed_files {
        if let Some(citation) = file["citation"].as_str() {
            add_citation(citation);
        }
    }
    for key in ["symbols", "call_edges", "references"] {
        if let Some(rows) = code_value[key].as_array() {
            for row in rows {
                if let Some(citation) = row["citation"].as_str() {
                    add_citation(citation);
                }
            }
        }
    }
    for key in ["added", "corrected", "forgotten", "stale"] {
        if let Some(rows) = vault[key].as_array() {
            for row in rows {
                if let Some(citation) = row["citation"].as_str() {
                    add_citation(citation);
                }
            }
        }
    }

    let notes_value: Vec<Value> = notes.iter().cloned().map(Value::String).collect();
    let data = json!({
        "tool": "context_diff",
        "mode": mode,
        "base": resolved_base,
        "since_ms": effective_since,
        "since_source": since_source,
        "since_iso": effective_since.map(rfc3339),
        "git": {
            "available": git_available,
            "reason": git_reason,
            "head": git_head(&ctx.root),
        },
        "changed_files": changed_files,
        "changed_file_count": changed_files.len(),
        "files_truncated": changed_files.len() >= MAX_FILES,
        "code": code_value,
        "vault": vault,
        "citations": citations,
        "notes": notes_value,
    });
    let text = render_diff_text(&data);
    Ok(Outcome::new("context.diff", text, data))
}
