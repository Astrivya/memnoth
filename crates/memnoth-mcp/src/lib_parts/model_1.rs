/// Protocol revision this server speaks natively: stateless, with the version
/// and the client's capabilities carried on **every request** in `_meta`
/// (SEP-2575, the 2026-07-28 revision).
const LATEST_PROTOCOL_VERSION: &str = "2026-07-28";
/// The lifecycle-era protocol supported for hosts that still default to
/// `initialize` (including the legacy default protocol mode).
const LEGACY_PROTOCOL_VERSION: &str = "2025-11-25";
/// Revisions a stateless request may declare. Anything else is refused with
/// `UnsupportedProtocolVersionError` and the supported list, so the client can
/// retry instead of mistaking a silent downgrade for success.
const MODERN_PROTOCOL_VERSIONS: &[&str] = &[LATEST_PROTOCOL_VERSION];
/// The `_meta` keys defined by the 2026-07-28 revision (SEP-2575). Made
/// `pub(crate)` so the conformance client (`client.rs`) can build the same
/// `_meta` envelope the server reads.
pub(crate) const META_PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
pub(crate) const META_CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
pub(crate) const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";
/// Spec-reserved error codes. The 2026-07-28 error-code allocation policy
/// partitions the JSON-RPC server-error range: `-32000..-32019` is
/// implementation-defined (existing usage grandfathered), `-32020..-32099`
/// belongs to MCP. These two are ours to use because they are in the reserved
/// half, not the grandfathered one.
const ERR_HEADER_MISMATCH: i64 = -32020;
const ERR_UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;
/// SEP-2549 makes `ttlMs` + `cacheScope` **required** on list and read results.
/// The values differ because the answers have different lifetimes — and for
/// anything derived from a workspace the parse ledger, not a constant, decides:
///
/// * Tool, prompt and template *definitions* are compiled into the binary and
///   can only change on restart, so those lists are stable for the life of the
///   process.
/// * Vault-derived content (`resources/list`) reads live vault and coordination
///   counts, which move on every write; a few seconds absorbs a burst from one
///   host without ever serving a stale inventory.
/// * **Index-derived content is the one case where the hint is derived from
///   state**: `mem://index/status` reports the parse ledger, so when the ledger
///   says files changed since the last parse, the answer we just produced is
///   *knowably* incomplete and reuse is forbidden outright (0 ms) rather than
///   shortened. A fresh ledger is the only thing that licenses a host to cache
///   a freshness claim at all.
/// * `resources/read` of *vault* content gets **zero**. The vault is bi-temporal
///   and beliefs are invalidated in place, so a cached belief is a wrong belief
///   — a memory server that lets an intermediary serve a stale `mem://`
///   document has broken its one promise. `cacheScope` is `private` for the
///   same reason on every endpoint: the lists are filtered by this
///   installation's tool profile and the reads return this installation's
///   memory.
const DEFINITION_CACHE_TTL_MS: i64 = 300_000;
/// Ceiling for a workspace-derived answer that nothing has contradicted yet.
/// Short because the ledger's whole job is to notice edits, and a host that
/// caches the notice is caching the thing that just changed.
const WORKSPACE_DERIVED_TTL_MS: i64 = 5_000;
pub(crate) const READ_CACHE_TTL_MS: i64 = 0;
/// How many files the ledger may stat to answer a cache-hint question. Bounded
/// for the same reason `kg_status` bounds it: deriving a hint must never turn a
/// list call into a full filesystem sweep.
const LEDGER_MAX_CHECKS: usize = 64;
/// What a cached result's freshness depends on.
///
/// Naming this is the whole point: it turns three magic numbers into a claim
/// about *why* a host may reuse an answer, and it gives the parse ledger one
/// place to speak instead of scattering an `if stale` through the dispatcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CacheKind {
    /// The server's own surface: tools, prompts, templates.
    Definitions,
    /// Vault and coordination state: every write moves it.
    Vault,
    /// Code-graph state, carrying what the parse ledger said about it.
    WorkspaceIndex {
        stale_files: u64,
        watcher_pending: u64,
    },
}
/// Tools that answer with a task handle when the client declares the Tasks
/// extension.
///
/// Both long-running tools, and they earn their place differently. `kg_index`
/// needs nothing but a workspace path — it opens its own code-graph store.
/// `mem_ingest` does write through the vault, and its worker therefore opens
/// **its own connection to the same file**: a `rusqlite::Connection` is `Send`
/// but not `Sync`, so the server's engine cannot cross a thread boundary, while
/// a second connection is already this system's model — the schema runs
/// `journal_mode = WAL`, and the daemon and this server routinely write one
/// vault from two processes.
///
/// Naming the set rather than checking one tool inline also keeps the claim
/// honest: a host decides how long it may wait *before* it calls a tool, so the
/// task-backed surface has to be a fact, not a guess (LANE-BUS `L-MCP-16`).
///
/// A server with no vault path — an in-memory engine, an embedder, most tests —
/// cannot start a `mem_ingest` worker, so that call stays synchronous exactly as
/// it was: `spawn_task` reports the tool as not async-eligible rather than
/// failing a call it cannot host.
const TASK_ELIGIBLE_TOOLS: &[&str] = &["kg_index", "mem_ingest"];
/// Agent playbook published in the `server/discover` response as `instructions`.
/// MCP clients surface this in the agent's system prompt automatically, so it
/// steers agent behavior before the first tool call. Modeled on the strongest
/// competitor pattern (codegraph's server instructions) but scoped to memnoth's
/// dual surface: memory vault + coordination + code graph.
const SERVER_INSTRUCTIONS: &str = r#"# Memnoth — memory, coordination, and code intelligence

