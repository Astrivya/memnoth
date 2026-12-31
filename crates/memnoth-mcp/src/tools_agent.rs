//! Agent-utility tool family: filesystem, git, time, sequential thinking, and
//! temporal vault queries.
//!
//! Research (2026 market survey): the tool categories agents actually lean on
//! are filesystem, git, time, and reasoning aids (Sequential Thinking MCP),
//! while the *uncontested* category is temporal memory — as-of recall and
//! contradiction detection — which the memory vault (memnoth-engine) already
//! stores via its entity_versions / relation_versions journal. No competitor
//! MCP (server-memory, Mem0, Graphiti, codebase-memory-mcp) exposes temporal
//! reasoning as a tool surface. That is the moat; these tools make it
//! callable.
//!
//! Design follows the codegraph lesson: keep the dense flagship (kg_explore)
//! first in steering; these are narrow, well-described verbs the agent picks
//! deliberately. All bounded (no unbounded reads), read-only where possible.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use anyhow::{Context, Result};
use memnoth_engine::MemoryEngine;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::{READ_ONLY, WRITE, arg_str, arg_usize, opt, output_object, req, tool, typed_tool};

/// Definitions for the agent-utility tools. Deliberate, narrow verbs — not
/// context-tax padding.
///
/// Membership is **not** declared here: it lives in `lib.rs`'s `TOOL_PROFILES`
/// table, one row per tool, so the same table answers `tools/list` and
/// `tools/call`. These used to be Full-only, which is why the temporal quartet
/// below (`vault_history` / `vault_asof` / `vault_contradictions` / `vault_top`)
/// was unreachable from the profile named for memory: the quartet is now in
/// `memory`, and the toolbox verbs are in `code`.
pub fn tool_definitions() -> Vec<Value> {
    vec![
        tool(
            "now",
            "Current wall-clock time (ms epoch + ISO-ish local string). Call when the task mentions 'now', 'today', dates, or relative time — models drift without a clock.",
            &[],
            READ_ONLY,
        ),
        tool(
            "think",
            "Sequential thinking scratchpad: append one reasoning step; returns the full chain so far (step numbers + text). Use for multi-step plans, tradeoff analysis, or any problem the model wants to reason about explicitly instead of in one shot.",
            &[req(
                "step",
                "string",
                "One reasoning step to append (e.g. 'option A fails because X')",
            )],
            WRITE,
        ),
        tool(
            "fs_list",
            "List a directory: one line per entry with kind (dir/file) and size. Bounded to 500 entries.",
            &[
                req(
                    "path",
                    "string",
                    "Directory path, relative to the workspace or absolute",
                ),
                opt(
                    "depth",
                    "integer",
                    "Recursion depth (0 = top level only, default 0)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "fs_read",
            "Read a file with line numbers, bounded to 2000 lines / 120 KB. Prefer kg_explore for symbol-level questions; use this when you need exact raw file content (config, manifests, generated code).",
            &[
                req(
                    "path",
                    "string",
                    "File path, relative to the workspace or absolute",
                ),
                opt("start_line", "integer", "0-based start line (default 0)"),
                opt("max_lines", "integer", "Line count cap (default 2000)"),
            ],
            READ_ONLY,
        ),
        tool(
            "git_status",
            "Git working-tree status: branch, staged/unstaged file list, ahead/behind. Call before proposing edits so the change plan matches reality.",
            &[],
            READ_ONLY,
        ),
        tool(
            "git_diff",
            "Unified diff of the working tree (unstaged + staged), bounded to 8000 lines. Call to see exactly what changed before reviewing or committing.",
            &[
                opt("path", "string", "Restrict to this path"),
                opt(
                    "staged",
                    "boolean",
                    "Show only staged changes (default false)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "git_log",
            "Recent commit history: hash, author, date, subject. Bounded to 50 commits.",
            &[
                opt("n", "integer", "Number of commits (default 20, max 50)"),
                opt("path", "string", "Restrict to commits touching this path"),
            ],
            READ_ONLY,
        ),
        typed_tool(
            "vault_history",
            "Full temporal history of an entity: every birth/rename/revoke/supersede with validity windows and change reasons, from the engine journal. Every version carries a `chain` of facts with the source -> date -> author provenance behind that belief; pass `fact` to narrow the chain to one claim and answer 'why do we believe X' without reading unrelated facts. Missing provenance is reported as null with the fields nobody recorded named in `unknown`, never invented. Names resolve fuzzily when no exact lineage exists (case-insensitive exact, then prefix, then substring); an ambiguous name returns `candidates` and a `next_step` instead of guessing. `limit`/`offset` page the versions (`total`/`has_more` say when there is more).",
            &[
                req("name", "string", "Entity name (current or historical)"),
                opt(
                    "fact",
                    "string",
                    "Only keep chain facts whose text contains this substring (case-insensitive). Omit for the whole chain. Empty result means the vault recorded no such fact — not that the entity has no history.",
                ),
                opt(
                    "limit",
                    "integer",
                    "Max versions to return (default 30, clamped 1..100)",
                ),
                opt(
                    "offset",
                    "integer",
                    "Versions to skip before the page (default 0)",
                ),
            ],
            READ_ONLY,
            vault_history_schema(),
        ),
        typed_tool(
            "vault_asof",
            "Recall the vault's belief state about an entity at a point in time: its name/kind/confidence then, plus facts and relations believed at that instant. Temporal reasoning no competitor MCP offers.",
            &[
                req("name", "string", "Entity name"),
                req(
                    "as_of_ms",
                    "integer",
                    "Epoch millis; use the 'now' tool to get the current instant",
                ),
                opt(
                    "known_ms",
                    "integer",
                    "Second clock: only facts recorded by this instant are returned. Omit for validity-time only.",
                ),
            ],
            READ_ONLY,
            vault_asof_schema(),
        ),
        typed_tool(
            "vault_contradictions",
            "Find contradicted beliefs about an entity: journaled versions that closed with a reason and revoked relations, PLUS the current belief that replaced them. Both sides are returned — `previous_*` is the belief that closed and `current_belief` is what the vault holds now (with its own fact provenance). Use before trusting a current belief: if the vault changed its mind, the reason is recorded here. Delegates to the engine so this answer and `mn vault contradictions` cannot disagree.",
            &[req("name", "string", "Entity name")],
            READ_ONLY,
            vault_contradictions_schema(),
        ),
        typed_tool(
            "vault_invariants",
            "Read-only proofs of the ten vault memory invariants (MI-1..MI-10): one row per rule with pass, violation or not_modelled. A rule the current schema cannot express is never counted as a pass. Use as a gate before trusting recall or syncing a vault.",
            &[],
            READ_ONLY,
            vault_invariants_schema(),
        ),
        // Evidence: the verify half of the change chain. Read-only, local, and
        // deliberately in `code`+`full` rather than `memory` so the default
        // memory profile keeps its 22-tool ceiling (provenance and both-sided
        // contradiction are answered by vault_history / vault_contradictions).
        typed_tool(
            "evidence_receipt_verify",
            "Verify an `mn-receipt/1` change receipt against its commit: schema family/version, commit binding, patch SHA-256, file list, approval attribution and measured-or-null beliefs. Reads `.memnoth/receipts/<commit>.json` from the served vault, or verifies a caller-supplied `receipt` document. Reports every check, including ones it could not run. This is a local consistency check against a commit and digest, NOT an authenticity attestation or a digital signature.",
            &[
                opt(
                    "commit",
                    "string",
                    "Commit to verify (default HEAD). A full 40/64-hex object name is read from disk even if git no longer knows the commit.",
                ),
                opt(
                    "receipt",
                    "object",
                    "A receipt document supplied by the caller instead of reading one from the vault. Git-dependent checks are reported as not checked when no vault path is available.",
                ),
            ],
            READ_ONLY,
            evidence_receipt_verify_schema(),
        ),
        typed_tool(
            "vault_top",
            "Most-referenced entities right now, ranked by access frequency then recency (every mem_search / mem_find_facts / mem_related read feeds the counters). Use to answer 'what is the team actually working on' or to scope context injection to what matters. Pass decay_ms to rank by exponential half-life decay instead, so stale hits age out and recent ones dominate.",
            &[
                opt(
                    "limit",
                    "integer",
                    "Max entities (default 10, clamped to 100)",
                ),
                opt(
                    "decay_ms",
                    "integer",
                    "Half-life in ms for exponential decay ranking (e.g. 604800000 = 7 days); omits to keep raw-count order. MEMNOTH_MCP_VAULT_TOP_DECAY_MS sets a deployment-wide default.",
                ),
            ],
            READ_ONLY,
            vault_top_schema(),
        ),
        typed_tool(
            "vault_proposals",
            "Team vault proposals: beliefs proposed by agents and teammates awaiting acceptance. Read-only view of the unattended half of the team vault — proposals are not beliefs until a person accepts them. Use to see what the team is considering before it lands in the vault.",
            &[opt(
                "status",
                "string",
                "Filter by status: proposed, accepted, rejected, expired (default: all)",
            )],
            READ_ONLY,
            vault_proposals_schema(),
        ),
        tool(
            "mem_search_team",
            "Search the shared team vault by relevance",
            &[req(
                "query",
                "string",
                "Search text matched against entity names and summaries",
            )],
            READ_ONLY,
        ),
        tool(
            "vault_asof_team",
            "Team vault belief state at a point in time",
            &[
                req("name", "string", "Entity name"),
                opt("at", "integer", "Epoch millis; defaults to now"),
            ],
            READ_ONLY,
        ),
    ]
}

/// Render a plain-text tool manifest: a `tools=<n>` header followed by one
/// `<name>` line per entry, in the order given. Pure — no I/O, no engine, no
/// global state. An empty slice renders exactly `tools=0`.
pub fn render_tool_manifest(names: &[String]) -> String {
    let mut out = format!("tools={}", names.len());
    for name in names {
        out.push('\n');
        out.push_str(name);
    }
    out
}

// ---------------------------------------------------------------------------
// Declared result shapes for the temporal quartet.
//
// These are the schemas a host validates `structuredContent` against, so each
// one describes what its handler returns *exactly* — the envelope's fields and
// their types. Item internals stay loose on purpose: pinning every journal
// column would turn any engine change into a protocol change. The guard test
// `typed_outputs_match_their_declared_schemas` walks the live payloads against
// these, because a schema that does not match what we send is worse than none.

fn vault_history_schema() -> Value {
    output_object(
        json!({
            "entity": {"type": "string", "description": "The entity name as asked"},
            "versions": {
                "type": "array",
                "items": {"type": "object"},
                "description": "Every version of the entity, oldest first, each with its validity window and change reason"
            },
            "count": {"type": "integer", "description": "Number of versions returned"},
            "unattributed_facts": {"type": "integer", "description": "Facts in the chain whose author nobody recorded"},
            "total": {"type": "integer", "description": "Versions in the full history before paging"},
            "has_more": {"type": "boolean", "description": "True when a later page exists; next_step carries the exact follow-up call"},
            "next_step": {"type": "string", "description": "Ready-to-run follow-up vault_history call when has_more, or the resolution guidance when unresolved; empty otherwise"},
            "resolved": {"type": "boolean", "description": "False when the asked name matched no single entity (see candidates)"},
            "resolved_name": {"type": "string", "description": "The entity name actually resolved, when fuzzy matching rewrote the asked name"},
            "name_match": {"type": "string", "description": "How a fuzzy name resolved: case-insensitive exact, prefix, or substring"},
            "candidates": {"type": "array", "items": {"type": "string"}, "description": "Candidate entity names when the asked name is ambiguous (capped at 10)"},
        }),
        &["entity", "versions", "count", "unattributed_facts"],
    )
}

fn vault_asof_schema() -> Value {
    output_object(
        json!({
            "entity": {"type": "string"},
            "as_of_ms": {"type": "integer", "description": "The instant asked about"},
            "known_ms": {"type": "integer", "description": "The recorded-time cut; present only when the caller supplied one"},
            "now_ms": {"type": "integer", "description": "Server clock when the answer was computed"},
            "believed_at": {
                "type": "array",
                "items": {"type": "object"},
                "description": "Entity versions whose validity window covers the instant"
            },
            "facts": {"type": "array", "items": {"type": "object"}, "description": "Facts believed at that instant"},
            "relations": {"type": "array", "items": {"type": "object"}, "description": "Outgoing relations believed at that instant"},
            "note": {
                "type": "string",
                "description": "Explains an empty `believed_at` (the entity was not believed then); empty otherwise"
            },
        }),
        &[
            "entity",
            "as_of_ms",
            "now_ms",
            "believed_at",
            "facts",
            "relations",
            "note",
        ],
    )
}

fn vault_contradictions_schema() -> Value {
    output_object(
        json!({
            "entity": {"type": "string"},
            "contradictions": {
                "type": "array",
                "items": {"type": "object"},
                "description": "Journaled versions and revoked relations, each with when and why the vault changed its mind. The closing side carries previous_name/previous_summary."
            },
            "count": {"type": "integer"},
            "current_belief": {
                "type": "object",
                "description": "The other side of the disagreement: the still-open belief with its facts and provenance. `present:false` means every generation is closed — no current belief is invented."
            },
            "guidance": {"type": "string", "description": "How to treat the current belief given what was found"},
        }),
        &[
            "entity",
            "contradictions",
            "count",
            "current_belief",
            "guidance",
        ],
    )
}

/// The verify report: a closed envelope with one row per check. `note` states
/// the claims fence in the payload itself, so a host that renders only the
/// structured half cannot silently turn a consistency check into an
/// authenticity claim.
fn evidence_receipt_verify_schema() -> Value {
    output_object(
        json!({
            "schema": {"type": "string", "description": "The receipt schema that was verified, e.g. mn-receipt/1"},
            "commit": {"type": "string", "description": "The commit the verification was requested for"},
            "bound_commit": {"type": "string", "description": "The commit the receipt actually names"},
            "ok": {"type": "boolean", "description": "True only when every check passed"},
            "checks": {
                "type": "array",
                "description": "One row per check, including checks that could not run",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"},
                        "ok": {"type": "boolean"},
                        "detail": {"type": "string"},
                    },
                    "required": ["name", "ok", "detail"],
                    "additionalProperties": false,
                }
            },
            "note": {"type": "string", "description": "Claims fence: local consistency check, not an authenticity attestation"},
        }),
        &["schema", "commit", "bound_commit", "ok", "checks", "note"],
    )
}

fn vault_invariants_schema() -> Value {
    output_object(
        json!({
            "schema": {"type": "string", "description": "mn-invariants/1"},
            "rows": {
                "type": "array",
                "description": "Exactly ten rows, MI-1 through MI-10, in order",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "string"},
                        "title": {"type": "string"},
                        "status": {"type": "string", "enum": ["pass", "violation", "not_modelled"]},
                        "evidence": {"type": "string"},
                        "affected_count": {"type": ["integer", "null"]},
                    }
                }
            },
            "has_violations": {"type": "boolean"},
            "violations": {"type": "integer"},
            "not_modelled": {"type": "integer"},
            "gate": {"type": "string", "enum": ["pass", "fail"]},
        }),
        &[
            "schema",
            "rows",
            "has_violations",
            "violations",
            "not_modelled",
            "gate",
        ],
    )
}

