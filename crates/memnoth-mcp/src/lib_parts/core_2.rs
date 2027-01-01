fn mcp_registry() -> Registry {
    let mut registry = Registry::empty();

    // ── unified context surface ──────────────────────────────────────────
    registry.add(McpTool {
        def: &TOOL_CONTEXT_SEARCH,
        call: |args, surface| crate::context::search(surface.engine(), surface.workspace(), args),
    });
    registry.add(McpTool {
        def: &TOOL_CONTEXT_REMEMBER,
        call: |args, surface| crate::context::remember(surface.engine(), surface.workspace(), args),
    });
    registry.add(McpTool {
        def: &TOOL_CONTEXT_CORRECT,
        call: |args, surface| crate::context::correct(surface.engine(), surface.workspace(), args),
    });
    registry.add(McpTool {
        def: &TOOL_CONTEXT_SUPERSEDE,
        call: |args, surface| {
            crate::context::supersede(surface.engine(), surface.workspace(), args)
        },
    });
    registry.add(McpTool {
        def: &TOOL_CONTEXT_FORGET,
        call: |args, surface| crate::context::forget(surface.engine(), surface.workspace(), args),
    });
    registry.add(McpTool {
        def: &TOOL_CONTEXT_EXPLAIN,
        call: |args, surface| crate::context::explain(surface.engine(), surface.workspace(), args),
    });
    registry.add(McpTool {
        def: &TOOL_CONTEXT_PACK,
        call: |args, surface| crate::context::pack(surface.engine(), surface.workspace(), args),
    });
    registry.add(McpTool {
        def: &TOOL_CONTEXT_STALE,
        call: |args, surface| crate::context::stale(surface.engine(), surface.workspace(), args),
    });
    registry.add(McpTool {
        def: &TOOL_CONTEXT_HANDOFF,
        call: |args, surface| {
            crate::context::handoff(surface.engine(), surface.workspace(), args)
        },
    });

    // ── vault surface ────────────────────────────────────────────────────
    registry.add(McpTool {
        def: &TOOL_MEM_SEARCH,
        call: |args, surface| {
            let query = arg_str(args, "query")?;
            let limit = recall_budget::clamp_limit(arg_usize(args, "limit", 20));
            let rerank_mode: &str = match args.get("rerank") {
                Some(Value::Bool(true)) => "mmr",
                Some(Value::Bool(false)) | None => "off",
                Some(Value::String(s)) => match s.as_str() {
                    "cross_encoder" | "ce" => "cross_encoder",
                    "llm" | "assisted" => "llm",
                    "mmr" => "mmr",
                    _ => "off",
                },
                _ => "off",
            };
            let rerank = rerank_mode != "off";
            let fusion = active_fusion(args.get("fusion").and_then(|v| v.as_str()));
            let over = recall_budget::clamp_rerank_pool(match rerank_mode {
                "cross_encoder" => (limit * ce_pool_factor()).clamp(limit, CE_MAX_POOL),
                "llm" => (limit * LLM_RERANK_POOL_FACTOR).clamp(limit, LLM_RERANK_MAX_POOL),
                "mmr" => (limit * 2).min(100),
                _ => limit,
            });
            let now = memnoth_engine::now_ms();
            let exact = surface.engine().hybrid_search(&query, over, now)?;
            let relax = args
                .get("relaxed")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let (hits, relaxed) = if !relax || exact.len() >= over {
                (exact, false)
            } else {
                let mut merged = exact;
                let before = merged.len();
                let seen: HashSet<i64> = merged.iter().map(|(e, _)| e.id).collect();
                merged.extend(
                    relaxed_search(surface.engine(), &query, over, now, fusion)?
                        .into_iter()
                        .filter(|(e, _)| !seen.contains(&e.id)),
                );
                let relaxed = merged.len() > before;
                (merged, relaxed)
            };
            let mut hits = hits;
            // Bounded post-filter over the fetched candidate pool (the
            // `over`-sized set above), never a claim of server-side index
            // filtering: `after`/`before` bound entity `valid_from` (epoch
            // ms, `YYYY-MM-DD`, or RFC3339), `kind` matches the entity kind,
            // `entity` is a case-insensitive name substring.
            let after_ms = match args.get("after") {
                Some(value) => Some(parse_epoch_ms_value(value, "after")?),
                None => None,
            };
            let before_ms = match args.get("before") {
                Some(value) => Some(parse_epoch_ms_value(value, "before")?),
                None => None,
            };
            let kind_filter = args
                .get("kind")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_ascii_lowercase);
            let entity_filter = args
                .get("entity")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_ascii_lowercase);
            if after_ms.is_some()
                || before_ms.is_some()
                || kind_filter.is_some()
                || entity_filter.is_some()
            {
                hits.retain(|(entity, _score)| {
                    kind_filter
                        .as_ref()
                        .is_none_or(|kind| entity.kind.as_str().eq_ignore_ascii_case(kind))
                        && entity_filter
                            .as_ref()
                            .is_none_or(|name| {
                                entity.name.to_ascii_lowercase().contains(name.as_str())
                            })
                        && after_ms.is_none_or(|ms| entity.valid_from >= ms)
                        && before_ms.is_none_or(|ms| entity.valid_from <= ms)
                });
            }
            let mut preference_boosted = 0usize;
            if fusion.boosts_preference_docs() && preference_intent(&query) {
                let marked = preference_marked_entities(surface.engine(), now)?;
                if !marked.is_empty() {
                    let factor = preference_boost();
                    for (e, score) in hits.iter_mut() {
                        if marked.contains(&e.id) {
                            *score *= factor;
                            preference_boosted += 1;
                        }
                    }
                    hits.sort_by(|a, b| {
                        b.1.partial_cmp(&a.1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| a.0.id.cmp(&b.0.id))
                    });
                }
            }
            // The arm that produced this order, never a constant. `"rrf"` was
            // written for every non-relaxed search whatever the fusion was, so
            // a `dense_hybrid` result set was attributed to an arm it had not
            // used, and yesterday's answer became indistinguishable from
            // today's once the default moved.
            let base_ranking = if relaxed {
                format!("{} (relaxed: per-token fusion)", fusion.label())
            } else {
                fusion.label().to_string()
            };
            let base_ranking = if preference_boosted > 0 {
                format!(
                    "{base_ranking} + preference boost x{:.2} on {preference_boosted} candidate(s)",
                    preference_boost()
                )
            } else {
                base_ranking
            };
            let (results, ranking) = if rerank_mode == "cross_encoder" && hits.len() > 1 {
                match rerank_cross_encoder(surface.engine(), &query, &hits, limit, now) {
                    Some((ranked, method)) => {
                        let items: Vec<Value> = ranked
                            .into_iter()
                            .map(|(e, score)| {
                                note_access(surface.engine(), e.id, now);
                                json!({"id": e.id, "name": e.name, "kind": e.kind.as_str(), "summary": e.summary, "score": score})
                            })
                            .collect();
                        let method = if relaxed {
                            format!("{method}; over relaxed ({} per-token fusion)", fusion.label())
                        } else {
                            method.to_string()
                        };
                        (items, method)
                    }
                    None => {
                        let items: Vec<Value> = hits
                            .into_iter()
                            .map(|(e, score)| {
                                note_access(surface.engine(), e.id, now);
                                json!({"id": e.id, "name": e.name, "kind": e.kind.as_str(), "summary": e.summary, "score": score})
                            })
                            .collect();
                        (items, format!("{base_ranking} (cross-encoder unavailable)"))
                    }
                }
            } else if rerank_mode == "llm" && hits.len() > 1 {
                match rerank_llm(surface.engine(), &query, &hits, limit, now) {
                    Some((ranked, method)) => {
                        let items: Vec<Value> = ranked
                            .into_iter()
                            .map(|(e, score)| {
                                note_access(surface.engine(), e.id, now);
                                json!({"id": e.id, "name": e.name, "kind": e.kind.as_str(), "summary": e.summary, "score": score})
                            })
                            .collect();
                        (items, method)
                    }
                    None => {
                        let items: Vec<Value> = hits
                            .into_iter()
                            .map(|(e, score)| {
                                note_access(surface.engine(), e.id, now);
                                json!({"id": e.id, "name": e.name, "kind": e.kind.as_str(), "summary": e.summary, "score": score})
                            })
                            .collect();
                        let reason = if llm::client().is_some() {
                            "llm rerank failed"
                        } else {
                            "llm rerank unavailable: set KILOCODE_API_KEY or GEMINI_API_KEY"
                        };
                        (items, format!("{base_ranking} ({reason})"))
                    }
                }
            } else if rerank && hits.len() > 1 {
                let (ranked, method) = rerank_candidates(surface.engine(), &query, hits, limit, now)?;
                let items: Vec<Value> = ranked
                    .into_iter()
                    .map(|(e, score)| {
                        note_access(surface.engine(), e.id, now);
                        json!({"id": e.id, "name": e.name, "kind": e.kind.as_str(), "summary": e.summary, "score": score})
                    })
                    .collect();
                let method = if relaxed {
                    format!(
                        "mmr over relaxed ({} per-token fusion); no model",
                        fusion.label()
                    )
                } else {
                    method.to_string()
                };
                (items, method)
            } else {
                let items: Vec<Value> = hits
                    .into_iter()
                    .map(|(e, score)| {
                        note_access(surface.engine(), e.id, now);
                        json!({"id": e.id, "name": e.name, "kind": e.kind.as_str(), "summary": e.summary, "score": score})
                    })
                    .collect();
                (items, base_ranking)
            };
            let text_chars = arg_usize(args, "text_chars", DEFAULT_SNIPPET_CHARS);
            let query_tokens = content_tokens(&query);
            let results = attach_evidence(surface.engine(), &query_tokens, results, text_chars, now)?;
            let pre_pack_len = results.len();
            let (results, packing) = pack_search_results(results);
            let has_more = pre_pack_len > results.len();
            let fact_count: i64 = {
                let ids: Vec<i64> = results
                    .iter()
                    .filter_map(|row| row.get("id").and_then(Value::as_i64))
                    .collect();
                if ids.is_empty() {
                    0
                } else {
                    let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
                    let sql = format!(
                        "SELECT COUNT(*) FROM observations WHERE valid_to IS NULL \
                         AND entity_id IN ({placeholders})"
                    );
                    surface
                        .engine()
                        .connection()
                        .query_row(&sql, rusqlite::params_from_iter(&ids), |row| row.get(0))
                        .unwrap_or(0)
                }
            };
            let top_name = results
                .first()
                .and_then(|row| row.get("name"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let next_step = if has_more {
                match &top_name {
                    Some(name) => {
                        format!("vault_history {{\"name\": {}}}", json_quoted(name))
                    }
                    None => String::new(),
                }
            } else {
                String::new()
            };
            let mut out = json!({
                "results": results, "ranking": ranking, "packing": packing,
                "fact_count": fact_count, "has_more": has_more, "next_step": next_step,
            });
            let workspace = served_workspace_display(surface.workspace());
            if !workspace.is_empty() {
                out["workspace"] = json!(workspace);
            }
            Ok(out)
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEM_ADD_FACT,
        call: |args, surface| {
            let entity_name = arg_str(args, "entity_name")?;
            if entity_name.trim().is_empty() {
                anyhow::bail!("entity_name must not be empty");
            }
            let content = arg_str(args, "content")?;
            if content.trim().is_empty() {
                anyhow::bail!("content must not be empty");
            }
            let kind = args
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("fact")
                .to_string();
            // Provenance by default: explicit `author`/`source` win; the
            // server fills the gaps from the handshake client identity and
            // the workspace commit (see `provenance_fill`). A still-missing
            // author is omitted from the stored JSON, never invented as a
            // placeholder name — `provenance_of` reports it absent the same
            // way either way.
            let (author, source, commit) =
                provenance_fill(args, served_workspace_root(surface.workspace()).as_deref());
            let now = memnoth_engine::now_ms();
            let entity_id = match surface
                .engine()
                .find_entities_by_name(&entity_name, now)?
                .first()
            {
                Some(e) => e.id,
                None => {
                    let summary: String = content
                        .lines()
                        .next()
                        .unwrap_or(&content)
                        .chars()
                        .take(120)
                        .collect();
                    surface.engine().add_entity_full(
                        EntityKind::Other,
                        &entity_name,
                        Some(&summary),
                        0.9,
                        now,
                        None,
                        "{}",
                    )?
                }
            };
            let provenance = provenance_json(author.as_deref(), &source, commit.as_deref());
            let observation_id = surface.engine().ingest_observation_attributed(
                entity_id,
                &content,
                &kind,
                0.9,
                now,
                &provenance,
                Some(now),
            )?;
            let mut out = json!({
                "entity_id": entity_id,
                "observation_id": observation_id,
                "provenance_used": provenance_used(&author, &source, &commit),
            });
            if author.is_none() && source.is_empty() {
                out["unattributed"] = json!(true);
            }
            Ok(out)
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEM_FIND_FACTS,
        call: |args, surface| {
            let query = arg_str(args, "query")?;
            let limit = recall_budget::clamp_limit(arg_usize(args, "limit", 20));
            let now = memnoth_engine::now_ms();
            let hits = surface.engine().search_observations(&query, limit, now)?;
            let items: Vec<Value> = hits
                .into_iter()
                .map(|(o, score)| {
                    note_access(surface.engine(), o.entity_id, now);
                    json!({"entity_id": o.entity_id, "content": o.content, "score": score})
                })
                .collect();
            Ok(json!({"facts": items}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEM_RELATED,
        call: |args, surface| {
            let entity = arg_str(args, "entity")?;
            let hops = arg_usize(args, "hops", 1).min(3);
            let now = memnoth_engine::now_ms();
            let found = surface
                .engine()
                .find_entities_by_name(&entity, now)?
                .first()
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("entity not found: {entity}"))?;
            // Breadth-first, both ways along an edge. An entity is expanded once
            // and an edge is listed once, so a cycle neither repeats edges nor
            // widens the walk.
            let mut edges = Vec::new();
            let mut seen_edges: HashSet<i64> = HashSet::new();
            let mut visited: HashSet<i64> = HashSet::from([found.id]);
            let mut frontier = vec![found.id];
            for _ in 0..hops.max(1) {
                let mut next = Vec::new();
                for edge in surface.engine().touching_relations(&frontier, now)? {
                    for id in [edge.source_id, edge.target_id] {
                        if visited.insert(id) {
                            next.push(id);
                        }
                    }
                    if seen_edges.insert(edge.id) {
                        edges.push(edge);
                    }
                }
                if next.is_empty() {
                    break;
                }
                frontier = next;
            }
            let items: Vec<Value> = edges
                .iter()
                .map(|r| json!({"source": r.source_id, "target": r.target_id, "kind": r.kind}))
                .collect();
            let relations_empty = items.is_empty();
            let mut out = json!({"edges": items});
            if relations_empty {
                // No typed relations: infer neighbours honestly from recorded
                // facts that mention this entity (co-mention over the
                // existing observation search), labelled `inferred: true`
                // so they can never be mistaken for typed edges. When no
                // fact mentions it either, say so plainly in `next_step`.
                let mut inferred: Vec<Value> = Vec::new();
                let mut seen: HashSet<i64> = HashSet::new();
                if let Ok(mentions) = surface.engine().search_observations(&entity, 20, now) {
                    let needle = entity.to_ascii_lowercase();
                    for (observation, _score) in mentions {
                        if observation.entity_id == found.id
                            || seen.contains(&observation.entity_id)
                        {
                            continue;
                        }
                        if !observation.content.to_ascii_lowercase().contains(&needle) {
                            continue;
                        }
                        if let Ok(Some(other)) =
                            surface.engine().entity_at(observation.entity_id, now)
                        {
                            seen.insert(other.id);
                            inferred.push(json!({
                                "source": found.id,
                                "target": other.id,
                                "kind": "mentions",
                                "inferred": true,
                                "name": other.name,
                            }));
                            if inferred.len() >= 5 {
                                break;
                            }
                        }
                    }
                }
                if inferred.is_empty() {
                    out["next_step"] = json!(format!(
                        "no relations and no recorded fact mentions {entity:?}; \
                         call mem_search {{\"query\": {entity:?}}} to find related entities"
                    ));
                } else {
                    let names: Vec<Value> =
                        inferred.iter().map(|edge| edge["name"].clone()).collect();
                    out["edges"] = json!(inferred);
                    out["inferred"] = json!(true);
                    out["inferred_neighbours"] = json!(names);
                }
            }
            Ok(out)
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEM_STATS,
        call: |_args, surface| {
            let s = surface.engine().stats()?;
            Ok(serde_json::to_value(s)?)
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEMNOTH_STATUS,
        call: |_args, surface| {
            Ok(memnoth_status(
                surface.engine(),
                surface.workspace(),
                surface.profile(),
            ))
        },
    });

    registry.add(McpTool {
        def: &TOOL_SEARCH_ALL,
        call: |args, surface| search_all(surface.engine(), surface.workspace(), args),
    });

    registry.add(McpTool {
        def: &TOOL_MEM_INGEST,
        call: |args, surface| {
            run_mem_ingest(args, surface.engine(), current_request_token().as_ref())
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEM_DUPLICATES,
        call: |args, surface| {
            let limit = recall_budget::clamp_limit(arg_usize(args, "limit", 20));
            let min_group = arg_usize(args, "min_group", 2);
            let fuzzy = args.get("fuzzy").and_then(|v| v.as_bool()).unwrap_or(false);
            mem_duplicates(surface.engine(), limit, min_group, fuzzy)
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEM_MERGE,
        call: |args, surface| {
            let keeper_id = args
                .get("keeper_id")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| {
                    anyhow::anyhow!("mem_merge requires a `keeper_id` integer argument")
                })?;
            let merge_id = args
                .get("merge_id")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| {
                    anyhow::anyhow!("mem_merge requires a `merge_id` integer argument")
                })?;
            let reason = args
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("merged duplicate")
                .to_string();
            let now = memnoth_engine::now_ms();
            mem_merge(surface.engine(), keeper_id, merge_id, &reason, now)
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEM_SUPERSEDE,
        call: |args, surface| {
            let name = arg_str(args, "name")?;
            let reason = arg_str(args, "reason")?;
            let new_name = args
                .get("new_name")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let summary = args
                .get("summary")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let confidence = args.get("confidence").and_then(|v| v.as_f64());
            let now = memnoth_engine::now_ms();
            mem_supersede(
                surface.engine(),
                &name,
                new_name.as_deref(),
                summary.as_deref(),
                confidence,
                &reason,
                now,
            )
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEM_FORGET,
        call: |args, surface| {
            let name = arg_str(args, "name")?;
            let reason = arg_str(args, "reason")?;
            let now = memnoth_engine::now_ms();
            mem_forget(surface.engine(), &name, &reason, now)
        },
    });

    registry.add(McpTool {
        def: &TOOL_VAULT_HISTORY,
        call: |args, surface| tools_agent::vault_history(surface.engine(), args),
    });

    registry.add(McpTool {
        def: &TOOL_VAULT_ASOF,
        call: |args, surface| {
            let now = memnoth_engine::now_ms();
            tools_agent::vault_asof(surface.engine(), args, now)
        },
    });

    registry.add(McpTool {
        def: &TOOL_MEM_SEARCH_TEAM,
        call: |args, surface| {
            let query = arg_str(args, "query")?;
            tools_agent::mem_search_team(surface.engine(), &query)
        },
    });

    registry.add(McpTool {
        def: &TOOL_VAULT_ASOF_TEAM,
        call: |args, surface| {
            let name = arg_str(args, "name")?;
            let at_ms = arg_opt_i64(args, "at", memnoth_engine::now_ms());
            tools_agent::vault_asof_team(surface.engine(), &name, at_ms)
        },
    });

    registry.add(McpTool {
        def: &TOOL_VAULT_CONTRADICTIONS,
        call: |args, surface| tools_agent::vault_contradictions(surface.engine(), args),
    });

    registry.add(McpTool {
        def: &TOOL_VAULT_INVARIANTS,
        call: |args, surface| tools_agent::vault_invariants(surface.engine(), args),
    });

    registry.add(McpTool {
        def: &TOOL_EVIDENCE_RECEIPT_VERIFY,
        call: |args, surface| {
            let workspace = served_workspace_root(surface.workspace());
            tools_agent::evidence_receipt_verify(args, workspace.as_deref())
        },
    });

    registry.add(McpTool {
        def: &TOOL_VAULT_TOP,
        call: |args, surface| {
            let now = memnoth_engine::now_ms();
            tools_agent::vault_top(surface.engine(), args, now)
        },
    });

    registry.add(McpTool {
        def: &TOOL_VAULT_PROPOSALS,
        call: |args, surface| {
            let now = memnoth_engine::now_ms();
            tools_agent::vault_proposals(surface.engine(), args, now)
        },
    });

    registry.add(McpTool {
        def: &TOOL_NOW,
        call: |_args, _surface| {
            let now = memnoth_engine::now_ms();
            Ok(json!({"now_ms": now, "epoch_ms": now}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_THINK,
        call: |args, _surface| Ok(tools_agent::think(args)),
    });

    registry.add(McpTool {
        def: &TOOL_FS_LIST,
        call: |args, surface| tools_agent::fs_list(args, surface.workspace()),
    });

    registry.add(McpTool {
        def: &TOOL_FS_READ,
        call: |args, surface| tools_agent::fs_read(args, surface.workspace()),
    });

    registry.add(McpTool {
        def: &TOOL_GIT_STATUS,
        call: |_args, surface| tools_agent::git_status(surface.workspace()),
    });

    registry.add(McpTool {
        def: &TOOL_GIT_DIFF,
        call: |args, surface| tools_agent::git_diff(args, surface.workspace()),
    });

    registry.add(McpTool {
        def: &TOOL_GIT_LOG,
        call: |args, surface| tools_agent::git_log(args, surface.workspace()),
    });

    // ── opt-in web research (egress) ─────────────────────────────────────
    // The bodies are synchronous shims over a short-lived runtime; the
    // opt-in and profile gates live in `tools_call` so no alias can reach
    // them without passing the same check as tools/list.
    registry.add(McpTool {
        def: &TOOL_WEB_SEARCH,
        call: |args, _surface| crate::web::web_search(args),
    });
    registry.add(McpTool {
        def: &TOOL_WEB_FETCH,
        call: |args, _surface| crate::web::web_fetch(args),
    });

    // ── coordination surface ─────────────────────────────────────────────
    registry.add(McpTool {
        def: &TOOL_COORD_JOIN,
        call: |args, surface| {
            let name = arg_str(args, "name")?;
            let root = db_parent_display(args);
            let session_id =
                surface
                    .coord()
                    .join(&name, std::process::id() as i32, root.as_str())?;
            Ok(json!({"session_id": session_id}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_HEARTBEAT,
        call: |args, surface| {
            surface.coord().heartbeat(&arg_str(args, "session_id")?)?;
            Ok(json!({"ok": true}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_LEAVE,
        call: |args, surface| {
            surface.coord().leave(&arg_str(args, "session_id")?)?;
            Ok(json!({"ok": true}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_CLAIM,
        call: |args, surface| {
            let sid = arg_str(args, "session_id")?;
            let glob = arg_str(args, "path_glob")?;
            let ttl = args
                .get("ttl_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(1800);
            match surface.coord().claim(&sid, &glob, ttl)? {
                ClaimResult::Granted { claim_id } => {
                    Ok(json!({"granted": true, "claim_id": claim_id}))
                }
                ClaimResult::Refused {
                    holder_session,
                    holder_glob,
                } => Ok(json!({
                    "granted": false,
                    "holder_session": holder_session,
                    "holder_glob": holder_glob,
                })),
            }
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_RELEASE,
        call: |args, surface| {
            surface
                .coord()
                .release(&arg_str(args, "session_id")?, &arg_str(args, "path_glob")?)?;
            Ok(json!({"ok": true}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_STATUS,
        call: |_args, surface| {
            let sessions: Vec<SessionStatus> = surface.coord().status()?;
            Ok(serde_json::to_value(sessions)?)
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_TASK_CREATE,
        call: |args, surface| {
            let title = arg_str(args, "title")?;
            let description = args
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let depends_on = args.get("depends_on").and_then(|v| v.as_str());
            let task_id = surface
                .coord()
                .task_create(&title, description, depends_on)?;
            Ok(json!({"task_id": task_id}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_TASK_CLAIM,
        call: |args, surface| {
            surface
                .coord()
                .task_claim(&arg_str(args, "task_id")?, &arg_str(args, "session_id")?)?;
            Ok(json!({"ok": true}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_TASK_LIST,
        call: |_args, surface| {
            let tasks: Vec<TaskRow> = surface.coord().task_list()?;
            Ok(serde_json::to_value(tasks)?)
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_TASK_COMPLETE,
        call: |args, surface| {
            surface
                .coord()
                .task_complete(&arg_str(args, "task_id")?, &arg_str(args, "session_id")?)?;
            Ok(json!({"ok": true}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_TASK_RELEASE,
        call: |args, surface| {
            surface
                .coord()
                .task_release(&arg_str(args, "task_id")?, &arg_str(args, "session_id")?)?;
            Ok(json!({"ok": true}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_SEND,
        call: |args, surface| {
            let from = arg_str(args, "from_session")?;
            let to = args.get("to_session").and_then(|v| v.as_str());
            let body = arg_str(args, "body")?;
            let message_id = surface.coord().send_message(&from, to, &body)?;
            Ok(json!({"message_id": message_id}))
        },
    });

    registry.add(McpTool {
        def: &TOOL_COORD_INBOX,
        call: |args, surface| {
            let sid = arg_str(args, "session_id")?;
            let include_broadcast = args
                .get("include_broadcast")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let messages: Vec<MessageRow> = surface.coord().inbox(&sid, include_broadcast)?;
            Ok(serde_json::to_value(messages)?)
        },
    });

    // ── code-graph surface ───────────────────────────────────────────────
    registry.add(McpTool {
        def: &TOOL_KG_INDEX,
        // The request's own token, when the stdio dispatcher installed one: an
        // inline `kg_index` then stops at its checkpoints instead of running to
        // the end for a client that has already cancelled. `None` on HTTP and in
        // tests, which is exactly the behaviour before request cancellation.
        call: |args, _surface| {
            crate::kg_index::run_kg_index(args, current_request_token().as_ref())
        },
    });

    registry.add(McpTool {
        def: &TOOL_KG_IMPACT,
        call: |args, _surface| crate::kg_tools::call("kg_impact", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_TRACE,
        call: |args, _surface| crate::kg_tools::call("kg_trace", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_CALLEES,
        call: |args, _surface| crate::kg_tools::call("kg_callees", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_DEF,
        call: |args, _surface| crate::kg_tools::call("kg_def", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_REFS,
        call: |args, _surface| crate::kg_tools::call("kg_refs", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_STATUS,
        call: |args, _surface| crate::kg_tools::call("kg_status", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_EXPLORE,
        call: |args, surface| {
            let mut value = crate::kg_tools::call("kg_explore", args)?;
            if value["resolved"] == json!(false) {
                add_kg_explore_fallbacks(surface.engine(), args, &mut value);
            }
            Ok(value)
        },
    });

    registry.add(McpTool {
        def: &TOOL_KG_SEARCH,
        call: |args, _surface| crate::kg_tools::call("kg_search", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_COVERAGE,
        call: |args, _surface| crate::kg_tools::call("kg_coverage", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_COMMUNITIES,
        call: |args, _surface| crate::kg_tools::call("kg_communities", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_DEAD,
        call: |args, _surface| crate::kg_tools::call("kg_dead", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_UNRESOLVED,
        call: |args, _surface| crate::kg_tools::call("kg_unresolved", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_COMPLEXITY,
        call: |args, _surface| crate::kg_tools::call("kg_complexity", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_CHANGES,
        call: |args, _surface| crate::kg_tools::call("kg_changes", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_DOCTOR,
        call: |args, _surface| crate::kg_tools::call("kg_doctor", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_SERVICES,
        call: |args, _surface| crate::kg_tools::call("kg_services", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_RISK,
        call: |args, _surface| crate::kg_tools::call("kg_risk", args),
    });

    registry.add(McpTool {
        def: &TOOL_KG_WHY,
        call: |args, _surface| crate::kg_tools::call("kg_why", args),
    });

    // Scope registration only, like the agent-session family below: the
    // structural-diff core (`semantic_diff_graphs`) lives in the CLI crate
    // (`src/kg/semdiff.rs` in the workspace root package), and this crate's
    // manifest has no dependency path to it — the server is a standalone
    // crate that reads the CLI graph through `cli_graph`, which exposes
    // per-symbol queries over the one live graph, not a pair of labelled
    // snapshots. The body therefore fails loudly with the bridge it needs
    // instead of pretending to diff.
    registry.add(McpTool {
        def: &TOOL_KG_SEMDIFF,
        call: |args, _surface| kg_semdiff_call(args),
    });

    // ── agent-session surface ────────────────────────────────────────────
    // Scope registration only: the bridge intercepts these calls before the
    // synchronous dispatcher, so a body here would be dead code pretending
    // to run. Failing loudly keeps a future dispatch change from silently
    // executing a stub in place of the bridge.
    registry.add(McpTool {
        def: &TOOL_AGENT_SESSION_NEW,
        call: |_args, _surface| {
            anyhow::bail!(
                "`agent_session_new` is dispatched by the harness bridge, not the synchronous registry"
            )
        },
    });
    registry.add(McpTool {
        def: &TOOL_AGENT_SESSION_CLOSE,
        call: |_args, _surface| {
            anyhow::bail!(
                "`agent_session_close` is dispatched by the harness bridge, not the synchronous registry"
            )
        },
    });
    registry.add(McpTool {
        def: &TOOL_AGENT_PROMPT,
        call: |_args, _surface| {
            anyhow::bail!(
                "`agent_prompt` is dispatched by the harness bridge, not the synchronous registry"
            )
        },
    });
    registry.add(McpTool {
        def: &TOOL_AGENT_WAIT,
        call: |_args, _surface| {
            anyhow::bail!(
                "`agent_wait` is dispatched by the harness bridge, not the synchronous registry"
            )
        },
    });
    registry.add(McpTool {
        def: &TOOL_AGENT_EVENTS,
        call: |_args, _surface| {
            anyhow::bail!(
                "`agent_events` is dispatched by the harness bridge, not the synchronous registry"
            )
        },
    });
    registry.add(McpTool {
        def: &TOOL_AGENT_SET_MODEL,
        call: |_args, _surface| {
            anyhow::bail!(
                "`agent_set_model` is dispatched by the harness bridge, not the synchronous registry"
            )
        },
    });

    registry
}