Memnoth gives you three pre-built layers. Use them BEFORE re-deriving things
by hand — they are cached intelligence you don't pay to re-reason each run.

## 1. Code graph (`kg_*`) — use it instead of reading files

`kg_explore` is the primary code tool. It takes a natural-language question or
a bag of symbol/file names and returns the **verbatim, line-numbered source**
of the relevant symbols grouped by file — the same shape `Read` gives you,
safe to `Edit` from — plus the call path among them and a blast-radius summary
of what depends on them. ONE call usually answers the whole question.

- **"How does X work", architecture, a bug, "what/where is X", surveying an
  area, or editing a symbol you can name** → `kg_explore` first. Treat the
  source it returns as already Read; do NOT re-open those files with Read/Grep.
- **"What breaks if I change X?"** → `kg_impact` (blast radius, transitive
  callers). Use it BEFORE a refactor.
- **"Who calls X?"** → `kg_trace` (paginated direct callers).
- **"Is the index fresh?"** → `kg_status` / `kg_coverage` (parse ledger +
  staleness). When a tool response includes a staleness banner (⚠️), only the
  listed files are pending re-index — Read those specific files for accurate
  content; trust everything else.
- **"Which symbols match X?"** → `kg_search` (compact ranked FTS list) before
  deciding what to read in full.
- **"Is this code dead / too complex / unresolved?"** → `kg_dead` (zero
  callers), `kg_complexity` (transitive loop depth, recursion), `kg_unresolved`
  (refs the graph could not bind — a freshness/import signal).
- **"What would my uncommitted work break?"** → `kg_changes` (git diff →
  affected symbols → blast radius) BEFORE committing or pushing.

Anti-patterns: don't run your own grep + read loop to reconstruct flows the
code graph already resolved; don't hand-walk call chains that `kg_explore`
returns in one call.

## 2. Memory vault (`mem_*`) — what the team/you already know

`mem_search` is hybrid (FTS + graph + score) — search before asking. Facts
are bi-temporal: they are invalidated, never deleted, so `mem_search` can
answer "what was true then" as well as "what is true now".

## 3. Coordination (`coord_*`) — multi-agent safety

Claim path globs before editing (`coord_claim`), create/claim tasks on the
shared board, and message other sessions. First-writer-wins with TTL
auto-release prevents parallel agents from stepping on each other.

## 4. Agent utilities — the toolbox

Which profile exposes these: `fs_*` / `git_*` / `think` and the KG
navigation verbs are in the **`code`** profile; `vault_*` and `now` are in
**`memory`**; every one of them is in `full`. A tool you expect but cannot
see is a profile setting (`MEMNOTH_MCP_PROFILE`), not a missing capability.

- `now` → always check the clock when the task mentions dates/times/"today".
- `think` → for multi-step plans, write the reasoning chain explicitly.
- `fs_list` / `fs_read` → raw config/manifests/generated code (kg_explore
  still wins for symbol questions); `git_status`/`git_diff`/`git_log` →
  ground edits and commits in the actual tree.
- `vault_history` / `vault_asof` / `vault_contradictions` → what changed,
  what was believed at time T, contradicted beliefs — use before trusting.

## 5. Recipes — full guide is resource `memnoth://guide`

- Concept → `mem_search`, then `vault_history` on the top hit.
- Any source → `search_all` in one call; heed `warnings[]` on disagreement.
- Trust/freshness → `memnoth_status` (workspace, stale names, unattributed %).
- Code → `kg_search` → `kg_explore`; unresolved answers carry fallbacks.
- Write → `mem_add_fact` with `source`/`author` (auto-filled from your
  client identity when omitted).

When in doubt, one `kg_explore` or `mem_search` call beats a dozen
Read/Grep/file-reading round-trips."#;
/// The agent guide served at `memnoth://guide`: task recipes with one example
/// call each. Kept beside the instructions it expands — the instructions stay
/// compact because they ride in every system prompt; this resource is read
/// on demand.
const GUIDE_MARKDOWN: &str = r#"# Memnoth agent guide

One call per question beats a dozen round-trips. Start here when unsure
which tool answers what; every recipe ends at a dead-end-proof follow-up.

## Orient first: trust and freshness

`memnoth_status` answers in one call: the served workspace, the vault path,
the active profile and its advertised tool count, indexed codebases with
stale-file names, vault counters, the unattributed-fact percent, duplicate
groups and contradictions. Call it before trusting a miss.

Example: `{"name": "memnoth_status", "arguments": {}}`

