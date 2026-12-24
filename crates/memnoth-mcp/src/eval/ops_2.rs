/// **MemoryArena** (`ZexueHe/memoryarena`) — one file per domain, one interdependent task
/// per record.
///
/// The haystack is the task's `backgrounds`: for travel it is the base person's details
/// that every later sub-task must respect, and for formal reasoning it is the per-subtask
/// definitions.
///
/// Shopping and progressive search ship **no** background, because they are genuinely
/// agentic — the agent searches an environment and the memory is what it learned while
/// doing so. Without an environment we cannot produce that memory, and inventing one from
/// the gold answers would be an oracle, so those records are **skipped with a notice** and
/// a run in which every record was skipped is an error. A silently oracle-assisted
/// "MemoryArena score" is the one outcome worse than no score.
fn load_memoryarena(items: &[Value], path: &str) -> Result<Corpus> {
    let domain = crate::gauntlet::ArenaDomain::from_path(path).ok_or_else(|| {
        anyhow::anyhow!(
            "MemoryArena file `{path}` does not name a domain — expected one of {}, {} , {}, {}, {}",
            "bundled_shopping",
            "progressive_search",
            "group_travel_planner",
            "formal_reasoning_math",
            "formal_reasoning_phys"
        )
    })?;

    let mut groups = Vec::new();
    let mut skipped = 0usize;
    for item in items {
        let task = crate::gauntlet::load_memoryarena_task(item, domain)?;
        if task.backgrounds.is_empty() {
            skipped += 1;
            continue;
        }
        let turns: Vec<(String, String)> = task
            .backgrounds
            .iter()
            .map(|b| ("background".to_string(), b.clone()))
            .collect();
        let mut docs = Vec::new();
        push_chunks(&mut docs, &format!("{}-bg", task.task_id), "", &turns);

        let questions = task
            .subtasks
            .iter()
            .zip(task.answers.iter())
            .enumerate()
            .map(|(i, (q, a))| Question {
                question_id: format!("{}-sub{i}", task.task_id),
                text: q.clone(),
                gold: Vec::new(),
                answer: Some(a.clone()),
                question_date: String::new(),
                category: None,
                gold_nuggets: Vec::new(),
                gold_order: Vec::new(),
            })
            .collect();
        groups.push(Group {
            name: format!("{}-{}", domain.name(), task.task_id),
            docs,
            questions,
        });
    }
    if skipped > 0 {
        eprintln!(
            "memnoth: MemoryArena {} — skipped {skipped} task(s) with no background (agentic domains need an environment; no oracle substitution is made)",
            domain.name()
        );
    }
    if groups.is_empty() {
        anyhow::bail!(
            "MemoryArena {} yielded no scorable tasks — this domain is agentic and needs an environment, not a harness",
            domain.name()
        );
    }
    Ok(Corpus {
        dataset: dataset_name(path, &format!("MemoryArena/{}", domain.name())),
        groups,
    })
}
/// **HaluMem** (`IAAR-Shanghai/HaluMem`) — one user per record.
///
/// Only the **dialogue** becomes documents. `memory_points` are the *ground truth* for the
/// extraction and update tasks — ingesting them would hand the reader the answers and turn
/// a hallucination benchmark into a transcription test. Their scoring lives in
/// `gauntlet::HaluTally`, which is per-operation, not per-answer.
///
/// Licence note, recorded where the loader is rather than only in a doc: HaluMem is
/// **CC-BY-NC-ND-4.0** — non-commercial and no-derivatives. Local evaluation is fine;
/// no HaluMem-derived figure should be published in a commercial or modified form.
fn load_halumem(items: &[Value], path: &str) -> Result<Corpus> {
    let mut groups = Vec::new();
    // Kept for the extraction-coverage report below. The users are otherwise fully consumed into
    // documents and questions, but their `memory_points` are the only place the corpus states what
    // *should* have been extracted, so dropping them here would leave the one instrument that
    // measures extraction loss with nothing to measure.
    let mut users: Vec<crate::gauntlet::HaluUser> = Vec::new();
    for item in items {
        let user = crate::gauntlet::load_halumem_user(item)?;
        let mut docs = Vec::new();
        let mut questions = Vec::new();
        for (si, session) in user.sessions.iter().enumerate() {
            let turns: Vec<(String, String)> = session
                .turns
                .iter()
                .map(|s| {
                    (
                        s.speaker.clone().unwrap_or_else(|| "speaker".to_string()),
                        s.text.clone(),
                    )
                })
                .collect();
            let session_id = format!("{}-s{si}", user.uuid);
            push_chunks(
                &mut docs,
                &session_id,
                session.start_time.as_deref().unwrap_or(""),
                &turns,
            );
            for (qi, (question, answer)) in session.questions.iter().enumerate() {
                if answer.trim().is_empty() {
                    continue;
                }
                questions.push(Question {
                    question_id: format!("{session_id}-q{qi}"),
                    text: question.clone(),
                    gold: Vec::new(),
                    answer: Some(answer.clone()),
                    question_date: session.start_time.clone().unwrap_or_default(),
                    category: None,
                    gold_nuggets: Vec::new(),
                    gold_order: Vec::new(),
                });
            }
        }
        let uuid = user.uuid.clone();
        // Taken **before** the QA check: a user that contributes no QA pair still has memory
        // points, and their extraction loss is just as real. Coverage is a property of the
        // corpus, and gating it on a question set would make it depend on which slice was run.
        users.push(user);
        if questions.is_empty() {
            // A user with no QA pair cannot contribute a number; skipping is correct, but
            // a run where every user is skipped must fail rather than report an empty set.
            continue;
        }
        groups.push(Group {
            name: uuid,
            docs,
            questions,
        });
    }
    if groups.is_empty() {
        anyhow::bail!("HaluMem yielded no users with QA pairs");
    }
    // The extraction-loss distribution, measured before anything is ingested. This is the one
    // HaluMem figure that describes the **corpus** rather than our answers — how much of each gold
    // memory point is literally present in the session it was extracted from. It is reported and
    // not scored, because it is a ceiling every system querying this corpus inherits; quoting it
    // as our own accuracy would be a category error, and leaving it unmeasured would hide that
    // ceiling behind whatever our answering score happens to be.
    let cov = crate::gauntlet::extraction_coverage(&users);
    if cov.n > 0 {
        println!(
            "HaluMem extraction coverage: n={} mean={:.3} p50={:.3} p10={:.3} min={:.3} · \
             paraphrased(<0.60)={} ({:.1}%)",
            cov.n,
            cov.mean,
            cov.p50,
            cov.p10,
            cov.min,
            cov.paraphrased,
            cov.paraphrased as f64 / cov.n as f64 * 100.0,
        );
    }
    if cov.distractor_n > 0 {
        println!(
            "  interference points: n={} mean={:.3} — above the primary mean means the extractor \
             is quoting content the benchmark injected specifically to be rejected",
            cov.distractor_n, cov.distractor_mean
        );
    }
    Ok(Corpus {
        dataset: dataset_name(path, "HaluMem"),
        groups,
    })
}
/// BEAM (`Mohammadta/BEAM`, `Mohammadta/BEAM-10M`).
///
/// Each record is one conversation and its probing questions, which makes the group
/// boundary the conversation — the same isolation semantics as LoCoMo, and for the
/// same reason: sharing one vault across conversations would measure a different,
/// much easier task.
///
/// **Gold evidence is empty on purpose.** BEAM scores answers against a *rubric of
/// nuggets*, not against a set of evidence documents, so there is no ground-truth
/// document id to put in `gold`. The retrieval lanes (`any@k`, MRR) therefore have
/// nothing to score and must not be run against this corpus; the E2E lane is the only
/// lane that means anything here, and the nugget judge is its scorer. Leaving the
/// vector empty is what makes that explicit — an empty gold that *looked* full would
/// silently produce a recall of 0.
fn load_beam(items: &[Value], path: &str) -> Result<Corpus> {
    let mut groups = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let size = item
            .get("chat_size")
            .and_then(crate::gauntlet::scalar_string)
            .unwrap_or_else(|| "1M".to_string());
        let conv = crate::gauntlet::load_beam_record(item, &size, idx)?;

        let turns: Vec<(String, String)> = conv
            .turns
            .iter()
            .map(|s| {
                (
                    s.speaker.clone().unwrap_or_else(|| "speaker".to_string()),
                    s.text.clone(),
                )
            })
            .collect();
        let mut docs = Vec::new();
        push_chunks(&mut docs, &conv.conversation_id, "", &turns);

        let mut questions = Vec::new();
        for q in &conv.questions {
            // The gold "answer" for a rubric question is the nugget list; for an
            // ordering question it is the gold sequence. Both are rendered into the
            // one string field the E2E lane carries, because that is what a judge is
            // given on the other benchmarks too.
            let gold_text = if !q.gold_order.is_empty() {
                q.gold_order.join(" -> ")
            } else {
                q.nuggets.join("; ")
            };
            if gold_text.trim().is_empty() {
                // A question with no rubric cannot be scored. Skipping it would
                // shrink the benchmark silently, so this is an error.
                anyhow::bail!(
                    "BEAM question {} carries no rubric nuggets and no gold order",
                    q.question_id
                );
            }
            questions.push(Question {
                question_id: q.question_id.clone(),
                text: q.question.clone(),
                gold: Vec::new(),
                answer: Some(gold_text),
                question_date: String::new(),
                category: Some(BEAM_CATEGORY_BASE + q.ability.index()),
                // The structured rubric, carried through **instead of** being flattened.
                // `answer` above keeps a human-readable rendering so the failure listing and
                // the hypotheses artifact stay legible; these are what the scorer reads.
                gold_nuggets: q.nuggets.clone(),
                gold_order: q.gold_order.clone(),
            });
        }
        if questions.is_empty() {
            anyhow::bail!(
                "BEAM conversation {} carried no probing questions",
                conv.conversation_id
            );
        }
        groups.push(Group {
            name: format!("{}-{}", conv.chat_size, conv.conversation_id),
            docs,
            questions,
        });
    }
    if groups.is_empty() {
        anyhow::bail!("BEAM dataset yielded no conversations");
    }
    Ok(Corpus {
        dataset: dataset_name(path, "BEAM"),
        groups,
    })
}
/// Split one session's turns into dated documents.
///
/// Every chunk carries the session's date header, because the date is read from the first
/// line of a retrieved item (`session_date`) and the reader needs it on each one: a
/// timeline that is only visible on the first passage of a session is not a timeline.
///
/// Chunk ids are `{session_id}@p{n}` where `n` is the chunk's position **in the original
/// turn order**, so ids are stable across runs and a skipped empty window cannot renumber
/// the chunks behind it. [`evidence_base`] maps them back, which is what keeps `any@k` a
/// session-level metric.
fn push_chunks(docs: &mut Vec<Doc>, session_id: &str, date: &str, turns: &[(String, String)]) {
    let per = chunk_turns();
    if per == 0 || turns.len() <= per {
        let body = doc_text(turns.iter().cloned());
        if body.trim().is_empty() {
            return;
        }
        docs.push(Doc {
            id: session_id.to_string(),
            text: with_session_date(date, body),
        });
        return;
    }
    for (n, window) in turns.chunks(per).enumerate() {
        let body = doc_text(window.iter().cloned());
        if body.trim().is_empty() {
            continue;
        }
        docs.push(Doc {
            id: format!("{session_id}@p{n}"),
            text: with_session_date(date, body),
        });
    }
}
/// LoCoMo: one group per conversation. Evidence ids are `D{session}:{turn}`, so
/// the session number is the evidence id `{sample_id}-s{NN}`.
fn load_locomo(items: &[Value], path: &str) -> Result<Corpus> {
    let mut groups = Vec::new();
    let mut skipped_adversarial = 0usize;
    for conv in items {
        let sample_id = conv
            .get("sample_id")
            .and_then(Value::as_str)
            .unwrap_or("conv-unknown")
            .to_string();
        let Some(blob) = conv.get("conversation").and_then(Value::as_object) else {
            continue;
        };
        let mut session_nums: Vec<u32> = blob
            .keys()
            .filter_map(|k| k.strip_prefix("session_"))
            .filter(|s| !s.ends_with("_date_time"))
            .filter_map(|s| s.parse().ok())
            .collect();
        session_nums.sort_unstable();

        let mut docs = Vec::new();
        for num in &session_nums {
            let turns = match blob
                .get(&format!("session_{num}"))
                .and_then(Value::as_array)
            {
                Some(t) => t,
                None => continue,
            };
            let turns: Vec<(String, String)> = turns
                .iter()
                .filter_map(|t| {
                    let text = t.get("text").and_then(Value::as_str)?;
                    let speaker = t
                        .get("speaker")
                        .and_then(Value::as_str)
                        .unwrap_or("speaker");
                    Some((speaker.to_string(), text.to_string()))
                })
                .collect();
            let date = blob
                .get(&format!("session_{num}_date_time"))
                .and_then(Value::as_str)
                .unwrap_or("");
            // LoCoMo's gold evidence is a whole session (`D12:3` -> session 12), so the
            // session id has to survive chunking as the base of every chunk id — which is
            // what `evidence_base` unwraps on the way back.
            push_chunks(&mut docs, &format!("{sample_id}-s{num:02}"), date, &turns);
        }

        let mut questions = Vec::new();
        for qa in conv
            .get("qa")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            // Category 5 is the adversarial/no-evidence lane: it expects an
            // abstention: its `adversarial_answer` is plausibly wrong, so both
            // reference harnesses exclude it from the headline. This release
            // does carry `evidence` on cat-5 rows (the turn that contradicts
            // the premise) — retrieving it is a different measurement, not an
            // answer, which is exactly why it stays excluded here too.
            if qa.get("category").and_then(Value::as_u64) == Some(5) {
                skipped_adversarial += 1;
                continue;
            }
            let Some(text) = qa.get("question").and_then(Value::as_str) else {
                continue;
            };
            let gold: Vec<String> = qa
                .get("evidence")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str())
                // `D12:3` -> session 12
                .filter_map(|e| e.strip_prefix('D'))
                .filter_map(|e| e.split(':').next())
                .filter_map(|n| n.parse::<u32>().ok())
                .map(|n| format!("{sample_id}-s{n:02}"))
                .collect();
            if gold.is_empty() {
                continue;
            }
            questions.push(Question {
                // Synthesised, not from the file: LoCoMo's release has no per-question
                // id. Indexed *after* the adversarial rows were skipped, so the id is a
                // stable function of the retained question order and re-loading the
                // same file always yields the same ids.
                question_id: format!("{sample_id}-q{}", questions.len()),
                text: text.to_string(),
                gold,
                answer: qa.get("answer").and_then(Value::as_str).map(str::to_string),
                // LoCoMo's release carries no per-question date. Left empty rather than
                // borrowed from the session dates: a wrong anchor is worse than none, and
                // the reference protocol for this dataset does not supply one either.
                question_date: String::new(),
                category: qa.get("category").and_then(Value::as_u64).map(|c| c as u32),
                gold_nuggets: Vec::new(),
                gold_order: Vec::new(),
            });
        }

        if !docs.is_empty() && !questions.is_empty() {
            groups.push(Group {
                name: sample_id,
                docs,
                questions,
            });
        }
    }
    if groups.is_empty() {
        anyhow::bail!("LoCoMo shape matched but produced no groups");
    }
    if skipped_adversarial > 0 {
        println!(
            "LoCoMo: excluded {skipped_adversarial} category-5 (adversarial) rows — they expect an \
             abstention, so they carry no retrieval gold"
        );
    }
    Ok(Corpus {
        dataset: dataset_name(path, "LoCoMo"),
        groups,
    })
}
/// LongMemEval-S: each question carries its own haystack, so each is a group —
/// that isolation is the benchmark's, not a convenience of this harness.
fn load_longmemeval(items: &[Value], path: &str) -> Result<Corpus> {
    let mut groups = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let Some(question) = item.get("question").and_then(Value::as_str) else {
            continue;
        };
        let gold: Vec<String> = item
            .get("answer_session_ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if gold.is_empty() {
            continue;
        }
        let ids = item.get("haystack_session_ids").and_then(Value::as_array);
        let sessions = item.get("haystack_sessions").and_then(Value::as_array);
        let (Some(ids), Some(sessions)) = (ids, sessions) else {
            continue;
        };
        let dates = item.get("haystack_dates").and_then(Value::as_array);
        let mut docs = Vec::new();
        for (i, session) in sessions.iter().enumerate() {
            let Some(id) = ids.get(i).and_then(Value::as_str) else {
                continue;
            };
            let turns: Vec<(String, String)> = session
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| {
                    let content = t.get("content").and_then(Value::as_str)?;
                    let role = t.get("role").and_then(Value::as_str).unwrap_or("turn");
                    Some((role.to_string(), content.to_string()))
                })
                .collect();
            let date = dates
                .and_then(|d| d.get(i))
                .and_then(Value::as_str)
                .unwrap_or("");
            push_chunks(&mut docs, id, date, &turns);
        }
        if docs.is_empty() {
            continue;
        }
        groups.push(Group {
            name: format!("q{idx:04}"),
            docs,
            questions: vec![Question {
                question_id: item
                    .get("question_id")
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| v.to_string())
                    })
                    .unwrap_or_else(|| format!("lme-idx-{idx}")),
                text: question.to_string(),
                gold,
                // **Not `as_str`.** 32 of the official 500 gold answers are JSON *integers*,
                // not strings, and `and_then(Value::as_str)` silently returns `None` for
                // them — after which the job builder skips the question for having no gold
                // answer. The effect was invisible in the header (it reads `asked=` fewer
                // than the group count) and it **biased the score upward**: the
                // integer-answer questions are almost all `temporal-reasoning` duration or
                // interval questions, which are this lane's weakest class, so a run that
                // dropped them was reporting a number the full 500-question set does not
                // support. Any JSON scalar is a valid gold answer; render it and keep it.
                answer: item.get("answer").map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                }),
                // The reference prompt's "Today's date is {question_date}", taken from
                // the dataset and converted to its human form.
                question_date: item
                    .get("question_date")
                    .and_then(Value::as_str)
                    .map(human_question_date)
                    .unwrap_or_default(),
                // Carried as a **label only** — never consulted to pick a prompt, an arm or
                // a budget. It is what makes the per-class table and the
                // `single-session-assistant` gate possible at all: without it the run can
                // only report an aggregate, and an aggregate of 70.0% concealed both a
                // 35.7% class and a 92.9% class that imply opposite fixes.
                category: item
                    .get("question_type")
                    .and_then(Value::as_str)
                    .and_then(lme_category),
                gold_nuggets: Vec::new(),
                gold_order: Vec::new(),
            }],
        });
    }
    if groups.is_empty() {
        anyhow::bail!("LongMemEval shape matched but produced no groups");
    }
    Ok(Corpus {
        dataset: dataset_name(path, "LongMemEval-S"),
        groups,
    })
}
/// Legacy flat shape: one gold document per question, built from its answer.
fn load_flat(items: &[Value], path: &str) -> Result<Corpus> {
    let mut docs = Vec::new();
    let mut questions = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let Some(question) = item.get("question").and_then(Value::as_str) else {
            continue;
        };
        let Some(answer) = item.get("answer").and_then(Value::as_str) else {
            continue;
        };
        let id = format!("answer-{idx:04}");
        docs.push(Doc {
            id: id.clone(),
            text: answer.to_string(),
        });
        questions.push(Question {
            question_id: format!("flat-q{}", questions.len()),
            text: question.to_string(),
            gold: vec![id],
            answer: Some(answer.to_string()),
            question_date: String::new(),
            category: None,
            gold_nuggets: Vec::new(),
            gold_order: Vec::new(),
        });
    }
    if docs.is_empty() {
        anyhow::bail!(
            "flat dataset yielded no documents — refusing to publish a recall number computed over nothing"
        );
    }
    Ok(Corpus {
        dataset: dataset_name(path, "flat question/answer"),
        groups: vec![Group {
            name: "flat".to_string(),
            docs,
            questions,
        }],
    })
}
/// Everything a reader needs in order to **re-run** a measurement, as one object.
///
/// Tier 3's last clause is "reproducible code/results", and a figure pasted out of a
/// terminal is neither: the reader cannot tell which knobs were set, which revision of
/// the dataset was loaded, or which commit produced it. A silently revised dataset is
/// the nastiest case, because the re-run *succeeds* and returns a different number under
/// the same name.
///
/// Two rules the shape enforces:
///
/// - **The dataset is identified by hash, not by path.** A path is a location; the hash
///   is the measurement's input.
/// - **Configuration is captured as a set, not as a list of remembered knobs.** Every
///   `MEMNOTH_*` variable present in the environment is recorded, so a knob that gets
///   added later appears in future reports without anyone updating this function —
///   which is exactly how a report drifts away from the run it describes.
///
/// API keys are recorded **as booleans only**. A report is meant to be committed.
///
/// That promise was broken by the blanket `MEMNOTH_*` capture itself: `MEMNOTH_E2E_KEYS` is a
/// comma-joined list of *live* Kilo keys, it is `MEMNOTH_`-prefixed, and so it was written in
/// cleartext into `e2e-reports/*.json` on every run of the loop — nine report files, five keys
/// each. `provenance_value` is the gate; see `is_secret_env`.
fn run_provenance(dataset: &str) -> Value {
    let bytes = std::fs::metadata(dataset).map(|m| m.len()).unwrap_or(0);
    let git = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    let config: serde_json::Map<String, Value> = std::env::vars()
        .filter(|(k, _)| k.starts_with("MEMNOTH_"))
        .map(|(k, v)| {
            let recorded = provenance_value(&k, &v);
            (k, recorded)
        })
        .collect();
    json!({
        "generated_at_ms": memnoth_engine::now_ms(),
        "git_rev": git,
        "dataset": {
            "path": dataset,
            "bytes": bytes,
            "sha256": sha256_file(dataset),
        },
        "config": config,
        "secrets_present": {
            "kilo": std::env::var("KILOCODE_API_KEY").map(|v| !v.trim().is_empty())
                .unwrap_or(false),
            "gemini": std::env::var("GEMINI_API_KEY").map(|v| !v.trim().is_empty())
                .unwrap_or(false),
        },
    })
}
/// The reader call, with the truncation retry.
///
/// A `length` finish is not a memory result — it is the budget losing a race with the
/// model's scratch work — so it is retried at double the budget rather than recorded.
/// Without this, every enumerated LoCoMo question scored as an abstention the memory
/// did not cause. The retry is bounded (3 attempts, ceiling `MEMNOTH_E2E_READER_MAX`)
/// so a genuinely broken call still fails loudly instead of looping.
/// The reader's output-token budget, shared by both providers.
///
/// One knob for both paths on purpose: the budget is a property of the *reader role* (the
/// answer contract asks for scratch work plus an answer, on top of an evidence block), not of
/// whichever provider happens to serve it — and a Gemini run that silently used half the
/// budget of an otherwise identical kilo run would look like a provider difference when it is
/// a configuration difference.
fn e2e_reader_budget() -> u32 {
    std::env::var("MEMNOTH_E2E_READER_TOKENS")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| *n >= 256)
        .unwrap_or(4096)
}
/// Evidence ordering for the reader: `oldest` (default) or `newest`.
///
/// WHY THIS IS A KNOB AND NOT A CONSTANT. The published LongMemEval answer prompt hands the
/// model its memories **sorted newest-first** ("Memories (sorted newest-first, grouped by
/// date)"), while this lane has always assembled them oldest-first under date headings. The
/// two orders trade different question classes against each other: newest-first puts the
/// *current* value of an updated fact before its superseded one, which is exactly what
/// `knowledge-update` scores; oldest-first puts the whole causal run of a topic in reading
/// order, which is what counting and temporal-interval questions like. Neither dominates on
/// argument, so it is measured rather than assumed — and the answer contract is told which
/// order it got, because an instruction that describes the evidence wrongly is worse than
/// no instruction. `MEMNOTH_E2E_ORDER=newest` flips it.
fn e2e_newest_first() -> bool {
    matches!(
        std::env::var("MEMNOTH_E2E_ORDER")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "newest" | "newest-first" | "desc" | "reverse"
    )
}
/// The reader pool for whichever provider is active. One entry point, so the reader loop
/// cannot iterate one provider's model list while calling the other's — which is how the
/// banner came to name a model that was never called.
fn e2e_reader_pool() -> Vec<String> {
    if e2e_reader_provider() == "gemini" {
        e2e_gemini_models()
    } else {
        e2e_models()
    }
}
