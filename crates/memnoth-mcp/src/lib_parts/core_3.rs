/// The `kg_semdiff` body until its bridge lands.
///
/// Typed the way `kg_services`/`kg_risk` answer in `kg_tools`: a structured
/// `supported: false` naming the reason and the nearest real answer, not an
/// error envelope a host has to parse as prose. The reason is precise about
/// what is missing — not a missing import that a one-line dependency would
/// fix, but two things: a dependency path from this standalone server crate
/// to the CLI crate that owns `semantic_diff_graphs`, and a snapshot source
/// for the two labelled revisions (the CLI builds them by indexing scratch
/// worktrees; this server holds only the one live graph `cli_graph` reads).
/// Copying the diff core into this crate to avoid that bridge is exactly
/// the drift `cli_graph`'s module doc argues against, so the receipt waits
/// for the bridge rather than arriving as a second implementation.
fn kg_semdiff_call(args: &Value) -> Result<Value> {
    let base = arg_str(args, "base")?;
    let head = arg_str(args, "head")?;
    Ok(json!({
        "tool": "kg_semdiff",
        "supported": false,
        "base_label": base,
        "head_label": head,
        "reason": "snapshot labels are not available in server context: this server holds no pair of indexed snapshots to diff, and the structural-diff core lives in the CLI crate, which this crate cannot link. Bridge needed (next slice): a shared snapshot reader over two labelled graphs, or delegation to `memnoth kg semdiff`.",
        "instead": "memnoth kg semdiff <base> <head>",
    }))
}
fn tools_call(
    engine: &MemoryEngine,
    coord: &Coord,
    profile: Profile,
    params: &Value,
    principal: Option<&str>,
    vault: Option<&Path>,
    legacy: Option<&dyn mrtr::LegacyElicit>,
) -> Result<Value> {
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("missing tool name"))?;
    // `memnoth mcp tools --counts`: per-profile tool counts and bytes, derived
    // from `memnoth_capability::surface_report` so every surface agrees. This
    // pseudo-tool is not in `TOOL_PROFILES` and bypasses the profile gate below.
    if name == "counts" {
        let rows: Vec<Value> = memnoth_capability::profile::surface_report()
            .into_iter()
            .map(|row| {
                let profile = crate::Profile::parse(Some(row.profile));
                let definitions = crate::web::advertised_tools(profile);
                json!({
                    "profile": row.profile,
                    "tools": row.tool_count,
                    "bytes": serde_json::to_string(&definitions)
                        .map(|s| s.len())
                        .unwrap_or(0),
                })
            })
            .collect();
        return Ok(Value::Array(rows));
    }

    // M3 compat aliases: a host configured for a rival memory server keeps
    // calling `retain`/`recall`/`create_entities`/`search_nodes`. In the full
    // profile those resolve to the native tool *before* the gate below, so a
    // migration needs no config rewrite. Narrow profiles are deliberately not
    // aliased, so their `tools/list` never carries rival vocabulary.
    let is_full_profile = crate::profile_name(profile).eq_ignore_ascii_case("full");
    let name = if is_full_profile {
        compat::resolve(name).unwrap_or(name)
    } else {
        name
    };
    // Unified-context backward-compatible aliases: the stale audit is named
    // `context_stale` canonically, but callers may reach it by the older
    // vault/kg spelling in every profile that exposes the canonical name.
    let name = match name {
        "vault_stale" | "kg_stale" => "context_stale",
        "context_recall" => "context_search",
        other => other,
    };
    // Web research is network egress, not a local read. Opt-in is checked
    // before the profile gate so a direct call cannot browse just because it
    // guessed a name that `tools/list` is hiding. The memory profile is also
    // refused below by `profile.allows`.
    if crate::web::is_web_tool(name) && !crate::web::enabled() {
        anyhow::bail!(
            "web tools are disabled: set MEMNOTH_WEB_RESEARCH=1 to allow web research egress"
        );
    }
    let mut args = params.get("arguments").cloned().unwrap_or(json!({}));
    // `kg_more` carries the KG tools that are not advertised; it hands the
    // call back to this function so the inner tool passes the same gate.
    if name == "kg_more" {
        return kg_more::call(engine, coord, profile, &args, principal, vault, legacy);
    }
    if name.starts_with("kg_") {
        args = crate::kg_tools::bind_trusted_workspace(&args, vault)?;
    }
    if !profile.allows(name) {
        anyhow::bail!(
            "tool '{name}' is not available in the '{}' tool profile; restart with \
              MEMNOTH_MCP_PROFILE=full to enable every memory/coordination/kg tool",
            crate::profile_name(profile)
        );
    }
    // Read-only is a launch mode, not a hint. Enforce it before the policy and
    // approval paths so no write can be reached by a host that ignores the
    // tool annotations.
    if let Some(refusal) = read_only_refusal(name, read_only()) {
        anyhow::bail!(refusal);
    }

    // Policy gate: blocking and fail-closed for mutating tools, deliberately
    // separate from the fail-open observability hooks below. A refusal is
    // synchronous, before any approval flow, and names the file and the exact
    // entry that produced it — the smallest request that can widen the rule.
    let policy_path = policy::path_from_env_or_vault(vault);
    let policy = policy::load(policy_path.as_deref());
    let mutating = required_scope(name).is_some();
    if let policy::Decision::Deny { rule } = policy.decide(name, mutating) {
        anyhow::bail!(
            "tool `{name}` is denied by {rule}. The smallest change that would allow it is \
             removing that rule; the agent cannot change the policy itself."
        );
    }

    // Plugin hook point (fail-open, detached): lets plugin authors observe or
    // audit tool calls without touching the daemon hook engine.
    dispatch_plugin_hook(HookEvent::ToolPre, name);
    // Fires on the way out of this function by `Drop`, so an error, an approval
    // request and a task handle all reach it.
    let _post_tool_hook = crate::plugin_hooks::PostToolHook { name };

    // dispatch so no code path can reach a bulk write without passing it, and
    // the only way past is the explicit env switch, a host that cannot be
    // asked, or a retry carrying a verified single-use approval.
    match mrtr::decision_with_legacy(name, &args, params, principal, legacy) {
        mrtr::Decision::Proceed => {}
        mrtr::Decision::Ask(result) => return Ok(result),
        mrtr::Decision::Deny(reason) => anyhow::bail!(reason),
    }

    // Long-running tools answer with a task handle instead of blocking past the
    // host's tool-call timeout — but only for a client that declared the Tasks
    // extension in its per-request capabilities. Everyone else (every legacy
    // client, and any modern host that has not opted in) gets the synchronous
    // answer it has always had, which is why enabling this cannot break a
    // caller that never asked for it.
    let progress = progress_token(params);
    if tasks::enabled()
        && TASK_ELIGIBLE_TOOLS.contains(&name)
        && tasks::client_declared(params)
        && let Some(handle) = spawn_task(name, &args, vault, progress.as_ref())
    {
        return Ok(handle);
    }
    // Every path below runs the tool inline on this thread, so `kg_index` and
    // `mem_ingest` can report real progress from here. The guards cover the
    // whole dispatch, so no early return inside them can leave a sink armed
    // for the next call.
    let _progress_guard = arm_kg_index_progress(name, progress.as_ref());
    let _ingest_progress_guard = arm_mem_ingest_progress(name, progress.as_ref());

    run_via_registry(&MCP_REGISTRY, name, &args, engine, coord, vault, profile)
}
/// Quote a string as a JSON literal for a ready-to-run `next_step` call.
/// Rust's `{:?}` escapes non-ASCII as `\u{...}`, which JSON rejects.
pub(crate) fn json_quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}
pub(crate) fn arg_str(args: &Value, key: &str) -> Result<String> {
    match args.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(other) => anyhow::bail!("argument `{key}` must be a string, got: {other}"),
        None => anyhow::bail!("missing string argument: {key}"),
    }
}
pub(crate) fn arg_usize(args: &Value, key: &str, default: usize) -> usize {
    args.get(key)
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(default)
}
pub(crate) fn arg_opt_i64(args: &Value, key: &str, default: i64) -> i64 {
    args.get(key).and_then(|v| v.as_i64()).unwrap_or(default)
}
/// Read the ledger off a store the caller **already has open**, so answering
/// "is this stale?" never costs a second connection to the same database.
pub(crate) fn freshness_of(store: &Store, root: &Path, max_checks: usize) -> Option<Freshness> {
    let report = memnoth_codegraph::staleness_report(store, root, max_checks).ok()?;
    Some(Freshness {
        kind: CacheKind::WorkspaceIndex {
            stale_files: report.stale_files,
            watcher_pending: report.watcher_pending,
        },
        report,
    })
}
/// The same answer for a caller with no store open (the resource paths).
/// `None` when there is no code graph to read — never a fabricated "fresh".
fn workspace_freshness(root: &Path, max_checks: usize) -> Option<Freshness> {
    let db = root.join(".memnoth/kg.db");
    if !db.exists() {
        return None;
    }
    freshness_of(&open_store(&db).ok()?, root, max_checks)
}
fn content_tokens(query: &str) -> Vec<String> {
    let mut out = text_terms(query);
    // Order by *discriminating power*, not length. An identifier like `007` or
    // `v2` is short and almost always the token that pins the answer, so
    // ranking by length alone dropped exactly the token that mattered (which is
    // what the first evidence run measured). Tokens carrying a digit lead, then
    // longer tokens — a cheap proxy for rarity that needs no index statistics.
    out.sort_by(|a, b| {
        let a_digit = a.chars().any(|c| c.is_ascii_digit());
        let b_digit = b.chars().any(|c| c.is_ascii_digit());
        b_digit
            .cmp(&a_digit)
            .then(b.len().cmp(&a.len()))
            .then(a.cmp(b))
    });
    // A total order, so duplicates are adjacent and the cap can never split a pair.
    out.dedup();
    out.truncate(RELAX_MAX_TOKENS);
    out
}
/// `PER_TOKEN_DEPTH` for this process, overridable by `MEMNOTH_MCP_TOKEN_DEPTH`.
///
/// W1.4 asks for a recall-versus-latency curve rather than a defended constant,
/// and a sweep is only honest if every point is produced by the *shipping* code
/// path. An environment knob is how the arena produces those points without a
/// second retriever living beside the one we ship — and it is undocumented in the
/// tool schema for the same reason `fusion` is: a knob no host sets must not cost
/// context bytes.
fn per_token_depth() -> usize {
    std::env::var("MEMNOTH_MCP_TOKEN_DEPTH")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(PER_TOKEN_DEPTH)
}
/// The dense arm's share of the fused rank contribution.
///
/// `DenseHybrid` keeps **1.0** — the arm that was measured, measured with that
/// value, and changing it in place would make its recorded number unattributable.
/// `DenseWeighted` defaults to **0.5**, so the dense arm only outranks a lexical hit
/// when it is more than twice as confident. `MEMNOTH_DENSE_WEIGHT` overrides either,
/// which is how the weight itself becomes a measurable knob instead of a belief.
fn dense_weight(fusion: Fusion) -> f64 {
    let default = match fusion {
        Fusion::DenseWeighted => 0.5,
        _ => 1.0,
    };
    std::env::var("MEMNOTH_DENSE_WEIGHT")
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|w| *w >= 0.0)
        .unwrap_or(default)
}
/// Terms the top hits agree on and the query does not already contain.
///
/// Ranked by **how many seed documents hold the term** first and rarity second, in
/// that order on purpose: a term in five of the eight top hits is evidence about the
/// topic, while a term in one hit may be that hit's own noise, and rarity alone would
/// prefer exactly those singleton oddities.
fn expansion_terms(
    engine: &MemoryEngine,
    query: &str,
    base: &[(Entity, f64)],
    now: i64,
) -> Result<Vec<String>> {
    let query_terms: HashSet<String> = text_terms(query).into_iter().collect();
    let mut agreement: HashMap<String, usize> = HashMap::new();
    for (entity, _) in base.iter().take(PRF_SEED_DOCS) {
        let mut text = entity.name.clone();
        if let Some(summary) = entity.summary.as_deref() {
            text.push(' ');
            text.push_str(summary);
        }
        for observation in engine
            .observations_for(entity.id, now)?
            .into_iter()
            .take(PRF_FACTS_PER_SEED)
        {
            text.push(' ');
            text.push_str(&observation.content);
        }
        for term in text_terms(&text) {
            if !query_terms.contains(&term) {
                *agreement.entry(term).or_insert(0) += 1;
            }
        }
    }
    let totals = corpus_totals(engine);
    let mut ranked: Vec<(String, f64, usize)> = agreement
        .into_iter()
        .map(|(term, count)| {
            let (df, _) = token_df(engine, &term);
            (term, idf_from_df(df, totals), count)
        })
        // Agreement, then rarity, then the term itself: a total order, so two runs on
        // one corpus cannot pick different expansions.
        .collect();
    ranked.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then(b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.0.cmp(&b.0))
    });
    Ok(ranked
        .into_iter()
        .take(PRF_MAX_TERMS)
        .map(|(term, _, _)| term)
        .collect())
}
/// Slots [`Fusion::GraphReserve`] holds for the 1-hop traversal **inside** the cut.
///
/// Default 5, because the metric that arm is judged on is `any@5`: reserving five of a ten-slot
/// cut is the largest change that can move a question's outcome without rewriting the whole
/// ordering. `MEMNOTH_GRAPH_RESERVE=0` makes the arm identical to `bm25` again, which is the null
/// the comparison needs — an arm with no null cannot show that its ingredient did anything.
fn graph_reserve() -> usize {
    std::env::var("MEMNOTH_GRAPH_RESERVE")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(5)
}
/// Whether a question asks about the user's **preferences/opinions** rather than a fact.
///
/// Deliberately phrase-based instead of matching a bare `like`: "what was the trip
/// like" is not a preference question, and boosting preference chatter into its answer
/// would trade one class's ranking for another's. Every phrase here is one a
/// preference question actually uses (the LME-S class's own wording plus the
/// equivalents rivals publish), and the negative cases live in the tests.
fn preference_intent(query: &str) -> bool {
    const PHRASES: &[&str] = &[
        "prefer",
        "favourite",
        "favorite",
        "rather",
        "recommend",
        "opinion",
        "should i",
        "would i",
        "do i like",
        "like best",
        "my kind of",
        "interested in",
        "tend to",
    ];
    let q = query.to_ascii_lowercase();
    PHRASES.iter().any(|p| q.contains(p))
}
/// Score multiplier for marker-bearing documents on a preference question.
///
/// Default 1.25 — enough to swap an adjacent pair, far too little to jump a document
/// past a hit that leads by a wide margin. Clamped to [1.0, 4.0] so a typo in the
/// environment cannot turn a ranking experiment into a rank-shuffling one.
fn preference_boost() -> f64 {
    std::env::var("MEMNOTH_PREFERENCE_BOOST")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|b| (1.0..=4.0).contains(b))
        .unwrap_or(1.25)
}
/// Depth of each marker search. Bounded because the union only has to name candidate
/// entities near the top; a marker that matches a thousand passages is not evidence that
/// the *document* states a preference.
fn preference_mark_depth() -> usize {
    std::env::var("MEMNOTH_PREFERENCE_DEPTH")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|d| *d > 0)
        .unwrap_or(50)
}
/// Entity ids whose observations carry a preference marker, as the union over the
/// marker lexicon.
///
/// One FTS pass per marker, paid **only** for a preference-intent question — the boost
/// exists for one class, so the class pays and every other search is untouched. The
/// union (rather than an AND over markers) is the right shape because any single
/// preference statement marks its document: a passage saying "I'd rather" need not also
/// say "favourite".
fn preference_marked_entities(engine: &MemoryEngine, now: i64) -> Result<HashSet<i64>> {
    let mut out: HashSet<i64> = HashSet::new();
    for marker in PREFERENCE_MARKERS {
        for (obs, _) in engine.search_observations(marker, preference_mark_depth(), now)? {
            out.insert(obs.entity_id);
        }
    }
    Ok(out)
}
/// Score multiplier per causal kind, applied to the **seed's own score**.
///
/// Ordered rather than equal because the three kinds answer different questions and the agentic
/// benchmarks grade them differently: `causes` names what produced the outcome that was asked
/// about, `enables` names a precondition (a cause one step removed), and `prevents` names something
/// pointing *away* from the outcome. Equal weights would leave the arm unable to say which kind
/// carried a question it won — and if one weight carried every win, the arm would be measuring
/// "edges exist" rather than "causality helps".
fn causal_kind_weight(kind: crate::gauntlet::CausalKind) -> f64 {
    match kind {
        crate::gauntlet::CausalKind::Causes => 1.0,
        crate::gauntlet::CausalKind::Enables => 0.8,
        crate::gauntlet::CausalKind::Prevents => 0.6,
    }
}
/// [`causal_kind_weight`] for the no-tie arm: identical proportions, every value strictly below
/// 1.0. A neighbour reached from the top hit therefore scores *less* than that hit — it still
/// surfaces where its seed was strong (which is the arm's whole mechanism) but can no longer be
/// interchangeable with the seed, or displace a different direct hit that happens to score the
/// same as the seed. `Prevents` is scaled too, not exempted: a `prevents` edge pointing away from
/// the outcome is the kind most likely to displace a correct hit, so exempting it would leave the
/// arm's most suspicious edges at full strength.
fn causal_kind_weight_soft(kind: crate::gauntlet::CausalKind) -> f64 {
    causal_kind_weight(kind) * CAUSAL_SOFT_CAP
}
/// Causal neighbours of the ranked seeds, each carrying its **inherited** score.
///
/// Returns `(target_id, score, kind_name)`. The kind is returned rather than folded away because a
/// `causes` edge that wins a question and a `prevents` edge that wins one are different findings
/// about the same arm, and a single number could not tell them apart.
///
/// Reads `outgoing_relations` per seed rather than `expand_frontier` over all of them for one
/// reason: `expand_frontier` returns a flat list, so the seed an edge came from would be lost, and
/// the inherited score is exactly what makes this arm score rather than tail. A causal neighbour of
/// the top hit must outrank one reached from the tenth, or an edge is worth no more than its seed.
fn causal_frontier(
    engine: &MemoryEngine,
    seeds: &[(i64, f64)],
    now: i64,
    soft: bool,
) -> Result<Vec<(i64, f64, &'static str)>> {
    let mut out: Vec<(i64, f64, &'static str)> = Vec::new();
    let mut seen: HashSet<i64> = seeds.iter().map(|(id, _)| *id).collect();
    for (seed_id, seed_score) in seeds {
        for rel in engine.outgoing_relations(*seed_id, now)? {
            // One filter for the whole vocabulary, called rather than re-listed. A traversal that
            // spelled the three kinds out again is how an alias accepted at write time becomes
            // invisible at read time: an edge that exists, is counted, and cannot be followed.
            if !crate::gauntlet::is_causal_relation_kind(&rel.kind) {
                continue;
            }
            let Some(kind) = crate::gauntlet::CausalKind::from_relation_kind(&rel.kind) else {
                // Unreachable while the predicate above and this parse share one alias table. Kept
                // as a `continue` rather than an `unwrap` so a future alias added to only one of
                // them degrades to "this edge is skipped" instead of panicking mid-retrieval.
                continue;
            };
            if rel.target_id == 0 || !seen.insert(rel.target_id) {
                continue;
            }
            let weight = if soft {
                causal_kind_weight_soft(kind)
            } else {
                causal_kind_weight(kind)
            };
            out.push((rel.target_id, weight * seed_score, kind.name()));
        }
    }
    Ok(out)
}
/// Resolve the fusion for one call: caller argument, then environment, then the
/// built-in default. An unparseable value falls through rather than erroring — a
/// typo must not turn a search into a failure.
pub(crate) fn active_fusion(requested: Option<&str>) -> Fusion {
    requested
        .and_then(Fusion::parse)
        .or_else(|| {
            std::env::var("MEMNOTH_MCP_FUSION")
                .ok()
                .and_then(|v| Fusion::parse(&v))
        })
        .unwrap_or(DEFAULT_FUSION)
}
/// Approximate number of rows in each index — the `N` of `idf` and the denominator
/// of the common-token rule.
///
/// **`MAX(rowid)`, not `COUNT(*)`**, and the difference is the difference between a
/// vault that scales and one that does not. `COUNT(*)` over an FTS5 table walks the
/// whole content table, so it costs O(corpus) *per search* — the scale curve showed
/// a perfectly selective query at 84 ms p50 on 50K entities with almost all of that
/// time in the two counts, because every search paid a full scan of the corpus
/// before it read a single post. `MAX(rowid)` is a rightmost-descent on the primary
/// key: O(log n), and it is the *better* denominator anyway, because a closed
/// revision still sits in the FTS index, so the highest assigned rowid is exactly
/// the population that `df` is counted against.
///
/// Nothing in this vault is ever deleted (revisions are closed, merges revoke), so
/// the estimate does not drift downward as memory ages — the failure mode that would
/// eventually misclassify a rare token as common. It is documented as an estimate
/// because it is one: a vault that does delete rows would need the exact count back.
fn corpus_totals(engine: &MemoryEngine) -> (i64, i64) {
    let conn = engine.connection();
    let entities = conn
        .query_row(
            "SELECT COALESCE(MAX(rowid), 0) FROM entities_fts",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let observations = conn
        .query_row(
            "SELECT COALESCE(MAX(rowid), 0) FROM observations_fts",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    (entities, observations)
}
/// Document frequency of one token over both FTS indexes, plus whether the
/// probe hit [`DF_PROBE_LIMIT`] and the true count is unknown ("common").
fn token_df(engine: &MemoryEngine, token: &str) -> (f64, bool) {
    let expr = MemoryEngine::sanitize_fts_query(token);
    if expr.is_empty() {
        return (0.0, false);
    }
    let conn = engine.connection();
    // COUNT over a LIMITed subquery lets SQLite stop scanning at the bound.
    let bounded = |fts: &str| -> std::result::Result<(i64, bool), rusqlite::Error> {
        conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM (SELECT 1 FROM {fts} WHERE {fts} MATCH ?1 LIMIT {DF_PROBE_LIMIT})"
            ),
            params![expr],
            |row| {
                let n: i64 = row.get(0)?;
                Ok((n, n >= DF_PROBE_LIMIT))
            },
        )
    };
    let entity_df = bounded("entities_fts").unwrap_or((0, false));
    let observation_df = bounded("observations_fts").unwrap_or((0, false));
    (
        (entity_df.0 + observation_df.0) as f64,
        entity_df.1 || observation_df.1,
    )
}
fn idf_from_df(df: f64, totals: (i64, i64)) -> f64 {
    let total = (totals.0 + totals.1) as f64;
    (1.0 + ((total + 1.0) / (df + 1.0)).ln()).min(MAX_IDF_WEIGHT)
}
/// Recency multiplier for the temporal variant: 1.5 for a belief added now,
/// tending to 1.0 as it ages, 30-day half-life. Bounded at both ends on purpose —
/// this is a tie-breaker between comparably relevant memories, not a licence for a
/// fresh wrong answer to outrank an old right one.
fn recency_multiplier(valid_from: i64, now: i64) -> f64 {
    const HALF_LIFE_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;
    let age = (now - valid_from).max(0) as f64;
    1.0 + 0.5 * 0.5f64.powf(age / HALF_LIFE_MS)
}
/// Record one hit on one token.
///
/// `raw` counts *every* matching chunk while `best` keeps only the best one, and
/// that difference is the length-bias fix: a long document that mentions a token
/// in ten chunks contributes **once** to the score, and the inflated chunk count
/// is visible only to the normalization that is supposed to know about length.
fn note(
    order: &mut Vec<i64>,
    best: &mut HashMap<i64, (f64, usize)>,
    raw: &mut HashMap<i64, usize>,
    id: i64,
    rank: usize,
    score: f64,
    by_score: bool,
) {
    *raw.entry(id).or_insert(0) += 1;
    let better = match best.get(&id) {
        Some((best_score, best_rank)) => {
            if by_score {
                score > *best_score
            } else {
                rank < *best_rank
            }
        }
        None => true,
    };
    if better {
        best.insert(id, (score, rank));
    }
    if !order.contains(&id) {
        order.push(id);
    }
}
fn union_primary_share() -> f64 {
    std::env::var("MEMNOTH_UNION_PRIMARY_SHARE")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| *v > 0.0 && *v <= 1.0)
        .unwrap_or(UNION_PRIMARY_SHARE_DEFAULT)
}
/// Attach the evidence itself to each ranked hit.
///
/// A hit that names a document but does not carry it is a *pointer*, not a memory:
/// the third-party retrieval harness scores a `content_hit` (does the returned
/// text contain the expected answer) and this server scored **0.000** on it while
/// a filesystem `grep` scored 0.297 — because every result was a path and a score.
/// A host given only names has to spend a second round trip per hit to learn
/// anything, which is exactly the context plumbing this server exists to remove.
///
/// `text_chars: 0` restores the name-and-score payload for callers that only want
/// candidates, and keeps the smaller context cost measurable either way.
fn attach_evidence(
    engine: &MemoryEngine,
    query_tokens: &[String],
    mut results: Vec<Value>,
    text_chars: usize,
    now: i64,
) -> Result<Vec<Value>> {
    if text_chars == 0 {
        return Ok(results);
    }
    for row in results.iter_mut() {
        let Some(id) = row.get("id").and_then(Value::as_i64) else {
            continue;
        };
        if let Some(text) = evidence_for(engine, id, query_tokens, now, text_chars)? {
            row["text"] = json!(text);
        }
    }
    Ok(results)
}
/// S1 fixed-cost output packing: keep the ranked results, cap the context.
///
/// This is the call site the S1 contract was written for. `attach_evidence`
/// fills each row to the *character* budget the host asked for, and a 20-row
/// answer at the default snippet size is unbounded in *tokens* — one row per
/// session, each session a different size. `pack_top_down` walks the ranked
/// rows once, keeps what fits in [`recall_budget::TOP200_PACK_TOKEN_BUDGET`],
/// skips an oversize row rather than truncating the answer, and is never empty:
/// if nothing fits, the head is kept alone and `over_budget` says so. Rank
/// order is preserved — packing never reorders a ranking.
///
/// The report rides along with the answer so a breach is visible to the caller
/// (and to the receipt) instead of being absorbed by the harness. It is four
/// small integers, and the tokens it costs are counted in the same pass.
/// The S1 pack budget actually applied, overridable for measurement.
///
/// **Why the override exists — a measured ceiling, three layers down.** `mem_search`'s total payload
/// was capped twice over and neither cap was visible from the caller. The answer lane asked for a
/// 60 000-character window and got **3 020 tokens**; it asked for 116 000 and got **6 801** — the same
/// number it got for 60 000, to four significant figures, which is what a *ceiling* looks like and not
/// what a *budget* looks like. The ceilings were: the answer lane's own per-session cap (now a knob,
/// [`PerSessionKey`] in `eval.rs`), and this one — `TOP200_PACK_TOKEN_BUDGET` = **7 000 tokens**, of
/// which the observed 6 801 is 97 %.
///
/// That matters because the reference point is not 7 000. BEAM's own harness uses a **29 000-token**
/// context window, so three consecutive arms were scored at 23 % of the reference's context while
/// being read as statements about prompting, retrieval and depth.
///
/// The default is unchanged, so the S1 contract ("single-pass top-200 packed into at most 7K
/// tokens/query") still holds and every figure recorded before this knob existed stays reproducible.
/// Reading the value once per search rather than caching it in a `OnceLock` is deliberate: a `OnceLock`
/// would fix the budget at whatever the first search in the process saw, which makes a run that changes
/// it mid-flight silently inconsistent with its own report.
fn pack_token_budget() -> u64 {
    std::env::var("MEMNOTH_PACK_TOKEN_BUDGET")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(recall_budget::TOP200_PACK_TOKEN_BUDGET)
}
/// The evidence for *this* query on one entity, assembled to the character budget.
///
/// Facts are ordered by **query-token overlap**, then by recency — the point is to
/// answer the question asked, and an entity with forty facts would otherwise hand
/// back whichever happened to be written first. Ties going to the newer fact means
/// a corrected belief is quoted in preference to the one it replaced.
///
/// Then, crucially, it **fills the budget with several facts rather than clipping
/// one**. A session is stored as several chunks, so the answer is frequently in a
/// sibling chunk of the fact that matched best: returning one clipped chunk spends
/// the same tokens and reports less. Assembling until the budget is spent is what
/// turns a snippet into evidence. One query per returned row, bounded by the
/// caller's own `limit` — no model, and no second pass over the corpus.
fn evidence_for(
    engine: &MemoryEngine,
    entity_id: i64,
    query_tokens: &[String],
    now: i64,
    max_chars: usize,
) -> Result<Option<String>> {
    let mut ranked: Vec<(usize, i64, String)> = engine
        .observations_for(entity_id, now)?
        .into_iter()
        .map(|o| {
            let lower = o.content.to_lowercase();
            let overlap = query_tokens
                .iter()
                .filter(|t| lower.contains(t.as_str()))
                .count();
            (overlap, o.valid_from, o.content)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));

    let mut out = String::new();
    for (_, _, content) in ranked {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            continue;
        }
        let used = out.chars().count();
        let separator = usize::from(!out.is_empty());
        if used + separator + trimmed.chars().count() > max_chars {
            let remaining = max_chars.saturating_sub(used + separator);
            if remaining >= MIN_PARTIAL_CHARS {
                if separator == 1 {
                    out.push(' ');
                }
                out.push_str(&truncate_chars(trimmed, remaining));
            }
            break;
        }
        if separator == 1 {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
    Ok(if out.is_empty() { None } else { Some(out) })
}
/// Rerank a fused candidate list with vault-native signals — the pass between
/// RRF fusion and the answer that other retrieval systems perform and we
/// used to skip.
///
/// Where the cross-encoder lives, if it is installed.
///
/// `MEMNOTH_CROSS_ENCODER_DIR` wins so a deployment can point at its own copy;
/// otherwise the conventional bench location is used. Resolution is separated from
/// loading so a missing model costs one `stat`, not an ONNX parse.
///
/// Only the `semantic` build can load a model, so the resolver is compiled for that
/// build alone; in a build without the ONNX stack nothing would call it.
#[cfg(feature = "semantic")]
fn cross_encoder_dir() -> Option<std::path::PathBuf> {
    let looks_like_a_model =
        |p: &std::path::Path| p.join("model.onnx").exists() && p.join("tokenizer.json").exists();
    if let Some(dir) = std::env::var_os("MEMNOTH_CROSS_ENCODER_DIR") {
        let p = std::path::PathBuf::from(dir);
        if looks_like_a_model(&p) {
            return Some(p);
        }
    }
    // Both `HOME` and `USERPROFILE` are candidates rather than one-or-the-other: a
    // shell that exports a Git-style `HOME` (`/c/Users/...`) leaves the joined path
    // unopenable to a Windows process, and the model is then reported missing while
    // sitting on disk. Trying both and keeping whichever actually holds the files
    // costs one `stat` on the wrong candidate and removes that whole class of
    // silent fallback.
    for home in ["HOME", "USERPROFILE"] {
        let Some(base) = std::env::var_os(home) else {
            continue;
        };
        let p = std::path::PathBuf::from(base).join("memnoth-memory-bench/models/ce-minilm-l6");
        if looks_like_a_model(&p) {
            return Some(p);
        }
    }
    None
}
/// The process-wide cross-encoder, loaded at most once.
///
/// Loading parses and optimises a ~90 MB ONNX graph, which is far too expensive to
/// do per search, so it is cached behind a `OnceLock`. **A missing model is cached
/// too** — every search in a process without the model pays one filesystem check
/// and nothing else, and the caller falls back to the fused order rather than
/// failing.
pub(crate) fn cross_encoder() -> Option<&'static CrossEncoder> {
    #[cfg(not(feature = "semantic"))]
    {
        // No ONNX runtime is linked in, so no model could be loaded even if one is on disk.
        None
    }
    #[cfg(feature = "semantic")]
    {
        static CE: std::sync::OnceLock<Option<CrossEncoder>> = std::sync::OnceLock::new();
        CE.get_or_init(|| {
            let dir = match cross_encoder_dir() {
                Some(d) => d,
                None => {
                    // **The one fallback that used to be silent, and it is the expensive one.**
                    //
                    // A missing cross-encoder turns every `rerank: cross_encoder` arm into the
                    // arm it was supposed to differ from — so a sweep reports "the reranker
                    // changes nothing" when in fact the reranker never ran, and the negative
                    // result gets attributed to the technique. Observed for real: the model had
                    // been downloaded under a previous home directory, and this process's
                    // `HOME` had moved to a new profile, so the path was correct in the docs and
                    // empty on disk.
                    warn_cross_encoder_missing_once();
                    return None;
                }
            };
            match memnoth_embedding::CrossEncoder::load_from_dir(&dir) {
                Ok(ce) => Some(ce),
                Err(e) => {
                    eprintln!(
                        "memnoth: cross-encoder at {} failed to load: {e}",
                        dir.display()
                    );
                    None
                }
            }
        })
        .as_ref()
    }
}
/// Warn once per process when a rerank was requested and **no cross-encoder model is
/// installed**.
///
/// Once, because this is a deployment condition and not a per-search event — but not
/// never, because a silent `None` here is indistinguishable from "the reranker was
/// measured and did not help". The message names every path that was checked, since the
/// usual cause is a moved `HOME` rather than a missing download.
#[cfg(feature = "semantic")]
fn warn_cross_encoder_missing_once() {
    static WARNED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if WARNED.set(()).is_ok() {
        eprintln!(
            "memnoth: cross-encoder rerank requested but NO model was found, so every \
             `cross_encoder` result in this process is the fused order UNCHANGED. Checked \
             MEMNOTH_CROSS_ENCODER_DIR, then \
             <home>/memnoth-memory-bench/models/ce-minilm-l6 for both HOME and USERPROFILE."
        );
    }
}