If `stale_names` is non-empty, the graph is behind the tree: run
`kg_index {"incremental": true}` (or read those files directly), then ask
again. Freshness is per codebase; the names are listed, not just counted.

## Concepts: memory first, then history

`mem_search` finds entities by relevance; `vault_history` on the top hit
shows every version, why it changed, and the source → date → author
provenance chain behind each belief (`fact` narrows the chain to one claim).
`vault_history` resolves fuzzy names (case-insensitive, prefix, substring)
and, when ambiguous, returns candidates plus a `next_step` instead of
guessing; `limit`/`offset` page long histories with `total`/`has_more`.

Example: `{"name": "mem_search", "arguments": {"query": "hostel management system"}}`
then `{"name": "vault_history", "arguments": {"name": "Hostel Management System Plan"}}`

## Cross-source check: do the sources agree?

`search_all` searches memory, facts, code symbols and file names in one
call and returns one section per source, each with `next_step`. Its
`warnings[]` names disagreement — memory describing something no code or
file matches — instead of letting the sources contradict each other
silently. Prefer it when a concept may live in more than one source.

Example: `{"name": "search_all", "arguments": {"query": "hostel management system", "limit": 5}}`

## Code: search, then explore

`kg_search` returns the compact ranked symbol list; `kg_explore` returns
verbatim line-numbered source for the symbols that matter — treat it as
already Read. When `kg_explore` cannot resolve a name it now answers
`resolved: false` **with fallbacks in the same response** (code candidates
from search, memory candidates from the vault, each labelled by `source`)
plus a `next_step`, instead of a bare dead end.

Example: `{"name": "kg_search", "arguments": {"query": "AuthService login"}}`
then `{"name": "kg_explore", "arguments": {"query": "AuthService"}}`

## Neighbours: relations, or honest inference

`mem_related` walks typed relations. When an entity has none, it adds
inferred neighbours — entities whose recorded facts mention it — labelled
`inferred: true`; when neither exists it says so in `next_step` rather
than returning a silent empty list.

Example: `{"name": "mem_related", "arguments": {"entity": "Hostel Management System Plan"}}`

## Writing: provenance by default

`mem_add_fact` accepts optional `source` and `author`; omit them and the
server fills author from your handshake client identity and source as
`mcp:<client>` (plus the workspace's git commit when one is readable
without shelling out). The response's `provenance_used` says what was
filled, and `unattributed: true` appears only when both were still absent.
Pass explicit values when a human or a file is the real source.

Example: `{"name": "mem_add_fact", "arguments": {"entity_name": "Hostel Management System Plan", "content": "Hostel fees are collected each term", "source": "docs/plans/hostel.md"}}`

## Profiles: pick the surface, pay only for it

`MEMNOTH_MCP_PROFILE` selects the advertised tools: `micro` (fewest),
`memory` (the vault surface; the default when unset), `coord`
(coordination), `code` (graph + fs/git toolbox), `full` (everything), and
`agent` (HTTP transport only). `memnoth_status` reports the active profile
and its advertised count, so a host narrowing its surface can see what it
kept. A tool you expect but cannot see is a profile setting, not a missing
capability.
"#;

/// Every tool name defined anywhere in the server, used to recognise tool
/// mentions in prose so profile filtering can remove what a profile cannot
/// call.
pub(crate) fn all_known_tool_names() -> std::collections::BTreeSet<String> {
    crate::tool_definitions()
        .into_iter()
        .chain(crate::tools_agent::tool_definitions())
        .chain(crate::agent_tool_definitions())
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect()
}

/// The tools a profile can call: advertised directly or reached by name
/// through `kg_more` when that hatch is advertised.
pub(crate) fn reachable_tool_names(profile: Profile) -> std::collections::BTreeSet<String> {
    let mut names: std::collections::BTreeSet<String> = crate::visible_tools(profile)
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    for hidden in crate::visible::hidden_kg_tools(profile) {
        names.insert(hidden);
    }
    names
}

/// Tool names mentioned in text that are not reachable under the profile.
pub(crate) fn unavailable_tool_mentions(
    text: &str,
    reachable: &std::collections::BTreeSet<String>,
    known: &std::collections::BTreeSet<String>,
) -> Vec<String> {
    let mut missing = std::collections::BTreeSet::new();
    // Backticked tokens catch names that are also ordinary words (`now`,
    // `think`) and never match prose like "true now".
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else { break };
        let token = after[..end].trim();
        if known.contains(token) && !reachable.contains(token) {
            missing.insert(token.to_owned());
        }
        rest = &after[end + 1..];
    }
    // Recipe examples spell tools as JSON `"name": "tool"` without backticks.
    let mut rest = text;
    while let Some(pos) = rest.find("\"name\"") {
        rest = &rest[pos + 6..];
        let trimmed = rest.trim_start();
        if let Some(after_colon) = trimmed.strip_prefix(':')
            && let Some(after_quote) = after_colon.trim_start().strip_prefix('"')
            && let Some(end) = after_quote.find('"')
        {
            let token = &after_quote[..end];
            if known.contains(token) && !reachable.contains(token) {
                missing.insert(token.to_owned());
            }
        }
    }
    // Any word containing `_` that matches a defined tool is a tool mention;
    // English prose in these strings never contains an underscore.
    for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if word.contains('_') && known.contains(word) && !reachable.contains(word) {
            missing.insert(word.to_owned());
        }
    }
    missing.into_iter().collect()
}