fn vault_top_schema() -> Value {
    output_object(
        json!({
            "top": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "entity_id": {"type": "integer"},
                        "name": {"type": "string"},
                        "kind": {"type": "string"},
                        "access_count": {"type": "integer"},
                        "decayed_score": {"type": "number", "description": "Present only when half-life decay is active: accesses weighted by exponential decay, so recent hits count more than old ones"}
                    }
                },
                "description": "Entities ranked by access frequency, then recency — or by decayed score when a half-life is configured"
            },
            "note": {"type": "string", "description": "How the ranking is computed"},
        }),
        &["top", "note"],
    )
}
fn vault_proposals_schema() -> Value {
    output_object(
        json!({
            "proposals": {
                "type": "array",
                "items": {"type": "object"},
                "description": "Each proposal: a belief proposed by an agent or teammate awaiting acceptance"
            },
            "count": {"type": "integer"},
            "waiting": {"type": "integer", "description": "Proposals still in 'proposed' status"},
        }),
        &["proposals", "count", "waiting"],
    )
}

// -------------------------------------------------------------------------
// sequential thinking
// -------------------------------------------------------------------------

static THINK_LOG: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn think(args: &Value) -> Value {
    let step = arg_str(args, "step").unwrap_or_default();
    let mut log = THINK_LOG.lock().unwrap_or_else(|p| p.into_inner());
    log.push(step);
    let chain: Vec<Value> = log
        .iter()
        .enumerate()
        .map(|(i, s)| json!({ "step": i + 1, "text": s }))
        .collect();
    json!({ "chain": chain, "steps": chain.len() })
}

