/// Published with every number below: recall and latency do not depend on a
/// model, and the token figures are an estimate at this ratio (the same
/// convention the profile-cost and rivals' published figures use).
/// Characters per token — **two ratios, because there are two distributions.**
///
/// Measured against `tiktoken` (`cl100k_base`) on this machine this session: JSON
/// schema text tokenizes at **4.009** chars/token and ingested conversational
/// prose at **4.239**. The single `4.0` this constant used to be was right for the
/// schemas and wrong for the corpus, which made every published context-tax figure
/// **8.2% too high** — i.e. it flattered us on the one axis the plan calls a moat,
/// which is the direction an error must never point. One ratio per distribution.
const CHARS_PER_TOKEN_JSON: f64 = 4.009;
const CHARS_PER_TOKEN_PROSE: f64 = 4.239;
const TOP_K: usize = 10;
/// Deterministic PRNG (xorshift64*) so a run is reproducible from the seed
/// alone — no `rand` dependency, and no chance a "different run" explains a
/// changed number.
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}
/// Vocabulary chosen so documents compete: every gold document shares topic
/// words with many distractors, which is what makes any@1 hard and any@10
/// meaningful.
const TOPICS: &[&str] = &[
    "deploy pipeline cache",
    "auth token rotation",
    "database migration ordering",
    "session manager timeout",
    "billing retry backoff",
    "search index shard",
    "event queue drain",
    "user profile sync",
    "report aggregation window",
    "file watcher debounce",
    "api rate limit bucket",
    "vault snapshot compaction",
];
const DETAILS: &[&str] = &[
    "retries twice before surfacing the error",
    "is pinned to the eu-west cluster",
    "runs only on weekday nights",
    "inherits its defaults from the base config",
    "was widened after the incident review",
    "logs every stage at debug level",
    "is disabled in the test environment",
    "depends on the legacy scheduler",
];
/// One document in a haystack. `id` is the identity ground truth names, and it
/// is also the file stem the document is written under — which is how a
/// retrieved entity maps back to an evidence id without a side table.
#[derive(Clone)]
struct Doc {
    id: String,
    text: String,
}
/// One question, and the documents that count as its evidence.
#[derive(Clone)]
struct Question {
    /// **The dataset's own question id — the join key the official judge needs.**
    ///
    /// Without it a hypotheses file cannot be scored by the benchmark's published
    /// evaluator, and a Tier-3 claim ("same public dataset, same official judge") has
    /// no mechanism behind it at all — the run would produce answers that nothing
    /// upstream could consume. LongMemEval carries `question_id` and it is kept
    /// verbatim. LoCoMo's release carries no per-question id, so one is **synthesised
    /// deterministically** (`{sample_id}-q{index}`) — stable across runs and therefore
    /// usable as a join key, and documented as synthesised rather than presented as
    /// the dataset's own.
    question_id: String,
    text: String,
    gold: Vec<String>,
    /// The dataset's gold answer, when it carries one (both LoCoMo and
    /// LongMemEval do; the synthetic corpus does not). Kept for the E2E QA
    /// lane, which scores a model's answer against it; the retrieval lanes
    /// ignore it entirely.
    answer: Option<String>,
    /// **The date the question is asked**, human-readable, when the dataset carries it.
    ///
    /// This is not decoration: 133 of LongMemEval's 500 questions are
    /// `temporal-reasoning`, and a question like "how long did I wait for the decision"
    /// is **unanswerable without a reference point** — the memories carry dates, the
    /// question carries the moment it was asked, and the answer is the difference. The
    /// lane never passed one before, which means every relative-time question was being
    /// answered against no anchor at all.
    ///
    /// Empty on datasets that carry no such column (LoCoMo's release, synthetic).
    question_date: String,
    /// LoCoMo's question class, when the dataset carries one (1 multi-hop,
    /// 2 temporal, 3 open-domain, 4 single-hop). Reported per category because
    /// an aggregate recall number cannot say *which* class is losing — and a
    /// class is exactly what a retrieval change fixes. `None` on datasets with
    /// no category (LongMemEval-S, synthetic).
    ///
    /// **Read only for reporting, never for behaviour.** Using it to choose a prompt
    /// would be an oracle label: reproducible only by someone holding the label file.
    category: Option<u32>,
    /// BEAM's rubric nuggets, kept **structured** rather than pre-joined into `answer`.
    ///
    /// The benchmark grades each nugget independently on a three-point scale and clamps it.
    /// Joining them into one string (which is what this loader used to do) makes that
    /// unrecoverable: the per-nugget structure is gone, so the only possible scorer is one
    /// holistic verdict, and the benchmark's own thresholds cannot be applied to anything.
    /// Empty on every family that has no rubric.
    gold_nuggets: Vec<String>,
    /// For BEAM's `event_ordering`: the gold sequence, in order.
    ///
    /// Kept as a `Vec` for the same reason as the nuggets, and for one more: an ordering
    /// question is a **ranking**, so scoring it needs two orderings. Rendering the gold as
    /// `A -> B -> C` and comparing strings makes the ability unreachable — a reader that
    /// gets every event right in the right order still fails unless it reproduces the arrow
    /// format. Empty for every other question.
    gold_order: Vec<String>,
}
/// One retrieval problem: the haystack and the questions asked against it.
///
/// Groups exist because both real datasets isolate their haystacks — one per
/// conversation for LoCoMo, one per question for LongMemEval. Answering every
/// question against one shared vault would be a *different* benchmark with a
/// much larger haystack, so the harness keeps the official shape and pays for it
/// with one vault per group.
#[derive(Clone)]
struct Group {
    name: String,
    docs: Vec<Doc>,
    questions: Vec<Question>,
}
struct Corpus {
    /// Named in the published output: a recall number without its dataset is
    /// the exact claim this lane refuses to make.
    dataset: String,
    groups: Vec<Group>,
}
impl Corpus {
    fn docs(&self) -> usize {
        self.groups.iter().map(|g| g.docs.len()).sum()
    }
    fn questions(&self) -> usize {
        self.groups.iter().map(|g| g.questions.len()).sum()
    }
    /// Which published benchmark this corpus is, read from the file it was loaded from.
    ///
    /// Used for **one** thing: pairing a measurement with the targets published for
    /// *that* benchmark. It never changes how anything is measured — an unrecognised
    /// file returns `None` and the tier verdict is simply not printed, because a target
    /// applied to the wrong benchmark is worse than no verdict at all.
    fn family(&self) -> &'static str {
        let d = self.dataset.to_ascii_lowercase();
        if d.contains("locomo") {
            "locomo"
        } else if d.contains("longmemeval") {
            "longmemeval"
        } else if d.contains("beam") {
            "beam"
        } else if d.contains("personamem") {
            "personamem"
        } else if d.contains("memoryarena") {
            "memoryarena"
        } else if d.contains("halumem") {
            "halumem"
        } else if d.contains("ama-bench")
            || d.contains("amabench")
            || d.contains("memoryagent")
            || d.contains("trajectory")
        {
            // Deliberately *after* the checks above: "personamem" and "memoryarena" both contain
            // letter runs that a looser token would collide with, and mis-typing a family is how
            // a target gets applied to the wrong benchmark.
            "agentic"
        } else {
            "unknown"
        }
    }
}
/// Aggregate metrics for one measured corpus.
#[derive(Default, Clone, Copy)]
struct Retrieval {
    any1: f64,
    // @3 is not decoration: it is the cut the strongest published retrieval lane
    // reports (LoCoMo Any@3 / All@3), so without it our numbers cannot be placed
    // beside theirs at all.
    any3: f64,
    any5: f64,
    any_k: f64,
    all3: f64,
    all_k: f64,
    mrr: f64,
    /// The depth `any_k` / `all_k` were measured at. On the row, not in a comment:
    /// W1.3 sweeps 10 / 20 / 50, and a table that says "any@10" while the run used
    /// 50 is a wrong number rather than a rounded one.
    k: usize,
    p50: f64,
    p95: f64,
    p99: f64,
    avg_payload_tokens: f64,
}
/// Widest cut any arm may be scored at. `top_k()` is the request; this is the
/// storage, and it is fixed so `Tally` stays cheap to clone across arms.
const MAX_K: usize = 50;
/// Per-question tallies, accumulated across every group before normalising.
#[derive(Clone)]
struct Tally {
    any_at: [usize; MAX_K + 1],
    all_at: [usize; MAX_K + 1],
    /// How deep this arm was scored (W1.3). Carried per tally rather than read from
    /// the environment at report time, so an arm's numbers always describe the run
    /// that produced them.
    depth: usize,
    rr_sum: f64,
    questions: usize,
    latencies: Vec<f64>,
    payload_tokens: f64,
}
impl Default for Tally {
    fn default() -> Self {
        Self {
            any_at: [0; MAX_K + 1],
            all_at: [0; MAX_K + 1],
            depth: TOP_K,
            rr_sum: 0.0,
            questions: 0,
            latencies: Vec::new(),
            payload_tokens: 0.0,
        }
    }
}
impl Tally {
    /// A tally that scores to `depth`, for the `top_k` sweep (W1.3).
    fn at_depth(depth: usize) -> Self {
        Self {
            depth: depth.clamp(1, MAX_K),
            ..Self::default()
        }
    }