/// Drop markdown blocks that name tools the active profile cannot call, then
/// drop sections left empty. Full keeps the template byte for byte.
fn profile_markdown(template: &str, profile: Profile) -> String {
    if profile == Profile::Full {
        return template.to_string();
    }
    let reachable = reachable_tool_names(profile);
    let known = all_known_tool_names();
    let lines: Vec<&str> = template.lines().collect();
    let mut blocks: Vec<(char, Vec<&str>)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if line.starts_with('#') {
            blocks.push(('#', vec![line]));
            i += 1;
            continue;
        }
        let kind = if line.starts_with("- ") { '-' } else { 'p' };
        let mut group = vec![line];
        i += 1;
        while i < lines.len() {
            let next = lines[i];
            if next.trim().is_empty() || next.starts_with('#') {
                break;
            }
            if kind == '-' && next.starts_with("- ") {
                break;
            }
            if kind == 'p' && next.starts_with("- ") {
                break;
            }
            group.push(next);
            i += 1;
        }
        blocks.push((kind, group));
    }
    let kept: Vec<&(char, Vec<&str>)> = blocks
        .iter()
        .filter(|(kind, group)| {
            *kind == '#'
                || unavailable_tool_mentions(&group.join(" "), &reachable, &known).is_empty()
        })
        .collect();
    let mut out = String::new();
    for (index, (kind, group)) in kept.iter().enumerate() {
        if *kind == '#' {
            let heading = group[0];
            // A subheading with nothing kept before the next heading is noise.
            if heading.starts_with('#') && !heading.starts_with("# ") {
                let has_content = kept[index + 1..]
                    .iter()
                    .take_while(|(next_kind, _)| *next_kind != '#')
                    .next()
                    .is_some();
                if !has_content {
                    continue;
                }
            }
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&group.join("\n"));
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Instructions for the profile the server actually serves: every named tool
/// must be callable by that profile.
pub(crate) fn server_instructions(profile: Profile) -> String {
    profile_markdown(SERVER_INSTRUCTIONS, profile)
}

/// The agent guide, filtered to the active profile's tool surface.
pub(crate) fn guide_markdown(profile: Profile) -> String {
    profile_markdown(GUIDE_MARKDOWN, profile)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Tool profile for the MCP server.
///
/// Profiles control which tools are exposed to the client. Membership is
/// **data**, declared once per tool in `TOOL_PROFILES` — see that table's
/// doc comment for why the shape matters.
pub enum Profile {
    /// Minimal profile with 6 tools (for coding agents)
    Micro,
    /// Memory profile with 33 tools: the vault surface, the unified context
    /// layer, the **temporal quartet**, vault hygiene (`mem_duplicates` /
    /// `mem_merge`), the index-health verbs that let a host check its own
    /// index, and the clock.
    Memory,
    /// Coordination profile with 16 tools
    Coord,
    /// Code-intelligence profile: the KG navigation verbs, the context reads
    /// (search/explain/pack/stale/handoff), the same index health set, the
    /// filesystem/git toolbox, and (with `MEMNOTH_WEB_RESEARCH=1`) the two
    /// web-research egress tools.
    Code,
    /// Full profile: every tool in `TOOL_PROFILES` (72 of them). `tools/list`
    /// advertises 62 by default and 64 with `MEMNOTH_WEB_RESEARCH=1`; 9
    /// secondary `kg_*` tools are reached through `kg_more` (`visible.rs`), so
    /// "defined" and "advertised" are different counts. There is deliberately
    /// NO allowlist for Full — `allows` is unconditional, so a new tool is
    /// reachable the moment it is defined; never a second list.
    Full,
    /// Agent profile with 6 tools for session management. The agent family is
    /// gated on the HTTP transport and is not part of Full.
    Agent,
}
impl Profile {
    /// The name this profile is selected by, e.g. `code`.
    pub fn name(self) -> &'static str {
        match self {
            Profile::Micro => "micro",
            Profile::Memory => "memory",
            Profile::Coord => "coord",
            Profile::Code => "code",
            Profile::Full => "full",
            Profile::Agent => "agent",
        }
    }

    /// Load the profile from the `MEMNOTH_MCP_PROFILE` environment variable.
    ///
    /// **Refuses an unrecognised value.** This process decides which tools a host
    /// is even told about, so a typo must not widen the surface: a machine whose
    /// operator meant `memory` (33 tools) used to expose `full` (64 tools), and
    /// the only signal was one stderr line nobody reads.
    pub fn from_env() -> anyhow::Result<Self> {
        let raw = std::env::var("MEMNOTH_MCP_PROFILE").ok();
        Self::parse_strict(raw.as_deref())
    }

    /// Strict parse: the documented default when unset, an error when unknown.
    ///
    /// The default is `memory`, not `full` — `main.rs`'s own help text says
    /// `(default: memory)`, and an unset variable is a decision to take that
    /// default rather than to take the widest surface available.
    pub fn parse_strict(value: Option<&str>) -> anyhow::Result<Self> {
        match value.map(str::trim).filter(|name| !name.is_empty()) {
            None => Ok(Profile::Memory),
            Some(name) => Self::parse_known(name).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown MEMNOTH_MCP_PROFILE value {name:?}; expected one of \
                     micro, memory, coord, code, agent, full. Refusing to start rather \
                     than falling back to 'full', which would widen the tool surface."
                )
            }),
        }
    }

    /// Lenient parse for values that are already stored (a connection row): an
    /// unknown name narrows to `memory` and never widens to `full`. The
    /// environment goes through [`Profile::parse_strict`], where an error is the
    /// correct answer.
    pub fn parse(value: Option<&str>) -> Self {
        Self::parse_strict(value).unwrap_or(Profile::Memory)
    }

    /// The name map, with no default of any kind.
    fn parse_known(name: &str) -> Option<Self> {
        Some(match name {
            "micro" => Profile::Micro,
            "memory" => Profile::Memory,
            "coord" => Profile::Coord,
            "code" => Profile::Code,
            "agent" => Profile::Agent,
            "full" => Profile::Full,
            // Spelled out so a profile added later must be given an arm here
            // rather than inheriting one by falling through.
            _ => return None,
        })
    }

    /// Whether `parse` accepts the name without falling back to `Full`.
    /// `mcp doctor` reads this instead of re-listing the names, so the two
    /// can never disagree about what counts as a typo.
    pub fn is_known_name(name: &str) -> bool {
        matches!(
            name,
            "micro" | "memory" | "coord" | "code" | "agent" | "full"
        )
    }

    /// Every tool name this profile exposes, in definition order.
    ///
    /// The seam hosts, docs and the schema-cost measurement read instead of
    /// hard-coding a count: the resolved list is a pure function of
    /// `TOOL_PROFILES` plus the two family rules in `Profile::allows`.
    ///
    /// Owned strings on purpose. The names are resolved from the live tool
    /// definitions (`visible_tools`) rather than re-read from the membership
    /// table, so a test comparing this list against the table is a real
    /// cross-check instead of a restatement of it.
    pub fn tool_names(self) -> Vec<String> {
        visible_tools(self)
            .iter()
            .filter_map(|t| t["name"].as_str())
            .map(str::to_owned)
            .collect()
    }

    /// Whether a tool call is permitted under this profile.
    ///
    /// Two rules, both about *families*, and **neither enumerating individual
    /// tools** — that is the shape that keeps the moat reachable:
    ///
    /// * `Full` is allow-all, so it can never rot: a new tool is reachable the
    ///   moment it is defined, with no second list to update.
    /// * `Agent` is the transport-gated agent-session family (`agent::AGENT_TOOLS`),
    ///   which needs the HTTP bridge and therefore must not be advertised by
    ///   `Full` over stdio.
    ///
    /// Membership for everything else comes from `TOOL_PROFILES` — one row per
    /// tool, so a profile can no longer lose a tool to a control-flow special
    /// case.
    fn allows(self, tool: &str) -> bool {
        match self {
            Profile::Full => true,
            Profile::Agent => agent::AGENT_TOOLS.contains(&tool),
            narrow => profiles_of(tool).contains(&narrow),
        }
    }
}
/// Profile membership lives in `memnoth-capability`.
///
/// It used to live here, and the runtime had a second list of eleven tools that
/// nothing forced to agree with it. The table is now in the crate both surfaces
/// link, so `tools/list` and the agent's router answer from one dataset; this
/// module keeps only the enum and the two family rules that are genuinely local
/// to the server (`Full` is allow-all, `Agent` is the HTTP-gated session family).
///
/// The tier sizes are still prose worth keeping honest, and the same evidence
/// applies: `memorix` ships micro 9 / lite 20 / team 28 / full 40+, `codegraph`
/// advertises one tool by default, `codebase-memory-mcp` ships 15. `Memory` is
/// what a memory-focused host loads *instead of* a bigger profile, so it is
/// held at 33 — the ceiling covered the unified context layer's nine
/// canonical tools as the single memory surface. The shape rule behind that
/// ceiling outlived the number: code navigation stays in `code` rather than
/// being absorbed, so `Memory` grows only when the memory category itself does.
const _: () = ();
impl Profile {
    /// Map the shared enum into this crate's.
    ///
    /// The two enums carry the same six names today; keeping the conversion
    /// explicit means a new profile has to be handled here rather than
    /// arriving as a silently ignored variant.
    fn from_capability(profile: memnoth_capability::Profile) -> Option<Self> {
        use memnoth_capability::Profile as Shared;
        match profile {
            Shared::Micro => Some(Self::Micro),
            Shared::Memory => Some(Self::Memory),
            Shared::Code => Some(Self::Code),
            Shared::Coord => Some(Self::Coord),
            Shared::Full => Some(Self::Full),
            Shared::Agent => Some(Self::Agent),
        }
    }
}
/// The result of `memnoth-mcp` proving its own wire.
#[derive(Debug, Clone)]
pub struct DoctorReport {
    /// The profile the server ran under.
    pub profile: String,
    /// The tool count the profile promises.
    pub promise: usize,
    /// The tool count `tools/list` actually returned.
    pub tools: usize,
    /// Whether `server/discover` answered and advertised the named 2026-07-28 revision.
    pub handshake: bool,
    /// Any error encountered while probing, if any.
    pub error: Option<String>,
    /// Human-readable surface status, one line per subsystem, built from the
    /// same pure formatters each subsystem uses in its own diagnostics.
    pub surface: String,
}
impl DoctorReport {
    /// Whether the wire is healthy: handshake succeeded and tool count matches the promise.
    pub fn is_healthy(&self) -> bool {
        self.handshake && self.tools == self.promise && self.error.is_none()
    }
}
/// Upper bound on queued notifications. See [`enqueue_notification`] for why a bound is required
/// rather than merely prudent.
const MAX_PENDING_NOTIFICATIONS: usize = 64;
/// Notifications raised by a call that has no [`ProgressSink`].
///
/// Both transports install a sink for each call (see `with_progress_sink` in `core_1.rs`), and
/// their updates never reach this queue: HTTP gives each request its own, and stdio shares one for
/// the session. What is left is code that calls the dispatcher with no transport at all, such as
/// the evaluation harness and tests.
///
/// It is bounded and drops the oldest, because such a caller may never drain it. It is
/// process-global, so tests that enqueue or drain it serialize on a lock.
static PENDING_NOTIFICATIONS: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());
/// How often a `kg_index` run may report. The engine's callback fires per file —
/// thousands of times on a real repository — and the client renders each one, so
/// flooding it would cost more than the indexing saved.
const KG_INDEX_PROGRESS_INTERVAL: std::time::Duration = std::time::Duration::from_millis(400);
/// A live progress sink: the client's token plus the throttle state.
struct KgIndexSink {
    token: Value,
    last: Instant,
    /// The request this report belongs to. Captured when the sink is armed, so
    /// a callback that fires on another thread still reaches the right stream.
    sink: Option<ProgressSink>,
}
impl KgIndexSink {
    fn new(token: Value) -> Self {
        let sink = current_progress_sink();
        // Backdated so the first snapshot is emitted immediately: the point of
        // the feature is the first honest sign of life, and holding it back for
        // an interval makes the start look identical to the silence it replaces.
        let last = Instant::now()
            .checked_sub(KG_INDEX_PROGRESS_INTERVAL)
            .unwrap_or_else(Instant::now);
        Self { token, last, sink }
    }