// -------------------------------------------------------------------------
// filesystem (bounded)
// -------------------------------------------------------------------------

pub(crate) fn fs_list(args: &Value, vault: Option<&Path>) -> Result<Value> {
    let path = arg_str(args, "path")?;
    let depth = arg_usize(args, "depth", 0).min(4);
    let workspace = crate::kg_tools::confined_workspace_root(vault)?;
    let root = crate::kg_tools::resolve_workspace_path(&workspace, &path)?;
    let mut entries: Vec<Value> = Vec::new();
    let mut stack: Vec<(std::path::PathBuf, usize)> = vec![(root, 0)];
    while let Some((dir, d)) = stack.pop() {
        if d > depth {
            continue;
        }
        let mut dir_entries = std::fs::read_dir(&dir)
            .with_context(|| format!("read_dir {}", dir.display()))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        dir_entries.sort_by_key(|e| e.file_name());
        for e in dir_entries {
            if entries.len() >= 500 {
                break;
            }
            let ft = e.file_type()?;
            let name = e.file_name().to_string_lossy().to_string();
            if ft.is_dir() {
                entries.push(json!({ "name": name, "kind": "dir", "size": null }));
                if d < depth {
                    stack.push((e.path(), d + 1));
                }
            } else {
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                entries.push(json!({ "name": name, "kind": "file", "size": size }));
            }
        }
    }
    Ok(json!({
        "entries": entries,
        "count": entries.len(),
        "workspace": crate::kg_tools::display_path(&workspace),
    }))
}

pub(crate) fn fs_read(args: &Value, vault: Option<&Path>) -> Result<Value> {
    let path = arg_str(args, "path")?;
    let start = arg_usize(args, "start_line", 0);
    let max_lines = arg_usize(args, "max_lines", 2000).min(2000);
    let workspace = crate::kg_tools::confined_workspace_root(vault)?;
    let root = crate::kg_tools::resolve_workspace_path(&workspace, &path)?;
    let bytes = std::fs::read(&root).with_context(|| format!("read {}", root.display()))?;
    if bytes.len() > 120 * 1024 {
        return Ok(json!({
            "error": "file exceeds 120 KB bound",
            "size_bytes": bytes.len(),
        }));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().skip(start).take(max_lines).collect();
    let numbered: Vec<Value> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| json!({ "line": start + i + 1, "text": l }))
        .collect();
    Ok(json!({
        "path": crate::normalize_path_str(&root.display().to_string()),
        "lines_returned": numbered.len(),
        "total_lines": text.lines().count(),
        "content": numbered,
    }))
}

// -------------------------------------------------------------------------
// git (read-only, bounded)
// -------------------------------------------------------------------------

