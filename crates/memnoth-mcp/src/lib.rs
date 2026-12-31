#![warn(missing_docs)]
// The E2E report is one `json!({...})` literal with ~85 keys, and `json!` expands each key through a
// nested macro call — so the recursion depth grows with the *number of fields*, not with the nesting
// a reader sees. At the default limit the literal compiles until a field is added, then fails with
// "recursion limit reached while expanding `$crate::json_internal!`" at the report, which reads like a
// problem in the field that was added rather than in the size of the object. Raised here, once, with
// headroom, because the report is the harness's record: adding a field to it must never be the change
// that breaks the build.
//
// `256` did not have headroom after all: adding four map-stage fields in `iter11` reached it, so the
// claim above is corrected rather than left standing. Raised to `512`, which is the value the compiler
// itself names in the diagnostic. If this is ever hit again the fix is not a third bump — it is to
// split the report into named sub-objects, because the depth is a function of the field count and the
// field count only grows.
#![recursion_limit = "512"]
// TODO: Change to #![deny(missing_docs)] after all public items are documented

//! memnoth-mcp — the memnoth MCP stdio server.
//!
//! # Overview
//!
//! Drop-in memory + coordination layer for any MCP client. Newline-delimited
//! JSON-RPC 2.0 over stdio.
//!
//! # Tool Profiles
//!
//! memnoth defines 72 tools in `TOOL_PROFILES`. `tools/list` advertises 62 by
//! default or 64 with `MEMNOTH_WEB_RESEARCH=1`: the two egress tools need that
//! opt-in, and 9 secondary KG tools are reached through `kg_more`, so
//! "defined" and "advertised" are different counts. The HTTP transport adds 6
//! agent-mode tools, across 6 profiles:
//!
//! | Profile | Tools | Use Case |
//! |---------|-------|----------|
//! | `micro` | 6 | Minimal context (coding agents) |
//! | `memory` | 33 | Memory + unified context: vault, temporal quartet, context_* |
//! | `code` | 29 | Code intelligence: KG navigation, fs/git and context_* reads |
//! | `coord` | 16 | Multi-agent coordination |
//! | `full` | 64 | Complete feature set |
//! | `agent` | 6 | Agent session management (HTTP transport only) |
//!
//! Membership is declared once per tool in `TOOL_PROFILES`; the counts above
//! are derived from it by `Profile::tool_names`.
//!
//! Set `MEMNOTH_MCP_PROFILE` to select a profile.
//!
//! # Key Tools
//!
//! - `context_search` — One cited search over vault beliefs/facts + code symbols
//! - `context_remember` — Record a belief with scope, provenance and confidence
//! - `context_explain` — Provenance and source chain for a belief or symbol
//! - `context_pack` — Token-budgeted, cited context bundle for a task
//! - `context_stale` - Beliefs whose linked files vanished or symbols stopped resolving
//! - `context_handoff` - Portable, token-budgeted handoff packet for a task
//! - `mem_search` / `mem_add_fact` / `kg_impact` / `kg_explore` — legacy names kept working

