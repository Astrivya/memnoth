//! Evidence harness: retrieval recall, latency percentiles, and context tax —
//! measured against the **shipping code**, so a published number cannot drift
//! from the server that produced it.
//!
//! Run with:
//!
//! ```text
//! cargo test -p memnoth-mcp --lib -- --ignored evidence --nocapture
//! ```
//!
//! Measurements, in the order the leaderboard's evidence axis ranks them:
//!
//! 1. **Retrieval recall** — evidence recall over a haystack, reported as
//!    `any@k` (the gold session is somewhere in the top *k*; the convention
//!    LongMemEval retrieval runs use) and `all@k` (every gold session is), plus
//!    MRR. Reported **with and without** the rerank pass, because a reranker that
//!    does not move recall is decoration and the honest thing to do with that
//!    result is publish it.
//! 2. **Latency** — p50 / p95 / p99 for search and for a write, so the
//!    performance axis stops being a design claim.
//! 3. **Context tax** — tokens to carry the whole corpus in prompt versus
//!    (profile schema + retrieved payload). This is the number rivals publish
//!    (1.9K / ~7K / 11.6K / 170 tokens) and the one a host actually pays.
//!
//! ## Datasets, and what these numbers are not
//!
//! Three corpora, one instrument — every document is written to disk and reaches
//! the vault through the same `mem_ingest` tool a host would call, then answered
//! through the same `mem_search` path. Nothing here bypasses the tool layer:
//!
//! - **built-in synthetic** (default) — a regression baseline on a haystack this
//!   repo generates, so a retrieval change cannot land unnoticed.
//! - **LoCoMo** (`MEMNOTH_EVIDENCE_DATASET=…/locomo10.json`) — 10 conversations,
//!   each conversation's sessions the haystack for that conversation's questions.
//!   Ground truth is the session named by each question's `evidence` dialogue
//!   ids. Category 5 (adversarial) is **excluded**, the same way the reference
//!   harnesses exclude it: those rows expect an abstention and have no evidence,
//!   so they score 0 by construction and would drag a headline number.
//! - **LongMemEval-S** (`…/longmemeval_s_cleaned.json`) — each question carries
//!   its own haystack of sessions, which is the benchmark's isolation semantics,
//!   so each becomes its own group. Ground truth is `answer_session_ids`.
//!
//! `MEMNOTH_EVIDENCE_GROUPS` caps how many groups run (the fast inner loop);
//! a published figure must name whether it was the cap or the full set.
//!
//! Retrieval recall and latency need **no model** — "was the gold session in the
//! top k?" is judge-free. That is deliberate: it is the half of these benchmarks
//! that can be run and re-run in seconds, and it is the half that found the two
//! real defects the first run reported. End-to-end QA scoring needs an LLM judge
//! and belongs to `research/memory-benchmarks`; this module does not claim it.

#![cfg(test)]
use anyhow::{Context, Result};
use memnoth_coord::Coord;
use memnoth_engine::{EntityKind, MemoryEngine};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;
// ============================================================================
// E2E QA lane — question → retrieved context → fixed LLM → fixed judge.
//
// Retrieval recall is necessary but not sufficient: a host consumes *answers*.
// This lane closes the loop over the same corpora, and its honesty rules are
// stricter than its scoring: the model, prompts, temperature and judge are
// fixed and named in the output; the retrieval budget is stated; a question
// whose gold answer is unavailable scores nothing rather than guessing. If
// `KILOCODE_API_KEY` (or legacy `KILO_API_KEY`) is unset, the lane reports
// NOT-RUN with the reason instead of inventing a number.
// ============================================================================

// --- Immutable eval manifest: the publishable-result gate -------------------
//
// A number pasted out of a terminal is not a result: it is a claim to strangers
// that cannot be checked unless the run carries the exact input bytes, the
// reader and judge that produced it, the temperature, the sampling frame and
// trial count, the per-task cost and failures, and the date it was observed.
// The manifest below is that record, and `guard_publishable_manifest` refuses
// to emit a report missing any part of it.
//
// It is built once from typed arguments and frozen as JSON — there is no path
// that edits a field after construction. Config is captured through
// `provenance_value`, the same redactor `run_provenance` uses, so the cleartext
// key that once leaked into reports cannot reappear here.

/// Behavioural tests for the manifest validator. These run in `--lib`; the
/// integration test in `tests/eval_manifest.rs` pins the field set at source
/// level so this list cannot shrink unnoticed.
#[cfg(test)]
mod eval_manifest_tests;
use std::sync::atomic::Ordering;
/// Tests for the answer-side plumbing, which is where a silent mistake costs the most:
/// every one of these functions sits between a correct answer and the count of it.
#[cfg(test)]
mod answer_side_tests;
/// Tests for the window-session recorder — the instrument that decides whether a miss was
/// retrieval or the reader, and therefore the one place where a wrong unit is a wrong diagnosis.
#[cfg(test)]
mod window_session_tests;
// One reader call against the selected provider — the **single** dispatch point.
//
// Factored out of the answer loop because the multi-session map stage has to use the
// *same* provider, model, key rotation and token budget as the final answer. A map pass
// that quietly ran on a different model or key would make the extract and the answer
// incomparable, and the provider is already a measured variable (`e2e_reader_provider`),
// so the two paths must not be able to drift apart.
// ---------------------------------------------------------------------------
// Reader transport retries
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------
// The multi-session map stage
//
// WHY THIS EXISTS, in one measurement: `multi-session` is 133 of LongMemEval's 500
// questions and it is our weakest class (57.9% end-to-end), while the *retrieval* under it
// is not the problem. A single flat context is. The reader gets one budget: the first few
// sessions fill it, the per-session cap spreads what is left, and the loop then `break`s —
// so a question whose facts sit in six sessions is answered from two or three of them, and
// the sessions that were never shown cannot be reasoned over by any prompt.
//
// The fix changes the *shape* of the read rather than the prompt: read each session on its
// own (map), then answer once over the compact extracts plus the raw evidence (reduce).
// The extracts are small enough that the reduce call can hold what the flat call could not.
//
// The gate is **structural** — how many distinct sessions carry evidence — and never the
// loader's `category`, because a question-type label is an oracle and using one would make
// our number incomparable with the published table.

// Reader errors are counted rather than folded into abstentions.
//
// **This counter exists because of a smoke run that scored 0/6 with 100% abstentions and
// looked like a memory failure.** It was the reader: the named model returned 404 for
// every question, the per-call error was swallowed into an abstention, and the only trace
// was a suspiciously fast `model p50 24 ms`. A reader that cannot speak is not a memory
// that cannot remember, and the two must never be added into one number.

// `rubric_items` is the number of nuggets the question is scored against, and it is passed in
// rather than looked up so the contract cannot disagree with the scorer: `0` means "not a rubric
// question", which is every LoCoMo, LongMemEval and agentic question, so this addition is
// unreachable for them and cannot move a figure already in the ledger.
// ============================================================================================
// The LongMemEval per-class contract
// ============================================================================================
//
// WHY THIS EXISTS, MEASURED. LongMemEval is the one benchmark where the rival comparison is fully
// like-for-like — same 500 questions, same class counts (78/133/56/30/70/133) — and we are 20.4 pp
// behind mem0's published `top_200` = 455/500. Read against our full 500-question run, the deficit is
// **102 questions and three classes carry 88 % of it**:
//
//     multi-session              133  ours 50.4 %  theirs 83.5 %   -> +44.0 Q (to 95 %: +60)
//     temporal-reasoning         133  ours 72.9 %  theirs 94.7 %   -> +29.0 Q (to 95 %: +30)
//     single-session-preference   30  ours 30.0 %  theirs 93.3 %   -> +19.0 Q (to 95 %: +20)
//     single-session-user         70  ours 87.1 %  theirs 95.7 %   -> +6.0 Q
//     knowledge-update            78  ours 88.5 %  theirs 91.0 %   -> +2.0 Q
//     single-session-assistant    56  ours 89.3 %  theirs 92.9 %   -> +2.0 Q
//
// Before these clauses, LongMemEval received the **generic** `E2E_ANSWER_SYSTEM` plus whichever
// family-agnostic clauses happened to match the question's wording. There was no per-class contract at
// all — while the reference answerer is a ~200-line rulebook with numbered procedures per class, tuned
// against exactly the failure modes above. The three clauses below port the **general mechanisms** from
// that rulebook.
//
// WHAT IS DELIBERATELY *NOT* PORTED, AND WHY. The reference prompt also contains rules that are answer
// keys for this specific question set rather than general instructions — verbatim examples include
// `"chandelier counts as jewelry"`, `"Potlucks/feasts/birthday parties count as dinner parties (BBQ
// doesn't)"`, `"Starting a *diorama project* ... EXPLICITLY COUNTS AS working on that model kit"` and
// `"If you don't have chords for a song (but have notes), output the notes"`. Those are memorised
// rubric answers, not rules about answering, and copying them would inflate our number by fitting the
// same 500 questions the rival fitted. It would also make the result non-replicable on any other set,
// which is the definition of the metric not meaning what it claims. The same judgment applies to the
// judge-side leniency later: matching the *protocol* is legitimate, borrowing its *answers* is not.