/// A git pathspec must stay relative to the trusted workspace and cannot be an
/// option (`--` is always inserted before it) or climb with `..`.
fn safe_git_path(path: &str) -> Result<()> {
    use std::path::Component;
    let parsed = Path::new(path);
    if parsed.is_absolute()
        || parsed.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        anyhow::bail!("git path `{path}` escapes the MCP server's trusted workspace");
    }
    Ok(())
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .context("failed to run git (is it on PATH?)")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        anyhow::bail!("git {} failed: {}", args.join(" "), err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub(crate) fn git_status(vault: Option<&Path>) -> Result<Value> {
    let root = crate::kg_tools::confined_workspace_root(vault)?;
    let short = git(&root, &["status", "--short", "--branch"])?;
    let lines: Vec<String> = short.lines().map(|l| l.to_string()).collect();
    Ok(json!({ "status": lines }))
}

fn git_diff_args(staged: bool, path: Option<&str>) -> Vec<String> {
    let mut cmd: Vec<String> = vec!["diff".into(), "--no-ext-diff".into(), "--unified=3".into()];
    if staged {
        cmd.push("--cached".into());
    } else {
        cmd.push("HEAD".into());
    }
    if let Some(p) = path {
        cmd.push("--".into());
        cmd.push(p.into());
    }
    cmd
}

pub(crate) fn git_diff(args: &Value, vault: Option<&Path>) -> Result<Value> {
    let root = crate::kg_tools::confined_workspace_root(vault)?;
    let path = args.get("path").and_then(|v| v.as_str());
    if let Some(p) = path {
        safe_git_path(p)?;
    }
    let staged = args
        .get("staged")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let run = |args: &[String]| -> Result<String> {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        git(&root, &refs)
    };
    let out = if staged {
        run(&git_diff_args(true, path))?
    } else {
        match run(&git_diff_args(false, path)) {
            Ok(out) => out,
            Err(_) => {
                // Unborn HEAD (a new repository with no commits): show the
                // staged changes against the empty tree plus any unstaged
                // changes against the index.
                let cached = run(&git_diff_args(true, path))?;
                let mut unstaged = vec![
                    "diff".to_string(),
                    "--no-ext-diff".to_string(),
                    "--unified=3".to_string(),
                ];
                if let Some(p) = path {
                    unstaged.push("--".to_string());
                    unstaged.push(p.to_string());
                }
                let worktree = run(&unstaged).unwrap_or_default();
                if cached.is_empty() || worktree.is_empty() || cached.ends_with('\n') {
                    format!("{cached}{worktree}")
                } else {
                    format!("{cached}\n{worktree}")
                }
            }
        }
    };
    let lines: Vec<&str> = out.lines().take(8000).collect();
    Ok(json!({
        "diff": lines.join("\n"),
        "truncated": out.lines().count() > 8000,
    }))
}

pub(crate) fn git_log(args: &Value, vault: Option<&Path>) -> Result<Value> {
    let root = crate::kg_tools::confined_workspace_root(vault)?;
    let n = arg_usize(args, "n", 20).min(50);
    let path = args.get("path").and_then(|v| v.as_str());
    if let Some(p) = path {
        safe_git_path(p)?;
    }
    let mut cmd: Vec<String> = vec![
        "log".into(),
        format!("--max-count={n}"),
        "--pretty=format:%h %an %ad %s".into(),
        "--date=short".into(),
    ];
    if let Some(p) = path {
        cmd.push("--".into());
        cmd.push(p.into());
    }
    let cmd_refs: Vec<&str> = cmd.iter().map(|s| s.as_str()).collect();
    let out = git(&root, &cmd_refs)?;
    let commits: Vec<Value> = out
        .lines()
        .map(|l| {
            let parts: Vec<&str> = l.splitn(4, ' ').collect();
            json!({
                "hash": parts.first().copied().unwrap_or(""),
                "author": parts.get(1).copied().unwrap_or(""),
                "date": parts.get(2).copied().unwrap_or(""),
                "subject": parts.get(3).copied().unwrap_or(""),
            })
        })
        .collect();
    Ok(json!({ "commits": commits }))
}

// -------------------------------------------------------------------------
// temporal vault (the moat)
// -------------------------------------------------------------------------

// Lineage is owned by `memnoth-engine::vault_history::lineage_ids`. This tool
// used to follow `supersedes` *relation rows* instead of the metadata stamps the
// writer actually puts down. A CLI correction writes metadata only — no
// relation — so the two surfaces disagreed about which entities belonged to one
// belief. Every temporal tool now resolves names through the one engine helper.

/// Fuzzy name resolution outcome for `vault_history`: one entity, several
/// candidates (the caller must choose — guessing here would attribute one
/// entity's history to another), or nothing at all.
enum FuzzyName {
    Unique(String, &'static str),
    Ambiguous(Vec<String>),
    None,
}

/// Resolve a name the exact lineage walk could not find, in widening stages:
/// case-insensitive exact, then prefix, then substring — over every entity
/// name the vault has ever carried. The first stage that matches anything
/// decides; more than one candidate at that stage is ambiguous.
fn fuzzy_entity_name(engine: &MemoryEngine, asked: &str) -> FuzzyName {
    let conn = engine.connection();
    let Ok(mut stmt) = conn.prepare("SELECT DISTINCT name FROM entities") else {
        return FuzzyName::None;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return FuzzyName::None;
    };
    let names: Vec<String> = rows.flatten().collect();
    let lowered = asked.to_ascii_lowercase();
    fn stage_matches(stage: usize, name: &str, needle: &str) -> bool {
        match stage {
            0 => name == needle,
            1 => name.starts_with(needle),
            _ => name.contains(needle),
        }
    }
    let stages: [(&str, usize); 3] = [
        ("case-insensitive exact", 0),
        ("prefix", 1),
        ("substring", 2),
    ];
    for (how, stage) in stages {
        let mut candidates: Vec<String> = names
            .iter()
            .filter(|name| stage_matches(stage, &name.to_ascii_lowercase(), &lowered))
            .cloned()
            .collect();
        candidates.sort();
        candidates.dedup();
        match candidates.len() {
            0 => continue,
            1 => return FuzzyName::Unique(candidates.pop().expect("one candidate"), how),
            _ => {
                candidates.truncate(10);
                return FuzzyName::Ambiguous(candidates);
            }
        }
    }
    FuzzyName::None
}

pub(crate) fn vault_history(engine: &MemoryEngine, args: &Value) -> Result<Value> {
    let asked = arg_str(args, "name")?;
    let limit = arg_usize(args, "limit", 30).clamp(1, 100);
    let offset = arg_usize(args, "offset", 0);
    // Fuzzy resolution only when the exact lineage walk finds nothing — a
    // name that resolves exactly (including through canonical names and
    // aliases) keeps today's answer byte-for-byte. An ambiguous fuzzy name
    // is never guessed: candidates plus a next step come back instead.
    let fuzzy = if memnoth_engine::vault_history::lineage_ids(engine, &asked)?.is_empty() {
        match fuzzy_entity_name(engine, &asked) {
            FuzzyName::Unique(name, how) => Some((name, how)),
            FuzzyName::Ambiguous(candidates) => {
                return Ok(json!({
                    "entity": asked,
                    "resolved": false,
                    "candidates": candidates,
                    "versions": [],
                    "count": 0,
                    "total": 0,
                    "has_more": false,
                    "unattributed_facts": 0,
                    "next_step": format!(
                        "{} is ambiguous; call vault_history with one exact candidate name from `candidates`",
                        crate::json_quoted(&asked)
                    ),
                }));
            }
            FuzzyName::None => {
                return Ok(json!({
                    "entity": asked,
                    "resolved": false,
                    "candidates": [],
                    "versions": [],
                    "count": 0,
                    "total": 0,
                    "has_more": false,
                    "unattributed_facts": 0,
                    "next_step": format!(
                        "no entity matches {}; call mem_search {{\"query\": {}}} to find the right name",
                        crate::json_quoted(&asked),
                        crate::json_quoted(&asked)
                    ),
                }));
            }
        }
    } else {
        None
    };
    let name = fuzzy
        .as_ref()
        .map(|(resolved, _)| resolved.clone())
        .unwrap_or_else(|| asked.clone());
    // Delegate to the engine's temporal history so every surface returns the
    // same shape: each version carries its `chain` of facts with the source →
    // date → author provenance chain. A missing source is reported as null
    // with "source" named in `unknown`, never invented.
    let mut result = memnoth_engine::entity_history(engine, &name)?;
    // Provenance is already in the chain; `fact` only narrows it to the claim
    // the caller asked "why" about. This is a projection over engine output,
    // never a second provenance implementation: the author/source/date fields
    // come straight from `provenance_of` in the engine, so a fact's provenance
    // is identical whether read here or through `mn vault history`.
    let needle = args
        .get("fact")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_ascii_lowercase);
    if let Some(needle) = needle {
        let mut unattributed = 0usize;
        if let Some(versions) = result["versions"].as_array_mut() {
            for version in versions.iter_mut() {
                if let Some(chain) = version["chain"].as_array_mut() {
                    chain.retain(|fact| {
                        fact["fact"]
                            .as_str()
                            .is_some_and(|text| text.to_ascii_lowercase().contains(&needle))
                    });
                    unattributed += chain.iter().filter(|fact| fact["author"].is_null()).count();
                }
            }
        }
        result["unattributed_facts"] = json!(unattributed);
    }
    // Page the versions (`limit`/`offset`): `total` is the full history,
    // `count` the page, and `next_step` the exact follow-up call when more
    // remains — a truncated history must never read as a complete one.
    let versions: Vec<Value> = result["versions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .skip(offset)
        .take(limit)
        .collect();
    let total = result["count"].as_u64().unwrap_or(0) as usize;
    let returned = versions.len();
    let has_more = offset + returned < total;
    result["versions"] = json!(versions);
    result["count"] = json!(returned);
    result["total"] = json!(total);
    result["has_more"] = json!(has_more);
    result["next_step"] = json!(if has_more {
        format!(
            "vault_history {{\"name\": {}, \"limit\": {limit}, \"offset\": {}}}",
            crate::json_quoted(&name),
            offset + returned
        )
    } else {
        String::new()
    });
    result["resolved"] = json!(true);
    if let Some((resolved_name, how)) = &fuzzy {
        result["resolved_name"] = json!(resolved_name);
        result["name_match"] = json!(how);
    }
    Ok(result)
}

pub(crate) fn vault_asof(engine: &MemoryEngine, args: &Value, now: i64) -> Result<Value> {
    let name = arg_str(args, "name")?;
    // Required in this tool's schema. Defaulting it to 0 answered "nothing was
    // believed at the epoch" for a call that simply left the instant out.
    if args.get("as_of_ms").is_none() {
        anyhow::bail!(
            "missing integer argument: as_of_ms (use the `now` tool for the current instant)"
        );
    }
    // Epoch-ms numbers keep working; `YYYY-MM-DD` (day-start UTC) and
    // RFC3339 strings are accepted too, and anything else errors naming the
    // accepted formats instead of silently answering for the epoch.
    let as_of = crate::parse_epoch_ms_value(&args["as_of_ms"], "as_of_ms")?;
    let known = match args.get("known_ms") {
        Some(value) => Some(crate::parse_epoch_ms_value(value, "known_ms")?),
        None => None,
    };
    // Resolve the name through the engine's lineage closure, not through
    // `supersedes` relation rows. CLI corrections write lineage as metadata;
    // a relation-based walk could not see them, so this tool and `mn vault
    // asof --name` answered differently for the same renamed belief.
    let ids = memnoth_engine::vault_history::lineage_ids(engine, &name)?;
    let conn = engine.connection();
    let mut believed: Vec<Value> = Vec::new();
    for id in &ids {
        let row = conn
            .query_row(
                "SELECT id, name, canonical_name, valid_from, valid_to, summary \
                   FROM entities WHERE id = ?1 AND valid_from <= ?2 \
                     AND (valid_to IS NULL OR valid_to > ?2) \
                     AND (invalid_at IS NULL OR invalid_at > ?2)",
                params![id, as_of],
                |r| {
                    Ok(json!({
                        "entity_id": r.get::<_, i64>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "canonical_name": r.get::<_, Option<String>>(2)?,
                        "valid_from": r.get::<_, i64>(3)?,
                        "valid_to": r.get::<_, Option<i64>>(4)?,
                        "summary": r.get::<_, Option<String>>(5)?,
                    }))
                },
            )
            .optional()?;
        if let Some(row) = row {
            believed.push(row);
        }
    }
    believed.sort_by_key(|v| v["valid_from"].as_i64().unwrap_or(0));
    // The newest open generation is the one whose facts the caller wants; when
    // every generation is closed, fall back to the oldest id so the answer can
    // still say which lineage was inspected.
    let entity_id = believed
        .last()
        .and_then(|v| v["entity_id"].as_i64())
        .or_else(|| ids.first().copied())
        .unwrap_or(0);
    // facts + relations believed at as_of
    // The second clock. `recorded_at <= known` is a separate question from
    // `valid_from <= as_of`: the first asks what we had learned by then, the
    // second what was true then. NULL recorded_at is excluded rather than
    // guessed, matching the SQL comparison's own semantics. (`known` was
    // parsed with `as_of` above so both clocks accept the same ISO forms.)

    let mut facts = Vec::new();
    let mut rels = Vec::new();
    if entity_id > 0 {
        // Facts believed at `as_of`, each carrying `recorded_at` and
        // `provenance` (`{"user","agent"}`) — same shape the CLI's vault
        // history returns so a fact's provenance is identical whichever
        // surface reads it.
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<Value> {
            let provenance: String = r.get(5)?;
            Ok(json!({
                "content": r.get::<_, String>(0)?,
                "kind": r.get::<_, String>(1)?,
                "confidence": r.get::<_, f64>(2)?,
                "valid_from": r.get::<_, i64>(3)?,
                "recorded_at": r.get::<_, Option<i64>>(4)?,
                "provenance": serde_json::from_str::<Value>(&provenance)
                    .unwrap_or(Value::Null),
            }))
        };
        if let Some(known_ms) = known {
            if let Ok(mut stmt) = engine.connection().prepare(
                "SELECT content, kind, confidence, valid_from, recorded_at, provenance \
                     FROM observations WHERE entity_id = ?1 AND valid_from <= ?2 \
                       AND (valid_to IS NULL OR valid_to > ?2) \
                       AND (invalid_at IS NULL OR invalid_at > ?2) \
                       AND recorded_at IS NOT NULL AND recorded_at <= ?3 \
                     ORDER BY valid_from, id",
            ) && let Ok(rows) =
                stmt.query_map(params![entity_id, as_of, known_ms], |r| map_row(r))
            {
                for row in rows {
                    facts.push(row?);
                }
            }
        } else if let Ok(mut stmt) = engine.connection().prepare(
            "SELECT content, kind, confidence, valid_from, recorded_at, provenance \
                 FROM observations WHERE entity_id = ?1 AND valid_from <= ?2 \
                   AND (valid_to IS NULL OR valid_to > ?2) \
                   AND (invalid_at IS NULL OR invalid_at > ?2) \
                 ORDER BY valid_from, id",
        ) && let Ok(rows) = stmt.query_map(params![entity_id, as_of], |r| map_row(r))
        {
            for row in rows {
                facts.push(row?);
            }
        }
        if let Ok(out) = engine.outgoing_relations(entity_id, as_of) {
            rels = out
                    .into_iter()
                    .map(|r| json!({ "target_id": r.target_id, "kind": r.kind, "confidence": r.confidence }))
                    .collect();
        }
    }
    let mut result = json!({
        "entity": name,
        "as_of_ms": as_of,
        "now_ms": now,
        "believed_at": believed,
        "facts": facts,
        "relations": rels,
        "note": if believed.is_empty() { "entity was not believed at this instant" } else { "" },
    });
    if let Some(known_ms) = known {
        result["known_ms"] = json!(known_ms);
    }
    Ok(result)
}

/// The team's unattended queue: beliefs proposed by agents and teammates that
/// no person has accepted yet.
///
/// This reads the `proposals` table, never `observations` — that separation is
/// what makes "not a belief until accepted" structural rather than a policy a
/// caller can forget. `waiting` counts what still needs a decision, so a queue
/// filtered to `accepted` truthfully reports no work waiting rather than
/// hiding the rest.
///
/// An unknown `status` is an error, not a silent empty list: a host that typos
/// `proposed` must not read "the team proposed nothing" from the answer.
pub(crate) fn vault_proposals(engine: &MemoryEngine, args: &Value, now: i64) -> Result<Value> {
    const STATUSES: [&str; 4] = ["proposed", "accepted", "rejected", "expired"];
    let raw = arg_str(args, "status").ok();
    let status = raw
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(status) = status
        && !STATUSES.contains(&status)
    {
        anyhow::bail!(
            "status must be one of proposed, accepted, rejected, expired; got '{status}'"
        );
    }
    let rows = engine.list_proposals(status, now)?;
    let waiting = rows.iter().filter(|row| row.status == "proposed").count();
    let proposals: Vec<Value> = rows
        .iter()
        .map(serde_json::to_value)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(json!({
        "proposals": proposals,
        "count": proposals.len(),
        "waiting": waiting,
    }))
}

/// Exponential half-life decay over the engine's access counters.
///
/// The ideal quantity is `effective = Σ_hits 0.5^(age/half_life)` — a hit today
/// counts 1.0, one half-life ago 0.5, two 0.25. That is what "frequency then
/// recency" was approximating by sorting: a raw count lets a 200-hit entity
/// that has been dead for a year outrank a 10-hit entity that is load-bearing
/// *this week*, and the question a ranking answers should be "what matters
/// now", not "what mattered once".
///
/// The engine keeps only aggregate counters (`access_stats`: count +
/// last_access), not a per-hit log, and the engine is another lane's file. So
/// this is the exact integral of the **uniform-spread approximation**: the
/// `access_count` hits are modelled as evenly distributed over
/// `[created_at, last_access]`, which integrates in closed form to
///
/// `count × half/(ln2·W) × (0.5^(age_last/half) − 0.5^(age_created/half))`,
///
/// `W = last_access − created_at` (collapsing to `count × 0.5^(age_last/half)`
/// when W ≤ 0, i.e. a single instantaneous burst). For spread-out traffic this
/// tracks the true sum closely; for a single old burst it is exact. A per-hit
/// access log in the engine would make this exact — filed to the KG lane
/// (`L-MCP-29`), and this function is the only place that changes.
///
/// Read-only and pure: a presentation decision ("rank by what matters now")
/// over data the engine already records. The engine's `top_entities` stays the
/// raw ordering for callers who want it.
fn decayed_access(
    conn: &rusqlite::Connection,
    half_life_ms: i64,
    now: i64,
) -> Result<HashMap<i64, f64>> {
    let mut out: HashMap<i64, f64> = HashMap::new();
    if half_life_ms <= 0 {
        return Ok(out);
    }
    let half = half_life_ms as f64;
    let mut stmt = conn.prepare(
        "SELECT a.entity_id, a.access_count, a.last_access, e.created_at \
         FROM access_stats a JOIN entities e ON e.id = a.entity_id \
         WHERE e.valid_from <= ?1 AND (e.valid_to IS NULL OR e.valid_to > ?1)",
    )?;
    let mut rows = stmt.query(params![now])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let count: i64 = row.get(1)?;
        let last: Option<i64> = row.get(2)?;
        let created: i64 = row.get(3)?;
        if count <= 0 {
            continue;
        }
        // Missing last_access (never read) contributes nothing.
        let Some(last) = last else { continue };
        let window = (last - created).max(0) as f64;
        let age_last = (now - last).max(0) as f64;
        let effective = if window <= 0.0 {
            count as f64 * 0.5f64.powf(age_last / half)
        } else {
            let age_created = (now - created).max(0) as f64;
            let ln2 = std::f64::consts::LN_2;
            count as f64
                * (half / (ln2 * window))
                * (0.5f64.powf(age_last / half) - 0.5f64.powf(age_created / half))
        };
        if effective > 0.0 {
            out.insert(id, effective);
        }
    }
    Ok(out)
}

pub(crate) fn vault_top(engine: &MemoryEngine, args: &Value, now: i64) -> Result<Value> {
    let limit = arg_usize(args, "limit", 10);
    // Per-call `decay_ms` wins; `MEMNOTH_MCP_VAULT_TOP_DECAY_MS` (e.g.
    // 604800000 = 7 days) is the deployment-wide default. Default OFF either
    // way: a half-life is a policy choice, and silently changing an existing
    // ranking's order is not a default a host ever asked for.
    let decay_ms = args.get("decay_ms").and_then(|v| v.as_i64()).or_else(|| {
        std::env::var("MEMNOTH_MCP_VAULT_TOP_DECAY_MS")
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
    });
    let items: Vec<Value> = if let Some(half_life) = decay_ms.filter(|h| *h > 0) {
        // Decay reorders, so the candidate set is the whole decayed map, not a
        // raw-count page: a recently-hot entity outside the count top-N must be
        // able to surface — that is the entire point of the decay pass.
        let conn = engine.connection();
        let mut decayed: Vec<(i64, f64)> =
            decayed_access(conn, half_life, now)?.into_iter().collect();
        decayed.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut items: Vec<Value> = Vec::new();
        for (id, d) in decayed {
            if items.len() >= limit {
                break;
            }
            let Some(e) = engine.entity_at(id, now)? else {
                continue;
            };
            let count: i64 = conn
                .query_row(
                    "SELECT access_count FROM access_stats WHERE entity_id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            items.push(json!({
                "entity_id": e.id,
                "name": e.name,
                "kind": e.kind.as_str(),
                "access_count": count,
                "decayed_score": (d * 1000.0).round() / 1000.0,
            }));
        }
        items
    } else {
        engine
            .top_entities(now, limit)?
            .into_iter()
            .map(|(e, count)| {
                json!({
                    "entity_id": e.id,
                    "name": e.name,
                    "kind": e.kind.as_str(),
                    "access_count": count,
                })
            })
            .collect()
    };
    let note = if decay_ms.is_some() {
        "ranked by exponential half-life decay of per-hit accesses (what matters now); raw access_count kept for comparison — depth of team knowledge, memary-style"
    } else {
        "ranked by access frequency then recency — depth of team knowledge, memary-style"
    };
    Ok(json!({
        "top": items,
        "note": note,
    }))
}