use anyhow::{Context, Result, bail};
use memnoth_capability::{
    Approval, CacheClass, Call, CostClass, Profile as CapProfile, Registry, Tool, ToolContext,
    ToolDef,
};
use rusqlite::params;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Instant;
mod agent;
mod catalog;
mod cli_graph;
// The `tools/list` projection, so the two anti-drift rules (membership from the
// shared table, stable order) live in one file rather than in the middle of the
// dispatcher.
/// Unified context model: canonical `context_*` tools over vault + code graph.
mod context;
mod kg_more;
mod visible;
// Opt-in web research (egress): `web_search` / `web_fetch`. Defined and
// registration-gated here; never advertised or callable without
// MEMNOTH_WEB_RESEARCH=1, even in code/full.
mod web;
use catalog::tool_definitions;
pub use visible::{compose_toolset, declared_names, visible_tools};
// W0.1 — the dense (embedding) retrieval arm. A sibling module rather than more
// functions here, because it owns a process-wide embedding cache and its own cost
// model, and none of that belongs in the dispatcher.
//
// The module name is identical in both builds; only the file differs, so every
// call site stays put and the no-ONNX build answers the same question (`is a
// dense arm available?`) with `None` rather than failing to compile.
#[cfg(feature = "semantic")]
#[path = "dense.rs"]
mod dense;
#[cfg(not(feature = "semantic"))]
#[path = "dense_stub.rs"]
mod dense;
#[cfg(test)]
mod eval;
// The memory gauntlet: scoring instruments + ingest shapes for every benchmark
// outside LoCoMo/LongMemEval (BEAM, PersonaMem, MemoryArena, HaluMem, FAMA/Memora).
// Written and tested *before* those benchmarks are run, so their classes are known
// rather than discovered by failing them.
/// Append-only local tool-call ledger read by `/stats` and session reports.
pub mod activity;
/// Append-only hash-chained record of tool calls (`mn-call/1`).
pub mod call_receipt;
/// M3 compat aliases: rival tool names → native tools, full profile only.
mod compat;
mod gauntlet;
mod http;
/// M3 hub surface: claim-gated routing to N downstream servers, trust receipts,
/// npm hygiene. Public so `memnoth mcp doctor` can report the same facts the
/// server would enforce.
pub mod hub;
mod kg_index;
mod kg_tools;
mod legacy_elicit;
/// Assisted retrieval (opt-in LLM listwise rerank). Off unless a caller asks for
/// `rerank=llm` and a key is present; labelled `assisted` when it answers.
mod llm;
mod mrtr;
mod oauth;
// W11-09 / P15-04: spec-conforming MCP client (stateless HTTP, _meta,
// MRTR, JSON Schema 2020-12, outputSchema, OAuth scope consent).
pub mod client;
/// Production wiring for the pin gate at the `tools/list` dispatch site:
/// loads the approved surface from `MEMNOTH_TOOL_PINS` and refuses drifted
/// publication. Disabled unless that variable is set.
mod pin_gate;
/// Tool-definition pinning (`pinHash/v1`): hash a `tools/list` surface and
/// gate publication on drift against an approved pin set.
pub mod pinning;
pub mod plugin_hooks;
mod policy;
/// S1 fixed-cost retrieval: per-arm recall budgets, rerank cap, token-budget
/// packing, exact per-stage accounting (scale lane).
mod recall_budget;
mod resource_templates;
mod surface_status;
mod symbol_resource;
mod tasks;
mod tools_agent;
pub use agent::AgentBridge;
pub use http::run_http_server;
#[cfg(test)]
use memnoth_capability::Receipt;
/// The unnarrated entry point is what the tests index fixtures with; every
/// production call goes through [`index_full_with_progress`] so that a client
/// which opted into progress actually receives it.
#[cfg(test)]
use memnoth_codegraph::index_full;
use memnoth_codegraph::{IndexPhase, IndexProgress, StalenessReport, Store, open_store};
#[cfg(test)]
use memnoth_coord::TaskStatus;
use memnoth_coord::{ClaimResult, Coord, MessageRow, SessionStatus, TaskRow};
use memnoth_engine::{Entity, EntityKind, MemoryEngine};
/// Canonical leader-socket path (session routing rendezvous). Re-exported for
/// the same reason as [`harness_runtime_dir`].
pub use memnoth_harness_api::leader_socket_path as harness_leader_socket_path;
/// Re-exported so binaries that depend on `memnoth-mcp` (e.g. the `memnoth`
/// CLI's ACP bridge) resolve socket paths from the same definition the
/// harness API clients use, without adding a second dependency edge.
pub use memnoth_harness_api::runtime_dir as harness_runtime_dir;
pub use plugin_hooks::{
    HookEvent, PluginHookSpec, dispatch_plugin_hook, matching_plugin_hooks, parse_plugin_hooks,
};
/// The whole MCP surface as one newline-joined status block, built from each
/// subsystem's own formatter. Re-exported so a CLI status surface and the
/// doctor report render the exact same bytes.
pub use surface_status::render_surface_status;
#[cfg(test)]
mod discover_identity_tests;
#[cfg(test)]
mod kg_semdiff_tests;
pub mod selftest;
#[cfg(test)]
mod tests;
thread_local! {
    /// The progress sink for a `kg_index` running on **this** thread, if the
    /// client opted into progress.
    ///
    /// Thread-local rather than global, and the reason is the reason a global
    /// would be wrong: the engine's callback fires on the thread that started the
    /// index — the request thread for an inline call, the worker thread for a
    /// task-backed one — so a shared slot would let two concurrent indexes report
    /// their file counts into each other's token.
    static KG_INDEX_SINK: RefCell<Option<KgIndexSink>> = const { RefCell::new(None) };
}
thread_local! {
    /// Progress sink for a `mem_ingest` on this thread. Same thread-local
    /// reasoning as [`KG_INDEX_SINK`]: a shared slot would let two concurrent
    /// ingests report into each other's token.
    static MEM_INGEST_SINK: RefCell<Option<MemIngestSink>> = const { RefCell::new(None) };
}
// ── document prose capture ──────────────────────────────────────────────────
//
// `memnoth-ingest` keeps *structure*: a file node named by its path, Rust
// symbols, markdown headings. It does not keep the prose. A `.txt` file yields
// nothing at all beyond a `"N lines, hash"` note, and a markdown body is
// discarded the moment its headings become concept entities. The consequence is
// that ingesting a directory of documents produces a set of filenames you cannot
// search — the one thing a memory server exists to prevent, and exactly what the
// first external-dataset run measured as zero recall.
//
// So the tool stores the body itself, chunked, as observations on the file's own
// entity. `mem_search` reaches those through its fact fusion, and because every
// observation is prefixed with the document path, a retrieved fact can always be
// traced back to the file that said it.
//
// The right home for this is `memnoth-ingest::ingest_file`, which already holds
// both the file entity and the text (filed as L-MCP-31, KG lane). It lives here
// because `mem_ingest` is the tool whose contract is "remember this directory",
// and the duplication of `SKIP_DIRS` / `MAX_FILE_BYTES` below is the smell that
// ask is meant to remove.