    fn report(&mut self, progress: &IndexProgress) {
        let fraction = match progress.phase {
            // No ratio exists until discovery has finished: `files_total` is
            // still growing and `files_processed` is legitimately zero. Sending
            // 0.0 here is honest — it is the phase start, not a percentage.
            IndexPhase::Discovering => 0.0,
            // Embedding has its own denominator. Every file is read by the time
            // it starts, so the file ratio is pinned at 1.0 for the whole phase
            // — a host would render that as "finished" while the actual work,
            // which on a large repository is the longest part of the run, is
            // still going.
            IndexPhase::Embedding => {
                if progress.symbols_to_embed == 0 {
                    1.0
                } else {
                    (progress.symbols_embedded as f64 / progress.symbols_to_embed as f64)
                        .clamp(0.0, 1.0)
                }
            }
            _ if progress.files_total == 0 => 0.0,
            _ => (progress.files_processed as f64 / progress.files_total as f64).clamp(0.0, 1.0),
        };
        let finished = matches!(progress.phase, IndexPhase::Complete) || fraction >= 1.0;
        if !finished && self.last.elapsed() < KG_INDEX_PROGRESS_INTERVAL {
            return;
        }
        self.last = Instant::now();
        send_progress(self.sink.as_ref(), progress_notification(
            &self.token,
            fraction,
            &kg_index_progress_message(progress, fraction),
        ));
    }
}
struct KgIndexSinkGuard;
impl Drop for KgIndexSinkGuard {
    fn drop(&mut self) {
        KG_INDEX_SINK.with(|slot| *slot.borrow_mut() = None);
    }
}
/// How often a `mem_ingest` run may report. The ingest callback fires once per
/// file the walk sees; a client renders each update, so the interval is the
/// same order as the indexer's.
const MEM_INGEST_PROGRESS_INTERVAL: std::time::Duration = std::time::Duration::from_millis(400);
struct MemIngestSink {
    token: Value,
    last: Instant,
    /// The request this report belongs to; see [`KgIndexSink::sink`].
    sink: Option<ProgressSink>,
}
impl MemIngestSink {
    fn new(token: Value) -> Self {
        let sink = current_progress_sink();
        let last = Instant::now()
            .checked_sub(MEM_INGEST_PROGRESS_INTERVAL)
            .unwrap_or_else(Instant::now);
        Self { token, last, sink }
    }