pub(crate) fn vault_contradictions(engine: &MemoryEngine, args: &Value) -> Result<Value> {
    let name = arg_str(args, "name")?;
    // Delegate to the engine's name-scoped audit. This MCP surface used to carry
    // its own SQL copy of the query; it double-counted a generation whose live
    // row and journal row share an entity_id and returned only the closing side.
    // The engine de-duplicates and adds `current_belief`, so the two surfaces
    // answer the same question with the same both-sides shape.
    let mut result = memnoth_engine::vault_contradictions(engine, &name)?;
    // `current_belief` is an object in the declared schema even when every
    // generation is closed. `present:false` says that plainly rather than
    // emitting null (which a strict host would reject against the schema) and
    // rather than inventing a belief that does not exist.
    if result["current_belief"].is_null() {
        result["current_belief"] = json!({"present": false});
    } else {
        result["current_belief"]["present"] = json!(true);
    }
    Ok(result)
}

/// The vault invariant gate, read-only. Delegates to the engine checker so the
/// MCP surface and `mn vault invariants` cannot disagree about a rule's status.
pub(crate) fn vault_invariants(engine: &MemoryEngine, _args: &Value) -> Result<Value> {
    use memnoth_engine::store::invariants::{InvariantStatus, check_invariants};

    let report = check_invariants(engine.connection());

    fn word(status: InvariantStatus) -> &'static str {
        match status {
            InvariantStatus::Pass => "pass",
            InvariantStatus::Violation => "violation",
            InvariantStatus::NotModelled => "not_modelled",
        }
    }

    let rows: Vec<Value> = report
        .rows
        .iter()
        .map(|row| {
            json!({
                "id": row.id,
                "title": row.title,
                "status": word(row.status),
                "evidence": row.evidence,
                "affected_count": row.affected_count,
            })
        })
        .collect();

    Ok(json!({
        "schema": "mn-invariants/1",
        "rows": rows,
        "has_violations": report.has_violations(),
        "violations": report.violations().len(),
        "not_modelled": report.not_modelled().len(),
        "gate": if report.has_violations() { "fail" } else { "pass" },
    }))
}

