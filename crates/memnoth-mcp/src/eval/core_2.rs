/// Temporal / belief correctness: does the history half of the vault actually
/// work end to end, or does it only read well in a docstring?
///
/// Written because the *write* half had never been exercised: `vault_asof`,
/// `vault_history` and `vault_contradictions` were all reachable from day one while
/// nothing in the tool surface could create a revision, so no benchmark could
/// have told us whether the journal was coherent. This drives the whole loop —
/// revise, retract, recover, explain — and reports each link separately, because
/// "temporal reasoning works" is not a claim, nine percentages are.
///
/// `#[ignore]`d: it is a measurement and must not fail a build.
#[test]
#[ignore = "temporal correctness measurement; run explicitly with --ignored --nocapture"]
fn evidence_temporal_belief_correctness() -> Result<()> {
    let scenarios: usize = std::env::var("MEMNOTH_TEMPORAL_SCENARIOS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40usize);
    let root = std::env::temp_dir().join(format!("memnoth-mcp-temporal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let db = root.join("vault.db");
    let engine = memnoth_engine::open_vault(&db)?;
    let coord = Coord::open(&db)?;
    let profile = crate::Profile::Memory;
    let mut t = TemporalTally::default();

    for i in 0..scenarios {
        t.scenarios += 1;
        let old = format!("auth-service-{i:03}");
        let new = format!("identity-service-{i:03}");
        let fact = format!("{old} owns the legacy token store");
        let reason = format!("renamed during consolidation {i:03}");

        tool_json(
            &engine,
            &coord,
            &db,
            profile,
            "mem_add_fact",
            json!({"entity_name": old, "content": fact}),
        )?;
        // A distinct millisecond on each side of the revision, so "believed at
        // `before`" is unambiguous rather than a boundary case.
        std::thread::sleep(std::time::Duration::from_millis(3));
        let before = memnoth_engine::now_ms();
        let (revised, _) = tool_json(
            &engine,
            &coord,
            &db,
            profile,
            "mem_supersede",
            json!({"name": old, "new_name": new, "reason": reason}),
        )?;
        std::thread::sleep(std::time::Duration::from_millis(3));

        // 1. The current belief is the successor, with the predecessor's facts on
        //    it — the transfer that makes a revision *answerable*.
        let (hits, _) = tool_json(
            &engine,
            &coord,
            &db,
            profile,
            "mem_search",
            json!({"query": new, "limit": 5, "text_chars": 200}),
        )?;
        let names = hit_names(&hits);
        if names.first().map(String::as_str) == Some(new.as_str()) {
            t.successor_found += 1;
        }
        if !names.iter().any(|n| n == &old) {
            t.predecessor_gone += 1;
        }
        if json_mentions(&hits, &fact) {
            t.fact_visible_now += 1;
        }

        // 2. The earlier belief is still recoverable, under the name it had then.
        let (asof, _) = tool_json(
            &engine,
            &coord,
            &db,
            profile,
            "vault_asof",
            json!({"name": old, "as_of_ms": before}),
        )?;
        if json_mentions(&asof, &fact) {
            t.historical_recovery += 1;
        }
        if json_mentions(&asof, &old) {
            t.historical_name += 1;
        }

        // 3. The change is explained, not just recorded.
        let (contra, _) = tool_json(
            &engine,
            &coord,
            &db,
            profile,
            "vault_contradictions",
            json!({"name": new}),
        )?;
        if json_mentions(&contra, &reason) {
            t.revise_reason += 1;
        }

        // 4. History lists both revisions, in time order.
        let (history, _) = tool_json(
            &engine,
            &coord,
            &db,
            profile,
            "vault_history",
            json!({"name": new}),
        )?;
        if i == 0 && std::env::var("MEMNOTH_TEMPORAL_DEBUG").is_ok() {
            eprintln!("\n[debug] supersede -> {revised}");
            eprintln!("[debug] history  -> {history}");
            eprintln!("[debug] contra   -> {contra}");
        }
        let versions = history["versions"].as_array().cloned().unwrap_or_default();
        if versions.len() >= 2 {
            t.history_lists_both += 1;
        }
        let stamps: Vec<i64> = versions
            .iter()
            .filter_map(|v| v["valid_from"].as_i64())
            .collect();
        if stamps.windows(2).all(|w| w[0] <= w[1]) {
            t.history_ordered += 1;
        }

        // 5. Retraction: gone from search, still recoverable, still explained.
        if i % 2 == 0 {
            t.forget_scenarios += 1;
            let forget_reason = format!("retracted {i:03}: superseded by a policy change");
            let before_forget = memnoth_engine::now_ms();
            std::thread::sleep(std::time::Duration::from_millis(3));
            tool_json(
                &engine,
                &coord,
                &db,
                profile,
                "mem_forget",
                json!({"name": new, "reason": forget_reason}),
            )?;
            let (after, _) = tool_json(
                &engine,
                &coord,
                &db,
                profile,
                "mem_search",
                json!({"query": new, "limit": 5}),
            )?;
            if !hit_names(&after).iter().any(|n| n == &new) {
                t.retracted_from_search += 1;
            }
            let (recovered, _) = tool_json(
                &engine,
                &coord,
                &db,
                profile,
                "vault_asof",
                json!({"name": new, "as_of_ms": before_forget}),
            )?;
            if json_mentions(&recovered, &fact) {
                t.retraction_recoverable += 1;
            }
            let (contra2, _) = tool_json(
                &engine,
                &coord,
                &db,
                profile,
                "vault_contradictions",
                json!({"name": new}),
            )?;
            if json_mentions(&contra2, &forget_reason) {
                t.retraction_reason += 1;
            }
        }
        let _ = revised;
    }

    println!("\n=== memnoth temporal / belief correctness ===");
    println!(
        "config: scenarios={} (revision only) forget_scenarios={}",
        t.scenarios, t.forget_scenarios
    );
    println!("\n{:<44} {:>8}", "property", "pass");
    println!(
        "{:<44} {:>8}",
        "current belief is the successor",
        t.all(t.successor_found)
    );
    println!(
        "{:<44} {:>8}",
        "predecessor no longer in search",
        t.all(t.predecessor_gone)
    );
    println!(
        "{:<44} {:>8}",
        "facts survived the revision",
        t.all(t.fact_visible_now)
    );
    println!(
        "{:<44} {:>8}",
        "earlier belief recoverable (vault_asof)",
        t.all(t.historical_recovery)
    );
    println!(
        "{:<44} {:>8}",
        "historical name preserved",
        t.all(t.historical_name)
    );
    println!(
        "{:<44} {:>8}",
        "revision reason explainable",
        t.all(t.revise_reason)
    );
    println!(
        "{:<44} {:>8}",
        "history lists both revisions",
        t.all(t.history_lists_both)
    );
    println!(
        "{:<44} {:>8}",
        "history ordered in time",
        t.all(t.history_ordered)
    );
    println!(
        "{:<44} {:>8}",
        "retraction removes from search",
        t.forget(t.retracted_from_search) + "*"
    );
    println!(
        "{:<44} {:>8}",
        "retracted belief recoverable",
        t.forget(t.retraction_recoverable) + "*"
    );
    println!(
        "{:<44} {:>8}",
        "retraction reason explainable",
        t.forget(t.retraction_reason) + "*"
    );
    println!("  * over the forget subset only");
    println!("=== end temporal run ===\n");

    assert!(t.scenarios >= 1, "no scenarios ran");
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
/// MCP execution arena: the protocol surface measured as a *payload*, not as a
/// feature list.
///
/// The capability board scores three things a feature list cannot show: what a
/// host pays before it calls anything (tools/list bytes), what an error costs it
/// (recovery, not just rejection), and whether the server is still correct after
/// being abused. `#[ignore]`d — a measurement, not an assertion.
#[test]
#[ignore = "MCP execution arena; run explicitly with --ignored --nocapture"]
fn evidence_mcp_execution_arena() -> Result<()> {
    let root = std::env::temp_dir().join(format!("memnoth-mcp-exec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let db = root.join("vault.db");
    let engine = memnoth_engine::open_vault(&db)?;
    let coord = Coord::open(&db)?;
    let now = memnoth_engine::now_ms();
    let seeded = engine.add_entity(EntityKind::Other, "exec-arena-entity", 0.9, now)?;
    engine.add_observation(seeded, "the exec arena seeds one fact", "fact", 0.9, now)?;

    println!("\n=== memnoth MCP execution arena ===");
    println!("\nprofile          tools   bytes   bytes/tool   list p50 ms   list p95 ms");
    let profiles = [
        ("micro", crate::Profile::Micro),
        ("memory", crate::Profile::Memory),
        ("code", crate::Profile::Code),
        ("coord", crate::Profile::Coord),
        ("full", crate::Profile::Full),
    ];
    for (name, profile) in profiles {
        let mut latencies = Vec::new();
        let mut bytes = 0usize;
        for _ in 0..25 {
            let started = Instant::now();
            let resp = crate::handle_message_for_profile(
                &engine,
                &coord,
                profile,
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
                None,
                Some(&db),
            )
            .ok_or_else(|| anyhow::anyhow!("tools/list produced no response"))?;
            latencies.push(started.elapsed().as_secs_f64() * 1000.0);
            bytes = serde_json::to_string(&resp["result"]["tools"])
                .map(|s| s.len())
                .unwrap_or(0);
        }
        latencies.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let count = profile.tool_names().len();
        println!(
            "{:<12} {:>7} {:>7} {:>12} {:>13.2} {:>13.2}",
            name,
            count,
            bytes,
            bytes / count.max(1),
            percentile(&latencies, 0.50),
            percentile(&latencies, 0.95)
        );
    }

    // Discovery integrity: every advertised tool must be callable in principle.
    let listed = crate::handle_message_for_profile(
        &engine,
        &coord,
        crate::Profile::Full,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
        None,
        Some(&db),
    )
    .ok_or_else(|| anyhow::anyhow!("tools/list produced no response"))?;
    let tools = listed["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    let before = names.len();
    names.sort_unstable();
    names.dedup();
    let unnamed = tools
        .iter()
        .filter(|t| t["description"].as_str().unwrap_or_default().is_empty())
        .count();
    let untyped = tools
        .iter()
        .filter(|t| t["inputSchema"]["type"] != json!("object"))
        .count();
    println!("\ndiscovery integrity");
    println!("  advertised                 {before}");
    println!("  duplicate names            {}", before - names.len());
    println!("  missing description        {unnamed}");
    println!("  schema not an object       {untyped}");

    // Invalid-call recovery: a rejection is only useful if the next call works.
    let probe = |label: &str, payload: Value| -> Result<(bool, String)> {
        let resp = crate::handle_message_for_profile(
            &engine,
            &coord,
            crate::Profile::Full,
            payload,
            None,
            Some(&db),
        )
        .ok_or_else(|| anyhow::anyhow!("{label} produced no response"))?;
        let rejected = resp.get("error").is_some() || resp["result"]["isError"] == json!(true);
        let message = resp["error"]["message"]
            .as_str()
            .or_else(|| resp["result"]["content"][0]["text"].as_str())
            .unwrap_or_default()
            .chars()
            .take(64)
            .collect::<String>();
        Ok((rejected, message))
    };
    println!("\ninvalid-call recovery (each must be rejected AND leave the server serving)");
    let cases: [(&str, Value); 3] = [
        (
            "unknown tool",
            json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call",
                   "params": {"name": "no_such_tool", "arguments": {}}}),
        ),
        (
            "missing required argument",
            json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call",
                   "params": {"name": "mem_search", "arguments": {}}}),
        ),
        (
            "unknown method",
            json!({"jsonrpc": "2.0", "id": 9, "method": "no/such/method", "params": {}}),
        ),
    ];
    // Captured before the loop consumes the array, so the denominator is the case list's
    // real length rather than a second hand-maintained constant that can drift from it.
    let total_cases = cases.len();
    let mut recovered = 0usize;
    for (label, payload) in cases {
        let (rejected, message) = probe(label, payload)?;
        // The survival check is the point: the same session must still answer.
        let survived = tool_json(
            &engine,
            &coord,
            &db,
            crate::Profile::Full,
            "mem_stats",
            json!({}),
        )
        .is_ok();
        if rejected && survived {
            recovered += 1;
        }
        println!(
            "  {:<26} rejected={:<6} survived={:<6} {}",
            label, rejected, survived, message
        );
    }
    // Reported, not merely accumulated. `rejected && survived` is the whole property this case
    // list exists to measure, and a counter nobody prints cannot distinguish "every invalid call
    // recovered" from "no invalid call was ever made" — the two states differ only here.
    println!("  error recovery: {recovered}/{total_cases} invalid calls rejected and survived");

    // Multi-step: a realistic mixed workload, timed end to end.
    let mut chain = Vec::new();
    let mut failures = 0usize;
    for step in 0..30 {
        let (tool, arguments) = match step % 3 {
            0 => ("mem_search", json!({"query": "exec arena", "limit": 5})),
            1 => (
                "mem_add_fact",
                json!({"entity_name": format!("exec-chain-{}", step / 3),
                       "content": format!("chain fact {step}")}),
            ),
            _ => (
                "vault_asof",
                json!({"name": "exec-arena-entity", "as_of_ms": now}),
            ),
        };
        match tool_json(&engine, &coord, &db, crate::Profile::Full, tool, arguments) {
            Ok((_, ms)) => chain.push(ms),
            Err(_) => failures += 1,
        }
    }
    chain.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    println!("\nmulti-step workload (search / mem_add_fact / vault_asof)");
    println!(
        "  calls={} failures={} p50={:.2}ms p95={:.2}ms",
        chain.len(),
        failures,
        percentile(&chain, 0.50),
        percentile(&chain, 0.95)
    );
    println!("=== end execution arena ===\n");

    assert!(tools.len() >= 40, "the full surface shrank unexpectedly");
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
/// Scale: does retrieval stay flat as the vault grows?
///
/// A latency quoted at one corpus size is a claim about that corpus, not about the
/// system. This builds vaults of increasing size through the public tool path and
/// re-measures the same metric at each, because "3.9 ms at 24K documents" only
/// means something if the next decade looks like the last one.
///
/// Vaults here are populated with direct engine writes rather than by ingesting
/// files: the question is *retrieval* cost versus index size, and `mem_ingest`'s
/// file walk measures something else (reported separately by the retrieval run,
/// whose ingest time and per-document rate are printed with its recall).
///
/// `#[ignore]`d — a measurement, and a slow one.
#[test]
#[ignore = "scale measurement; run explicitly with --ignored --nocapture"]
fn evidence_scale_curve() -> Result<()> {
    let sizes: Vec<usize> = std::env::var("MEMNOTH_SCALE_SIZES")
        .ok()
        .map(|v| v.split(',').filter_map(|s| s.trim().parse().ok()).collect())
        .filter(|v: &Vec<usize>| !v.is_empty())
        .unwrap_or_else(|| vec![1_000, 10_000, 50_000]);
    let queries: usize = std::env::var("MEMNOTH_SCALE_QUERIES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(200usize);

    println!("\n=== memnoth scale curve ===");
    println!(
        "Two query shapes, because retrieval cost here is driven by how many documents a\n\
         query token matches, not by how many documents the vault holds. \"Selective\" asks\n\
         about one entity by a token only it carries; \"ubiquitous\" shares every word with\n\
         a twelfth of the corpus. A vault is only as fast as its worst realistic query."
    );
    println!(
        "\n{:>9} {:>9} {:>9} {:>7} {:>9} {:>9} {:>9} {:>9} {:>9} {:>7} {:>9}",
        "entities",
        "facts",
        "disk MiB",
        "build s",
        "sel p50",
        "sel p95",
        "ubi p50",
        "ubi p95",
        "pin p50",
        "pin@10%",
        "facts/s"
    );
    for n in sizes {
        let root = std::env::temp_dir().join(format!("memnoth-scale-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        let db = root.join("vault.db");
        let engine = memnoth_engine::open_vault(&db)?;
        let coord = Coord::open(&db)?;
        let now = memnoth_engine::now_ms();

        let started = Instant::now();
        let mut facts = 0usize;
        for i in 0..n {
            let name = format!("scale-entity-{i:06}");
            let id = engine.add_entity(EntityKind::Other, &name, 0.9, now)?;
            for f in 0..3 {
                engine.add_observation(
                    id,
                    &format!("{name} {} record {f}", TOPICS[(i + f) % TOPICS.len()]),
                    "fact",
                    0.9,
                    now,
                )?;
                facts += 1;
            }
        }
        let build_s = started.elapsed().as_secs_f64();

        let timed = |query: &str, latencies: &mut Vec<f64>| -> Result<serde_json::Value> {
            let (payload, ms) = tool_json(
                &engine,
                &coord,
                &db,
                crate::Profile::Memory,
                "mem_search",
                json!({"query": query, "limit": 10, "text_chars": 0}),
            )?;
            latencies.push(ms);
            Ok(payload)
        };
        let mut selective = Vec::with_capacity(queries);
        let mut ubiquitous = Vec::with_capacity(queries);
        let mut pinned = Vec::with_capacity(queries);
        let mut pinned_hit = 0usize;
        for q in 0..queries {
            let i = (q * 7919) % n;
            timed(&format!("scale-entity-{i:06} record"), &mut selective)?;
            // All-common: every token is shared corpus-wide, so the cap-skip path
            // degrades it by design — the claim is bounded *latency*, not recall.
            timed(
                &format!("what do we know about {} record", TOPICS[i % TOPICS.len()]),
                &mut ubiquitous,
            )?;
            // Pinned: the same common tokens plus the one discriminative ordinal.
            // The assertion is recall: a common token must never drown the rare
            // one, and the pinned entity must appear in the top 10.
            let name = format!("scale-entity-{i:06}");
            let payload = timed(
                &format!("{name} {} record", TOPICS[i % TOPICS.len()]),
                &mut pinned,
            )?;
            if json_mentions(&payload, &name) {
                pinned_hit += 1;
            }
        }
        for latencies in [&mut selective, &mut ubiquitous] {
            latencies.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        }
        let disk = std::fs::metadata(&db).map(|m| m.len()).unwrap_or(0) as f64 / (1024.0 * 1024.0);
        println!(
            "{:>9} {:>9} {:>9.1} {:>7.1} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>7.0} {:>9.0}",
            n,
            facts,
            disk,
            build_s,
            percentile(&selective, 0.50),
            percentile(&selective, 0.95),
            percentile(&ubiquitous, 0.50),
            percentile(&ubiquitous, 0.95),
            percentile(&pinned, 0.50),
            100.0 * pinned_hit as f64 / queries.max(1) as f64,
            facts as f64 / build_s
        );

        drop(engine);
        drop(coord);
        let _ = std::fs::remove_dir_all(&root);
    }
    println!("=== end scale curve ===\n");
    Ok(())
}
fn dataset_name(path: &str, kind: &str) -> String {
    format!(
        "{kind} ({})",
        Path::new(path)
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string())
    )
}
/// Turns per ingested document for the external datasets.
///
/// **The largest structural difference from the reference harness, and it was invisible
/// from the outside.** The reference ingests a *pair* of turns as one memory (its
/// `pair_turns`), so a haystack of ~53 sessions becomes hundreds of short, dated,
/// information-dense units. This lane ingested **one document per session**, so a single
/// retrieval unit was a wall of ~30 turns and the reader's context was mostly filler.
///
/// Two effects, and the second is the one that reaches the E2E number:
///
/// - **Ranking.** BM25 normalises by length, so a term matched inside a short passage
///   scores far above the same term buried in a long session. One ingest change makes the
///   whole lexical stack more precise without touching the ranking code.
/// - **Context density.** Under the same character budget, 40 short items carry many more
///   usable facts than 40 session blobs — which is what a counting or interval question
///   actually needs, and why the reference's own prompt can warn that "items at positions
///   30-200 are commonly missed".
///
/// `MEMNOTH_EVIDENCE_CHUNK=0` restores one document per session. That is the configuration
/// **every earlier number in the ledger was measured under**, so the switch is the first
/// thing to flip when comparing a new run against an old one.
fn chunk_turns() -> usize {
    match std::env::var("MEMNOTH_EVIDENCE_CHUNK") {
        Ok(v) => v.trim().parse::<usize>().unwrap_or(2),
        Err(_) => 2,
    }
}
fn with_session_date(date: &str, body: String) -> String {
    if date.is_empty() {
        body
    } else {
        format!("Session at {date}\n{body}")
    }
}
/// The session a retrieved document belongs to.
///
/// Chunked ingest names a passage `{session_id}@p{n}` while a question's evidence is
/// stated at **session** level, so every comparison between the two has to be made on the
/// base id. Without this, chunking would score *zero* for a correct answer — the worst
/// possible failure mode for a retrieval change, and one that would look like a regression
/// in retrieval rather than a bug in the grader.
///
/// Splitting on `@` is safe because neither dataset's session ids contain one, and it is
/// asserted by a test rather than assumed.
fn evidence_base(id: &str) -> &str {
    id.split('@').next().unwrap_or(id)
}
/// Whether a retrieved document is evidence for a gold session.
fn same_evidence(ranked_id: &str, gold_id: &str) -> bool {
    ranked_id == gold_id || evidence_base(ranked_id) == gold_id
}
/// The session a `mem_search` hit belongs to, from its entity name.
fn session_key_of_hit(name: &str) -> String {
    evidence_base(&doc_id_of(name)).to_string()
}
/// Collapse a passage-level ranking into a **session-level** ranking, keeping the best
/// position each session reached.
///
/// This is what makes chunking an improvement rather than a metric change: passages are
/// retrieved, then scored as sessions, so `any@k` stays the same quantity the published
/// numbers report — "was the gold session inside the top k" — instead of silently becoming
/// the easier "was one of its passages".
///
/// The caller must over-fetch for this to be free: collapsing `k` passages can leave far
/// fewer than `k` sessions, and a depth-10 measurement that collapses to 3 rows is not a
/// depth-10 measurement.
fn collapse_to_sessions(raw: &[String], depth: usize) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::with_capacity(raw.len());
    let mut out: Vec<String> = Vec::with_capacity(depth);
    for id in raw {
        let base = evidence_base(id);
        if seen.insert(base) {
            out.push(base.to_string());
            if out.len() >= depth {
                break;
            }
        }
    }
    out
}
/// SHA-256 of a file, streamed. `None` when it cannot be read.
///
/// Streamed rather than slurped because the LongMemEval set is 277 MB and the report is
/// supposed to be the cheap part of a run.
fn sha256_file(path: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 23];
    loop {
        let n = std::io::Read::read(&mut file, &mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(format!("{:x}", hasher.finalize()))
}
/// Whether a variable *name* says its value is a credential.
///
/// The value cannot be recognised reliably (a key is just a string), and the name is chosen
/// by us, so the name is what is tested. Deliberately broad: over-redacting a knob costs a
/// reader one field, while under-redacting writes a live credential to a file that is meant
/// to be committed.
fn is_secret_env(name: &str) -> bool {
    // `TOKENS` is a *budget* in this harness, not a credential — redacting
    // `MEMNOTH_E2E_READER_TOKENS` would hide the operating point that every figure has to be
    // quoted beside, which is the whole reason the config block exists.
    const NOT_SECRET: &[&str] = &["MEMNOTH_E2E_READER_TOKENS"];
    if NOT_SECRET.contains(&name) {
        return false;
    }
    let upper = name.to_ascii_uppercase();
    ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL", "AUTH"]
        .iter()
        .any(|needle| upper.contains(needle))
}
/// What a single `MEMNOTH_*` variable is recorded as.
///
/// A redacted value keeps its **length** and drops its content: that is enough to read the
/// report and tell whether six keys were configured or one, which is the only thing the
/// `config` block was ever used for, and not enough to spend a single token.
fn provenance_value(name: &str, value: &str) -> Value {
    if is_secret_env(name) {
        json!(format!("<redacted:{} chars>", value.chars().count()))
    } else {
        json!(value)
    }
}
/// Build an immutable manifest from every value a publishable result needs.
///
/// Each field is a typed argument rather than a caller-supplied `Value`, so a
/// caller cannot hand over a half-filled manifest. `config` is captured through
/// `provenance_value`, so secret environment variables are redacted before the
/// manifest ever exists rather than scrubbed afterwards.
#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_manifest(
    dataset_sha256: &str,
    model_id: &str,
    model_version: &str,
    temperature: f64,
    judge_id: &str,
    judge_version: &str,
    reader_id: &str,
    status: &str,
    sample_count: usize,
    trials: usize,
    per_task: Vec<Value>,
    failures: Vec<String>,
    observed_date: &str,
    config: &[(&str, String)],
) -> Value {
    let config: serde_json::Map<String, Value> = config
        .iter()
        .map(|(name, value)| (name.to_string(), provenance_value(name, value)))
        .collect();
    json!({
        "dataset_sha256": dataset_sha256,
        "model_id": model_id,
        "model_version": model_version,
        "temperature": temperature,
        "judge_id": judge_id,
        "judge_version": judge_version,
        "reader_id": reader_id,
        "status": status,
        "sample_count": sample_count,
        "trials": trials,
        "per_task": per_task,
        "failures": failures,
        "observed_date": observed_date,
        "config": config,
    })
}
/// Every reason `manifest` cannot be published. Empty means complete.
///
/// Presence (and non-empty strings) is checked for every required field first,
/// then value domains: a temperature other than 0, a status outside
/// `full`/`subset`, zero samples or trials, per-task rows without tokens and
/// tool_calls, a `failures` value that is not a list, and any `config` entry
/// whose name marks it a secret but whose value escaped the redactor.
fn manifest_violations(manifest: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let Some(obj) = manifest.as_object() else {
        return vec!["manifest is not an object".to_string()];
    };

    for field in MANIFEST_REQUIRED_FIELDS {
        match obj.get(*field) {
            None => out.push(format!("missing manifest field `{field}`")),
            Some(Value::Null) => out.push(format!("null manifest field `{field}`")),
            Some(Value::String(s)) if s.trim().is_empty() => {
                out.push(format!("empty manifest field `{field}`"))
            }
            _ => {}
        }
    }

    if obj.contains_key("temperature")
        && obj.get("temperature").and_then(Value::as_f64) != Some(0.0)
    {
        out.push("`temperature` must be exactly 0".to_string());
    }
    if let Some(status) = obj.get("status").and_then(Value::as_str)
        && !matches!(status, "full" | "subset")
    {
        out.push(format!(
            "`status` must be `full` or `subset`, got `{status}`"
        ));
    }
    for field in ["sample_count", "trials"] {
        if obj.contains_key(field) && obj.get(field).and_then(Value::as_u64).unwrap_or(0) == 0 {
            out.push(format!("`{field}` must be a positive integer"));
        }
    }
    if let Some(rows) = obj.get("per_task") {
        match rows.as_array() {
            None => out.push("`per_task` must be an array".to_string()),
            Some(rows) => {
                for (i, row) in rows.iter().enumerate() {
                    for key in ["tokens", "tool_calls"] {
                        if row.get(key).and_then(Value::as_u64).is_none() {
                            out.push(format!("per_task[{i}] missing numeric `{key}`"));
                        }
                    }
                }
            }
        }
    }
    if let Some(failures) = obj.get("failures")
        && !failures.is_array()
    {
        out.push("`failures` must be an array".to_string());
    }
    if let Some(config) = obj.get("config").and_then(Value::as_object) {
        for (name, value) in config {
            if is_secret_env(name) && !value.as_str().unwrap_or_default().starts_with("<redacted:")
            {
                out.push(format!("config.{name} is a secret that was not redacted"));
            }
        }
    }
    out
}
/// The gate: refuse to emit a publishable result with an incomplete manifest.
fn guard_publishable_manifest(manifest: &Value) -> Result<()> {
    let violations = manifest_violations(manifest);
    if violations.is_empty() {
        Ok(())
    } else {
        anyhow::bail!(
            "refusing to publish an eval result: incomplete manifest ({})",
            violations.join("; ")
        )
    }
}
