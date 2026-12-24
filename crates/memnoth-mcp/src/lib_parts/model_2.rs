/// Words that carry no retrieval signal and are the usual reason an AND query
/// matches nothing. Deliberately small: this is a recall aid, not an NLP stack,
/// and an unknown word is better searched than dropped.
const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "what", "when", "where", "which", "who", "why",
    "how", "does", "did", "was", "were", "are", "is", "has", "have", "had", "into", "from",
    "about", "there", "their", "its", "you", "your", "our", "us", "we", "it", "of", "in", "on",
    "to", "at", "by", "as", "or", "an", "be", "not", "all", "any", "can",
];
/// How deep each token is searched in the relaxed pass.
///
/// This is a **recall ceiling, not a tuning knob**: a token whose best hits sit
/// below this depth cannot contribute at all, so a vault larger than the window
/// silently loses documents that the engine itself ranked. It was 20, which the
/// external LoCoMo run showed costs real recall once documents are chunked
/// (272 documents, ~1000 chunks, and every token competing inside a window that
/// held a fiftieth of them). It was then 50, raised to 150 after the **flat**
/// haystack run — the shape the third-party harness uses, where all 272 documents
/// are one corpus and a common first name saturates the window with chunks of a
/// single long session before another document's chunk is ever seen. Bounded
/// work, not a per-vault cost: two limited FTS queries per token.
/// Raised 150 → 400 on 2026-09-17, and the reason is a **budget nobody was
/// spending**. The lane's own latency measurement is p50 **1.94 ms** against a
/// ≤10 ms budget, so the depth window was the cheapest source of ceiling left: a
/// token whose best hits sit below the window cannot contribute at all, which means
/// every document ranked 151–400 for a query token was *invisible* to fusion while
/// the engine had already ranked it. `any@1 ≤ any@10`, and the tier-1 targets are
/// `any@5 ≥ 95%` — so lifting the ceiling is the only route, and this is bounded
/// work rather than a per-vault cost: two `LIMIT`ed FTS queries per token.
///
/// It is a knob, not a constant to defend: `MEMNOTH_MCP_TOKEN_DEPTH` sweeps it, and
/// the sweep is what should fix the value at the measured knee rather than this
/// comment.
const PER_TOKEN_DEPTH: usize = 400;
/// Largest length divisor the bounded normalization may apply (W2.2).
///
/// Rank fusion over a 60-constant spans `1/61 .. 1/360` — a **5.9× spread** — so
/// any adjustment inside that range can only reorder what fusion found, while an
/// adjustment *outside* it decides the order by itself and lets the adjusted arm
/// fill the candidate cap. `sqrt(150) = 12.2`, so the unbounded divisor leaves the
/// range at the top end, and 3.0 keeps the correction strictly inside it.
const NORM_MAX_DIVISOR: f64 = 3.0;
/// How far down a ranked list the temporal-intent boost may reach, and how much
/// it counts for (W4.1).
///
/// Bounded because the pass reads each candidate's facts, and a boost is a
/// tie-breaker between memories that are already comparably relevant — not a
/// licence for a date mention to outrank a better answer.
const TEMPORAL_INTENT_WINDOW: usize = 256;
const TEMPORAL_DATE_BOOST: f64 = 1.5;
/// Pseudo-relevance feedback (W1.6) — the **model-free ceiling lever**.
///
/// Every class whose ceiling is the binding constraint fails the same way: the
/// question's vocabulary is not the document's. Open-domain sits at a **73.9%**
/// `any@10`, and `any@1` can never exceed it, so no reranker can reach 95 until
/// candidates come from somewhere new. Dense retrieval attacks that with a model;
/// this attacks it with the corpus itself — the classic Rocchio fix:
///
/// 1. rank once with the shipping arm;
/// 2. mine the terms the top hits **share** and the query lacks;
/// 3. rank again with those terms added;
/// 4. fuse the two rankings, weighting the original higher.
///
/// It needs no model, so its number can be published as `raw`. It is bounded at
/// every step (seeds, facts per seed, terms, and a fixed pool factor) because a
/// feedback pass that grows with the corpus would be a new scaling problem instead
/// of a new ranking.
///
/// The failure mode it must avoid is **query drift** — feedback terms pulled from an
/// irrelevant top hit send the second pass somewhere else entirely. Two guards, and
/// both are deliberate: a term must appear in **more than one** seed document
/// (agreement, not a single document's vocabulary), and the original ranking keeps
/// weight 1.0 against `PRF_EXPANSION_WEIGHT`, so a drifted second pass cannot
/// outvote a confident first one.
const PRF_SEED_DOCS: usize = 8;
const PRF_FACTS_PER_SEED: usize = 8;
const PRF_MAX_TERMS: usize = 6;
const PRF_EXPANSION_WEIGHT: f64 = 0.6;
const PRF_POOL_FACTOR: usize = 3;
/// How the per-token pass combines evidence into one ranking.
///
/// Selectable because "this fusion is better" is a claim to be *measured*
/// against its own alternatives on real data, not asserted in a comment.
/// `mem_search` accepts an (undocumented) `fusion` argument so the retrieval
/// arena in `eval.rs` can score every variant through the public dispatch path,
/// and `MEMNOTH_MCP_FUSION` lets an operator pin one if a default ever regresses
/// them. It is deliberately absent from the tool schema: a knob no host sets must
/// not cost context bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Fusion {
    /// A — rank fusion (`1/(60+rank)`) with the graph fused inline, every token
    /// equal. This is what shipped before the arena ran, and it is kept under its
    /// own name so the improvement is attributable rather than asserted.
    Rrf,
    /// A minus the graph — the arm that separates *removing the traversal* from
    /// *changing the scoring*, which no other single arm can do.
    RrfNoGraph,
    /// A plus per-token IDF weights.
    RrfIdf,
    /// A plus IDF weights, minus the inline graph.
    RrfIdfNoGraph,
    /// IDF-weighted BM25 scores summed per token, no graph. Scores rather than
    /// ranks: ranks throw away how much better the best hit was, and on both real
    /// datasets that information turns out to be worth more than the fusion rule.
    Bm25,
    /// Bm25 plus the graph, *appended below every scored hit* instead of fused
    /// into the ranking. Keeps the traversal capability without letting it
    /// outrank a text match.
    Bm25Graph,
    /// IDF + rank fusion + a length normalization (worst single-token chunk count,
    /// sqrt). **Measured negative on both real datasets** — LoCoMo any@1 63.1% to
    /// 57.2%, LongMemEval 79.2% to 45.6% — because the long sessions are exactly
    /// the ones that hold the answer. Kept, named, and not the default.
    RrfIdfNorm,
    /// RrfIdfNorm plus a recency multiplier. On these two corpora every document is
    /// ingested at the same instant, so the multiplier is constant and this
    /// reproduces `RrfIdfNorm` exactly — a fact about the corpora, not evidence for
    /// or against recency.
    RrfIdfTemporal,
    /// `Bm25Graph`'s lexical half, rank-fused with a whole-corpus dense (embedding)
    /// arm. Every other variant here is a different way of ranking *the same lexical
    /// evidence*, and the arena says that space is exhausted — the eight lexical arms
    /// span 63.0–64.3% any@1 on LoCoMo while open-domain sits at a **73.9% any@10
    /// ceiling**. `any@1` cannot exceed `any@10`, so no reranker and no fusion rule
    /// can lift that ceiling; only retrieval that does not depend on token overlap
    /// can. See `dense.rs`.
    DenseHybrid,
    /// **W1.2 — best-chunk scoring.** The identical candidate set and per-token
    /// evidence as `Bm25`, combined with `max` over tokens instead of `sum`.
    ///
    /// A document is a session of ~30 turns, and it is ranked today by an aggregate
    /// over every chunk it owns — so a session that mentions the query word forty
    /// times outranks the one session that *answers* it once. Ranking by the single
    /// strongest match is a different combiner on identical evidence, which is what
    /// makes this pair an ablation instead of two retrievers.
    BestChunk,
    /// **W3.1 — facet coverage.** Multi-hop is the worst class by far (`all@3`
    /// **16.0%**, against 77–90% everywhere else), because a multi-hop question
    /// needs *two* pieces of evidence inside the same cut and a per-token sum cannot
    /// tell "matched one facet strongly" from "matched both facets". This multiplies
    /// a candidate's fused score by the number of **distinct query facets it
    /// answered** — the cheapest honest form of set assembly. The expensive one
    /// (MMR) was measured harmful.
    FacetCoverage,
    /// **W4.1 — query-side temporal intent.** A date in the question (a year, a
    /// month) is evidence that the answering memory *mentions that date*, so
    /// candidates whose facts carry it are promoted. Deliberately scoring the date a
    /// match carries rather than blacklisting temporal words: `"we"`, `"me"` and
    /// `"did"` are read as weekdays by naive parsers, and blacklisting them costs
    /// the answer rather than sharpening it.
    TemporalIntent,
    /// **W2.2 — the cap hypothesis for the written-off normalization.**
    /// Byte-for-byte `RrfIdfNorm` except that the length divisor is clamped inside
    /// RRF's own dynamic range.
    ///
    /// We recorded `rrf_idf_norm` as 82.1% → 53.6% and refused it, without a
    /// diagnosis. A published recall-boost implementation documents the same
    /// shape as a measured defect: an adjustment whose range exceeds the flat
    /// rank fusion's span does not reorder, it *replaces* the ordering, and the
    /// adjusted arm then
    /// fills the candidate cap. `sqrt(150) = 12.2×` exceeds RRF's 5.9×, so the
    /// unbounded divide is a candidate cause — and the only way to tell a real
    /// effect from a cap interaction is to measure both side by side.
    RrfIdfNormBounded,
    /// **The ceiling lever, with the displacement risk removed by construction.**
    ///
    /// `DenseHybrid` fuses the dense arm *into* the lexical ranking, and on the
    /// synthetic corpus that cost 35 pp of `any@1` — a document only the dense arm
    /// found was admitted *above* documents lexical retrieval had already ranked
    /// correctly. But the ceiling argument has not gone away: `any@1 ≤ any@10`, and
    /// open-domain's ceiling is **73.9%**, so nothing can reach 95 without new
    /// candidates. This arm gets the new candidates without paying the displacement
    /// cost: every lexical hit keeps its position, and dense-only entities are
    /// **appended below** them, exactly as `Bm25Graph` appends the graph.
    ///
    /// It therefore **cannot lower `any@1`** and can only raise `any@10` — which is
    /// what makes it a clean experiment rather than another hopeful one.
    DenseTail,
    /// `DenseHybrid` with the dense arm's rank contribution **scaled**, because
    /// equal-weight rank fusion is an assumption and the synthetic run suggests it
    /// is the wrong one. `MEMNOTH_DENSE_WEIGHT` sets the share (default 0.5, i.e.
    /// dense outranks lexical only when it is more than twice as confident). This is
    /// the documented fix — weight in *rank* space, never by multiplying
    /// scores — applied to the arm that regressed.
    DenseWeighted,
    /// **Pseudo-relevance feedback — the model-free ceiling lever.**
    ///
    /// The one thing every class's ceiling failure has in common is a *vocabulary*
    /// gap: the question says "how did we decide to ship" and the document says
    /// "release gate review". Dense retrieval attacks that with a model;
    /// `Relaxed`/PRF attacks it with the corpus itself: rank once, mine the terms
    /// that the top hits share and the query lacks, then rank again with them. It is
    /// the classic Rocchio fix, it needs no model, and it can therefore be published
    /// as `raw`.
    Prf,
    /// **The candidate *union* — the recall stage, separated from the ranking stage.**
    ///
    /// Every arm above answers one question ("what is the best way to rank what
    /// lexical retrieval found") and the arena says that question is settled: the
    /// lexical arms span 63.0–64.3% any@1 while open-domain's **any@10 ceiling is
    /// 73.9%**. `any@1 ≤ any@5 ≤ any@10`, so no ordering rule can reach the Tier
    /// targets — and that is true on LoCoMo too, where `any@5` needs a ceiling above
    /// 95 while the measured ceiling is **93.6**. A reranker reorders a pool; it
    /// cannot add a document the pool never held.
    ///
    /// `DenseHybrid` and `Prf` attack the ceiling with a *better single generator*.
    /// This arm attacks it with a **union of generators that fail differently**: the
    /// shipping arm's own list, plus facet coverage (multi-hop), temporal intent
    /// (dates), PRF (vocabulary gap) and the dense tail (paraphrase). Half the pool is
    /// the shipping arm's own top hits, **in its own order**, so the pool's first half
    /// can never be worse than the shipping arm's; the other half is drawn round-robin
    /// from the other four so no single generator can fill it — a pool whose novelty
    /// half came from one source would not be a union.
    ///
    /// It is a **pool for a reranker, not a ranking.** A union's score column is not
    /// comparable across sources (a `0.0` graph-tail hit and a BM25 score are different
    /// units), so a union read *without* a reranker is order-of-arrival, not relevance.
    /// That is why it is measured as `union + cross_encoder` / `union + llm` and why it
    /// is not the default.
    Union,
    /// **Spine 1's graph arm.** `Bm25` — the measured best single ranking — with the 1-hop
    /// traversal given **slots reserved inside the cut**, instead of being appended below an
    /// already-full candidate pool.
    ///
    /// WHY THIS EXISTS, and it is a measurement rather than a preference: on the full 500-group
    /// LongMemEval arena run (2026-09-18), `bm25_graph` scored **identical to `bm25` on every
    /// metric, to the digit**. The graph tail is appended after `pool` lexical hits and then
    /// truncated away at `limit`, so the traversal runs, finds neighbours, and cannot enter the
    /// result. The capability is exercised and *invisible* — which means "the graph does not help
    /// on LongMemEval" has never actually been tested, only its invisibility has.
    ///
    /// `GraphReserve` prices the trade explicitly: the last `graph_reserve()` slots of the cut are
    /// filled from the traversal rather than from lexical ranks. That costs at most that many
    /// lexical positions and **guarantees** the graph is visible, which is what turns the next run
    /// into a measurement of the graph instead of of its invisibility.
    GraphReserve,
    /// **The AMA-Bench recipe: causal edges, and retrieval that follows them.**
    ///
    /// `GraphReserve` proved a traversal can be made *visible* inside the cut; this asks the
    /// different question of whether the **kind** of edge matters. It differs from `bm25_graph` in
    /// two ways at once, and both are load-bearing: it selects only `causes` / `enables` /
    /// `prevents` rather than every edge, and it gives a neighbour a **score** rather than a 0.0
    /// tail — a fraction of the seed's own score, so a causal neighbour of the top hit can enter
    /// the cut instead of sitting below every lexical match.
    ///
    /// The null for this arm is `bm25_graph`, not `MEMNOTH_GRAPH_RESERVE=0`.
    CausalGraph,
    /// **The preference channel.** `Bm25Graph` plus a bounded score boost for documents
    /// that *state a preference*, applied only when the question asks about one.
    ///
    /// Why this is not another ranking tweak: on the LongMemEval-S arena the
    /// `single-session-preference` class sits at any@1 **33.3%** against a 100% ceiling
    /// (MRR .513) — 66.7 pp of its ceiling lost at rank 1, the largest per-class gap in
    /// that run — while any@10 is already 100%. So recall is not the problem. The
    /// question ("what do I prefer for X") is phrased in the vocabulary of the *value*,
    /// while the document that answers it is phrased as a preference statement ("I'd
    /// rather…", "my favourite…", "I usually…"). Lexical overlap therefore selects
    /// topic documents over the one expressing the preference, and no rank-fusion rule
    /// can repair a list whose ordering ignored the document type the question wanted.
    ///
    /// The boost is intent-gated (only a preference question pays for it), marker-gated
    /// (only documents carrying a preference lexeme are touched) and bounded
    /// (`MEMNOTH_PREFERENCE_BOOST`, default 1.25) so it can reorder near-ties rather
    /// than promote a weak document past a strong one.
    PreferenceBoost,
    /// **The no-tie variant of [`Fusion::CausalGraph`].** Same causal edges, same per-kind
    /// ordering, same seed selection — the only difference is that every inherited weight is
    /// scaled to stay strictly below its own seed's score (`causal_kind_weight_soft`).
    ///
    /// Why the distinction is a different arm and not a tweak to `causal_graph`: the measured
    /// failure of `causal_graph` on LongMemEval-S (−4.0 pp any@1, worse in every shard) has a
    /// named candidate cause — a `Causes` neighbour inherits at weight 1.0 and can *tie the seed
    /// it came from*, so a neighbour of the top hit is interchangeable with the top hit. Making
    /// the arm's weights stop tying is a one-line change; proving it fixes the LME-S regression
    /// without giving back the LoCoMo gain is a measurement, and a measurement needs both arms to
    /// stay separately selectable or the before/after cannot be attributed.
    CausalSoft,
}
impl Fusion {
    /// **Every arm, in one place.** `label()` cannot be forgotten (the compiler
    /// enforces it) but a hand-maintained *list* of arms can be — and that is how a
    /// new arm once stayed untested while the arena reported it as measured. Any test
    /// that needs "all arms" iterates this, so adding a variant is one edit here.
    ///
    /// `#[cfg(test)]` because that is its whole audience: the eval harness lives in a
    /// test-only module (`#[cfg(test)] mod eval`), so in a release build nothing reads
    /// this list. Publishing it in the artifact would be carrying a test fixture.
    #[cfg(test)]
    pub(crate) const ALL: &'static [Fusion] = &[
        Self::Rrf,
        Self::RrfNoGraph,
        Self::RrfIdf,
        Self::RrfIdfNoGraph,
        Self::Bm25,
        Self::Bm25Graph,
        Self::RrfIdfNorm,
        Self::RrfIdfTemporal,
        Self::DenseHybrid,
        Self::BestChunk,
        Self::FacetCoverage,
        Self::TemporalIntent,
        Self::RrfIdfNormBounded,
        Self::DenseTail,
        Self::DenseWeighted,
        Self::Prf,
        Self::Union,
        Self::GraphReserve,
        Self::CausalGraph,
        Self::CausalSoft,
        Self::PreferenceBoost,
    ];

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "rrf" => Some(Self::Rrf),
            "rrf_no_graph" => Some(Self::RrfNoGraph),
            "rrf_idf" => Some(Self::RrfIdf),
            "rrf_idf_no_graph" => Some(Self::RrfIdfNoGraph),
            "bm25" => Some(Self::Bm25),
            "bm25_graph" => Some(Self::Bm25Graph),
            "rrf_idf_norm" => Some(Self::RrfIdfNorm),
            "rrf_idf_temporal" => Some(Self::RrfIdfTemporal),
            "dense_hybrid" => Some(Self::DenseHybrid),
            "best_chunk" => Some(Self::BestChunk),
            "facet_coverage" => Some(Self::FacetCoverage),
            "temporal_intent" => Some(Self::TemporalIntent),
            "rrf_idf_norm_bounded" => Some(Self::RrfIdfNormBounded),
            "dense_tail" => Some(Self::DenseTail),
            "dense_weighted" => Some(Self::DenseWeighted),
            "prf" => Some(Self::Prf),
            "union" => Some(Self::Union),
            "graph_reserve" => Some(Self::GraphReserve),
            // `causal` alone as well, so a bare `causal` needle reaches this arm. The selector no
            // longer matches only by substring — it has `=exact` and `!exclude` forms, because a
            // `fusion1` sweep pulled 16 arms instead of the 9 it named — but this alias still
            // earns its line: a substring need would also drag in anything else carrying
            // "causal", and the label is the thing a report is attributed by.
            "causal_graph" | "causal" => Some(Self::CausalGraph),
            "causal_soft" | "causal_no_tie" => Some(Self::CausalSoft),
            "preference_boost" | "preference" => Some(Self::PreferenceBoost),
            _ => None,
        }
    }

    /// One line a host can read in the response, naming what produced the order.
    /// Every variant keeps its own name even where it shares an ingredient with
    /// another, so a result set produced yesterday can still be attributed after
    /// the default has moved on.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Rrf => "rrf",
            Self::RrfNoGraph => "rrf_no_graph",
            Self::RrfIdf => "rrf_idf",
            Self::RrfIdfNoGraph => "rrf_idf_no_graph",
            Self::Bm25 => "bm25",
            Self::Bm25Graph => "bm25_graph",
            Self::RrfIdfNorm => "rrf_idf_norm",
            Self::RrfIdfTemporal => "rrf_idf_temporal",
            Self::DenseHybrid => "dense_hybrid",
            Self::BestChunk => "best_chunk",
            Self::FacetCoverage => "facet_coverage",
            Self::TemporalIntent => "temporal_intent",
            Self::RrfIdfNormBounded => "rrf_idf_norm_bounded",
            Self::DenseTail => "dense_tail",
            Self::DenseWeighted => "dense_weighted",
            Self::Prf => "prf",
            Self::Union => "union",
            Self::GraphReserve => "graph_reserve",
            Self::CausalGraph => "causal_graph",
            Self::CausalSoft => "causal_soft",
            Self::PreferenceBoost => "preference_boost",
        }
    }

    fn uses_idf(self) -> bool {
        !matches!(self, Self::Rrf | Self::RrfNoGraph)
    }

    /// Whether the primary list is the raw BM25 **score** list
    /// (`search_entities`) rather than a fused **rank** list — expressed as the
    /// positive case deliberately.
    ///
    /// It was written as `uses_ranks()` with a `matches!` list of rank variants,
    /// and when two variants were added to the enum they fell out of that list and
    /// silently changed arm: the same arm name measured two different retrievers
    /// across arena runs. That is exactly the failure a benchmark exists to catch,
    /// and it is why the answer is now stated as "does it use scores" — a new
    /// variant has to opt *in* to scores instead of being opted out by omission.
    fn uses_scores(self) -> bool {
        matches!(
            self,
            Self::Bm25
                | Self::Bm25Graph
                | Self::DenseHybrid
                | Self::BestChunk
                | Self::FacetCoverage
                | Self::TemporalIntent
                | Self::DenseTail
                | Self::DenseWeighted
                | Self::Prf
                | Self::Union
                | Self::GraphReserve
                | Self::PreferenceBoost
        )
    }

    /// Whether the 1-hop traversal is fused *into* the ranked list. The two
    /// `*_no_graph` arms ask the index directly instead.
    fn fuses_graph_inline(self) -> bool {
        matches!(
            self,
            Self::Rrf
                | Self::RrfIdf
                | Self::RrfIdfNorm
                | Self::RrfIdfTemporal
                | Self::RrfIdfNormBounded
        )
    }

    /// Whether this variant carries the lexical arm's **score** list into the dense
    /// stage. All three dense variants do, because they are all "the measured lexical
    /// ranking, plus a second arm" — which is what makes their comparison an
    /// ablation of the placement rule rather than of the retriever.
    fn has_dense_arm(self) -> bool {
        matches!(
            self,
            Self::DenseHybrid | Self::DenseTail | Self::DenseWeighted
        )
    }

    /// Whether the 1-hop traversal is given **reserved slots inside the cut** rather than being
    /// appended below an already-full pool.
    ///
    /// A predicate rather than a comment inside the placement code, for the same reason
    /// `uses_scores` is one: the only thing distinguishing this arm from `bm25` is the placement
    /// rule, so if that difference is not expressible as a property then nothing can assert it —
    /// and an arm whose difference from its control is untestable is an arm that can silently
    /// become a copy of it (which is precisely what happened to `bm25_graph`).
    ///
    /// `#[cfg(test)]`: it exists to be *asserted*, and its assertions are tests.
    #[cfg(test)]
    fn reserves_graph_slots(self) -> bool {
        matches!(self, Self::GraphReserve)
    }

    /// Whether this arm follows **causal** edges rather than any edge at all.
    ///
    /// A predicate for the same reason `reserves_graph_slots` is one: the entire difference between
    /// this arm and `bm25_graph` is which relations it reads and how it scores them, so if that
    /// difference is not expressible as a property then no test can assert it — and an arm whose
    /// difference from its control is untestable can silently become a copy of it, which is exactly
    /// what happened to `bm25_graph`.
    fn follows_causal_edges(self) -> bool {
        matches!(self, Self::CausalGraph | Self::CausalSoft)
    }

    /// Whether inherited causal scores must stay **strictly below** their seed
    /// (`CausalSoft`) rather than being allowed to tie it (`CausalGraph`).
    ///
    /// Expressed as its own predicate so the two arms' difference is a named property
    /// with a test, not an `if fusion == …` buried in the expansion loop: the LME-S
    /// regression this exists to fix was a *weight* difference, and a difference that
    /// cannot be asserted is a difference that can silently disappear.
    fn caps_causal_inheritance(self) -> bool {
        matches!(self, Self::CausalSoft)
    }

    /// Whether this arm re-scores **preference-stating** documents when the question
    /// asks about preferences.
    ///
    /// A predicate for the same reason as the others: the entire difference between
    /// this arm and `bm25_graph` is the boost, so if that difference is not expressible
    /// as a property, no test can assert the arm is not a copy of its control.
    fn boosts_preference_docs(self) -> bool {
        matches!(self, Self::PreferenceBoost)
    }
}
/// Lexemes that mark a passage as *stating a preference* rather than describing a
/// topic — the document type the preference class asks for and lexical overlap does not
/// select. Single lowercase tokens only: they are searched as quoted FTS terms, so a
/// multi-word entry would be escaped into a phrase the marker search could never match
/// (asserted in the tests).
const PREFERENCE_MARKERS: &[&str] = &[
    "prefer",
    "prefers",
    "preferred",
    "favourite",
    "favorite",
    "rather",
    "usually",
    "enjoy",
    "enjoys",
    "love",
    "loves",
    "hate",
    "hates",
    "dislike",
    "dislikes",
    "tend",
    "tends",
];
/// Ceiling on every inherited causal score. `0.9` is a deliberate headroom, not a tuned value:
/// it must be below 1.0 for any kind, and the first measurement of this arm is what decides
/// whether the gap is wide enough.
const CAUSAL_SOFT_CAP: f64 = 0.9;
/// The variant `mem_search` uses when the caller does not name one.
///
/// Set from the arena, not from preference. On the full LoCoMo set (10
/// conversations, 1536 questions) and on a 250-group stride sample of
/// LongMemEval-S (11,952 documents), score-ranked retrieval beat rank-fusion on
/// every aggregate that matters, and this variant is score-ranked with the graph
/// kept as a tail:
///
/// | arm | LoCoMo any@1 / any@10 / MRR | LongMemEval-S any@1 / any@10 / MRR |
/// |---|---|---|
/// | `rrf` (shipped before 2026-09-26) | 60.0 / — / 0.716 | 80.4 / — / 0.857 |
/// | `bm25_graph` (**default**) | 63.5 / **92.5** / 0.733 | **85.0** / **99.0** / **0.897** |
/// | `facet_coverage` | 65.8 / 92.3 / 0.748 | not measured |
/// | `temporal_intent` | 64.8 / 92.4 / 0.741 | not measured |
/// | `causal_graph` (selectable) | **66.4** / 92.0 / **0.752** | 81.0 / 98.0 / 0.874 |
///
/// **Why the default did *not* move to `causal_graph`, after it won on LoCoMo.** Both rows above
/// are measured full-set-style: LoCoMo 1536 scored questions, N=1, shipping path, no model; and
/// LongMemEval-S capped at 100/500 groups with a 3-shard split that reproduced the single-process
/// capped row to the digit (85.0 / 94.0 / 96.0 / 99.0 / .897) before being used for the comparison.
/// `causal_graph` trades datasets: **+2.9 pp any@1 on LoCoMo but −4.0 pp on LongMemEval-S**, and it
/// is worse in *every* LME-S shard (85.3 vs 91.2, 75.8 vs 81.8, tie) while giving back any@10 on
/// both (92.0 vs 92.5; 98.0 vs 99.0). A default has to be the arm that is best across datasets,
/// not one that wins the smaller corpus by losing the larger one — so the win is kept as a
/// selectable arm and the trade is published instead of the highlight.
///
/// The mechanism is visible in `causal_kind_weight`: a `Causes` neighbour inherits its seed's score
/// at weight **1.0**, i.e. it can tie its own seed. On LoCoMo (abstract questions) that conversion
/// is worth 2.9 pp at rank 1; on LongMemEval (questions that often quote the fact verbatim) it
/// displaces lexical hits that were already correct. `causal_soft` is the no-tie variant of the
/// same arm — identical except that every inherited weight is scaled below 1.0, so a neighbour can
/// never tie or outrank the seed that produced it. It is being measured on both datasets before
/// anyone touches the default again. MMR rerank stays net-negative on top of both
/// (LoCoMo any@1 66.4 → 65.0).
///
/// `MEMNOTH_MCP_FUSION` is the escape hatch: `causal_graph` opts a corpus into the LoCoMo profile.
const DEFAULT_FUSION: Fusion = Fusion::Bm25Graph;
/// Ceiling on the IDF weight. Without it a single identifier that appears in one
/// document out of a million would outvote the rest of the query; with it the
/// ratio between the rarest and the commonest term stays bounded — which is what
/// keeps "rare tokens win" from becoming *rare-token tyranny*.
const MAX_IDF_WEIGHT: f64 = 6.0;
/// Smoothed inverse document frequency of one token over both FTS indexes:
/// `1 + ln((N+1)/(df+1))`, capped at [`MAX_IDF_WEIGHT`]. A token in every document
/// keeps weight ~1, so this can only ever *demote* the ubiquitous — never silence
/// the rare, and never divide by zero for a term no document holds.
///
/// `df` is read straight from the index with a bounded `COUNT(*) ... MATCH`
/// ([`token_df`]), because that is the vault's only record of *how many documents
/// contain a term*: the engine exposes ranked search, not corpus statistics. The
/// proper home is an
/// engine-level `document_frequency()` (KG lane, `L-MCP-34`); until it exists this
/// is the smallest possible read-only probe. It counts closed revisions too, on
/// purpose — term rarity is a property of the corpus, not of which revision
/// currently holds.
/// Upper bound on rows walked by one document-frequency probe.
///
/// The df probe is a `COUNT(*) ... MATCH`, and FTS5 answers it by walking the
/// token's entire posting list — so on a large corpus the *probe itself* is the
/// linear-in-N cost: at 50K entities the ubiquitous query paid seven full-corpus
/// walks per search (p50 106 ms), and even selective queries paid two. Bounding
/// the count at [`DF_PROBE_LIMIT`] rows makes the probe O(1) instead: past the
/// bound we do not know the exact df, and we do not need it — a token in >4096
/// documents is by definition common, contributes little discriminative value
/// to a fusion over `PER_TOKEN_DEPTH` candidates, and is skipped whenever the
/// query holds a rarer alternative. Datasets searched in this repo top out at
/// ~24K documents with no token above ~8% df, so the bound is never hit there;
/// the full re-baseline on LoCoMo + LongMemEval guards that claim.
const DF_PROBE_LIMIT: i64 = 4096;
/// Share of the corpus above which a query token is treated as carrying no
/// evidence and is not searched at all.
///
/// This is a **latency** rule, and it is the difference between a vault that scales
/// and one that does not. FTS5 answers `ORDER BY bm25(...) LIMIT k` by walking every
/// document that matches, so a token costs in proportion to its document frequency,
/// not to `k`. Measured on the scale curve: with one token present in every fact,
/// p50 went 26 ms → 203 ms → 981 ms from 1K → 10K → 50K entities — linear in the
/// corpus, for a query that was otherwise perfectly selective.
///
/// The threshold is not a tuning knob either. A term held by a third of the corpus
/// cannot discriminate between the documents that contain it, so searching it buys
/// a small, IDF-discounted amount of score for a large amount of I/O. At least one
/// token is always searched: a query made entirely of ubiquitous words is still a
/// query, and silently answering nothing would be worse than being slow.
const COMMON_TOKEN_DF_RATIO: f64 = 0.30;
/// Share of a union pool reserved for the shipping arm's own top hits.
///
/// A knob rather than a constant because the trade-off it encodes is empirical: 1.0
/// makes the union an expensive alias for the primary arm (no novelty), 0.0 makes it
/// a four-way novelty pool with the best lexical hits pushed out of the rerank
/// window. 0.5 ("half the pool is the ordering we already trust") is the hypothesis,
/// and `MEMNOTH_UNION_PRIMARY_SHARE` exists so the arena can falsify it.
const UNION_PRIMARY_SHARE_DEFAULT: f64 = 0.5;
/// The generators a union pools, **the shipping arm first** (it defines the pool's
/// top half, so it must not move).
///
/// Each generator after the first is here because it fails differently from the
/// primary, not because it is good: facet coverage returns multi-hop sets the
/// per-token sum cannot assemble, temporal intent returns candidates whose *dates*
/// match, PRF returns documents in the corpus's vocabulary rather than the
/// question's, and the dense tail returns paraphrases with no token overlap at all.
/// A generator that is individually worse than the primary can still contribute the
/// one document the primary could not reach — which is the entire point of a union.
const UNION_SOURCES: &[Fusion] = &[
    Fusion::Bm25Graph,
    Fusion::FacetCoverage,
    Fusion::TemporalIntent,
    Fusion::Prf,
    Fusion::DenseTail,
];
/// Seed count for the graph tail. Matches the seeds `hybrid_search` uses for its
/// own inline expansion, so the tail is the same traversal — only its *placement*
/// changed.
const GRAPH_SEED_COUNT: usize = 10;
/// Facts per candidate examined by the rerank, and tokens per fact.
///
/// These two bounds are the rerank's cost model. The pass is opt-in and measured to
/// *cost recall* on both real datasets (`eval::evidence_fusion_arena`: LongMemEval
/// all@3 73.6% to 56.0%), so it exists for callers who want a diverse list rather
/// than a relevant one — and a caller using it for diversity should not be charged
/// for reading the entire corpus to get it.
const MAX_RERANK_FACTS: usize = 32;
const MAX_RERANK_TOKENS_PER_FACT: usize = 64;
/// Characters of evidence text attached to each `mem_search` hit by default.
///
/// Set at the knee of a measured frontier, not picked for roundness. Swept on the
/// third-party LoCoMo lane (272 documents, 1986 queries, one provider per budget,
/// `MEMNOTH_TEXT_CHARS`), content-hit against characters returned per query:
///
/// | budget | content-hit | chars/query | ~tokens/query |
/// |---|---|---|---|
/// | 0 (names only) | 0.000 | 0 | 0 |
/// | 320 | 0.060 | 1 601 | 400 |
/// | **1 200** | **0.328** | **5 877** | **1 469** |
/// | unlimited | 0.332 | 5 973 | 1 493 |
/// | filesystem `grep` (baseline) | 0.297 | 9 960 | 2 490 |
///
/// So 1200 is where the answer starts actually being *in* the response: past it the
/// curve is flat to within 0.004, and below it the server hands back pointers
/// instead of memories. It also clears the `grep` baseline on the metric while
/// using 41% fewer characters to do it — which is the only form of the context-tax
/// claim that survives a like-for-like comparison. A caller who only wants
/// candidates sets `text_chars: 0`.
///
/// Assembling several facts to fill the budget was measured against clipping the
/// single best one: content-hit 0.328 either way at 1200 (+2% characters). It is
/// kept because it is the version that degrades gracefully — a small budget still
/// yields the best fact, and a document chunked differently than LoCoMo's is not
/// forced to report an arbitrary slice — but it is **not** claimed as an
/// improvement, because on the one corpus that could measure it, it was not one.
const DEFAULT_SNIPPET_CHARS: usize = 1200;
/// A partial fact is only worth including if there is room for a readable slice;
/// below this the remainder is noise that costs tokens without carrying a phrase.
const MIN_PARTIAL_CHARS: usize = 40;
#[cfg(not(feature = "semantic"))]
struct CrossEncoder;
#[cfg(not(feature = "semantic"))]
#[allow(dead_code)]
impl CrossEncoder {
    /// Mirrors `memnoth_embedding::CrossEncoder::rerank`. Unreachable in a
    /// build without the semantic stack — the guard, not a code path.
    fn rerank(&self, _query: &str, _candidates: &[String]) -> anyhow::Result<Option<Vec<f32>>> {
        unreachable!("no cross-encoder without the `semantic` feature")
    }
}
/// How deep a pool the cross-encoder is allowed to reorder.
///
/// This is the **ceiling of the conversion lever**: a reranker can only promote what
/// candidate generation returned, so a pool of `limit × 8` caps how far down the
/// lexical ranking a correct answer can be rescued from. The pass is local and cheap
/// (no network, no cost per candidate beyond one forward run), so a deeper pool buys
/// recall that a shallower one cannot — and `MEMNOTH_CE_POOL_FACTOR` is how the depth
/// becomes a measured choice rather than a constant nobody revisited.
///
/// Bounded at `CE_MAX_POOL` because the cost is linear in candidates and this pass is
/// opt-in per call: an unbounded pool would make `rerank=cross_encoder` on a large
/// vault a slower search than the caller asked for.
const CE_MAX_POOL: usize = 400;
/// Candidate pool for the assisted rerank, and the characters of each candidate
/// that reach the prompt. Both bounded because this pass spends money.
const LLM_RERANK_POOL_FACTOR: usize = 4;
const LLM_RERANK_MAX_POOL: usize = 80;
const LLM_RERANK_PASSAGE_CHARS: usize = 480;
/// Upper bound on observations examined by `mem_duplicates`. Grouping needs the
/// whole current belief state, but a scan without a ceiling would let one call
/// on a huge vault balloon the server's memory; the cap is declared in the
/// response rather than applied silently.
const DUPLICATE_FACT_SCAN_CAP: usize = 20_000;
/// Directory names the `search_all` file walk never descends into.
const SEARCH_ALL_SKIP_DIRS: &[&str] = &["target", "node_modules", ".git", ".memnoth"];
/// Walk bounds for the `search_all` file section: shallow (depth 3), capped
/// entries scanned, so a huge tree stays a name match, not a crawl.
const SEARCH_ALL_MAX_DEPTH: usize = 3;
const SEARCH_ALL_MAX_SCANNED: usize = 2000;
struct Arg {
    name: &'static str,
    ty: &'static str,
    desc: &'static str,
    required: bool,
    /// Allowed values, emitted as JSON Schema `enum`. Empty means "no restriction".
    /// A mode argument that is only *described* in prose is not reachable by a host
    /// that reads the schema — which is exactly how `rerank=cross_encoder` was
    /// unreachable until this existed.
    values: &'static [&'static str],
    /// Element type when `ty` is `array`. Without it the schema said
    /// `"type": "array"` and stopped, which tells a host the shape of nothing.
    items: Option<&'static str>,
}
struct Annotations {
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    open_world: bool,
}
const READ_ONLY: Annotations = Annotations {
    read_only: true,
    destructive: false,
    idempotent: true,
    open_world: false,
};
/// Mutating calls, including lookups that record an access counter before
/// answering: those change vault state on every call, so they are neither
/// read-only nor idempotent.
const WRITE: Annotations = Annotations {
    read_only: false,
    destructive: false,
    idempotent: false,
    open_world: false,
};
/// Destructive writes: the call closes or replaces vault state, so a host
/// gating on `destructiveHint` must confirm it before it runs.
const DESTRUCTIVE: Annotations = Annotations {
    read_only: false,
    destructive: true,
    idempotent: false,
    open_world: false,
};
const ENTITY_LIST_CAP: usize = 100;
/// How many suggestions `completion/complete` may return. The spec caps a
/// response at 100 and requires `hasMore` when there are more, so the cap is
/// never a truncation a host can miss.
const COMPLETION_MAX_VALUES: usize = 100;
/// Tools whose result is a typed object: they declare an `outputSchema`, and a
/// call answers with `structuredContent` as well as text.
///
/// The set is named rather than derived so the two halves can be checked against
/// each other — a tool that declares a schema but returns no structured content,
/// or one that returns structured content nothing declared, is exactly the drift
/// `typed_outputs_match_their_declared_schemas` fails on.
/// # W8.3 — why the *cheap* tools were typed and the expensive ones were not
///
/// A tool with an `outputSchema` answers twice: once as `structuredContent` and
/// once as serialized text, because the spec asks a server that returns structured
/// content to also return the JSON. That duplication is **free** for a payload of
/// three integers and **ruinous** for `mem_search`, whose contract is 1,200
/// characters of evidence per hit across 20 hits — typing it would double the
/// single largest thing this server sends, which is precisely the context-tax
/// axis the dominance plan treats as a moat.
///
/// So the set grows by *shape*, not by coverage: small, fixed-envelope answers are
/// typed, and the large prose payloads stay text-only on purpose. `mem_stats` is
/// left out for a different reason — its envelope is the engine's own stat struct,
/// and pinning the engine's columns here would make any engine change a protocol
/// change.
const TYPED_OUTPUT_TOOLS: &[&str] = &[
    "vault_history",
    "vault_asof",
    "vault_contradictions",
    "vault_invariants",
    "vault_top",
    "evidence_receipt_verify",
    "vault_proposals",
    "coord_join",
    "coord_heartbeat",
    "coord_leave",
    "coord_task_create",
    "kg_impact",
    "kg_def",
    "kg_refs",
    "kg_search",
    "kg_status",
    "kg_index",
    "kg_trace",
    "kg_explore",
    "kg_changes",
    "kg_callees",
    "kg_dead",
];