    fn finish(mut self) -> Retrieval {
        self.latencies
            .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let total = self.questions.max(1) as f64;
        Retrieval {
            any1: self.any_at[1] as f64 / total,
            any3: self.any_at[3] as f64 / total,
            any5: self.any_at[5] as f64 / total,
            any_k: self.any_at[self.depth] as f64 / total,
            all3: self.all_at[3] as f64 / total,
            all_k: self.all_at[self.depth] as f64 / total,
            k: self.depth,
            mrr: self.rr_sum / total,
            p50: percentile(&self.latencies, 0.50),
            p95: percentile(&self.latencies, 0.95),
            p99: percentile(&self.latencies, 0.99),
            avg_payload_tokens: self.payload_tokens / total,
        }
    }
}
/// LoCoMo's question classes, in the dataset's own numbering.
///
/// Reported separately because an aggregate cannot say *which* class is losing,
/// and the class is the thing a retrieval change actually fixes: a cross-encoder
/// moves single-hop, query-side temporal parsing moves temporal, and neither
/// moves the other. An aggregate hides that behind one number.
const LOCOMO_CATEGORIES: &[(u32, &str)] = &[
    (4, "single-hop"),
    (1, "multi-hop"),
    (2, "temporal"),
    (3, "open-domain"),
];
/// PersonaMem's questions are all one class here; the label exists so a future
/// per-category split has a number to use without renumbering anything.
const PERSONAMEM_CATEGORY: u32 = 200;
/// BEAM's ten abilities are numbered **above** LoCoMo's four.
///
/// Two benchmarks share one `category: Option<u32>` field on [`Question`], so the
/// numbering spaces are disjoint by construction: LoCoMo owns 1-4, BEAM owns 100+.
/// A collision would silently print one benchmark's class name against the other's
/// score, which is worse than printing `unknown`.
const BEAM_CATEGORY_BASE: u32 = 100;
/// LongMemEval's six question classes, numbered **above** BEAM's ten.
///
/// **Read only for reporting and for the class gate — never to choose a prompt, an arm or
/// a budget.** The dataset ships `question_type`, and letting it steer behaviour would make
/// the headline number unreproducible without the label file, which is the oracle input the
/// Tier-3 criteria exclude. As a *label* it is what lets a run say which class is losing,
/// which is the rule LoCoMo's `category` has always followed here.
const LME_CATEGORY_BASE: u32 = 300;
/// The six classes, in the dataset's own spelling.
const LME_CATEGORIES: &[&str] = &[
    "single-session-user",
    "single-session-assistant",
    "single-session-preference",
    "multi-session",
    "temporal-reasoning",
    "knowledge-update",
];
/// AMA-Bench's task types, numbered **above** LongMemEval's six.
///
/// AMA's own leaderboard slices by domain and task type — one number over the whole set hides that
/// `swebench` and `crafter` fail for completely different reasons — so the class has to travel in
/// the report. The dataset ships `task_type` per episode, and it is read as a **label only**, never
/// to choose a prompt or a budget (the same rule LME's `question_type` follows).
const AMA_CATEGORY_BASE: u32 = 500;
/// The task types AMA-Bench's published test set actually contains, plus the two its synthetic
/// generators name but the open-ended file does not carry.
///
/// **Measured, not guessed.** `dataset/test/open_end_qa_set.jsonl` (50.45 MB, 208 episodes, 2 496 QA
/// pairs) was read on 2026-09-28 and its `task_type` values counted: `spider2` 51, `swebench` 36,
/// `webarena` 31, `alfworld` 30, `gaia_level2` 15, `gaia_level1` 10, `babaisai` 6, `crafter` 6,
/// `minihack` 6, `2048` 6, `candy_crush` 6, `gaia_level3` 5 — twelve, not the six the repository's
/// `README` names, and not the "500+" a first reading of its class space suggested. `textworld` and
/// `babyai` are kept because the repository's own synthetic-data tools generate them, so a run over
/// a generated set must not report them as `unknown`; they are the only two entries nothing on disk
/// has produced.
///
/// The order is **append-only**: nothing is ever renumbered, because a class number is written into
/// every report and a reordering would silently relabel an archived table.
///
/// An unmapped value is reported as `unknown` (never borrowed from another class) and
/// `load_trajectory` prints the unmapped values it saw, so a run over a newly generated set states
/// its own vocabulary instead of leaving a class silently called `unknown`.
const AMA_TASK_TYPES: &[&str] = &[
    "babaisai",
    "crafter",
    "textworld",
    "babyai",
    "swebench",
    "spider2",
    // --- measured against the published open-ended set, 2026-09-28 (append-only) ---
    "webarena",
    "alfworld",
    "gaia_level1",
    "gaia_level2",
    "gaia_level3",
    "minihack",
    "2048",
    "candy_crush",
];
/// One arm of the retrieval arena.
///
/// `relaxed: false` is not a fusion variant — it is the **control**: the exact AND
/// query plus whatever graph expansion `hybrid_search` fuses in. Every other arm
/// adds exactly one component over the previous one, which is what makes the table
/// an ablation rather than a leaderboard of seven opaque retriever names.
struct Arm {
    name: &'static str,
    fusion: Option<&'static str>,
    relaxed: bool,
    /// The rerank **mode** (`None` = off), not a boolean: the cross-encoder made
    /// "rerank" a choice between mechanisms rather than on/off, and an arena that can
    /// only express the boolean cannot measure the arm the product now ships.
    rerank: Option<&'static str>,
    /// One sentence naming what this arm adds over the arm above it.
    adds: &'static str,
}
/// The arena, in ablation order. Weights are not scored here: this table says
/// which components earn recall, and the leaderboard is where that gets priced.
const ARMS: &[Arm] = &[
    Arm {
        name: "0 exact AND",
        fusion: None,
        relaxed: false,
        rerank: None,
        adds: "control: whole-query AND over name/summary, plus 1-hop graph expansion; no per-token pass",
    },
    Arm {
        name: "A rrf",
        fusion: Some("rrf"),
        relaxed: true,
        rerank: None,
        adds: "+ per-token pass, rank fusion (1/(60+rank)), every token equal",
    },
    Arm {
        name: "G rrf_no_graph",
        fusion: Some("rrf_no_graph"),
        relaxed: true,
        rerank: None,
        adds: "− the graph, fusion rule unchanged: isolates the traversal's contribution from the scoring's",
    },
    Arm {
        name: "H rrf_idf_no_graph",
        fusion: Some("rrf_idf_no_graph"),
        relaxed: true,
        rerank: None,
        adds: "+ IDF over G: the rank-fusion row of the grid, weighted",
    },
    Arm {
        name: "C rrf_idf",
        fusion: Some("rrf_idf"),
        relaxed: true,
        rerank: None,
        adds: "+ IDF over A: same weighting, graph fused back inline",
    },
    Arm {
        name: "B bm25",
        fusion: Some("bm25"),
        relaxed: true,
        rerank: None,
        adds: "the H candidate set ranked by scores instead of ranks — how much better the best hit was, not just that it was first",
    },
    Arm {
        name: "F bm25_graph",
        fusion: Some("bm25_graph"),
        relaxed: true,
        rerank: None,
        adds: "+ the graph, appended *below* every scored hit instead of fused into the ranking",
    },
    Arm {
        name: "D rrf_idf_norm",
        fusion: Some("rrf_idf_norm"),
        relaxed: true,
        rerank: None,
        adds: "+ length normalization (worst per-token chunk count, sqrt) — measured NEGATIVE on both datasets",
    },
    Arm {
        name: "E rrf_idf_temporal",
        fusion: Some("rrf_idf_temporal"),
        relaxed: true,
        rerank: None,
        adds: "+ recency multiplier; identical to D here because these corpora have no recency spread, so it is untested, not validated",
    },
    Arm {
        name: "best + mmr",
        fusion: Some("bm25"),
        relaxed: true,
        rerank: Some("mmr"),
        adds: "+ the MMR rerank pass over the best arm — the one component whose benefit has to outrun its latency",
    },
    Arm {
        name: "I dense_hybrid",
        fusion: Some("dense_hybrid"),
        relaxed: true,
        rerank: None,
        adds: "+ a whole-corpus dense (embedding) arm rank-fused with F — the only arm in this table that can raise the any@10 *ceiling* rather than reorder what lexical retrieval already found",
    },
    Arm {
        name: "F + cross_encoder",
        fusion: Some("bm25_graph"),
        relaxed: true,
        rerank: Some("cross_encoder"),
        adds: "+ a local ONNX cross-encoder rescores F's pool: isolates the conversion lever with no change to candidate generation",
    },
    Arm {
        name: "I + cross_encoder",
        fusion: Some("dense_hybrid"),
        relaxed: true,
        rerank: Some("cross_encoder"),
        adds: "+ both levers at once: a raised ceiling AND joint query-passage rescoring — the combination the 95% arithmetic actually requires",
    },
    Arm {
        name: "J best_chunk",
        fusion: Some("best_chunk"),
        relaxed: true,
        rerank: None,
        adds: "(W1.2) B's exact candidate set, combined with max over tokens instead of sum — the single strongest chunk ranks a document, not the total number of chunks it matched",
    },
    Arm {
        name: "K facet_coverage",
        fusion: Some("facet_coverage"),
        relaxed: true,
        rerank: None,
        adds: "(W3.1) B plus a multiply by the number of distinct query facets answered: set assembly for multi-hop, the class sitting at 16.0% all@3",
    },
    Arm {
        name: "L temporal_intent",
        fusion: Some("temporal_intent"),
        relaxed: true,
        rerank: None,
        adds: "(W4.1) B plus a bounded boost for candidates whose facts carry a date the question named — scores the date a match carries instead of blacklisting temporal words",
    },
    Arm {
        name: "M rrf_idf_norm_bounded",
        fusion: Some("rrf_idf_norm_bounded"),
        relaxed: true,
        rerank: None,
        adds: "(W2.2) D with the length divisor clamped inside RRF's own 5.9x dynamic range — the arm that tells a real effect from the cap interaction we never diagnosed",
    },
    Arm {
        name: "N dense_tail",
        fusion: Some("dense_tail"),
        relaxed: true,
        rerank: None,
        adds: "(W0.1-R2) I's dense arm, but every lexical hit keeps its position and dense-only documents are appended BELOW them — so any@1 cannot fall while the ceiling can still rise. The clean ceiling experiment.",
    },
    Arm {
        name: "O dense_weighted",
        fusion: Some("dense_weighted"),
        relaxed: true,
        rerank: None,
        adds: "(W0.1-R3) I's placement with the dense arm's share scaled to 0.5 in RANK space — tests whether equal weight is what caused the 35 pp regression",
    },
    Arm {
        name: "P prf",
        fusion: Some("prf"),
        relaxed: true,
        rerank: None,
        adds: "(W1.6) model-free pseudo-relevance feedback: rank with F, mine the terms the top hits agree on, rank again, fuse at weight 0.6 — the only ceiling lever in this table that needs no model, so it can be published as raw",
    },
    Arm {
        name: "Q prf + cross_encoder",
        fusion: Some("prf"),
        relaxed: true,
        rerank: Some("cross_encoder"),
        adds: "+ both levers: feedback raises the ceiling, the cross-encoder converts it — the first arm here that attacks ceiling AND conversion together without a model",
    },
    Arm {
        name: "R prf + llm (assisted)",
        fusion: Some("prf"),
        relaxed: true,
        rerank: Some("llm"),
        adds: "(W2.4) + an ASSISTED listwise rerank — the lane every high published rival number sits in, labelled so it can never be quoted as raw",
    },
    Arm {
        name: "S dense_tail + llm (assisted)",
        fusion: Some("dense_tail"),
        relaxed: true,
        rerank: Some("llm"),
        adds: "(assisted) the ceiling arm that cannot lose any@1, plus the assisted rerank: the combination with the highest expected ceiling and the least ability to regress",
    },
    Arm {
        name: "T union",
        fusion: Some("union"),
        relaxed: true,
        rerank: None,
        adds: "(W0.2) the POOL itself: half F's own top hits in F's order, half drawn round-robin from facet coverage, temporal intent, PRF and the dense tail. Read WITHOUT a reranker this is order-of-arrival, not relevance — the row exists as the control for the two below, and its only honest claim is that its membership is a superset of F's",
    },
    Arm {
        name: "U union + cross_encoder",
        fusion: Some("union"),
        relaxed: true,
        rerank: Some("cross_encoder"),
        adds: "(W0.2) the ceiling (T) converted locally: the arm that can move LoCoMo any@5, whose 95 target sits ABOVE the 93.6 any@10 ceiling every pure-ordering arm is bounded by",
    },
    Arm {
        name: "V union + llm (assisted)",
        fusion: Some("union"),
        relaxed: true,
        rerank: Some("llm"),
        adds: "(assisted) the widest pool read listwise — the arm with the largest ceiling lift, labelled so it can never be quoted as raw",
    },
    // --- the two arms added after `bm25_graph` was measured inert at every cut ---------------
    // Both exist to answer a question the table could not previously ask: `F` (bm25_graph) is
    // identical to `B` (bm25) on all 500 groups **to the digit**, because its traversal is
    // appended below an already-full lexical pool and can never enter the `k` being measured. So
    // the graph has never actually been measured on LongMemEval, and W and X are the arms that
    // can measure it. Read them against F, never against B.
    Arm {
        name: "W graph_reserve",
        fusion: Some("graph_reserve"),
        relaxed: true,
        rerank: None,
        adds: "(Spine 1) the traversal's neighbours held in slots reserved INSIDE the cut, which is the only way a graph edge can be seen at any@1..5; control is F, whose neighbours are tailed past the cut",
    },
    Arm {
        name: "X causal_graph",
        fusion: Some("causal_graph"),
        relaxed: true,
        rerank: None,
        adds: "(AMA-Bench recipe) only causes/enables/prevents traversed, and neighbours SCORED rather than tailed: isolates whether the KIND of an edge carries information, with F as its control",
    },
    Arm {
        name: "Y preference_boost",
        fusion: Some("preference_boost"),
        relaxed: true,
        rerank: None,
        adds: "+ bounded boost for documents that STATE a preference, on preference-intent questions only (F is its control): the LME-S single-session-preference class loses 66.7 pp of its ceiling at rank 1 while any@10 is already 100%",
    },
    // Z is X with **one** property changed. X won LoCoMo's rank-1 conversion (+2.9 pp any@1) and lost
    // LongMemEval-S's (−4.0 pp, worse in every shard, 81.0 vs 85.0), and the named cause is that a
    // `Causes` neighbour inherits its seed's score at weight 1.0 and can therefore *tie* the hit it
    // came from. Z scales every inherited weight strictly below 1.0 and changes nothing else — so the
    // pair X/Z measures the tie itself, and the arm is listed here so it cannot go unmeasured.
    Arm {
        name: "Z causal_soft",
        fusion: Some("causal_soft"),
        relaxed: true,
        rerank: None,
        adds: "X with every inherited causal weight strictly below 1.0 (no neighbour may tie its own seed); the X/Z pair isolates whether the tie is what LME-S pays for and what LoCoMo wins on",
    },
];
/// One arm's headline numbers, extracted from a `Tally` so the tier arithmetic can be
/// computed and tested as data instead of being read off a printed table by eye.
#[derive(Clone, Copy)]
struct ArmMetrics {
    name: &'static str,
    any1: f64,
    any5: f64,
    any10: f64,
}
#[derive(Default)]
struct TemporalTally {
    scenarios: usize,
    successor_found: usize,
    predecessor_gone: usize,
    fact_visible_now: usize,
    historical_recovery: usize,
    historical_name: usize,
    revise_reason: usize,
    history_lists_both: usize,
    history_ordered: usize,
    forget_scenarios: usize,
    retracted_from_search: usize,
    retraction_recoverable: usize,
    retraction_reason: usize,
}
impl TemporalTally {
    /// Percentage over every scenario, for the properties every scenario exercises.
    fn all(&self, part: usize) -> String {
        ratio(part, self.scenarios)
    }
    /// Percentage over the retraction subset, for the properties only that subset can
    /// exercise. Kept separate because dividing the retraction count by the scenario
    /// count silently halved it (a first version of this table reported 100% on a
    /// 50% result).
    fn forget(&self, part: usize) -> String {
        ratio(part, self.forget_scenarios)
    }
}
/// Every field a publishable eval result must carry.
/// Single source of truth: `manifest_violations` reads this list, so adding a
/// field here makes every manifest that predates it incomplete until it is
/// carried — the same mechanism `Fusion::ALL` uses to keep the arena honest.
pub(crate) const MANIFEST_REQUIRED_FIELDS: &[&str] = &[
    "dataset_sha256", // identity of the input, not its path
    "model_id",       // reader model
    "model_version",
    "temperature", // must be exactly 0
    "judge_id",
    "judge_version",
    "reader_id",
    "status", // "full" | "subset"
    "sample_count",
    "trials",
    "per_task", // per-task tokens / tool_calls
    "failures",
    "observed_date",
];
/// One judged answer. `judge2_hit` is the second judge family's verdict
/// (`None` when no second judge ran or the answer was never judged).
///
/// `judge1_votes` holds **one verdict per repeat of the primary judge** (W6.3),
/// and `hit` is their majority. A single pass cannot distinguish an 88% score from
/// a 91% one, because the judge's own variance on the same answer is unmeasured —
/// which is exactly why the strongest rival in this lane publishes `--num_runs 3`
/// with a standard deviation. The votes are kept individually rather than
/// pre-aggregated so the *per-run* accuracies can be recomputed and their σ
/// reported, which is the only way the repeat count buys anything.
struct E2eRow {
    /// The dataset row this answer belongs to, and the answer itself — kept so the
    /// run can emit a hypotheses file in the official format. Without both fields the
    /// E2E lane measures a number that **nothing upstream can reproduce**, which is the
    /// difference between a Tier-2 estimate and a Tier-3 claim.
    question_id: String,
    hypothesis: String,
    /// The gold answer, kept for the **failure listing**.
    ///
    /// A score is not a diagnosis: two runs at 74% and 95% looked identical in the header,
    /// and without the (question, gold, produced) triple the only available response is to
    /// guess at the cause. This is what makes a miss readable — an abstention on a question
    /// whose answer is present, a wrong entity, a date two months off. Stored on the row
    /// rather than looked up later so a failure listing cannot describe a different dataset
    /// revision than the one that was scored.
    gold: String,
    /// The question's class, when the dataset carries one. On the row so the per-class
    /// table (and the `single-session-assistant` gate) are computed from the run that was
    /// actually scored rather than joined afterwards from a possibly-different revision.
    category: Option<u32>,
    /// Whether this question carried a relative-time anchor. Recorded so a run over a
    /// dataset that lacks one cannot be mistaken for a temporal-reasoning measurement.
    had_question_date: bool,
    hit: bool,
    /// The **credit** this question earned, not only whether it cleared the pass bar.
    ///
    /// `hit` is a boolean and every aggregate in this lane has been a rate over it, but the two
    /// benchmarks that score item-by-item — BEAM's rubric and AMA's per-question grades — publish a
    /// **mean credit** (`{0, 0.5, 1.0}` per question), and their official figure is that mean, not a
    /// pass rate. The harness was computing the fraction and then keeping only `score >= 0.5`, so a
    /// comparable BEAM number was unobtainable at any cost: the information was spent before it
    /// reached a report. `gauntlet::ClassTally` already carries `score_sum`/`avg_score()` for exactly
    /// this purpose and had never been fed anything but the boolean.
    score: f64,
    judge2_hit: Option<bool>,
    judge1_votes: Vec<bool>,
    /// Requested judge repeats that produced **no readable verdict**, after re-asking. A repeat
    /// missing from `judge1_votes` changes the majority's denominator, so it is recorded on the
    /// row rather than only in a global counter.
    judge_unmeasured: usize,
    /// How many reader votes produced an answer, out of how many were asked.
    /// `vote_count < votes` is the honest signal that the *answer* was unstable —
    /// a different, earlier failure than judge disagreement, and one that a single
    /// sample cannot see at all.
    vote_count: usize,
    votes: usize,
    abstained: bool,
    /// Lexical overlap between the question and its own evidence window — the quantity that gates the
    /// abstention-rescue pass (`job.overlap >= @` in the vote loop).
    ///
    /// On the row because it is the only thing that separates "the reader refused and was never
    /// offered a second pass" from "the reader refused twice". Measured on the first temporal arm:
    /// 14 of 133 questions (10.5%) ended abstained with **non-empty** windows (4-7 sessions each) and
    /// `reader_errors == 0`, so neither retrieval nor the gateway explains them — and the rescue pass,
    /// which exists precisely for that shape, fires only above a **0.5** overlap floor. Without this
    /// field in the artifact the two cases produce the same store of rows.
    overlap: f64,
    /// Reader calls that failed for a **transport** reason on this question, after retries.
    ///
    /// On the row rather than only in the global counter, because the two failure kinds are
    /// indistinguishable from the headline and imply opposite fixes: `abstained` with
    /// `reader_errors == 0` is the reader declining (coverage or prompt), while
    /// `reader_errors > 0` is the gateway losing the question (budget and concurrency). The
    /// full-500 LongMemEval run had **54 of the latter**, worth 10.8 percentage points, and the
    /// report filed every one of them as a memory failure.
    reader_errors: u32,
    context_tokens: usize,
    /// The evidence window this question was answered from — the only thing in a run that
    /// can settle **whether the gold answer was ever retrieved**.
    ///
    /// The aggregates cannot say it and the miss rows cannot either: a wrong answer reads
    /// the same whether the reader misread a window that contained the answer or reasoned
    /// correctly over a window that never had it, and the two imply opposite work
    /// (reader/contract vs retrieval). Kept on the row so the split is computed from the
    /// run that was scored; written out only when `MEMNOTH_E2E_EVIDENCE_ARTIFACT` names a
    /// path, because unlike the answer this text is large.
    evidence: String,
    /// The **session ids whose passages actually reached the reader**, in emission order.
    ///
    /// `evidence` answers "was the labelled gold session in the window" — the right question for
    /// a lookup, and the wrong one for a **counting** question. A count is satisfied by a set:
    /// gold `17` needs the seventeen instances, usually spread over several sessions, and a
    /// window holding the one labelled session can still be missing most of them. Measured
    /// 2026-09-28: every LongMemEval miss record's `evidence` sat at the artifact's 8 000-char
    /// cap while its own `context_tokens` reported ~6-7 k tokens (~24-28 k chars) of reader
    /// context — so "absent from the artifact" was unreadable as "absent from the window", and
    /// a count miss could not be attributed to retrieval or to the reader at all.
    ///
    /// The id list is a few hundred bytes, so it is written **uncapped** beside the capped text
    /// and settles that attribution exactly. Empty unless `MEMNOTH_E2E_EVIDENCE_ARTIFACT` names a
    /// path, for the same reason `evidence` is.
    window_sessions: Vec<String>,
    /// The **ranked retrieval result** — session ids returned by the search, in rank order —
    /// *before* the recency tier, the coverage sweep and the character budget can each add to or
    /// drop from it.
    ///
    /// `window_sessions` settles "did this reach the reader"; this settles "did the search surface
    /// it at all". The two together are the three-way attribution a miss needs, because "never
    /// retrieved" (query/ingest work) and "retrieved and then packed out" (window-size work) are
    /// different fixes and the same miss before this pair existed. Measured 2026-10-03 on v2: 84 %
    /// of misses have the gold snippet's vocabulary absent from the window — which is not yet the
    /// same claim as "the search never found it".
    retrieved_sessions: Vec<String>,
    latency_ms: f64,
}
/// Fixed model for the whole lane. One model, named in every published table.
/// Probed before locking the protocol: the first choice (step-3.7-flash:free)
/// spent 45 s per call reasoning in prose and twice truncated before emitting
/// JSON; ling-3.0-flash emits contract JSON at temperature 0 in ~2 s. Same
/// model serves as judge — one instrument, one disclosure.
const E2E_MODEL: &str = "inclusionai/ling-3.0-flash-vl:free";
/// Reader calls that errored, across the whole run. Never folded into the score.
static READER_ERRORS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Counts rows where reasoning-shaped text reached the judged string through a route that
/// bypassed `extract_answer`'s shape filters. See the funnel guard for why it is measured
/// rather than merely asserted.
static E2E_ENVELOPE_GUARD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Counts multiple-choice rows whose reader answer named one of the printed options while the
/// envelope's `found` flag said otherwise. See the rescue in the answer funnel: `found` answers
/// *"did the memories state this outright"*, which a selection question can never satisfy, so the
/// flag alone would turn a chosen option into a canned refusal.
static E2E_MCQ_FOUND_RESCUED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// Passages added by the coverage sweep, summed over a run. Reported because the knob's whole
/// point is to raise coverage: a run with `MEMNOTH_E2E_SWEEP=40` that added zero rows is a run
/// where the sweep found every strided document already retrieved, and reading its score as "the
/// sweep did not help" would then be reading the wrong thing.
static E2E_SWEPT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Questions the coverage sweep was **withheld from** by the class filter.
///
/// Recorded beside `E2E_SWEPT` because the two together describe the arm and one alone does not:
/// `added = 0, skipped = 0` is a knob that never fired, while `added > 0, skipped > 0` is a knob
/// that fired only where it was allowed to. Reading the first as "the sweep did not help" is the
/// mistake this counter exists to prevent.
static E2E_SWEEP_SKIPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Documents added by the **working-memory tier** (`MEMNOTH_E2E_RECENT`), summed over a run.
///
/// Recorded for the same reason as `E2E_SWEPT`: `added = 0` means the tier was already covered
/// by the ranking, and a score that did not move is then evidence about the *corpus*, not about
/// the tier. Without the count the two are indistinguishable.
static E2E_RECENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Documents promoted to the front of the window by the **step-reference pin**
/// (`MEMNOTH_E2E_PIN`), summed over a run. Same rule as `E2E_SWEPT`: `added = 0` on a corpus that
/// asks step-reference questions means the extractor found nothing to pin, and a score that did not
/// move is then not evidence about pinning.
static E2E_PINNED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Questions where the server's **own** pack budget was exhausted — i.e. the window was cut off by
/// `mem_search` rather than by the ranking having nothing more to give.
///
/// This counter exists because that distinction was invisible for three whole iterations. The answer
/// lane asked for 60 000 characters and for 116 000 and received **6 801 tokens both times**: with
/// nothing counting the server's ceiling, both readings look like "more context did not help" when
/// they are in fact "more context was never requested of the server, and never granted".
///
/// `over_budget` is the server's own flag, not a guess from comparing sizes: `pack_top_down` sets it
/// when it cannot fit what it was given, which is precisely the cut-off case.
static E2E_PACK_OVER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Summed `packing.tokens` over every search in the run — the server's own token count for the
/// payload, as opposed to this lane's `context_chars / 4` estimate of what it kept from it.
static E2E_PACK_TOKENS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