/// Search the shared team vault: same shape as `mem_search` but reads the
/// team namespace path configured by `mcp add --team`.
pub(crate) fn mem_search_team(engine: &MemoryEngine, query: &str) -> Result<Value> {
    let conn = engine.connection();
    // Access counters live in `access_stats`, joined — never-read entities
    // count as zero rather than erroring the whole search.
    let mut stmt = conn.prepare(
        "SELECT e.name, e.kind, e.summary, e.confidence FROM entities e \
         LEFT JOIN access_stats a ON a.entity_id = e.id \
         WHERE e.name LIKE ?1 OR e.summary LIKE ?1 \
         ORDER BY COALESCE(a.access_count, 0) DESC LIMIT 20",
    )?;
    let rows = stmt.query_map(params![format!("%{query}%")], |r| {
        Ok(json!({
            "name": r.get::<_, String>(0)?,
            "kind": r.get::<_, String>(1)?,
            "summary": r.get::<_, Option<String>>(2)?,
            "confidence": r.get::<_, f64>(3)?,
        }))
    })?;
    let mut hits = Vec::new();
    for row in rows {
        hits.push(row?);
    }
    Ok(json!({
        "query": query,
        "scope": "team",
        "hits": hits,
    }))
}

/// Team vault belief state at a point in time: same as `vault_asof` but for
/// the team namespace.
pub(crate) fn vault_asof_team(engine: &MemoryEngine, name: &str, at_ms: i64) -> Result<Value> {
    let conn = engine.connection();
    // Versions are keyed by `entity_id`; the name lives on the entity row.
    let mut stmt = conn.prepare(
        "SELECT v.snapshot, v.valid_from, v.valid_to FROM entity_versions v \
         JOIN entities e ON e.id = v.entity_id \
         WHERE e.name = ?1 AND v.valid_from <= ?2 AND (v.valid_to IS NULL OR v.valid_to > ?2) \
         ORDER BY v.valid_from DESC LIMIT 1",
    )?;
    let row = stmt.query_row(params![name, at_ms], |r| {
        let snapshot: String = r.get(0)?;
        let parsed: Value = serde_json::from_str(&snapshot).unwrap_or(Value::Null);
        Ok(json!({
            "entity": name,
            "at": at_ms,
            "scope": "team",
            "belief": parsed,
        }))
    })?;
    Ok(row)
}

// -------------------------------------------------------------------------
// evidence: receipt verification
//
// The `mn-receipt/1` document model lives in the CLI crate, which this server
// cannot depend on (the dependency direction is CLI -> mcp). Until that model
// and `verify()` are extracted into a shared `memnoth-evidence` crate, this is
// the smallest equivalent: the document is read as JSON and every check is
// recomputed locally. The checks mirror `receipt.rs` so the two surfaces cannot
// disagree about what "verified" means. No new dependency is introduced —
// `sha2` is already a dependency of this crate.
// -------------------------------------------------------------------------

const RECEIPT_SCHEMA_FAMILY: &str = "mn-receipt";
const RECEIPT_SCHEMA_VERSION: u32 = 1;

const RECEIPT_CLAIMS_FENCE: &str = "Local consistency check: schema, commit binding, patch digest \
     and file list are recomputed from the local repository where one is available; approvals and \
     beliefs are read as recorded, with unmeasured fields named rather than filled. This is NOT an \
     authenticity attestation or a digital signature, and it makes no claim about a hosted service.";

fn receipt_schema_supported(schema: &str) -> bool {
    match schema.rsplit_once('/') {
        Some((family, major)) => {
            family == RECEIPT_SCHEMA_FAMILY && major.parse::<u32>() == Ok(RECEIPT_SCHEMA_VERSION)
        }
        None => false,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize()[..])
}

fn git_bytes(root: &Path, args: &[&str]) -> std::result::Result<Vec<u8>, String> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|e| format!("run `git {}`: {e}", args.join(" ")))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(output.stdout)
}

fn git_text(root: &Path, args: &[&str]) -> std::result::Result<String, String> {
    Ok(String::from_utf8_lossy(&git_bytes(root, args)?)
        .trim()
        .to_string())
}

fn push_check(checks: &mut Vec<Value>, name: &str, ok: bool, detail: String) {
    checks.push(json!({"name": name, "ok": ok, "detail": detail}));
}