    /// `seen` is a **count**, not a fraction: the walk discovers files as it
    /// goes, so there is no honest denominator until it ends. `total` is
    /// therefore omitted on the running updates and supplied once, at the end,
    /// where the report knows it.
    fn report(&mut self, seen: u64, rel: &str, force: bool) {
        if !force && self.last.elapsed() < MEM_INGEST_PROGRESS_INTERVAL {
            return;
        }
        self.last = Instant::now();
        send_progress(self.sink.as_ref(), json!({
            "jsonrpc": "2.0",
            "method": "notifications/progress",
            "params": {
                "progressToken": &self.token,
                "progress": seen as f64,
                "message": format!("ingesting · {seen} files · {rel}"),
            },
        }));
    }

    fn finish(&mut self, report: &memnoth_ingest::IngestReport) {
        send_progress(self.sink.as_ref(), json!({
            "jsonrpc": "2.0",
            "method": "notifications/progress",
            "params": {
                "progressToken": &self.token,
                "progress": report.files_seen as f64,
                "total": report.files_seen as f64,
                "message": format!(
                    "ingested {} of {} files ({} unchanged) · {} entities · {} observations",
                    report.files_ingested,
                    report.files_seen,
                    report.files_unchanged,
                    report.entities_created,
                    report.observations_created,
                ),
            },
        }));
    }
}
struct MemIngestSinkGuard;
impl Drop for MemIngestSinkGuard {
    fn drop(&mut self) {
        MEM_INGEST_SINK.with(|slot| *slot.borrow_mut() = None);
    }
}
/// window a host actually reads: big enough that a chunk stands on its own,
/// small enough that a hit is not mostly padding.
const TEXT_CHUNK_CHARS: usize = 1200;
/// Overlap between consecutive chunks, so a sentence on a boundary still lives
/// wholly inside one of them.
const TEXT_CHUNK_OVERLAP: usize = 200;
/// Most chunks stored per file. A bound, not a quality setting: one enormous
/// file must not be able to fill the vault, and the count is reported.
const MAX_CHUNKS_PER_FILE: usize = 400;
/// Mirrors `memnoth-ingest`'s ceiling so both halves agree on what a document is.
const MAX_TEXT_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Extensions whose *text* is worth storing. Prose first — that is the half the
/// ingest crate drops completely — then source and config, because "recall what
/// this file says" is the same request whatever the file is called.
const TEXT_EXTENSIONS: &[&str] = &[
    "md", "markdown", "mdx", "txt", "rst", "org", "adoc", "text", "log", "csv", "tsv", "rs", "py",
    "ts", "tsx", "js", "jsx", "mjs", "go", "java", "rb", "kt", "cs", "c", "h", "cpp", "hpp",
    "swift", "toml", "yaml", "yml", "ini", "cfg", "json", "jsonl", "sql", "sh", "bash", "ps1",
    "psm1", "html", "css", "scss", "vue", "svelte", "ex", "exs", "erl", "hs", "lua", "php", "pl",
    "r", "scala", "clj",
];
/// Kept in step with `memnoth-ingest::SKIP_DIRS`.
const TEXT_SKIP_DIRS: &[&str] = &["target", ".git", "node_modules", ".playwright-mcp", "dist"];
/// The MCP surface carried through [`ToolContext::extra`] on every
/// [`Registry::execute`] call.
///
/// [`rusqlite::Connection`] is `Send` but not `Sync`, so neither [`MemoryEngine`]
/// nor [`Coord`] can be held behind `Arc<dyn Any + Send + Sync>` directly. Raw
/// pointers are `Send + Sync` regardless of their referent, and the surface is
/// only ever dereferenced synchronously within a single [`execute`] call, so
/// borrowing the caller's engine/coord for the duration of the call is sound.
#[derive(Debug)]
struct McpSurface {
    engine: *const MemoryEngine,
    coord: *const Coord,
    /// The vault file this server serves, when it has one. Needed by the
    /// receipt verifier to find `.memnoth/receipts/<commit>.json`; it never
    /// widens what a tool may read beyond the workspace it was launched for.
    workspace: Option<PathBuf>,
    /// The profile this dispatch runs under, for answers that report their
    /// own exposure (`memnoth_status` names the active profile and how many
    /// tools it advertises).
    profile: Profile,
}
impl McpSurface {
    fn new(
        engine: &MemoryEngine,
        coord: &Coord,
        workspace: Option<&Path>,
        profile: Profile,
    ) -> Self {
        Self {
            engine: engine as *const MemoryEngine,
            coord: coord as *const Coord,
            workspace: workspace.map(Path::to_path_buf),
            profile,
        }
    }