// ============================================================================================
// The atomic-fact pre-pass (`MEMNOTH_E2E_FACTS`)
// ============================================================================================
//
// WHY THIS IS THE STEP THAT MATTERS. The rival store is ~200 **short, dated, atomic facts** per query,
// LLM-extracted from the conversation with the user's own wording and no assistant text, reconciled
// against their neighbours, and returned at a mean of ~6.7-6.9 K tokens — about **130 characters per
// item**. Ours is `mem_search` over the vault's extraction-derived entity text at **~680 characters per
// item** with the verbatim path off by default. At the same 200-item depth, 680-character units hold
// roughly a fifth as many distinct facts as 130-character ones, and a multi-session question needs two
// facts that live in two different conversations — which is why that class is 33 points behind while the
// three single-session classes are 2-6 points behind. No prompt clause can recover a fact whose unit
// never made it into the window, so this is the only change in the plan that can plausibly reach their
// 83.5 % on `multi-session`.
//
// The measurements that shaped it, all recorded before it was written:
//   * `s3-pack29` (BEAM, 28 839 tokens delivered) scored **33.75 %** against `sc2-cap`'s 41.25 % at
//     6 801 tokens - 4.2x the context and 7.5 pp worse. So this is emphatically **not** "ask for more
//     tokens": it is the same token budget spent on smaller, more numerous, better-targeted units.
//   * `sc2-rec` (a tail of the conversation appended) scored 27.50 %. Volume without targeting is a loss.

#[cfg(test)]
/// The judge's verdict is a tri-state, and these pin the two things that used to be
/// indistinguishable from a "no": a verdict we could not read, and the same verdict spelled the
/// way a model actually spells it.
mod judge_verdict_tests;
mod loader_tests {
    use super::*;

    /// The loader must read both real dataset shapes and refuse anything else,
    /// because a silently different corpus is a silently different number.
    #[test]
    fn dataset_shapes_are_detected_by_their_fields() {
        let locomo = json!([{
            "sample_id": "conv-26",
            "conversation": {
                "session_1": [
                    {"speaker": "Caroline", "dia_id": "D1:1", "text": "Hey Mel!"},
                    {"speaker": "Mel", "dia_id": "D1:2", "text": "Hi!"}
                ],
                "session_1_date_time": "1:56 pm on 8 May, 2023",
                "session_2": [{"speaker": "Mel", "dia_id": "D2:1", "text": "About the group"}]
            },
            "qa": [
                {"question": "When did Caroline go?", "answer": "7 May 2023", "evidence": ["D1:3"], "category": 2},
                {"question": "An adversarial one", "answer": "no answer", "evidence": [], "category": 5}
            ]
        }]);
        let corpus = load_locomo(locomo.as_array().unwrap(), "locomo10.json").unwrap();
        assert_eq!(corpus.groups.len(), 1);
        assert_eq!(corpus.docs(), 2);
        // The category-5 row is excluded, so one question survives.
        assert_eq!(corpus.questions(), 1);
        assert_eq!(corpus.groups[0].questions[0].gold, vec!["conv-26-s01"]);
        assert!(corpus.groups[0].docs[0].text.contains("Caroline: Hey Mel!"));

        let lme = json!([{
            "question_id": "e47becba",
            "question": "What degree did I graduate with?",
            "answer": "Business Administration",
            "answer_session_ids": ["answer_280352e9"],
            "haystack_session_ids": ["sharegpt_yywfIrx_0", "other_1"],
            "haystack_dates": ["2023/05/20 (Sat) 02:21", "2023/05/21 (Sun) 03:00"],
            "haystack_sessions": [
                [{"role": "user", "content": "I graduated with a degree in Business Administration."}],
                [{"role": "user", "content": "Unrelated chatter about the weather."}]
            ]
        }]);
        let corpus =
            load_longmemeval(lme.as_array().unwrap(), "longmemeval_s_cleaned.json").unwrap();
        assert_eq!(corpus.groups.len(), 1);
        assert_eq!(corpus.docs(), 2);
        assert_eq!(
            corpus.groups[0].questions[0].gold,
            vec!["answer_280352e9".to_string()]
        );

        // An unrecognised shape is an error, never a silent empty corpus.
        assert!(load_dataset_from(json!([{"unexpected": 1}])).is_err());
    }