/// Verify an `mn-receipt/1` document against its commit.
///
/// Every check is reported, including the ones that could not run. A receipt
/// whose commit left the repository is verified as far as it can be: the
/// schema, binding, approvals and beliefs are still readable, and the checks
/// that need the commit say so instead of disappearing from the report — a
/// report listing only what it checked reads as a report where all passed.
pub(crate) fn evidence_receipt_verify(args: &Value, workspace: Option<&Path>) -> Result<Value> {
    let mut wanted = args
        .get("commit")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or("HEAD")
        .to_owned();

    // A caller-supplied document wins; otherwise read the receipt this vault
    // wrote. A full object name whose receipt is on disk is readable even when
    // git no longer knows the commit (amend / rebase / force-push).
    let receipt: Value = if let Some(supplied) = args.get("receipt") {
        match supplied {
            Value::String(text) => {
                serde_json::from_str(text).context("caller-supplied receipt is not JSON")?
            }
            Value::Object(_) => supplied.clone(),
            other => anyhow::bail!("`receipt` must be an object or a JSON string, got {other}"),
        }
    } else {
        let root = workspace.ok_or_else(|| {
            anyhow::anyhow!(
                "no workspace is bound to this server; pass `receipt` explicitly to verify a \
                 caller-supplied document"
            )
        })?;
        // Receipts are named by the full commit id, even for `HEAD` or a short
        // hash, so resolve through git before building the path.
        if let Ok(resolved) = git_text(
            root,
            &["rev-parse", "--verify", &format!("{wanted}^{{commit}}")],
        ) {
            let resolved = resolved.trim();
            if !resolved.is_empty() {
                wanted = resolved.to_string();
            }
        }
        let path = root
            .join(".memnoth")
            .join("receipts")
            .join(format!("{wanted}.json"));
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("no receipt for {wanted} at {}", path.display()))?;
        serde_json::from_str(&text)
            .with_context(|| format!("{} is not a valid mn-receipt/1 document", path.display()))?
    };

    let schema = receipt["schema"].as_str().unwrap_or("").to_owned();
    let bound = receipt["change"]["commit"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let mut checks: Vec<Value> = Vec::new();

    let schema_ok = receipt_schema_supported(&schema);
    push_check(
        &mut checks,
        "schema",
        schema_ok,
        if schema.is_empty() {
            "the receipt has no schema field".to_string()
        } else if schema_ok {
            format!("`{schema}` is this build's schema")
        } else {
            format!("found `{schema}`; this build reads `mn-receipt/1` only")
        },
    );

    let commit_ok = !bound.is_empty() && bound == wanted;
    push_check(
        &mut checks,
        "commit",
        commit_ok,
        if commit_ok {
            format!("the receipt is bound to {wanted}")
        } else {
            format!(
                "the receipt is bound to {}, but verification was requested for {wanted}",
                if bound.is_empty() { "nothing" } else { &bound }
            )
        },
    );

    let repo = workspace.map(Path::to_path_buf);
    let exists = repo.as_deref().is_some_and(|root| {
        git_text(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{bound}^{{commit}}"),
            ],
        )
        .is_ok()
    });
    push_check(
        &mut checks,
        "commit-exists",
        exists,
        if exists {
            format!("{bound} is in this repository")
        } else if repo.is_none() {
            "not checked: no repository path is bound to this server".to_string()
        } else {
            format!(
                "{bound} is not in this repository: the history it described moved \
                 (amend, rebase or force-push)"
            )
        },
    );

    if exists && let Some(root) = repo.as_deref() {
        let base = receipt["change"]["base"]
            .as_str()
            .filter(|text| !text.is_empty());
        let patch_args: Vec<&str> = match base {
            Some(base) => vec!["diff", "--binary", "--full-index", base, bound.as_str()],
            None => vec![
                "show",
                "--binary",
                "--full-index",
                "--format=",
                bound.as_str(),
            ],
        };
        let patch = git_bytes(root, &patch_args).unwrap_or_default();
        let digest = sha256_hex(&patch);
        let expected = receipt["change"]["patch_sha256"].as_str().unwrap_or("");
        push_check(
            &mut checks,
            "patch",
            !expected.is_empty() && digest == expected,
            format!("patch sha256 {digest}"),
        );

        let status_args: Vec<&str> = match base {
            Some(base) => vec!["diff", "--name-status", "-M", base, bound.as_str()],
            None => vec!["show", "--name-status", "-M", "--format=", bound.as_str()],
        };
        let status = git_text(root, &status_args).unwrap_or_default();
        let measured: BTreeSet<String> = status
            .lines()
            .filter_map(|line| line.split('\t').next_back().map(str::to_owned))
            .collect();
        let recorded: BTreeSet<String> = receipt["change"]["files"]
            .as_array()
            .map(|files| {
                files
                    .iter()
                    .filter_map(|file| file["path"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        push_check(
            &mut checks,
            "files",
            recorded == measured,
            format!(
                "receipt lists {} file(s), git shows {}",
                recorded.len(),
                measured.len()
            ),
        );
    } else {
        for name in ["patch", "files"] {
            push_check(
                &mut checks,
                name,
                false,
                if repo.is_none() {
                    "not checked: no repository path is bound to this server".to_string()
                } else {
                    format!("not checked: {bound} is not in this repository")
                },
            );
        }
    }

    let approvals = receipt["authority"]["approvals"].as_array();
    let unattributed = approvals
        .map(|rows| {
            rows.iter()
                .filter(|row| {
                    row["approved_by"]
                        .as_str()
                        .is_none_or(|name| name.trim().is_empty() || name == "unknown")
                })
                .count()
        })
        .unwrap_or(0);
    push_check(
        &mut checks,
        "approvals-attributed",
        unattributed == 0,
        if approvals.is_none_or(|rows| rows.is_empty()) {
            "no approvals were needed for this change".to_string()
        } else if unattributed == 0 {
            format!(
                "{} approval(s), every one names a person",
                approvals.map_or(0, Vec::len)
            )
        } else {
            format!("{unattributed} approval(s) name no person")
        },
    );

    // Measured-or-null: an empty measured list and an unmeasured field are not
    // the same claim, and the report keeps them apart.
    let beliefs_detail = match receipt.get("beliefs") {
        Some(Value::Array(beliefs)) => {
            let missing = beliefs
                .iter()
                .filter(|belief| belief["author"].is_null())
                .count();
            if beliefs.is_empty() {
                "measured: no vault fact names an impacted symbol".to_string()
            } else if missing == 0 {
                format!("{} belief(s), every one names a person", beliefs.len())
            } else {
                format!(
                    "{} belief(s), {missing} without a recorded author (named in `unknown`, not \
                     filled)",
                    beliefs.len()
                )
            }
        }
        _ => format!(
            "not measured: {}",
            receipt["beliefs_unavailable"]
                .as_str()
                .unwrap_or("no reason recorded")
        ),
    };
    push_check(&mut checks, "beliefs", true, beliefs_detail);

    let ok = checks
        .iter()
        .all(|check| check["ok"].as_bool().unwrap_or(false));
    Ok(json!({
        "schema": schema,
        "commit": wanted,
        "bound_commit": bound,
        "ok": ok,
        "checks": checks,
        "note": RECEIPT_CLAIMS_FENCE,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use memnoth_engine::EntityKind;

    #[test]
    fn render_tool_manifest_is_exact_for_mixed_names() {
        let names: Vec<String> = ["kg_explore", "mem_search", "now"]
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        assert_eq!(
            render_tool_manifest(&names),
            "tools=3\nkg_explore\nmem_search\nnow"
        );
    }

    #[test]
    fn render_tool_manifest_is_exact_for_empty_input() {
        assert_eq!(render_tool_manifest(&[]), "tools=0");
    }

    #[test]
    fn vault_asof_known_ms_is_a_second_independent_clock() {
        const T0: i64 = 1_700_000_000_000;
        const DAY: i64 = 86_400_000;
        let engine = MemoryEngine::open_in_memory().expect("in-memory vault");
        let id = engine
            .add_entity(EntityKind::Concept, "clock", 0.9, T0)
            .expect("entity");
        let conn = engine.connection();
        conn.execute(
            "INSERT INTO observations \
                (entity_id, content, kind, confidence, valid_from, recorded_at, provenance) \
             VALUES (?1, 'early', 'fact', 1.0, ?2, ?2, '{\"user\":\"a\"}')",
            params![id, T0],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO observations \
                (entity_id, content, kind, confidence, valid_from, recorded_at, provenance) \
             VALUES (?1, 'late', 'fact', 1.0, ?2, ?3, '{\"user\":\"a\"}')",
            params![id, T0, T0 + 10 * DAY],
        )
        .unwrap();

        let at = T0 + 20 * DAY;
        let all = vault_asof(&engine, &json!({"name": "clock", "as_of_ms": at}), at).unwrap();
        assert_eq!(all["facts"].as_array().unwrap().len(), 2);
        assert!(all.get("known_ms").is_none(), "no cut was asked for");

        let known = vault_asof(
            &engine,
            &json!({"name": "clock", "as_of_ms": at, "known_ms": T0 + 5 * DAY}),
            at,
        )
        .unwrap();
        assert_eq!(known["known_ms"], T0 + 5 * DAY);
        let facts = known["facts"].as_array().unwrap();
        assert_eq!(facts.len(), 1, "a fact learned later was not known then");
        assert_eq!(facts[0]["content"], "early");
    }

    /// A CLI correction writes lineage as metadata (`supersedes` /
    /// `superseded_by`) and no relation. The old relation-walking chain could
    /// not see it, so `vault_asof` and `mn vault asof --name` disagreed about
    /// which generation was current after a rename. Both now use the engine's
    /// lineage closure.
    #[test]
    fn vault_asof_follows_a_correction_written_as_metadata() {
        const T0: i64 = 1_700_000_000_000;
        const DAY: i64 = 86_400_000;
        let engine = MemoryEngine::open_in_memory().expect("in-memory vault");
        let old = engine
            .add_entity(EntityKind::Concept, "svc", 0.9, T0)
            .expect("first belief");
        let new = engine
            .supersede_entity(old, None, Some("svc-v2"), None, None, "renamed", T0 + DAY)
            .expect("correction");

        for name in ["svc", "svc-v2"] {
            let answer = vault_asof(
                &engine,
                &json!({"name": name, "as_of_ms": T0 + 2 * DAY}),
                T0 + 2 * DAY,
            )
            .unwrap();
            let believed = answer["believed_at"].as_array().unwrap();
            assert_eq!(believed.len(), 1, "one current generation: {answer}");
            assert_eq!(believed[0]["entity_id"], new, "asked by {name:?}");
            assert_eq!(believed[0]["name"], "svc-v2");
        }
    }

    #[test]
    fn vault_invariants_reports_ten_rows_without_faking_a_pass() {
        let engine = MemoryEngine::open_in_memory().expect("in-memory vault");
        let value = vault_invariants(&engine, &json!({})).expect("invariants tool");

        assert_eq!(value["schema"], "mn-invariants/1");
        assert_eq!(value["gate"], "pass");
        assert_eq!(value["violations"], 0);
        assert_eq!(value["not_modelled"], 2);

        let rows = value["rows"].as_array().expect("rows array");
        assert_eq!(rows.len(), 10);
        assert!(
            rows.iter()
                .any(|row| row["id"] == "MI-3" && row["status"] == "pass")
        );
    }

    /// Provenance is not a new tool: it is the chain `vault_history` already
    /// returns from the engine, narrowed to the fact asked about. A missing
    /// author must stay null and be named in `unknown`, never filled in.
    #[test]
    fn vault_history_fact_filter_narrows_the_provenance_chain() {
        const T0: i64 = 1_700_000_000_000;
        let engine = MemoryEngine::open_in_memory().expect("in-memory vault");
        let id = engine
            .add_entity(EntityKind::Concept, "provenance-target", 0.9, T0)
            .expect("entity");
        let conn = engine.connection();
        for (content, provenance, recorded) in [
            (
                "alpha claim",
                r#"{"user":"alice","source":"postmortem.md","agent":"mn"}"#,
                T0,
            ),
            ("beta claim", "{}", T0 + 1),
        ] {
            conn.execute(
                "INSERT INTO observations \
                    (entity_id, content, kind, confidence, valid_from, recorded_at, provenance) \
                 VALUES (?1, ?2, 'fact', 1.0, ?3, ?4, ?5)",
                params![id, content, T0, recorded, provenance],
            )
            .unwrap();
        }

        let all = vault_history(&engine, &json!({"name": "provenance-target"})).unwrap();
        let chain = all["versions"][0]["chain"].as_array().unwrap();
        assert_eq!(chain.len(), 2, "the whole chain is returned by default");
        assert_eq!(
            all["unattributed_facts"], 1,
            "the empty-provenance row has no author"
        );

        let narrowed = vault_history(
            &engine,
            &json!({"name": "provenance-target", "fact": "ALPHA"}),
        )
        .unwrap();
        let chain = narrowed["versions"][0]["chain"].as_array().unwrap();
        assert_eq!(chain.len(), 1, "only the asked-about fact survives");
        assert_eq!(chain[0]["fact"], "alpha claim");
        assert_eq!(chain[0]["author"], "alice");
        assert_eq!(chain[0]["source"], "postmortem.md");
        assert_eq!(chain[0]["date"], T0);
        assert_eq!(narrowed["unattributed_facts"], 0);

        let missing = vault_history(
            &engine,
            &json!({"name": "provenance-target", "fact": "ghost"}),
        )
        .unwrap();
        assert_eq!(missing["unattributed_facts"], 0);
        assert!(
            missing["versions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["chain"].as_array().is_some_and(Vec::is_empty)),
            "no fact matched — the entity still exists, but no provenance is invented"
        );
    }

    /// The MCP copy of contradiction detection used to carry its own SQL and
    /// return only the closing side. Now it delegates to the engine and always
    /// exposes the current side as an object with `present`.
    #[test]
    fn vault_contradictions_always_exposes_both_sides() {
        let engine = MemoryEngine::open_in_memory().expect("in-memory vault");
        let value = vault_contradictions(&engine, &json!({"name": "nobody"})).unwrap();
        assert_eq!(value["entity"], "nobody");
        assert_eq!(value["count"], 0);
        assert!(value["contradictions"].as_array().unwrap().is_empty());
        assert_eq!(
            value["current_belief"]["present"], false,
            "no open belief is invented when every generation is closed"
        );
        assert!(
            value["guidance"].as_str().unwrap().contains("both sides"),
            "the answer says what the two halves mean"
        );
    }

    fn sample_receipt() -> Value {
        json!({
            "schema": "mn-receipt/1",
            "change": {
                "commit": "abc123",
                "patch_sha256": "0000000000000000000000000000000000000000000000000000000000000000",
                "files": []
            },
            "authority": {"approvals": []},
            "beliefs": []
        })
    }

    #[test]
    fn receipt_verify_reports_every_check_and_no_authenticity_claim() {
        let report = evidence_receipt_verify(
            &json!({"commit": "abc123", "receipt": sample_receipt()}),
            None,
        )
        .unwrap();
        assert_eq!(report["schema"], "mn-receipt/1");
        assert_eq!(report["bound_commit"], "abc123");
        assert!(!report["ok"].as_bool().unwrap(), "no repo was bound");
        let checks = report["checks"].as_array().unwrap();
        let names: Vec<&str> = checks
            .iter()
            .map(|check| check["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "schema",
                "commit",
                "commit-exists",
                "patch",
                "files",
                "approvals-attributed",
                "beliefs"
            ]
        );
        let note = report["note"].as_str().unwrap();
        assert!(note.contains("NOT an authenticity attestation"));
        assert!(!note.to_ascii_lowercase().contains("signed"));
        assert!(
            checks
                .iter()
                .find(|check| check["name"] == "commit-exists")
                .unwrap()["detail"]
                .as_str()
                .unwrap()
                .starts_with("not checked"),
            "a check that could not run is reported, not silently passed"
        );
    }

    #[test]
    fn receipt_verify_refuses_a_schema_it_cannot_read() {
        let mut receipt = sample_receipt();
        receipt["schema"] = json!("mn-receipt/2");
        let report =
            evidence_receipt_verify(&json!({"commit": "abc123", "receipt": receipt}), None)
                .unwrap();
        let schema_check = report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["name"] == "schema")
            .unwrap();
        assert_eq!(schema_check["ok"], false);
        assert!(
            schema_check["detail"]
                .as_str()
                .unwrap()
                .contains("mn-receipt/1")
        );
    }

    #[test]
    fn git_diff_default_compares_head_and_staged_uses_cache() {
        let default = git_diff_args(false, None).join(" ");
        assert!(default.ends_with(" HEAD"), "{default}");
        assert!(!default.contains("--cached"), "{default}");
        let staged = git_diff_args(true, Some("a.py")).join(" ");
        assert!(staged.contains("--cached"), "{staged}");
        assert!(!staged.contains("HEAD"), "{staged}");
        assert!(staged.ends_with(" -- a.py"), "{staged}");
    }

    #[test]
    fn git_path_arguments_cannot_escape_or_inject_options() {
        assert!(safe_git_path("src/lib.rs").is_ok());
        assert!(safe_git_path("a.py").is_ok());
        assert!(safe_git_path("../outside").is_err());
        assert!(safe_git_path("src/../../outside").is_err());
        assert!(safe_git_path("/etc/passwd").is_err());
        assert!(safe_git_path("--output=/tmp/leak").is_ok());
        let args = git_diff_args(false, Some("--output=/tmp/leak")).join(" ");
        assert!(
            args.contains(" -- --output=/tmp/leak"),
            "a leading-dash path must be placed after `--`: {args}"
        );
    }
}