/// Characters of document body per stored observation. Sized to the retrieval
macro_rules! tool_def {
    ($name:ident, $wire_name:expr, $desc:expr, $approval:expr, $cost:expr, $cache:expr $(,)?) => {
        const $name: ToolDef = ToolDef {
            name: $wire_name,
            description: $desc,
            schema: tool_schema_stub,
            approval: $approval,
            cost: $cost,
            cache: $cache,
        };
    };
}
// ── vault surface ────────────────────────────────────────────────────────
tool_def!(
    TOOL_CONTEXT_SEARCH,
    "context_search",
    "Unified cited search over vault beliefs/facts and the code graph",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_CONTEXT_REMEMBER,
    "context_remember",
    "Record a belief/fact/decision/lesson/gotcha/correction with provenance",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_CONTEXT_CORRECT,
    "context_correct",
    "Correct a belief or fact while keeping history readable",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_CONTEXT_SUPERSEDE,
    "context_supersede",
    "Supersede an entity through time",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_CONTEXT_FORGET,
    "context_forget",
    "Retract a belief with a journaled reason",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_CONTEXT_EXPLAIN,
    "context_explain",
    "Explain a belief/fact or symbol with provenance and why",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_CONTEXT_PACK,
    "context_pack",
    "Token-budgeted cited context bundle for a task or query",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_CONTEXT_STALE,
    "context_stale",
    "Beliefs whose linked files or symbols no longer resolve",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_CONTEXT_HANDOFF,
    "context_handoff",
    "Portable task handoff packet: cited context, goal/plan, session summary, verify-next",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_MEM_SEARCH,
    "mem_search",
    "Search the memory vault by relevance",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Persistent,
);
tool_def!(
    TOOL_MEM_ADD_FACT,
    "mem_add_fact",
    "Attach an atomic fact to an entity",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_MEM_FIND_FACTS,
    "mem_find_facts",
    "Full-text search over atomic facts",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Persistent,
);
tool_def!(
    TOOL_MEM_RELATED,
    "mem_related",
    "Graph neighbors of an entity",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Persistent,
);
tool_def!(
    TOOL_MEM_STATS,
    "mem_stats",
    "Vault counters",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_MEMNOTH_STATUS,
    "memnoth_status",
    "Composite status: workspace, vault, codebases, provenance",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_SEARCH_ALL,
    "search_all",
    "Cross-source search: memory, facts, code and files in one call",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_MEM_INGEST,
    "mem_ingest",
    "Ingest a directory into the vault",
    Approval::MutatesWorkspace,
    CostClass::Expensive,
    CacheClass::Session,
);
tool_def!(
    TOOL_MEM_DUPLICATES,
    "mem_duplicates",
    "Vault hygiene duplicate groups",
    Approval::ReadOnly,
    CostClass::Expensive,
    CacheClass::Session,
);
tool_def!(
    TOOL_MEM_MERGE,
    "mem_merge",
    "Merge a duplicate vault entity",
    Approval::MutatesWorkspace,
    CostClass::Expensive,
    CacheClass::Session,
);
tool_def!(
    TOOL_MEM_SUPERSEDE,
    "mem_supersede",
    "Revise an entity through time",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_MEM_FORGET,
    "mem_forget",
    "Retract a belief",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_VAULT_HISTORY,
    "vault_history",
    "Entity history chain",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_VAULT_ASOF,
    "vault_asof",
    "Belief state at a point in time",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_VAULT_CONTRADICTIONS,
    "vault_contradictions",
    "Contradicted beliefs",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_VAULT_INVARIANTS,
    "vault_invariants",
    "Read-only vault invariant gate",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_EVIDENCE_RECEIPT_VERIFY,
    "evidence_receipt_verify",
    "Verify an mn-receipt/1 change receipt",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::NoStore,
);
tool_def!(
    TOOL_VAULT_TOP,
    "vault_top",
    "Top entities by access",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_MEM_SEARCH_TEAM,
    "mem_search_team",
    "Search the shared team vault by relevance",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_VAULT_ASOF_TEAM,
    "vault_asof_team",
    "Team vault belief state at a point in time",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_VAULT_PROPOSALS,
    "vault_proposals",
    "Team vault proposals awaiting acceptance",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
// ── clock / scratchpad / toolbox ─────────────────────────────────────────
tool_def!(
    TOOL_NOW,
    "now",
    "Wall clock",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::NoStore,
);
tool_def!(
    TOOL_THINK,
    "think",
    "Sequential thinking scratchpad",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::NoStore,
);
tool_def!(
    TOOL_FS_LIST,
    "fs_list",
    "Bounded directory listing",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_FS_READ,
    "fs_read",
    "Read a file",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_GIT_STATUS,
    "git_status",
    "Git working tree status",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_GIT_DIFF,
    "git_diff",
    "Git diff",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_GIT_LOG,
    "git_log",
    "Git log",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
// ── opt-in web research (egress, MEMNOTH_WEB_RESEARCH=1) ─────────────────
tool_def!(
    TOOL_WEB_SEARCH,
    "web_search",
    "Discover current facts outside the local vault/code graph",
    Approval::ReadOnly,
    CostClass::Expensive,
    CacheClass::NoStore,
);
tool_def!(
    TOOL_WEB_FETCH,
    "web_fetch",
    "Read one remote page as bounded text",
    Approval::ReadOnly,
    CostClass::Expensive,
    CacheClass::NoStore,
);
// ── coordination surface ─────────────────────────────────────────────────
tool_def!(
    TOOL_COORD_JOIN,
    "coord_join",
    "Join the coordination room",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_HEARTBEAT,
    "coord_heartbeat",
    "Keep session alive",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_LEAVE,
    "coord_leave",
    "Leave the coordination room",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_CLAIM,
    "coord_claim",
    "Claim a path glob",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_RELEASE,
    "coord_release",
    "Release a path glob",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_STATUS,
    "coord_status",
    "Coordination room status",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_TASK_CREATE,
    "coord_task_create",
    "Create a task",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_TASK_CLAIM,
    "coord_task_claim",
    "Claim a task",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_TASK_LIST,
    "coord_task_list",
    "List tasks",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_TASK_COMPLETE,
    "coord_task_complete",
    "Complete a claimed task",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_TASK_RELEASE,
    "coord_task_release",
    "Release a claimed task",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_SEND,
    "coord_send",
    "Send a coordination message",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_COORD_INBOX,
    "coord_inbox",
    "Read coordination inbox",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
// ── code-graph surface ───────────────────────────────────────────────────
tool_def!(
    TOOL_KG_INDEX,
    "kg_index",
    "Index a workspace into the code graph",
    Approval::MutatesWorkspace,
    CostClass::Expensive,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_IMPACT,
    "kg_impact",
    "Blast radius of a symbol",
    Approval::ReadOnly,
    CostClass::Expensive,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_TRACE,
    "kg_trace",
    "Paginated direct callers",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_CALLEES,
    "kg_callees",
    "What a symbol calls, as the names mentioned in its body",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_DEF,
    "kg_def",
    "Where a symbol is defined, with its snippet",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_REFS,
    "kg_refs",
    "Every place a symbol is mentioned",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_STATUS,
    "kg_status",
    "Code graph staleness",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_EXPLORE,
    "kg_explore",
    "Symbol discovery with source snippets",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_SEARCH,
    "kg_search",
    "Symbol search",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_COVERAGE,
    "kg_coverage",
    "Index health by parse status",
    Approval::ReadOnly,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_COMMUNITIES,
    "kg_communities",
    "Code graph communities",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_DEAD,
    "kg_dead",
    "Dead code scan",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_UNRESOLVED,
    "kg_unresolved",
    "Unresolved call sites",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_COMPLEXITY,
    "kg_complexity",
    "Functions by loop depth",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_CHANGES,
    "kg_changes",
    "Git-diff impact",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_DOCTOR,
    "kg_doctor",
    "Code graph health check",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_SERVICES,
    "kg_services",
    "Deployment shape",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_RISK,
    "kg_risk",
    "Taint reach",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_WHY,
    "kg_why",
    "Shortest call path",
    Approval::ReadOnly,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_KG_SEMDIFF,
    "kg_semdiff",
    "Structural diff of two revisions",
    Approval::ReadOnly,
    CostClass::Expensive,
    CacheClass::Session,
);
// ── agent-session surface ────────────────────────────────────────────────
// Registered so the transport scope table can see these tools (see
// `required_scope`): execution stays with the async bridge in `agent.rs`,
// which intercepts `agent_*` calls before this registry ever runs. Every
// member of the family is classified mutating, including the two the wire
// advertises as reads, so a read-only bearer cannot drive or observe a
// harness session someone else's token created.
tool_def!(
    TOOL_AGENT_SESSION_NEW,
    "agent_session_new",
    "Start a harness agent session",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_AGENT_SESSION_CLOSE,
    "agent_session_close",
    "Close a harness agent session",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
tool_def!(
    TOOL_AGENT_PROMPT,
    "agent_prompt",
    "Submit a prompt to a harness agent session",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::Session,
);
tool_def!(
    TOOL_AGENT_WAIT,
    "agent_wait",
    "Wait for a harness session condition",
    Approval::MutatesWorkspace,
    CostClass::Moderate,
    CacheClass::NoStore,
);
tool_def!(
    TOOL_AGENT_EVENTS,
    "agent_events",
    "Read a harness session's event tail",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::NoStore,
);
tool_def!(
    TOOL_AGENT_SET_MODEL,
    "agent_set_model",
    "Switch a harness session's model",
    Approval::MutatesWorkspace,
    CostClass::Cheap,
    CacheClass::Session,
);
#[cfg(test)]
mod tool_bus_tests;
/// The reranker type.
///
/// With the `semantic` feature this is the real ONNX cross-encoder. Without it
/// there is no runtime that could build one, so a local stand-in keeps the
/// signature; [`cross_encoder`] never hands one out, and the call sites fall
/// back to the fused order exactly as they do when no model is installed.
#[cfg(feature = "semantic")]
use memnoth_embedding::CrossEncoder;
#[cfg(test)]
mod prompt_profile_tests;

include!("lib_parts/core_1.rs");
include!("lib_parts/core_2.rs");
include!("lib_parts/core_3.rs");
include!("lib_parts/core_4.rs");
include!("lib_parts/core_5.rs");
include!("lib_parts/core_6.rs");
include!("lib_parts/model_1.rs");
include!("lib_parts/request_cancel.rs");
include!("lib_parts/model_2.rs");
include!("lib_parts/ops_1.rs");
include!("lib_parts/ops_2.rs");
include!("lib_parts/ops_3.rs");
include!("lib_parts/view.rs");