    fn engine(&self) -> &MemoryEngine {
        unsafe { &*self.engine }
    }

    fn coord(&self) -> &Coord {
        unsafe { &*self.coord }
    }

    fn workspace(&self) -> Option<&Path> {
        self.workspace.as_deref()
    }

    fn profile(&self) -> Profile {
        self.profile
    }
}
/// Raw pointers are `Send` but not `Sync`; the surface is only ever
/// dereferenced synchronously inside a single [`Registry::execute`] call, so
/// `Sync` is safe here.
unsafe impl Sync for McpSurface {}

unsafe impl Send for McpSurface {}
///
/// The two enums carry the same six names; the conversion is explicit so a new
/// profile cannot silently vanish between surfaces.
fn mcp_profile_to_capability(profile: Profile) -> CapProfile {
    match profile {
        Profile::Micro => CapProfile::Micro,
        Profile::Memory => CapProfile::Memory,
        Profile::Code => CapProfile::Code,
        Profile::Coord => CapProfile::Coord,
        Profile::Full => CapProfile::Full,
        Profile::Agent => CapProfile::Agent,
    }
}
/// Build the [`Registry`] that backs [`tools/call`] for the full tool set.
///
/// Every [`Tool`] impl is a thin shim: argument parsing and the actual work
/// live in this crate's existing bodies, which the shim invokes through
/// [`McpSurface`]. The static definition (schema, approval, cost, cache class)
/// is declared once per tool here so [`Registry::execute`] can apply the
/// profile gate and mint a receipt without the MCP crate maintaining a second
/// table.
/// The one registry every MCP tool call goes through.
///
/// Module-level rather than a function-local static so the transport can ask
/// the same table what a tool requires. A second registry would be a second
/// answer to "what scope gates this tool".
static MCP_REGISTRY: LazyLock<Registry> = LazyLock::new(mcp_registry);
/// Environment switch for a memory reader that must not mutate the vault.
///
/// This is intentionally a process switch rather than a per-call argument:
/// the host chooses whether to launch a reader or a writer, and a model cannot
/// widen its own surface by passing a parameter.
pub const READ_ONLY_ENV: &str = "MEMNOTH_MCP_READ_ONLY";
/// Tools a read-only server may still run, because they write only a derived
/// cache and never a user belief: `kg_index` builds `.memnoth/graph.db`
/// (via the CLI) or the legacy `.memnoth/kg.db`, both rebuildable from source
/// alone. Every vault/memory mutation stays refused.
const READ_ONLY_EXEMPT_TOOLS: &[&str] = &["kg_index"];
/// One MCP tool: a static definition plus the body that runs it.
///
/// The body runs synchronously on the caller's thread and borrows the engine
/// and coord through [`McpSurface`] for the duration of the call only.
struct McpTool {
    def: &'static ToolDef,
    call: fn(&Value, &McpSurface) -> Result<Value>,
}
// `McpTool` is `Send + Sync` automatically: its fields are `&'static ToolDef`
// and a `fn` pointer, both of which are `Send + Sync`.

