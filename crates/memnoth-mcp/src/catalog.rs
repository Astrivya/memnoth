//! The wire catalogue: every tool's name, description and input schema.
//!
//! Split from `lib.rs`, which owns dispatch and transport: these are pure data,
//! and a 600-line `vec![...]` of schemas made every unrelated edit to the server
//! touch the file that also owns the JSON-RPC loop. `tools_agent` holds the
//! second half of the catalogue for the same reason.

use serde_json::Value;

use crate::{
    Annotations, DESTRUCTIVE, READ_ONLY, WRITE, coord_join_schema, coord_ok_schema,
    coord_task_create_schema, kg_callees_schema, kg_changes_schema, kg_dead_schema, kg_def_schema,
    kg_explore_schema, kg_impact_schema, kg_index_schema, kg_refs_schema, kg_search_schema,
    kg_status_schema, kg_trace_schema, one_of, opt, opt_list, req, tool, typed_tool,
};

pub(crate) fn tool_definitions() -> Vec<Value> {
    vec![
        tool(
            "context_search",
            "Unified search over vault beliefs/facts and code symbols in one cited result set. Each hit carries a stable id, source, type/kind, provenance (author, source, commit, scope, recorded_at) and a citation; vault hits expose observation ids and temporal fields, code hits expose path/line/snippet. Use scope=vault|code|all, type to filter fact/entity/symbol kinds, belief_scope to filter recorded scope labels, and as_of for vault time travel.",
            &[
                req(
                    "query",
                    "string",
                    "Search text matched against vault beliefs/facts and code symbol names",
                ),
                one_of(
                    "scope",
                    "string",
                    "Which source to search (default all)",
                    &["all", "vault", "code"],
                ),
                opt(
                    "type",
                    "string",
                    "Filter: vault entity/fact kind (fact, decision, lesson, gotcha, correction, ...) or code symbol kind",
                ),
                opt(
                    "belief_scope",
                    "string",
                    "Keep only vault facts recorded with this scope label",
                ),
                opt(
                    "as_of",
                    "string",
                    "Vault time-travel instant: epoch ms, YYYY-MM-DD, or RFC3339 (code results stay current)",
                ),
                opt(
                    "limit",
                    "integer",
                    "Maximum unified results (default 10, clamped to 50)",
                ),
                opt(
                    "text_chars",
                    "integer",
                    "Characters of fact text/snippet to include per hit (default 1200)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "context_remember",
            "Record a belief/fact/decision/lesson/gotcha/correction in the vault with explicit scope, provenance and confidence. Reuses an existing entity by name or creates one; carries the existing write policy and read-only/approval gates. Returns stable entity/observation ids and a citation. Existing fact tools keep working.",
            &[
                req(
                    "content",
                    "string",
                    "The belief/fact/decision/lesson/gotcha/correction text to store",
                ),
                opt(
                    "name",
                    "string",
                    "Entity the fact is about (created if absent; derived from content when omitted)",
                ),
                opt(
                    "kind",
                    "string",
                    "Observation kind: fact, decision, lesson, gotcha, correction, belief (default fact)",
                ),
                opt(
                    "entity_kind",
                    "string",
                    "Entity kind when the entity must be created (concept, decision, project, file, symbol, ...; default derived from kind)",
                ),
                opt(
                    "scope",
                    "string",
                    "Scope label stored with provenance, e.g. project, team, user, workspace (default workspace)",
                ),
                opt("confidence", "number", "Confidence 0..1 (default 0.9)"),
                opt(
                    "author",
                    "string",
                    "Who recorded this; defaults to handshake client identity then environment identity",
                ),
                opt(
                    "source",
                    "string",
                    "Where this came from (path or URL); defaults to mcp:<client>",
                ),
                opt(
                    "path",
                    "string",
                    "Alternate source naming: stored as the fact source when source is omitted",
                ),
                opt("reason", "string", "Optional reason stored with provenance"),
            ],
            WRITE,
        ),
        tool(
            "context_correct",
            "Correct a belief or fact without destroying history: closes a specific observation and records its corrected replacement, or revises the entity summary/name/confidence through the temporal engine, recording the reason and provenance. Prefer this when a fact was wrong; use context_supersede for a reframing/rename.",
            &[
                req("name", "string", "Current entity name to correct"),
                req(
                    "reason",
                    "string",
                    "Why the belief is being corrected; journaled with the change",
                ),
                opt(
                    "content",
                    "string",
                    "Corrected fact text; with observation_id it replaces that fact, without it appends a correction fact",
                ),
                opt(
                    "observation_id",
                    "integer",
                    "Specific observation id to close and replace (requires content)",
                ),
                opt(
                    "kind",
                    "string",
                    "Kind for the correction fact (default correction; observation replacement keeps the old kind)",
                ),
                opt(
                    "new_name",
                    "string",
                    "Rename the entity via temporal supersession",
                ),
                opt("summary", "string", "Revised entity summary"),
                opt("confidence", "number", "Revised confidence 0..1"),
                opt(
                    "scope",
                    "string",
                    "Scope label for the correction provenance (default existing or workspace)",
                ),
                opt("author", "string", "Who is correcting this"),
                opt("source", "string", "Source of the correction"),
                opt(
                    "path",
                    "string",
                    "Alternate source naming for the correction",
                ),
            ],
            DESTRUCTIVE,
        ),
        tool(
            "context_supersede",
            "Supersede an entity through time: closes the current revision, opens its successor with the new name/summary/confidence, moves live facts/edges and journals the reason. History remains readable at earlier instants and by either name. Use for renames/reframings; use context_correct for a wrong fact.",
            &[
                req("name", "string", "Current entity name to supersede"),
                req(
                    "reason",
                    "string",
                    "Why the belief changed; journaled and returned by history queries",
                ),
                opt(
                    "new_name",
                    "string",
                    "New name for the successor (omit to keep the name)",
                ),
                opt("summary", "string", "New summary for the successor"),
                opt(
                    "confidence",
                    "number",
                    "New confidence 0..1 for the successor",
                ),
                opt(
                    "content",
                    "string",
                    "Optional new fact to record on the successor with the change reason",
                ),
                opt(
                    "scope",
                    "string",
                    "Scope label for an optional content fact",
                ),
                opt("author", "string", "Who recorded this revision"),
                opt("source", "string", "Source of this revision"),
                opt(
                    "path",
                    "string",
                    "Alternate source naming for this revision",
                ),
            ],
            DESTRUCTIVE,
        ),
        tool(
            "context_forget",
            "Retract a belief with a journaled reason and no successor. Requires a reason, never silently deletes rows: the entity and its facts remain readable as of earlier instants and in contradiction/history views while current search stops returning them. Use dry_run to preview exactly what would be retracted.",
            &[
                req("name", "string", "Current entity name to retract"),
                req(
                    "reason",
                    "string",
                    "Why it is no longer believed; journaled and surfaced by contradiction queries",
                ),
                opt(
                    "dry_run",
                    "boolean",
                    "Preview the target and facts without changing the vault (default false)",
                ),
            ],
            DESTRUCTIVE,
        ),
        tool(
            "context_explain",
            "Explain one belief/fact or code symbol with provenance, sources, citations and why: for a vault belief returns its entity state, current facts with author/source/date/observation ids, history summary and relations; for a symbol returns definitions, snippets, callers/references and related vault beliefs. Accepts name, symbol or a numeric entity id.",
            &[
                opt(
                    "name",
                    "string",
                    "Belief/entity name (falls back to a symbol of that name when no belief exists)",
                ),
                opt(
                    "symbol",
                    "string",
                    "Force a code symbol explanation for this name or qname",
                ),
                opt("id", "integer", "Numeric vault entity id to explain"),
                opt(
                    "as_of",
                    "string",
                    "Vault instant to explain: epoch ms, YYYY-MM-DD, or RFC3339",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "context_pack",
            "Build a token-budgeted, cited context bundle for a task or query from vault beliefs/facts plus code symbols. Candidates are ranked across both sources, packed deterministically until the token budget is spent, and returned with citations, provenance, token accounting, omitted items and exact source counts. Never exceeds budget_tokens.",
            &[
                req(
                    "task",
                    "string",
                    "Task description or query the bundle should support",
                ),
                opt(
                    "budget_tokens",
                    "integer",
                    "Maximum bundle token budget (default 1200, clamped to 32..20000)",
                ),
                one_of(
                    "scope",
                    "string",
                    "Which source to draw from (default all)",
                    &["all", "vault", "code"],
                ),
                opt(
                    "as_of",
                    "string",
                    "Vault time-travel instant: epoch ms, YYYY-MM-DD, or RFC3339",
                ),
                opt(
                    "limit",
                    "integer",
                    "Maximum candidate items considered before packing (default 20, clamped to 50)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "context_stale",
            "List current beliefs whose evidence links no longer resolve: file paths mentioned in prompts/provenance/entity links that do not exist in the workspace, or symbols (kind=symbol entities, provenance symbol links, backticked code names) that no longer resolve in the code graph. Read-only and non-mutating; reports file_links_checked, symbol_links_checked and unverified links honestly when no graph is indexed.",
            &[
                opt(
                    "name",
                    "string",
                    "Restrict the audit to entities whose name contains this substring",
                ),
                opt(
                    "scope",
                    "string",
                    "Restrict to facts recorded with this scope label",
                ),
                opt(
                    "limit",
                    "integer",
                    "Maximum stale rows returned (default 100, clamped to 500)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "context_handoff",
            "Build a portable, token-budgeted task handoff packet: cited vault beliefs and code-graph hits from context_pack, the active goal/plan and recent session/checkpoint summary when local state is available, and an explicit open-questions/verify-next section. Deterministic Markdown and JSON, redacted, never exceeds budget_tokens. Read-only.",
            &[
                req("task", "string", "Task the next agent is continuing"),
                opt(
                    "budget_tokens",
                    "integer",
                    "Maximum packet token budget (default 1200, clamped to 32..20000)",
                ),
                opt(
                    "scope",
                    "string",
                    "Which source to pack: all, vault or code (default all)",
                ),
                opt("type", "string", "Restrict to one belief or symbol type"),
                opt(
                    "as_of",
                    "string",
                    "Vault time-travel instant: epoch ms, YYYY-MM-DD, or RFC3339",
                ),
                opt(
                    "session",
                    "string",
                    "Session name for goal/plan/session lookup (default latest)",
                ),
                opt(
                    "limit",
                    "integer",
                    "Maximum context candidates considered (default 20, clamped to 50)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "mem_search",
            "Search the memory vault by relevance: ranked entities with the best-matching fact text for each hit",
            &[
                req(
                    "query",
                    "string",
                    "Search text matched against entity names and graph content",
                ),
                opt(
                    "limit",
                    "integer",
                    "Maximum number of results to return (default 20)",
                ),
                opt(
                    "text_chars",
                    "integer",
                    "Characters of matched fact text to include per hit, taken from the observations that best match this query (default 1200; 0 returns names and scores only, which is much cheaper)",
                ),
                opt(
                    "after",
                    "string",
                    "Keep only entities whose valid_from is at/after this instant (epoch ms, YYYY-MM-DD, or RFC3339). Bounded post-filter over the fetched candidate pool, not index-side filtering",
                ),
                opt(
                    "before",
                    "string",
                    "Keep only entities whose valid_from is at/before this instant (epoch ms, YYYY-MM-DD, or RFC3339). Bounded post-filter over the fetched candidate pool",
                ),
                opt(
                    "kind",
                    "string",
                    "Keep only entities of this kind (case-insensitive). Bounded post-filter over the fetched candidate pool",
                ),
                opt(
                    "entity",
                    "string",
                    "Keep only entities whose name contains this substring (case-insensitive). Bounded post-filter over the fetched candidate pool",
                ),
                one_of(
                    "rerank",
                    "string",
                    "How to reorder the fused candidates before returning; the response names the method that actually ran under `ranking`. `off` keeps fusion order (default). `mmr` is a model-free MMR pass (lexical relevance + redundancy penalty, vault-native). `cross_encoder` rescores each candidate against the query jointly with a local ONNX cross-encoder — it can promote a passage that shares little vocabulary with the question, and silently falls back to fusion order when no model is installed. `llm` is an **assisted** listwise rerank: an external model orders the candidate passages and the response's `ranking` says `assisted` and names the provider and model, so a result produced with a model is never mistaken for a model-free one. Every mode except `off` is fail-open: a missing model or an unavailable provider returns the fused order and says so, never an error. A boolean is still accepted for compatibility: `true` means `mmr`, `false` means `off`.",
                    &["off", "mmr", "cross_encoder", "llm"],
                ),
            ],
            WRITE,
        ),
        tool(
            "mem_find_facts",
            "Full-text search over atomic facts (observations); returns matching fact contents with scores",
            &[
                req(
                    "query",
                    "string",
                    "Full-text query matched against stored fact contents",
                ),
                opt(
                    "limit",
                    "integer",
                    "Maximum number of facts to return (default 20)",
                ),
            ],
            WRITE,
        ),
        tool(
            "mem_add_fact",
            "Attach an atomic fact to an entity, creating the entity if it does not exist",
            &[
                req(
                    "entity_name",
                    "string",
                    "Name of the entity to attach the fact to; auto-created when missing",
                ),
                req(
                    "content",
                    "string",
                    "Atomic fact text to store as an observation on the entity",
                ),
                opt(
                    "kind",
                    "string",
                    "Observation kind label, e.g. \"fact\", \"decision\", \"gotcha\" (default \"fact\")",
                ),
                opt(
                    "author",
                    "string",
                    "Who recorded this fact; omit and it is filled from your handshake client identity (then the environment identity)",
                ),
                opt(
                    "source",
                    "string",
                    "Where this fact came from (e.g. a file path or URL); omit and it defaults to `mcp:<client>` (or `path`/`file` when sent)",
                ),
                opt(
                    "path",
                    "string",
                    "Alternate source naming: a client-provided path stored as the fact's source when `source` is omitted",
                ),
            ],
            WRITE,
        ),
        tool(
            "mem_supersede",
            "Revise an entity through time: closes the current revision and opens its successor with the new name/summary/confidence, moving its facts and graph edges across and journaling why. Use for renames and re-framings instead of creating a second entity — history stays readable via vault_history and vault_asof.",
            &[
                req("name", "string", "Current entity name to revise"),
                req(
                    "reason",
                    "string",
                    "Why the belief changed; journaled and returned by vault_history",
                ),
                opt(
                    "new_name",
                    "string",
                    "New name for the successor (omit to keep the name and revise only summary/confidence)",
                ),
                opt("summary", "string", "New summary for the successor"),
                opt(
                    "confidence",
                    "number",
                    "New confidence 0..1 for the successor",
                ),
            ],
            DESTRUCTIVE,
        ),
        tool(
            "mem_forget",
            "Retract a belief: closes the entity with a journaled reason and no successor, so it stops appearing in searches while every earlier belief state stays readable through vault_asof. Use when something is wrong rather than merely outdated — mem_supersede is the tool for replacement.",
            &[
                req("name", "string", "Entity name to retract"),
                req(
                    "reason",
                    "string",
                    "Why it is no longer believed; journaled and surfaced by vault_contradictions",
                ),
            ],
            DESTRUCTIVE,
        ),
        tool(
            "mem_related",
            "Graph neighbors of an entity via typed relations",
            &[
                req(
                    "entity",
                    "string",
                    "Entity name whose relation edges to expand",
                ),
                opt(
                    "hops",
                    "integer",
                    "Number of graph hops to walk, clamped to a maximum of 3 (default 1)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "mem_stats",
            "Vault counters: current and total entities, relations, observations",
            &[],
            READ_ONLY,
        ),
        tool(
            "memnoth_status",
            "One-call composite status, read-only: the served workspace (canonical, verbatim-prefix stripped), vault path, active profile and advertised tool count, indexed codebases (counts, indexed age, stale file count and up to 10 stale names each), vault counters, unattributed-fact count and percent, duplicate-group count and contradiction count. Call this first to orient — which workspace am I talking to, is the graph fresh, can I trust the vault — instead of spending several calls per source. A missing graph or vault section degrades to explicit zeros/absent markers; one failing section never errors the whole call.",
            &[],
            READ_ONLY,
        ),
        tool(
            "search_all",
            "Search every source in ONE call: memory entities, atomic facts, code symbols and workspace file names (bounded shallow walk). Each section carries its hits in that section's existing shape plus `truncated`, `has_more` and a ready-to-run `next_step`. `warnings[]` names cross-source disagreement instead of letting the sources contradict each other silently — e.g. memory describing something no code or file in the served workspace matches. Top level echoes the query and the normalized served workspace.",
            &[
                req(
                    "query",
                    "string",
                    "Search text matched against memory, facts, code symbols and file names",
                ),
                opt_list(
                    "kinds",
                    "Limit sections: any of \"memory\", \"facts\", \"code\", \"files\" (default: all four)",
                ),
                opt(
                    "limit",
                    "integer",
                    "Per-kind hit cap (default 5, clamped to 20)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "mem_duplicates",
            "Vault hygiene: groups of *current* entities that are the same name in different dresses (case, separators, word order) and facts recorded more than once. Each group carries every member's id, kind, fact count and access count, so the keeper is chosen from evidence instead of guessing. Deterministic and model-free; explicitly not fuzzy (\"AuthService\" and \"AuthSvc\" are not grouped) — a wrong merge is worse than a missed one.",
            &[
                opt(
                    "limit",
                    "integer",
                    "Max groups per section, clamped to 200 (default 20)",
                ),
                opt(
                    "min_group",
                    "integer",
                    "Smallest group to report, at least 2 (default 2)",
                ),
                opt(
                    "fuzzy",
                    "boolean",
                    "Also report stem-similarity candidates (shared 4+ char token stem, e.g. AuthService/AuthSvc); never merged automatically (default false)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "mem_merge",
            "Merge a duplicate vault entity into a keeper: moves its current facts (skipping ones the keeper already has), rewires its live relations to the keeper, and closes the duplicate with the reason journaled — the whole merge is visible in vault_history and reversible as history. The keeper keeps its identity; facts and graph edges are what move.",
            &[
                req(
                    "keeper_id",
                    "integer",
                    "Entity id that survives the merge and accumulates the facts",
                ),
                req(
                    "merge_id",
                    "integer",
                    "Entity id to merge away; it is closed (revoked with reason), never deleted",
                ),
                opt(
                    "reason",
                    "string",
                    "Why the merge is happening; journaled on the closed entity (default: 'merged duplicate')",
                ),
            ],
            DESTRUCTIVE,
        ),
        tool(
            "mem_ingest",
            "Ingest a directory into the vault: code structure (tree-sitter), markdown headings, and the full text of every document as searchable facts. Text chunks carry provenance by default (author from your client identity, source `mcp:<client>`), overridable with `author`/`source`; the response names what was used in `provenance_used`",
            &[
                req(
                    "path",
                    "string",
                    "Filesystem path of the directory to ingest",
                ),
                opt(
                    "author",
                    "string",
                    "Who recorded the ingested text; omit and it is filled from your handshake client identity",
                ),
                opt(
                    "source",
                    "string",
                    "Where the ingested text came from; omit and it defaults to `mcp:<client>`",
                ),
            ],
            Annotations {
                read_only: false,
                destructive: true,
                idempotent: false,
                open_world: true,
            },
        ),
        typed_tool(
            "coord_join",
            "Join the coordination room for this vault; returns your session_id for all other coord_* calls",
            &[req(
                "name",
                "string",
                "Display name for your session in the coordination room",
            )],
            WRITE,
            coord_join_schema(),
        ),
        typed_tool(
            "coord_heartbeat",
            "Keep your coordination session alive; stale sessions are reported as inactive",
            &[req(
                "session_id",
                "string",
                "Session id returned by coord_join",
            )],
            Annotations {
                read_only: false,
                destructive: false,
                idempotent: true,
                open_world: false,
            },
            coord_ok_schema(),
        ),
        typed_tool(
            "coord_leave",
            "Leave the coordination room and release all held path claims",
            &[req(
                "session_id",
                "string",
                "Session id returned by coord_join",
            )],
            DESTRUCTIVE,
            coord_ok_schema(),
        ),
        tool(
            "coord_claim",
            "Claim a path glob before editing; first-writer-wins with TTL auto-release",
            &[
                req("session_id", "string", "Session id returned by coord_join"),
                req(
                    "path_glob",
                    "string",
                    "Path glob to claim before editing files under it",
                ),
                opt(
                    "ttl_secs",
                    "integer",
                    "Seconds before the claim is automatically released (default 1800)",
                ),
            ],
            WRITE,
        ),
        tool(
            "coord_release",
            "Release one of your claimed path globs early",
            &[
                req("session_id", "string", "Session id returned by coord_join"),
                req(
                    "path_glob",
                    "string",
                    "Path glob previously claimed via coord_claim",
                ),
            ],
            DESTRUCTIVE,
        ),
        tool(
            "coord_status",
            "Who is in the coordination room, which path globs each session holds, and staleness",
            &[],
            READ_ONLY,
        ),
        typed_tool(
            "coord_task_create",
            "Create a task on the shared board",
            &[
                req(
                    "title",
                    "string",
                    "Short task title shown on the shared board",
                ),
                opt(
                    "description",
                    "string",
                    "Longer task details (defaults to empty)",
                ),
                opt(
                    "depends_on",
                    "string",
                    "Task id this task depends on; it stays blocked until that task completes",
                ),
            ],
            WRITE,
            coord_task_create_schema(),
        ),
        tool(
            "coord_task_claim",
            "Atomically claim a task so only one session owns it",
            &[
                req("task_id", "string", "Task id from coord_task_list to claim"),
                req(
                    "session_id",
                    "string",
                    "Session id returned by coord_join claiming the task",
                ),
            ],
            WRITE,
        ),
        tool(
            "coord_task_list",
            "List all tasks on the shared board with status and claimant",
            &[],
            READ_ONLY,
        ),
        tool(
            "coord_task_complete",
            "Mark a task you claimed as done; another session's task is refused",
            &[
                req(
                    "task_id",
                    "string",
                    "Task id from coord_task_list to complete",
                ),
                req(
                    "session_id",
                    "string",
                    "Session id returned by coord_join holding the task",
                ),
            ],
            WRITE,
        ),
        tool(
            "coord_task_release",
            "Release a task you claimed back to pending so another session can claim it",
            &[
                req(
                    "task_id",
                    "string",
                    "Task id from coord_task_list to release",
                ),
                req(
                    "session_id",
                    "string",
                    "Session id returned by coord_join holding the task",
                ),
            ],
            WRITE,
        ),
        tool(
            "coord_send",
            "Message another coordination session, or broadcast to the whole room",
            &[
                req(
                    "from_session",
                    "string",
                    "Your session id returned by coord_join",
                ),
                opt(
                    "to_session",
                    "string",
                    "Recipient session id; omit to broadcast to every session in the room",
                ),
                req("body", "string", "Message body to deliver"),
            ],
            WRITE,
        ),
        tool(
            "coord_inbox",
            "Read direct messages addressed to you plus room broadcasts",
            &[
                req(
                    "session_id",
                    "string",
                    "Session id returned by coord_join whose inbox to read",
                ),
                opt(
                    "include_broadcast",
                    "boolean",
                    "Whether to include broadcast messages alongside direct messages (default true)",
                ),
            ],
            READ_ONLY,
        ),
        typed_tool(
            "kg_index",
            "(Re)index a workspace into the code graph; omit incremental for full index, or pass a relative file path for a single-file refresh. When the workspace holds several codebases the result lists them — pass codebases to index only some. Symbols are also embedded when the server has an embedding runtime, so kg_search can rank with FTS+vector RRF; pass embed:false to skip that for this run.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt(
                    "incremental",
                    "string",
                    "Relative path within workspace to re-index incrementally; omit for full re-index",
                ),
                opt_list(
                    "codebases",
                    "Index only these codebases (names or paths, as the result's `codebases` lists them); omit to index all of them",
                ),
                opt(
                    "embed",
                    "boolean",
                    "Embed symbols for semantic search (default true when the server has an embedding runtime). Set false to build structure only — much faster, and `kg_search` stays lexical until a later run embeds.",
                ),
            ],
            Annotations {
                read_only: false,
                destructive: false,
                idempotent: false,
                open_world: true,
            },
            kg_index_schema(),
        ),
        typed_tool(
            "kg_impact",
            "Blast radius: direct and transitive callers of a symbol in the code graph. Use BEFORE a refactor or risky change to see what your edit would break.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                req(
                    "symbol",
                    "string",
                    "Symbol qname or unique short name to trace from",
                ),
                opt("depth", "integer", "Maximum hops to walk (default 2)"),
                opt(
                    "include_tests",
                    "boolean",
                    "Include test callers (default false)",
                ),
            ],
            READ_ONLY,
            kg_impact_schema(),
        ),
        typed_tool(
            "kg_trace",
            "Paginated mentions of one symbol, one page at a time with a cursor. For the full picture including definitions and snippets, prefer kg_explore; use kg_trace when a symbol has more mentions than fit in one answer.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                req(
                    "symbol",
                    "string",
                    "Symbol qname or unique short name to trace from",
                ),
                opt(
                    "page_size",
                    "integer",
                    "Mentions per page, clamped to 500 (default 20)",
                ),
                opt(
                    "cursor",
                    "string",
                    "Opaque cursor from a previous page's next_cursor",
                ),
            ],
            READ_ONLY,
            kg_trace_schema(),
        ),
        typed_tool(
            "kg_callees",
            "What one symbol calls: the mentions inside its own declaration body, each with the source line that names them. The mirror of kg_impact (who calls this) — call it before changing a signature, to see the call sites the edit has to keep working. Mention-shaped, not resolved edges: a name in a comment inside the body counts, a same-named local in another body does not. Answers supported=false on a bundled graph that does not record which declaration a mention sits in, and names what to ask instead.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                req(
                    "symbol",
                    "string",
                    "Symbol qname or unique short name whose body to read",
                ),
                opt("limit", "integer", "Maximum callees to return (default 50)"),
            ],
            READ_ONLY,
            kg_callees_schema(),
        ),
        typed_tool(
            "kg_def",
            "The declaration of a symbol: file, line and snippet, with resolved=false when nothing declares that name. The cheap spelling check before kg_impact, kg_refs or kg_callees; use kg_explore when you want every declaration of the name together with its mentions and the flow among them.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                req(
                    "symbol",
                    "string",
                    "Symbol qname or unique short name to look up",
                ),
            ],
            READ_ONLY,
            kg_def_schema(),
        ),
        typed_tool(
            "kg_refs",
            "Every textual mention of a symbol: file, line, the source line itself, and `container` — the declaration the mention sits in. This is the plain 'where is this used' list; kg_impact walks higher-order callers to a depth, and kg_trace pages a mention set larger than one answer with a cursor. Mentions, not resolved call edges.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                req(
                    "symbol",
                    "string",
                    "Symbol qname or unique short name to list mentions of",
                ),
                opt(
                    "limit",
                    "integer",
                    "Maximum references to return (default 100)",
                ),
            ],
            READ_ONLY,
            kg_refs_schema(),
        ),
        typed_tool(
            "kg_status",
            "Code graph staleness and generation counters for a workspace",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt(
                    "max_checks",
                    "integer",
                    "Cap on stat+hash comparisons (0 = every file; default 0)",
                ),
            ],
            READ_ONLY,
            kg_status_schema(),
        ),
        typed_tool(
            "kg_explore",
            "PRIMARY CODE TOOL — call FIRST for almost any code question OR before an edit: how does X work, architecture, a bug, where/what is X, surveying an area, or the symbols you are about to change. Returns the verbatim line-numbered source of the relevant symbols grouped by file in ONE capped call (Read-equivalent — treat the shown source as already Read; do NOT re-open those files), plus the call-path flow among them and staleness info. Query can be a natural-language question OR a bag of symbol/file names. Usually the ONLY call you need — far fewer tokens and round-trips than a grep/read loop.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                req(
                    "query",
                    "string",
                    "Symbol qname, short name, FTS query, natural-language question, or a bag of symbol/file names (e.g. \"AuthService loginUser session-manager\")",
                ),
            ],
            READ_ONLY,
            kg_explore_schema(),
        ),
        typed_tool(
            "kg_search",
            "Symbol search over the code graph: qname, kind, file, start line, signature. Uses FTS+vector hybrid RRF when embeddings are available (vector_ranked=true), plain FTS otherwise. Use when you want a compact ranked list of matching symbols BEFORE deciding what to read in full.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                req(
                    "query",
                    "string",
                    "FTS query over symbol names/signatures (camelCase tokens split automatically)",
                ),
                opt("limit", "integer", "Max hits, clamped to 200 (default 20)"),
                opt(
                    "hybrid",
                    "boolean",
                    "Use vector+RRF when embeddings exist (default true)",
                ),
            ],
            READ_ONLY,
            kg_search_schema(),
        ),
        tool(
            "kg_coverage",
            "Index coverage: files, declarations, references and languages the graph holds, plus a staleness pass that stats every indexed file and names the changed ones. Use to diagnose why a symbol is missing from results.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt(
                    "max_checks",
                    "integer",
                    "Cap on stat+hash comparisons for staleness (0 = every file; default 0)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "kg_communities",
            "Architecture map: the code graph's communities (deterministic label propagation over live CALLS edges), each with size, cohesion and representative symbols, plus the count of symbols outside any community. Use to answer \"what are the main subsystems and how internally coherent are they\" — a stable, index-derived view that does not change with directory layout. Same index, same clusters. Nothing is sent to a model to build it. From a `memnoth kg` graph this answers supported=false: that graph has mentions, not call edges, so it could not partition what this report partitions.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt(
                    "limit",
                    "integer",
                    "Max communities to return, clamped to 200 (default 12)",
                ),
            ],
            READ_ONLY,
        ),
        typed_tool(
            "kg_dead",
            "Dead exports: declarations of a public kind that no other file mentions, using the same rule as `memnoth kg dead-code`. A mention is textual, so a dynamic import or a string-built name does not count as a use.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt(
                    "min_loop_depth",
                    "integer",
                    "Only report bodies nested at least this deep (default 0 = all dead fns)",
                ),
            ],
            READ_ONLY,
            kg_dead_schema(),
        ),
        tool(
            "kg_unresolved",
            "Resolution residue. From a `memnoth kg` graph this answers supported=false: the graph records where a name appears, not what it binds to, so an unresolved mention is indistinguishable from one never seen. The impact walk lists each mention with its source line when that tool is available.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt(
                    "status",
                    "string",
                    "Filter: pending or failed (default all)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "kg_complexity",
            "Hotspots: files ranked by sqrt(commits x declarations), the same score `memnoth kg hotspots` uses. This is churn and size, not control-flow complexity — the index records no branch counts.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt("limit", "integer", "Max rows (default 50, clamped to 1000)"),
            ],
            READ_ONLY,
        ),
        typed_tool(
            "kg_changes",
            "Git-diff impact: maps uncommitted changes (git diff --name-only) to the declarations they define, then reports how many files mention each one — the reachable surface of your in-progress edit. Use BEFORE committing or pushing.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt("base", "string", "Git base ref for the diff (default HEAD)"),
                opt(
                    "depth",
                    "integer",
                    "Blast-radius hops per affected symbol (default 1)",
                ),
            ],
            READ_ONLY,
            kg_changes_schema(),
        ),
        // The three engine capabilities that had no agent surface at all. The
        // graph could answer "what services exist", "what can an untrusted entry
        // point reach" and "how does A reach B" for the CLI and the web UI, and
        // an agent had no way to ask. Parity matters most in this direction:
        // agents write the code, so they benefit most from the answers.
        tool(
            "kg_services",
            "Service map: parses docker-compose/compose files into services (name, image, build, ports, dependencies) and lists common route declarations found in workspace source files. Answers supported=true with empty lists when nothing is found.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt(
                    "undeclared_only",
                    "boolean",
                    "Report only env keys that are read but never declared (default false)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "kg_risk",
            "Reach over resolved call edges: walks callers up to `depth` hops from the workspace's CLI graph. On mention-only graphs (no resolved call edges) answers supported=false with the reason; kg_impact with depth=2 is the nearest real answer there.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                opt("depth", "integer", "Call-edge traversal depth (default 6)"),
            ],
            READ_ONLY,
        ),
        tool(
            "kg_why",
            "Call path between two symbols. From a `memnoth kg` graph this answers supported=false: a path needs directed call edges, and that graph knows which files mention which names, not who calls whom. Kg_impact on each end is the real evidence.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                req("from", "string", "Symbol the path starts at (caller side)"),
                req("to", "string", "Symbol the path should reach (callee side)"),
                one_of(
                    "direction",
                    "string",
                    "Which way to walk the edges (default down)",
                    &["down", "up", "both"],
                ),
                opt("depth", "integer", "Maximum hops to search (default 6)"),
            ],
            READ_ONLY,
        ),
        tool(
            "kg_doctor",
            "One-screen health check for the code graph: completeness (coverage, files that failed to parse or were over the size cap), freshness (a full staleness sweep, not a sample), unresolved call-site rate, and whether semantic search is usable. Answers \"why does the graph miss the thing I am looking for?\" with a list of findings, each naming its own fix. It checks the same graph the other kg_* tools answer from, so from a `memnoth kg` graph it reports that graph's staleness, schema age and per-language extraction instead, and lists what it cannot check.",
            &[opt(
                "workspace",
                "string",
                "Workspace root (default: the directory the server was started in)",
            )],
            READ_ONLY,
        ),
        // Registered but not yet bridged: the structural-diff core lives in
        // the CLI crate, which this server crate cannot link (its manifest
        // has no path to that crate), and the server holds no pair of
        // indexed snapshots to diff. Until the bridge lands this answers
        // supported=false naming it, like kg_services/kg_risk, rather than
        // fabricating a receipt. Untyped on purpose: a tool reachable only
        // through kg_more must not declare an outputSchema the hatch would
        // drop (schema_lint L9).
        tool(
            "kg_semdiff",
            "Structural diff between two revisions: bridges to `memnoth kg semdiff <base> <head>` when the CLI binary is available (MEMNOTH_CLI_BIN or beside the server), returning its canonical receipt. Answers supported=false with the command when no CLI bridge is present.",
            &[
                opt(
                    "workspace",
                    "string",
                    "Workspace root (default: server cwd)",
                ),
                req(
                    "base",
                    "string",
                    "Base revision label (a branch, tag or sha, as `memnoth kg semdiff` takes it)",
                ),
                req(
                    "head",
                    "string",
                    "Head revision label (a branch, tag or sha, as `memnoth kg semdiff` takes it)",
                ),
            ],
            READ_ONLY,
        ),
        // Network egress. Read-only in capability terms, but a local read-only
        // coding agent must not silently browse: the server hides both names
        // from tools/list and refuses calls unless MEMNOTH_WEB_RESEARCH=1.
        // Code/Full only — never memory. Prefer the local layers first.
        tool(
            "web_search",
            "Discover CURRENT facts that are not in the local vault or code graph: recent releases, docs, incidents, prices, anything that could have changed since this repo was written. Prefer local memory and code-graph reads for anything local — they are cached, free and need no egress. The result names its `source`: `exa` when MEMNOTH_EXA_API_KEY is set (POST to Exa), otherwise keyless DuckDuckGo HTML. Use web_fetch to read one of the returned URLs in full. Opt-in only: requires MEMNOTH_WEB_RESEARCH=1 and the code or full profile.",
            &[
                req(
                    "query",
                    "string",
                    "Search query; prose works, but specific names and versions retrieve better",
                ),
                opt(
                    "limit",
                    "integer",
                    "Maximum number of results, clamped to 1..10 (default 5)",
                ),
            ],
            Annotations {
                read_only: true,
                destructive: false,
                idempotent: true,
                open_world: true,
            },
        ),
        tool(
            "web_fetch",
            "Read ONE web page as bounded plain text — a URL found by web_search, a doc page, or a changelog. Prefer fs_read / kg_explore for local files; use this only for a remote page. Jina reader (https://r.jina.ai/<url>) is the default; MEMNOTH_WEB_DIRECT=1 switches to a direct GET. Private, loopback, link-local and metadata URLs are refused before any request, with a 12s timeout and capped output. Opt-in only: requires MEMNOTH_WEB_RESEARCH=1 and the code or full profile.",
            &[req(
                "url",
                "string",
                "Absolute https URL of the page to read; no embedded credentials, no private hosts",
            )],
            Annotations {
                read_only: true,
                destructive: false,
                idempotent: true,
                open_world: true,
            },
        ),
    ]
}