    /// **AMA-Bench's record shape, end to end** — the shape that silently measured nothing.
    ///
    /// Two things had to be true for this benchmark to be runnable at all, and neither was: a
    /// turn-shaped object (`{turn_idx, action, observation}`) had no `kind`/`type`/`role`, so the
    /// trace loader errored out; and the questions live under `qa_pairs`, so a trace that *did*
    /// load carried zero questions and finished as a clean 0-of-0.
    #[test]
    fn ama_bench_expands_turns_and_reads_qa_pairs() {
        let ama = json!([{
            "episode_id": 30,
            "task": "Baba Is You-style rule-manipulation grid puzzle",
            "task_type": "babaisai",
            "domain": "Game",
            "trajectory": [
                {"turn_idx": 0, "action": "left", "observation": "Active rules:\nbaba is you"},
                {"turn_idx": 1, "action": "up", "observation": "rule `win` 1 step to the left"}
            ],
            "qa_pairs": [
                {"question": "Which direction did the agent move first?", "answer": "left",
                 "type": "openend", "question_uuid": "abc-1"},
                {"question": "How many rules were active?", "answer": "1",
                 "type": "mcq", "question_uuid": "abc-2"}
            ]
        }]);
        let corpus = load_trajectory(ama.as_array().unwrap(), "open_end_qa_set.jsonl").unwrap();
        assert_eq!(corpus.groups.len(), 1);
        // Two turns → **four** steps: a turn-shaped object becomes an action and an observation,
        // because that pair is the structure the AMA recipe retrieves along. Collapsing it would
        // keep every word and lose the causality.
        assert_eq!(corpus.docs(), 4);
        let docs: Vec<&str> = corpus.groups[0]
            .docs
            .iter()
            .map(|d| d.text.as_str())
            .collect();
        assert!(docs[0].contains("action: left"), "{:?}", docs[0]);
        assert!(
            docs[1].contains("observation: Active rules"),
            "{:?}",
            docs[1]
        );
        assert!(docs[2].contains("action: up"), "{:?}", docs[2]);
        // The expansion must not let a turn's two steps collide on a document id — a duplicate id
        // would ingest one over the other and score the run against half a trace.
        let mut ids: Vec<&str> = corpus.groups[0]
            .docs
            .iter()
            .map(|d| d.id.as_str())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 4);
        // Questions, and the class that the leaderboard slices by.
        assert_eq!(corpus.questions(), 2);
        assert_eq!(corpus.groups[0].questions[0].question_id, "abc-1");
        assert_eq!(
            corpus.groups[0].questions[0].answer.as_deref(),
            Some("left")
        );
        assert_eq!(
            corpus.groups[0].questions[0].category,
            Some(AMA_CATEGORY_BASE)
        );
        assert_eq!(class_label(AMA_CATEGORY_BASE), "babaisai");
        assert_eq!(ama_category("Baba Is You"), None);
        assert_eq!(ama_category("swebench"), Some(AMA_CATEGORY_BASE + 4));
    }

    fn load_dataset_from(v: Value) -> Result<Corpus> {
        let first = v
            .as_array()
            .and_then(|a| a.first())
            .cloned()
            .unwrap_or(Value::Null);
        if first.get("haystack_sessions").is_some() {
            load_longmemeval(v.as_array().unwrap(), "x")
        } else if first.get("conversation").is_some() && first.get("qa").is_some() {
            load_locomo(v.as_array().unwrap(), "x")
        } else {
            load_flat(v.as_array().unwrap(), "x")
        }
    }

    /// The doc id a retrieved name maps back to is the whole ground-truth
    /// contract: `mem_ingest` names the file entity by its path.
    #[test]
    fn a_retrieved_path_maps_back_to_its_evidence_id() {
        assert_eq!(doc_id_of("conv-26-s01.md"), "conv-26-s01");
        assert_eq!(doc_id_of("answer_280352e9.md"), "answer_280352e9");
        assert_eq!(doc_id_of("nested/dir/doc.md"), "doc");
        assert_eq!(doc_id_of("no-extension"), "no-extension");
    }

    /// The tier verdict, which is the code that decides whether a tier may be claimed.
    ///
    /// Six properties, each of which this project has got wrong at least once in prose:
    /// a capped run claiming a tier, a target compared against a sweep depth, a target
    /// quoted above its own ceiling, and a benchmark whose family was guessed. The
    /// synthetic numbers below are chosen to sit **exactly** on the boundaries, because a
    /// boundary is where a `>=` becomes a `>` without anyone noticing.
    #[test]
    fn the_tier_verdict_refuses_to_overclaim() {
        let arm = |name: &'static str, any1: f64, any5: f64, any10: f64| ArmMetrics {
            name,
            any1,
            any5,
            any10,
        };
        let now = [arm("F bm25_graph", 63.4, 88.6, 93.6)];

        // 1. Every target missing, and the two that sit above the ceiling flagged.
        let lines = tier_verdict("locomo", 10, false, &now);
        let text = lines.join("\n");
        assert!(
            text.contains("ceiling (best any@10 over 1 arms) 93.6%"),
            "{text}"
        );
        assert!(text.contains("MISS"), "{text}");
        assert!(
            text.matches("[UNREACHABLE by reranking]").count() >= 2,
            "any@5 >= 95 and any@1 >= 95 are both above a 93.6 ceiling, so both must be \
             flagged unreachable rather than merely missed: {text}"
        );

        // 2. A target is MET exactly at the boundary, not only strictly above it.
        let exact = tier_verdict("locomo", 10, false, &[arm("x", 95.0, 95.0, 98.0)]);
        let text = exact.join("\n");
        assert!(!text.contains("MISS"), "exactly on target is MET: {text}");
        assert!(!text.contains("UNREACHABLE"), "{text}");

        // 3. The best arm per metric is chosen per metric, not once for the whole row.
        let split = tier_verdict(
            "locomo",
            10,
            false,
            &[
                arm("wide", 60.0, 99.0, 99.0),
                arm("narrow", 96.0, 61.0, 99.0),
            ],
        )
        .join("\n");
        assert!(
            split.contains("(wide"),
            "any@5 must be credited to the wide arm: {split}"
        );
        assert!(
            split.contains("(narrow"),
            "any@1 must be credited to the narrow arm: {split}"
        );

        // 4. A depth sweep is not a target measurement.
        let swept = tier_verdict("locomo", 20, false, &now).join("\n");
        assert!(
            swept.contains("WITHHELD") && swept.contains("top_k=20"),
            "{swept}"
        );

        // 5. A capped run may not claim a tier, however good the numbers look.
        let capped =
            tier_verdict("longmemeval", 10, true, &[arm("x", 99.0, 99.0, 99.0)]).join("\n");
        assert!(capped.contains("SAMPLED RUN"), "{capped}");

        // 6. An unrecognised benchmark gets no verdict at all, rather than the wrong one.
        assert!(tier_verdict("unknown", 10, false, &now).is_empty());
        assert!(tier_targets("unknown").is_empty());
        assert_ne!(
            tier_targets("longmemeval")[1].1,
            tier_targets("locomo")[1].1
        );
        // And the family is read from the dataset *path*, on the real filenames — the
        // synthetic corpus must NOT pick up a target set it was never measured against.
        let corpus = |dataset: &str| Corpus {
            dataset: dataset.to_string(),
            groups: Vec::new(),
        };
        assert_eq!(corpus("datasets/locomo10.json").family(), "locomo");
        assert_eq!(
            corpus("datasets/longmemeval_s_cleaned.json").family(),
            "longmemeval"
        );
        assert_eq!(corpus("synthetic").family(), "unknown");
    }

    /// The E2E tier verdict, which is the gate on the headline number.
    ///
    /// The load-bearing case is the **withheld** one: Tier 3 is a full-500-question
    /// claim, and a rate measured on 12 questions is not a smaller version of that
    /// claim, it is a different measurement. A gate that only fires on the good path
    /// is not a gate, so the refusals are asserted first.
    #[test]
    fn the_e2e_tier_verdict_withholds_on_a_sampled_run() {
        // 12 of 500 asked: no tier line at all, only the refusal.
        let sampled = e2e_tier_verdict("longmemeval", 12, 500, 99.0, None);
        assert_eq!(sampled.len(), 1, "{sampled:?}");
        assert!(sampled[0].contains("WITHHELD"), "{sampled:?}");
        assert!(sampled[0].contains("12 of 500"), "{sampled:?}");
        assert!(
            !sampled[0].contains("MET"),
            "a 99% sample must not print a met tier: {sampled:?}"
        );

        // Full run: every eligible question asked, tiers compared, and the boundary is
        // `>=` so exactly 95.0 is MET.
        let full = e2e_tier_verdict("longmemeval", 500, 500, 95.0, Some(1.25)).join("\n");
        assert!(full.contains("tier 3") && full.contains("MET"), "{full}");
        assert!(full.contains("sigma 1.25 pp"), "{full}");
        let just_under = e2e_tier_verdict("longmemeval", 500, 500, 94.9, Some(1.25)).join("\n");
        assert!(just_under.contains("MISS"), "94.9 is not 95: {just_under}");

        // One reader vote and one judge run is not a publishable figure, and the line
        // says what to set rather than leaving a bare number.
        let unmeasured = e2e_tier_verdict("locomo", 1536, 1536, 91.0, None).join("\n");
        assert!(unmeasured.contains("NOT MEASURED"), "{unmeasured}");
        assert!(
            unmeasured.contains("MEMNOTH_E2E_JUDGE_RUNS=3"),
            "{unmeasured}"
        );

        // An unrecognised benchmark gets no E2E targets — and **one line saying so**, never an
        // empty list. The caller writes its report only when there is something here, so an empty
        // verdict meant BEAM/AMA runs printed a class table and persisted nothing at all.
        let unknown = e2e_tier_verdict("unknown", 500, 500, 99.0, None);
        assert_eq!(unknown.len(), 1, "{unknown:?}");
        assert!(unknown[0].contains("no published target"), "{unknown:?}");
        assert!(
            unknown[0].contains("unknown"),
            "the family is named: {unknown:?}"
        );
        assert!(!unknown[0].contains("MET"), "{unknown:?}");
        assert!(e2e_tier_targets("unknown").is_empty());
        // A run that asked nothing is persisted too, for the same reason.
        let nothing = e2e_tier_verdict("locomo", 0, 0, 0.0, None);
        assert_eq!(nothing.len(), 1, "{nothing:?}");
        assert!(nothing[0].contains("0 question"), "{nothing:?}");
        // And the two families genuinely differ, so a copy-paste cannot unify them.
        assert_ne!(
            e2e_tier_targets("locomo")[0].1,
            e2e_tier_targets("longmemeval")[0].1
        );
    }

    /// The inferred-intent cue lists, pinned at both ends.
    ///
    /// A cue list is a **prompt clause**, and two failure modes are invisible in the
    /// E2E number: a cue that never fires (the clause is dead weight) and a cue so
    /// broad that the clause fires on almost every question (the reader is told to
    /// treat ordinary retrieval questions as multi-hop, which is worse than no clause
    /// The agentic contract reaches `agentic` and nothing else.
    ///
    /// A clause that fires on another family's questions changes a figure in the ledger, so the
    /// negatives here are the load-bearing assertions — LoCoMo's 95.65% and both REDUCE arms were
    /// produced without this text, and BEAM's `abstention` block is a case where declining **is**
    /// the right answer (3 of 8 correct in the screen).
    #[test]
    fn the_no_decline_clause_reaches_the_agentic_family_only() {
        let agentic = e2e_answer_system("agentic", 0, "What went wrong at step 18?");
        assert!(
            agentic.contains("WHAT YOUR EVIDENCE IS"),
            "agentic must be told what its evidence is"
        );
        assert!(
            agentic.contains("do not reply `found: false`"),
            "the escape hatch must be closed"
        );
        for (family, question) in [
            ("locomo", "When did Jon and Gina go to the beach?"),
            (
                "longmemeval",
                "How many hours have I spent playing games in total?",
            ),
            (
                "beam",
                "Can you provide a detailed summary of the entire process?",
            ),
        ] {
            let sys = e2e_answer_system(family, 0, question);
            assert!(
                !sys.contains("WHAT YOUR EVIDENCE IS"),
                "{family} must not receive the agentic clause"
            );
        }
    }

    /// The subset instrument's parser: both written forms, and the two things that would make it
    /// silently match nothing.
    ///
    /// The verdict parser accepts every shape a judge writes a verdict in.
    ///
    /// MEASURED reason: only the `match` key was read, so a judge that answered `{"verdict": "yes"}`
    /// or `Yes, the hypothesis matches.` produced an **unreadable** verdict — and an unreadable
    /// verdict is scored as a miss. That was 17.4% of one AMA arm. The conservative half of this test
    /// matters as much as the permissive half: a sentence that merely mentions "yes" is still `None`,
    /// because a wrong yes is worse than an unreadable row.
    #[test]
    fn the_verdict_parser_reads_every_shape_a_judge_writes() {
        // The key the prompt asks for, unchanged.
        assert_eq!(judge_match(r#"{"match": true}"#), Some(true));
        assert_eq!(judge_match(r#"{"match": "NO"}"#), Some(false));
        // The keys a model reaches for instead of `match`.
        assert_eq!(judge_match(r#"{"verdict": "yes"}"#), Some(true));
        assert_eq!(judge_match(r#"{"result": false}"#), Some(false));
        assert_eq!(judge_match(r#"{"is_match": 1}"#), Some(true));
        // Verdict-first prose, with markup.
        assert_eq!(
            judge_match("Yes, the hypothesis matches the reference answer."),
            Some(true)
        );
        assert_eq!(judge_match("**No** — the dates differ."), Some(false));
        assert_eq!(judge_match("```json\n{\"match\": true}\n```"), Some(true));
        // Conservative: a verdict that is not the first word is not a verdict.
        assert_eq!(
            judge_match("The hypothesis does not say yes to that."),
            None
        );
        assert_eq!(
            judge_match("Comparing the two, the later statement says yes."),
            None
        );
    }

    /// A stray `}` must not take the process down with it.
    ///
    /// MEASURED, not hypothetical: this scanner decremented an unsigned counter on every `}` seen
    /// outside a string, so one closing brace ahead of the object — a model narrating an example, or
    /// a truncated object — panicked the worker *after* all 48 questions of a shard had been
    /// answered. The shard exited 101, its report was never written, and its answers were lost with
    /// it. The fix is a guard, and the case is asserted so the guard cannot be "simplified" away.
    #[test]
    fn a_stray_closing_brace_does_not_panic_the_object_scanner() {
        assert!(parse_model_json("} nothing open here").is_none());
        // The real object after a stray brace is still found.
        assert!(parse_model_json("reasoning } then {\"match\": true}").is_some());
        assert!(parse_model_json("{\"a\": 1} trailing } ").is_some());
        // A brace inside a string is still not a brace.
        assert!(parse_model_json("{\"note\": \"a } brace\"}").is_some());
    }

    /// The class filter decides whether the sweep runs at all on a question, and the failure mode
    /// worth asserting is the one that *looks like a result*: a spec that parsed to nothing would
    /// leave the window tight and then be reported as "the sweep did not help".
    #[test]
    fn the_sweep_class_filter_defaults_to_every_class_and_parses_both_directions() {
        // Unset, blank and comment-only all mean "every class" — never "no class".
        assert!(matches!(parse_class_list(""), SweepClasses::All));
        assert!(matches!(parse_class_list("   \n\t"), SweepClasses::All));
        assert!(matches!(
            parse_class_list("# sweep everything"),
            SweepClasses::All
        ));
        // An allowlist, in every separator the hand-written forms use.
        let only = parse_class_list("summarization, multi_session_reasoning\n event_ordering");
        for l in ["summarization", "multi_session_reasoning", "event_ordering"] {
            assert!(sweep_applies_to_label(&only, l), "{l}");
        }
        assert!(!sweep_applies_to_label(&only, "preference_following"));
        // A denylist is the same list with a leading `-` or `!`.
        let except = parse_class_list("-preference_following,instruction_following");
        assert!(!sweep_applies_to_label(&except, "preference_following"));
        assert!(sweep_applies_to_label(&except, "summarization"));
        let bang = parse_class_list("!preference_following");
        assert!(!sweep_applies_to_label(&bang, "Preference_Following"));
        // A question with no class is swept only when there is no filter to apply.
        assert!(sweep_applies(&SweepClasses::All, None));
        assert!(!sweep_applies(&parse_class_list("summarization"), None));
    }

    /// `MEMNOTH_E2E_QIDS` is what makes a 35-question arm possible at all (the reader-intent router
    /// reaches 35 of LongMemEval's 500 questions, and the capped six-class sample drew 3 of them, so
    /// the first arm measured nothing). A filter that mis-parses its list does not fail loudly at the
    /// call site — it drops the corpus and the run scores 0 rows — so the parse is asserted here
    /// rather than trusted.
    #[test]
    fn question_id_list_parser_accepts_both_written_forms() {
        // Comma-separated, as pasted into an environment variable.
        let comma = parse_question_id_list("aae3761f,6cb6f249 , 28dc39ac");
        assert_eq!(comma.len(), 3, "{comma:?}");
        assert!(comma.contains("6cb6f249"));
        // One per line with comments, as written into a file. The `#` marker is stripped anywhere in
        // the line, so a trailing note cannot turn an id into an unmatchable `abc # note`.
        let lines =
            parse_question_id_list("# summation markers\naae3761f  # in total\n\n  6cb6f249\r\n");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines.contains("aae3761f"), "{lines:?}");
        assert!(lines.contains("6cb6f249"), "{lines:?}");
        // Both forms at once, and duplicates collapse: the set is what the filter compares against.
        let mixed = parse_question_id_list("a,b\nb,c\n");
        assert_eq!(mixed.len(), 3, "{mixed:?}");
        // An empty or comment-only spec is an *empty* set, and the call site treats an empty
        // `MEMNOTH_E2E_QIDS` as unset rather than as "match nothing" — the two differ by whether the
        // run happens at all, so the distinction is asserted, not assumed.
        assert!(parse_question_id_list("").is_empty());
        assert!(parse_question_id_list("# only a comment\n\n").is_empty());
    }

    /// The funnel guard refuses the row that was actually measured, and leaves real answers alone.
    ///
    /// The BEAM arm carried `1M_4@p778.md#0: user: I'm trying to implement a caching mechanism …`
    /// to the judge as its answer — the evidence's own citation line, copied back — even though
    /// every shape filter in `extract_answer` refuses text containing `@p`. Whatever route produced
    /// that row, the check now sits where the judged string is decided. The positives below are the
    /// five measured reasoning rows (quoted from the LoCoMo misses, where the same leak was worth
    /// 1.81 pp); the negatives are real golds of the shapes that must survive.
    #[test]
    fn reasoning_that_reaches_the_judge_is_refused_there_too() {
        for leaked in [
            "1M_4@p778.md#0: user: I'm trying to implement a caching mechanism for the API layer",
            // The AMA `top_n=120` arm's row: an evidence row returned as the answer, content hash and
            // all. It carries no `@p`, which is why the citation rule needed the `.md#`/`#s<n>.md`
            // shapes added rather than a second example of the first one.
            "0#s20.md#0: step 20 action: right 1 lines, 4e57321820d0b6dd83ed2a0e280fe679f29a61ffae6d8c541f62c36daf452ec1",
            "[[memory:156#s27.md]]",
            "[3] source: 104#s40.md\n104#s40.md#0: step 14 observation: Query executed successfully",
            "Thus the set: {A",
            "Let's search for \"beach\" in each memory.",
            "- with a fellow volunteer",
            "Any other mentions of the trip? We need to check the July session.",
        ] {
            assert!(
                looks_like_reasoning_not_answer(leaked),
                "must be refused at the funnel: {leaked}"
            );
        }
        // Real answers that must not be caught by the same rule.
        for gold in [
            "March 18, 2024",
            "140 hours",
            // A filename without an id in front of it is a real answer (`which file did I change`).
            "README.md",
            "I edited options.py and re-ran the migration.",
            "Yes",
            "2020",
            // A question that *ends* the answer is a real answer shape (`What did I say I would
            // do?`); only a question mark with text **after** it is the reader carrying on.
            "What did I say I would do?",
            "The system uses an LSTM-based language detection service. (10000, 128)",
            "1. Sprint review on April 1\n2. Preparing slides\n3. Microservices architecture",
        ] {
            assert!(
                !looks_like_reasoning_not_answer(gold),
                "must survive the funnel: {gold}"
            );
        }
    }

    /// at all). The second is the dangerous one — a first draft of this list contained
    /// bare `" and "`, which fires on most English questions — so the ordinary-looking
    /// negatives below are the actual assertions of this test.
    #[test]
    fn inferred_intent_fires_on_its_cues_and_not_on_ordinary_questions() {
        // Knowledge-update wins over temporal when both cue families appear.
        let update = reader_intent_hint("When did I say I would currently prefer the studio?");
        assert!(
            update.unwrap_or_default().contains("MOST RECENT"),
            "{update:?}"
        );
        // Plain temporal.
        let temporal = reader_intent_hint("How many days did the trip last?");
        assert!(
            temporal.unwrap_or_default().contains("COMPUTED"),
            "{temporal:?}"
        );
        assert!(reader_intent_hint("What year did they move?").is_some());
        // Counting and computation, which the reference prompt treats as their own classes.
        let counting = reader_intent_hint("How many books did I finish this year?");
        assert!(
            counting.unwrap_or_default().contains("second full pass"),
            "{counting:?}"
        );
        let compute = reader_intent_hint("How much did I spend on gifts?");
        assert!(
            compute.unwrap_or_default().contains("CALCULATED"),
            "{compute:?}"
        );
        // **A stated total outranks both of them**, and this is the change that came out of the
        // `multi-session` analysis: 35 official questions carry an explicit summation marker and
        // before this branch 12 of them got no cue and 9 were told to compute a date difference
        // ("how many hours … in total" matches the temporal phrase list). Real question, real gold,
        // and all five of its gold sessions were in the reader's evidence: 140 hours, answered 195.
        let total = reader_intent_hint("How many hours have I spent playing games in total?");
        assert!(total.unwrap_or_default().contains("TOTAL"), "{total:?}");
        assert!(
            total.unwrap_or_default().contains("enumeration"),
            "{total:?}"
        );
        // The marker decides, not the wording: the same question without it is a temporal one.
        assert!(
            reader_intent_hint("How many hours have I spent playing games?")
                .unwrap_or_default()
                .contains("COMPUTED")
        );
        // A no-cue shape that used to be exactly that: a stated total with no cue word at all.
        assert!(
            reader_intent_hint("What is the total amount I spent on luxury items?")
                .unwrap_or_default()
                .contains("TOTAL")
        );
        assert!(
            reader_intent_hint("What is the total number of views on my videos?")
                .unwrap_or_default()
                .contains("TOTAL")
        );
        // Temporal wins over counting for a date-unit question: "how many days" is an
        // interval, and the temporal clause is the right advice for it.
        assert!(
            reader_intent_hint("How many days did the trip last?")
                .unwrap_or_default()
                .contains("COMPUTED")
        );
        // Multi-hop, on a strong cue only.
        assert!(
            reader_intent_hint("Which two instruments does she play?")
                .unwrap_or_default()
                .contains("two or more")
        );
        // Ordinary questions get no clause. These are the load-bearing negatives:
        // "and", "list" and "each" were all rejected as cues precisely because they
        // appear in questions that are single-fact lookups.
        for ordinary in [
            "What is the name of my sister's cat?",
            "What did I buy at the market and where?",
            "List my hobbies",
            "Which city does each of them live in?",
            "I need to know the pricing and the timeline for the migration",
            "What is the capital of the country where I was born?",
        ] {
            assert!(
                reader_intent_hint(ordinary).is_none(),
                "`{ordinary}` must not be forced into an intent bucket: {:?}",
                reader_intent_hint(ordinary)
            );
        }
    }

    /// The conflict clause's trigger is the **window**, and the question that motivated it is the
    /// load-bearing negative: it carries no conflict cue, so the question-keyed clause cannot reach
    /// it, and the class it belongs to has scored 0.031 on every arm ever taken.
    #[test]
    fn the_conflict_clause_fires_on_the_evidence_not_on_the_question() {
        // The real shape, taken from mem0's own BEAM-1M result file for a question their judge
        // scored 1.0 on all four nuggets. The question carries **no** conflict cue, so the clause
        // keyed on question vocabulary never fires on it — which is why this class has scored 0.031.
        let question = "Have I ever worked on solving partial derivative problems before?";
        assert!(
            !question_is_about_a_conflict(question),
            "the premise of this test: the question itself has no conflict cue"
        );
        let window = "--- 2024-01-12 ---\n[1] user: you have never solved any partial derivative problems\n\
--- 2024-01-24 ---\n[2] user: completed 6 practice problems on partial derivatives with 5 correct answers\n";
        assert!(
            evidence_contains_a_conflict(window),
            "a negated claim and its affirmative counterpart in one window"
        );
        let system = e2e_answer_system_over("beam", 4, question, window);
        assert!(
            system.contains("THESE MEMORIES DISAGREE"),
            "the clause must reach the contract: {system}"
        );
        // One shared content word is a topic, not a claim — the entity-mismatch rule owns that case
        // and firing here would put this clause in front of every question about a named entity.
        let one_word = "--- 2024-03-01 ---\n[1] user: I have never been to Paris\n\
--- 2024-04-02 ---\n[2] user: I have been to Paris twice\n";
        assert!(!evidence_contains_a_conflict(one_word), "{one_word}");
        // A window with no negation at all is not a conflict.
        assert!(!evidence_contains_a_conflict(
            "--- 2024-04-02 ---\n[1] user: I booked a flight to Lisbon in April\n"
        ));
        // LoCoMo is the one benchmark this lane leads; its adversarial class is questions with a
        // false premise, not memories that disagree, so the clause must not reach its contract.
        assert!(
            !e2e_answer_system_over("locomo", 0, question, window)
                .contains("THESE MEMORIES DISAGREE")
        );
        // The old entry point is unchanged when no evidence is passed, so every figure already in
        // the ledger stays reproducible byte for byte.
        assert_eq!(
            e2e_answer_system("beam", 4, question),
            e2e_answer_system_over("beam", 4, question, "")
        );
    }

    /// The ordering clause reaches exactly the shapes it was written for, and its **trigger is
    /// checked against all three corpora** — a clause that fires on a question in an archived run
    /// makes that run's figure irreproducible.
    #[test]
    fn the_ordering_clause_fires_on_sequence_questions_and_nowhere_in_the_ledger() {
        // The eight real BEAM `event_ordering` questions, which is the whole population it reaches.
        for q in [
            "How did my discussions about integrating and optimizing language and translation \
             services progress in order? Mention ONLY and ONLY ten items.",
            "Can you reconstruct the sequence in which I brought up different aspects of my \
             recommendation engine development and optimization in order?",
            "Can you reconstruct the timeline of when I first mentioned each aspect of my system \
             architecture and related tooling in order?",
        ] {
            assert!(looks_like_ordering_question(q), "must fire: {q}");
            assert!(
                e2e_answer_system("beam", 5, q).contains("THIS QUESTION ASKS FOR A SEQUENCE"),
                "the clause must reach the contract: {q}"
            );
        }
        // A rubric question that is not an ordering question gets breadth, not ordering.
        let breadth = e2e_answer_system("beam", 5, "Summarise the whole process in detail.");
        assert!(
            breadth.contains("RUBRIC OF SEVERAL INDEPENDENT ITEMS"),
            "{breadth}"
        );
        assert!(!breadth.contains("ASKS FOR A SEQUENCE"), "{breadth}");
        // **The negatives are the load-bearing ones**: the cue set matches 0 of LoCoMo's 1 986
        // questions and 0 of LongMemEval's 500, so no ledger figure can move. The samples below are
        // representative shapes from those two sets rather than invented ones.
        for q in [
            "When did Jon and Gina go to the beach?",
            "What did Melanie do after the move to Boston in July 2023?",
            "How many books did I read in the past two months?",
            "What is the total cost of the car cover and detailing spray I purchased?",
            "Can you recommend some resources where I can learn more about video editing?",
        ] {
            assert!(!looks_like_ordering_question(q), "must not fire: {q}");
            assert!(
                !e2e_answer_system("locomo", 0, q).contains("ASKS FOR A SEQUENCE"),
                "must not reach the contract: {q}"
            );
        }
    }

    /// The preference clause has to fire, and has to **outrank the other families**.
    ///
    /// These are real questions from the official set's `single-session-preference` class, not
    /// invented ones — and three of them also carry a temporal or counting cue ("this weekend",
    /// "ways", "ideas") that would otherwise capture the question and tell the reader to compute
    /// a fact. Before this clause existed the lane answered all thirty as lookups and scored
    /// nothing on a class worth 6% of the benchmark.
    #[test]
    fn preference_requests_are_recognised_and_win_over_the_other_intents() {
        for pref in [
            "Can you recommend some resources where I can learn more about video editing?",
            "Can you suggest a hotel for my upcoming trip to Miami?",
            "I've been struggling with my slow cooker recipes. Any advice on getting better results?",
            "My kitchen's becoming a bit of a mess again. Any tips for keeping it clean?",
            "What should I serve for dinner this weekend with my homegrown ingredients?",
            "Can you recommend a show or movie for me to watch tonight?",
            "I've been thinking about ways to stay connected with my colleagues. Any suggestions?",
            "I've been feeling a bit stuck with my paintings lately. Do you have any ideas on how I can find new inspiration?",
        ] {
            let hint = reader_intent_hint(pref).unwrap_or_default();
            assert!(
                hint.contains("RECOMMENDATION REQUEST"),
                "`{pref}` must be read as a preference request, got {hint:?}"
            );
        }
        // And a lookup that merely mentions a plan is still a lookup.
        for lookup in [
            "What time did my flight to Miami leave?",
            "How many recipes did I cook last month?",
        ] {
            let hint = reader_intent_hint(lookup).unwrap_or_default();
            assert!(
                !hint.contains("RECOMMENDATION REQUEST"),
                "`{lookup}` is a lookup, not a recommendation: {hint:?}"
            );
        }
    }

    /// The gauntlet loaders, exercised through the **real** `load_dataset` dispatch on
    /// files on disk.
    ///
    /// Unit tests over each parser cannot catch the thing most likely to be wrong: the
    /// dispatch. Five benchmarks across three container shapes (JSON array, JSONL, CSV +
    /// sibling JSONL) all reach the same entry point, and a missing branch would fall
    /// through to `load_flat`, which *succeeds* while measuring something else entirely.
    /// These assertions are therefore about the branch taken, not only the parsed values.
    #[test]
    fn gauntlet_datasets_dispatch_by_input_shape_and_fields() -> Result<()> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("memnoth-dispatch-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir)?;

        // --- MemoryArena, JSONL, one file per domain -------------------------
        // A domain with no backgrounds is agentic and must be refused, not scored
        // against an empty haystack.
        let shopping = dir.join("bundled_shopping-data.jsonl");
        std::fs::write(
            &shopping,
            r#"{"id":0,"questions":["q1","q2"],"answers":["a1","a2"]}"#,
        )?;
        // `Corpus` is deliberately not `Debug` (it holds whole corpora), so the error is
        // extracted by match rather than `unwrap_err`.
        let err = match load_dataset(shopping.to_str().unwrap()) {
            Ok(_) => panic!("a domain with no background must be refused, not scored"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("agentic"),
            "shopping must be refused as agentic: {err}"
        );

        // A domain with backgrounds is scorable; the path names the domain.
        let travel = dir.join("group_travel_planner-data.jsonl");
        std::fs::write(
            &travel,
            r#"{"id":0,"backgrounds":"Jennifer: 3 days from St. Petersburg to Rockford","questions":["I am Eric, joining Jennifer"],"answers":["day 1: Rockford"]}"#,
        )?;
        let arena = load_dataset(travel.to_str().unwrap())?;
        assert_eq!(
            arena.family(),
            "memoryarena",
            "MemoryArena must not fall through to flat"
        );
        assert_eq!(arena.questions(), 1);
        assert!(arena.docs() >= 1, "the background must become a document");

        // --- HaluMem, JSONL, one user per record -----------------------------
        let halumem = dir.join("HaluMem-Medium.jsonl");
        std::fs::write(
            &halumem,
            r#"{"uuid":"u1","persona_info":"Martin","sessions":[{"start_time":"Dec 15, 2025, 08:41:23","dialogue":[{"role":"user","content":"I am considering a career change"}],"memory_points":[{"index":1,"memory_content":"Martin considers a career change","memory_source":"primary","is_update":"True"}],"questions":[{"question":"What is Martin considering?","answer":"a career change"}]}]}"#,
        )?;
        let halu = load_dataset(halumem.to_str().unwrap())?;
        assert_eq!(halu.family(), "halumem");
        assert_eq!(halu.questions(), 1);
        // The integrity property of this loader: only the *dialogue* becomes documents.
        // Ingesting `memory_points` would hand the reader the extraction ground truth and
        // turn a hallucination benchmark into a transcription test. One session of one
        // turn at chunk_turns()=2 is exactly one document.
        assert_eq!(
            halu.docs(),
            1,
            "only dialogue may be ingested; memory_points are the gold"
        );

        // --- PersonaMem, CSV + sibling JSONL ---------------------------------
        let contexts = dir.join("shared_contexts_32k.jsonl");
        std::fs::write(
            &contexts,
            concat!(
                r#"{"ctx-a": [[{"role": "user", "content": "I love Thai food"}], [{"role": "assistant", "content": "Noted"}]]}"#,
                "\n"
            ),
        )?;
        let questions_csv = dir.join("questions_32k.csv");
        std::fs::write(
            &questions_csv,
            "shared_context_id,end_index_in_shared_context,question,options,answer\n\
ctx-a,2,Which cuisine does the user prefer?,Italian|Thai|Indian,B\n",
        )?;
        let pm = load_dataset(questions_csv.to_str().unwrap())?;
        assert_eq!(pm.family(), "personamem");
        assert_eq!(pm.questions(), 1);
        // The truncation point is part of the group identity: `end_index=2` must be
        // answered against two sessions, and the group name records that.
        assert_eq!(pm.groups[0].name, "ctx-a#2");
        assert_eq!(pm.groups[0].docs.len(), 2, "two sessions in scope");
        let q = &pm.groups[0].questions[0];
        assert!(
            q.text.contains("Options:"),
            "MCQ options must reach the reader"
        );
        assert_eq!(q.answer.as_deref(), Some("B) Thai"));

        // A CSV whose context file is missing must fail loudly rather than answer
        // against nothing.
        let orphan = dir.join("questions_128k.csv");
        std::fs::write(
            &orphan,
            "shared_context_id,question,options,answer\nzz,Who?,a|b,A\n",
        )?;
        let err = match load_dataset(orphan.to_str().unwrap()) {
            Ok(_) => panic!("a question whose shared context is missing must not be answered"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("absent"),
            "a missing context must be an error: {err}"
        );

        std::fs::remove_dir_all(&dir).ok();
        Ok(())
    }

    /// The class plumbing the `single-session-assistant` gate depends on.
    ///
    /// The gate is only meaningful if the class survives the whole path: loader → question →
    /// job → row → table. Each step is a place a `None` can silently appear, and a gate that
    /// evaluates zero observations would print nothing while looking like it passed.
    #[test]
    fn longmemeval_classes_map_to_labels_and_never_collide_with_the_other_benchmarks() {
        // Every class the dataset ships maps to a distinct number and back to its own name.
        let mut seen: Vec<u32> = Vec::new();
        for name in LME_CATEGORIES {
            let cat = lme_category(name).unwrap_or_else(|| panic!("{name} must map"));
            assert!(!seen.contains(&cat), "{name} collided with another class");
            seen.push(cat);
            assert_eq!(class_label(cat), *name, "the label must round-trip");
        }
        assert_eq!(seen.len(), 6);
        // The gate's class is reachable by name, which is what the gate looks up.
        assert_eq!(
            class_label(lme_category("single-session-assistant").unwrap()),
            "single-session-assistant"
        );
        // An unknown class is unlabelled rather than borrowing a name (or a gate).
        assert_eq!(lme_category("brand-new-class"), None);
        assert_eq!(class_label(LME_CATEGORY_BASE + 99), "unknown");
        // The three numbering spaces stay disjoint: a LongMemEval class must not be read
        // through the BEAM table (they are both `>= 100`). Checked at compile time, so a
        // later renumbering fails the build rather than this one test.
        const _: () = assert!(LME_CATEGORY_BASE > BEAM_CATEGORY_BASE);
        assert_eq!(class_label(LME_CATEGORY_BASE), "single-session-user");
        assert_eq!(class_label(BEAM_CATEGORY_BASE), "abstention");
        assert_eq!(class_label(PERSONAMEM_CATEGORY), "personamem");
        assert_eq!(class_label(3), "open-domain");
    }

    /// The multiple-choice contract keys on the **wording** and its grader stays **opt-in**.
    ///
    /// Both halves are load-bearing. The gate is the shape of the question (two or more lettered
    /// option lines), not PersonaMem's class label, so it cannot become true of a question the
    /// dataset happened to label; and the grader is off unless asked for, so no recorded ledger
    /// moves because a new instrument was added underneath it.
    #[test]
    fn the_mcq_contract_fires_on_a_lettered_question_and_scores_by_the_letter() {
        let question =
            "Which would I prefer?\nOptions:\nA) early meetings\nB) late meetings\nC) neither";
        assert!(looks_like_a_multiple_choice_question(question));
        assert_eq!(mcq_option_letters(question), vec!['A', 'B', 'C']);
        // A prose question is not multiple choice, and neither is a sentence that merely opens
        // with an option marker - one letter is not an answer space.
        assert!(!looks_like_a_multiple_choice_question(
            "How many books did I finish?"
        ));
        assert!(!looks_like_a_multiple_choice_question(
            "A) is not an option here, and this sentence never offers B)"
        ));

        // The gold must use the option marker, or it is an ordinary sentence-shaped gold.
        assert_eq!(mcq_gold_letter("B) late meetings"), Some('B'));
        assert_eq!(mcq_gold_letter("B. late meetings"), Some('B'));
        assert_eq!(mcq_gold_letter("the answer is late"), None);

        let offered = vec!['A', 'B', 'C'];
        assert_eq!(mcq_answer_letter("B) late meetings", &offered), Some('B'));
        assert_eq!(mcq_answer_letter("B", &offered), Some('B'));
        assert_eq!(
            mcq_answer_letter("**B)** late meetings", &offered),
            Some('B')
        );
        // Two different letters is not a coin flip: the judge reads it instead.
        assert_eq!(
            mcq_answer_letter("A) early, or maybe B) late", &offered),
            None
        );
        // The shape the smoke run actually produced is not a letter, so it is not scored here.
        assert_eq!(
            mcq_answer_letter(
                "All four are already in your own words from past sessions.",
                &offered
            ),
            None
        );
        // The discriminative contract's own final line wins over the working above it, which lists
        // options - and the `A` of `ANSWER` must not itself read as option A.
        let worked = "Option A) assumes an early riser, which the memories contradict.\n\
                      Option B) matches what they said in the newest session.\n\
                      ANSWER: B) Keep meetings in the afternoon.";
        assert_eq!(mcq_answer_letter(worked, &offered), Some('B'));
        assert_eq!(mcq_answer_letter("ANSWER: A", &offered), Some('A'));
        assert_eq!(
            mcq_answer_letter("**ANSWER: C) neither**", &offered),
            Some('C')
        );
        // The word alone is not an answer: with no offered letter on that line the prose below
        // still decides, and ambiguity still goes to the judge.
        assert_eq!(
            mcq_answer_letter("ANSWER: none of them\nA) one\nB) two", &offered),
            None
        );

        // An answer that names no offered option is the judge's row, not this grader's.
        assert_eq!(mcq_answer_letter("E) something else", &offered), None);

        if std::env::var("MEMNOTH_E2E_MCQ_CONTRACT").is_err() {
            assert!(!e2e_mcq_contract_enabled(), "off unless asked for");
        }
        if std::env::var("MEMNOTH_E2E_MCQ_INTRINSIC").is_err() {
            assert!(!e2e_mcq_intrinsic_enabled(), "off unless asked for");
        }
    }

    /// The verbatim switch must default **off**, or every number already in the ledger
    /// would describe a configuration nobody can re-run.
    #[test]
    fn verbatim_evidence_is_off_by_default_and_the_gate_is_percentage_shaped() {
        // The tests run in one process, so the environment is the assertion target here
        // rather than a fixture: unset means off, and any value other than "0" means on.
        if std::env::var("MEMNOTH_E2E_VERBATIM").is_err() {
            assert!(!e2e_verbatim(), "verbatim must be opt-in");
        }
        // A garbage or out-of-range gate target falls back rather than disabling the gate.
        assert!(e2e_ss_assistant_gate() > 0.0 && e2e_ss_assistant_gate() <= 100.0);
    }

    /// The multi-session map stage must default **on** (it targets the largest single loss
    /// on the board) while remaining switchable, and every one of its knobs must be
    /// positive so a bad environment value cannot silently turn the stage off or make it
    /// call a provider zero times.
    #[test]
    fn the_map_stage_defaults_on_with_positive_knobs() {
        if std::env::var("MEMNOTH_E2E_REDUCE").is_err() {
            assert!(e2e_reduce_enabled(), "the map stage is on by default");
        }
        assert!(e2e_reduce_sessions() >= 1);
        assert!(e2e_reduce_min_sessions() >= 1);
        assert!(e2e_reduce_chars() >= 1);
        assert!(e2e_map_notes_chars() >= 1);
        assert!(e2e_map_concurrency() >= 1);
        // Percentage-shaped, like the single-session-assistant gate: a garbage target falls
        // back to the default rather than disabling the gate.
        assert!(e2e_multi_session_gate() > 0.0 && e2e_multi_session_gate() <= 100.0);
    }

    /// **The property that keeps a single-session question on the old path.** An empty map
    /// stage must leave the reader prompt *byte-identical* to the pre-map prompt: if an
    /// absent extract could still alter the prompt, then every question the structural gate
    /// excluded would be subtly different from the configuration the ledger's numbers were
    /// recorded under, and the two runs would not be comparable.
    #[test]
    fn an_empty_map_stage_leaves_the_reader_prompt_unchanged() {
        let without = e2e_reader_prompt("MEM", "Q?", "2026-01-01", None, None);
        let empty = e2e_reader_prompt("MEM", "Q?", "2026-01-01", None, Some(""));
        let blank = e2e_reader_prompt("MEM", "Q?", "2026-01-01", None, Some("  \n \t "));
        assert_eq!(without, empty);
        assert_eq!(without, blank);
        assert!(!without.contains("Per-session extracts"));
        assert!(without.contains("Memories (chronological"));
    }

    /// Extracts must be labelled as extracts and appear **before** the memories, so the
    /// reader meets the digest first and the record second — and is told which one wins a
    /// disagreement. Without the label the reduce call would read a per-session summary as
    /// corpus text and could quote a drift back to the judge as the source's own words.
    #[test]
    fn extracts_are_labelled_and_precede_the_memories() {
        let prompt = e2e_reader_prompt(
            "MEM",
            "Q?",
            "2026-01-01",
            None,
            Some("[session s1 @ d1]\nalice moved to Lisbon"),
        );
        let extracts = prompt
            .find("Per-session extracts")
            .expect("the section is present when notes are non-empty");
        let memories = prompt
            .find("Memories (chronological")
            .expect("the memories header survives");
        assert!(extracts < memories, "extracts come before the memories");
        assert!(prompt[extracts..memories].contains("trust the memories below"));
        assert!(prompt.contains("alice moved to Lisbon"));
    }

    /// The counting pass must count what the map actually said. It reads the per-session replies, not
    /// the joined note block, because the join is capped and a tally taken after it would inherit the
    /// shortfall it exists to remove.
    #[test]
    fn the_tally_counts_lines_and_collapses_repeats() {
        let per_session = vec![
            (
                "s1".to_string(),
                "- Zara boots\n- the navy blue blazer".to_string(),
            ),
            ("s2".to_string(), "1. Zara boots\nNONE".to_string()),
            ("s3".to_string(), "  ".to_string()),
        ];
        let (block, raw, distinct) = e2e_tally_block(&per_session).expect("something was counted");
        assert_eq!(raw, 3, "boots, blazer, and the boots again");
        assert_eq!(
            distinct, 2,
            "the second mention of the boots is the same pair"
        );
        assert!(block.contains("session s1: 2"));
        assert!(block.contains("session s2: 1"));
        assert!(block.contains("session s3: 0"));
        assert!(block.contains("answer with 2"));
    }

    /// A question the map stage had nothing for must be left byte-identical to a run without the
    /// pass — the same property `an_empty_map_stage_leaves_the_reader_prompt_unchanged` protects.
    #[test]
    fn the_tally_produces_nothing_when_there_is_nothing_to_count() {
        assert!(e2e_tally_block(&[]).is_none());
        assert!(e2e_tally_block(&[("s1".to_string(), "NONE".to_string())]).is_none());
        assert!(e2e_tally_block(&[("s1".to_string(), "   \n  \n".to_string())]).is_none());
    }

    /// The pass fires on exactly the class it was measured on: the four probes that found 111 of the
    /// 133 multi-session questions to be counting questions.
    #[test]
    fn the_counting_questions_are_the_ones_the_pass_targets() {
        assert!(is_counting_question(
            "How many items of clothing do I need to pick up or return from a store?"
        ));
        assert!(is_counting_question(
            "What is the total amount I spent on luxury items in the past few months?"
        ));
        assert!(is_counting_question("How much money did I raise in total?"));
        assert!(is_counting_question(
            "What is the number of museums I visited?"
        ));
        assert!(!is_counting_question("Where did I move to in 2023?"));
        // "totally" is not "total".
        assert!(!is_counting_question(
            "Did I totally forget about the appointment?"
        ));
    }

    /// The map prompt must carry the session's identity and date: a fact extracted without
    /// them cannot be ordered against another session's facts in the reduce, which is the
    /// whole point of mapping per session. An **undated** session must not be given an
    /// invented date — the same rule the chronological evidence order already follows.
    #[test]
    fn the_map_prompt_carries_the_session_and_its_date() {
        let dated = e2e_map_prompt("alice: hi", "Where did she move?", "2026-03-04", "s7");
        assert!(dated.contains("Session s7, recorded 2026-03-04"));
        assert!(dated.contains("alice: hi"));
        assert!(dated.contains("Where did she move?"));
        let undated = e2e_map_prompt("x", "q", "  ", "s1");
        assert!(undated.contains("Session s1:"));
        assert!(!undated.contains("recorded"));
    }
}
/// Tests for the arena's **selector** and its **arm table**.
///
/// These exist because two defects shipped past every other check in this lane:
///
/// 1. The exact-needle form compared `=bm25` against the display name `"B bm25"`, matched
///    nothing, and failed all 16 shards in 0.25 s with an empty table.
/// 2. `graph_reserve` and `causal_graph` were in the `Fusion` enum, wired end to end through
///    retrieval, and **absent from this table** — so the two arms built to make the graph visible
///    on LongMemEval had no way to be run at all.
///
/// Both are invisible to a compile and to a 219-test suite, because nothing tied the table to the
/// enum or the selector to a name. The matching rule is a pure function and the table is compared
/// against `Fusion::ALL` here, for exactly that reason.
#[cfg(test)]
mod arm_selection_tests;
#[cfg(test)]
mod eval_summary_tests;
/// Tests for the LongMemEval per-class contract and the atomic-fact pre-pass.
///
/// The clauses themselves are prose and cannot be asserted; what *can* be asserted is every decision
/// around them that would be wrong silently — which question each clause attaches to, when it attaches
/// at all, and whether the extractor reads back the shape it asked for.
#[cfg(test)]
mod lme_class_contract_tests;
/// Tests for the per-session cap's **key** — the defect that made an entire depth iteration
/// read as a null result. See [`PerSessionKey`].
#[cfg(test)]
mod per_session_key_tests;
/// Tests for the reader retry ladder.
///
/// WHY THIS MATTERS ENOUGH TO TEST: the reader had **no retry at all**. A throttled call became
/// an abstention the memory was blamed for — 54 questions and 10.8 percentage points on the
/// full-500 LongMemEval run. That is exactly the number this ladder exists to recover, so its
/// shape is asserted rather than assumed: the classification, the backoff bounds, the breaker,
/// and the three outcomes a call can have (recovered, exhausted, not retryable).
///
/// The policy is passed in rather than read from the environment so these tests neither sleep
/// nor mutate global state. That is not pedantry — the arena's arm selector shipped broken
/// precisely because its only reachable configuration was an environment variable.
#[cfg(test)]
mod reader_retry_tests;
/// Tests for the step-reference pin. The defect it exists for is a **unit** mismatch — the
/// document id numbers steps by position in the flattened list, the rendered header numbers them by
/// the dataset's own clock, and the question quotes the clock — so the tests are about which number
/// wins, not about string handling.
#[cfg(test)]
mod step_pin_tests;

include!("eval/core_1.rs");
include!("eval/core_2.rs");
include!("eval/core_3.rs");
include!("eval/core_4.rs");
include!("eval/core_5.rs");
include!("eval/core_6.rs");
include!("eval/core_7.rs");
include!("eval/core_8.rs");
include!("eval/model_1.rs");
include!("eval/model_2.rs");
include!("eval/model_3.rs");
include!("eval/model_4.rs");
include!("eval/ops_1.rs");
include!("eval/ops_2.rs");
include!("eval/ops_3.rs");
include!("eval/ops_4.rs");
include!("eval/view_1.rs");
include!("eval/view_2.rs");