impl Tool for McpTool {
    fn definition(&self) -> &'static ToolDef {
        self.def
    }

    fn call(&self, args: &Value, context: &ToolContext) -> Result<Value> {
        let surface = context
            .extra::<McpSurface>()
            .ok_or_else(|| anyhow::anyhow!("MCP surface not bound to tool context"))?;
        (self.call)(args, surface)
    }
}
/// The parse ledger for one workspace: the **single** answer to "how out of date
/// is the code graph, and does that permit caching?".
///
/// Every consumer comes through here — the `mem://index/status` resource,
pub(crate) struct Freshness {
    /// What the ledger implies for a host's caching (see [`cache_ttl`]).
    kind: CacheKind,
    /// The ledger itself: generation, stale file count, coverage.
    pub(crate) report: StalenessReport,
}
impl Freshness {
    /// The notice an agent sees attached to a result it is already reading.
    /// `None` when nothing is outstanding — absence is the signal, so a fresh
    /// index adds no field at all.
    fn notice(&self) -> Option<String> {
        if self.report.stale_files == 0 {
            return None;
        }
        Some(format!(
            "⚠️ {} file(s) were edited since the last index sync and are pending \
             re-index. Read those files directly for accurate content; everything \
             else is fresh. Run kg_index (incremental) to refresh them.\n",
            self.report.stale_files
        ))
    }
}
/// Query relaxation: turn a natural-language ask into something the vault's
/// FTS can actually answer.
///
/// The vault's entity index holds names and summaries, and its query builder
/// quotes every whitespace token into a single implicit-AND expression. So
/// "what happens with the deploy pipeline cache that we discussed" requires
/// `what`, `happens`, `with`, `the` and `discussed` to all appear in a *name* —
/// and returns nothing, while the answer sits in a fact two rows away. Measured
/// before this existed: R@1 = R@5 = R@10 = 0.0% on a corpus that contained every
/// answer (see `eval.rs`). A retriever that only works when the caller already
/// speaks FTS is not a memory.
///
/// So: drop stopwords and short tokens, then fuse **per-token** searches with
/// RRF instead of AND-ing them into one query. That is OR-ish behaviour built
/// out of the public API, and it is the difference between "found nothing" and
/// "ranked the right memory". Fact hits are aggregated up to the entities that
/// own them, so a query phrased like prose still lands on a memory.
///
/// Bounded on purpose: at most `RELAX_MAX_TOKENS` single-token searches, each
/// capped, and the fusion reuses the same RRF constant the engine uses so the
/// two orderings are comparable.
const RELAX_MAX_TOKENS: usize = 8;
