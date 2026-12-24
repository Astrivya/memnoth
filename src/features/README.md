# features/ — Product Feature Cores

Pure, deterministic decision engines. Mostly "Wave-6 F##" / "ALG##" modules: glossary lifecycle, expert routing, policy evaluation, counterfactual branches, retrieval experiments, calibration, outcome learning.

## Files

```
features/
├── mod.rs                          Module declarations (20 pub mod)
│
├── glossary.rs                     Scoped terms, evidence tiers, lifecycle (1,550 lines)
├── glossary_verb.rs                Wired to local vault (689 lines)
├── expert_routing.rs               Offer/outcome/inbox/ranking core (1,605 lines)
├── expert_routing_verb.rs          Consent-aware wiring (134 lines)
├── counterfactual.rs               Branch overlays on the trunk (2,199 lines)
├── counterfactual_verb.rs          Scenario receipt (245 lines)
├── retrieval_experiments.rs        4-arm offline replay (2,583 lines)
├── retrieval_experiments_verb.rs   JSON receipt with coverage (328 lines)
│
├── policy_engine.rs                Deterministic policy evaluation (836 lines)
├── confidence_calibration.rs       Wilson interval per stratum (560 lines)
├── outcome_learning.rs             PendingReview + reward-hacking guard (364 lines)
├── causal_discovery.rs             Temporal precedence ranking (342 lines)
├── digital_twin.rs                 Multiset divergence detection (369 lines)
├── dreaming.rs                     Human-gated draft approval (199 lines)
├── meeting_memory.rs               Speaker attribution + decisions (255 lines)
├── pagination_follower.rs          Fail-closed cursor walk (527 lines)
├── red_team.rs                     Three-valued probe gate (140 lines)
├── regulatory_packs.rs             SHA-256 canonical manifest (280 lines)
├── toll_free_router.rs             Hosted vs local lane decision (179 lines)
└── web_research.rs                 Search + page reader, net_guard gated (659 lines)
```

## Architecture

```mermaid
graph TD
    subgraph "Core + Verb pairs"
        GLOSSARY["glossary.rs"] --> GLOSSARYV["glossary_verb.rs"]
        EXPERT["expert_routing.rs"] --> EXPERTV["expert_routing_verb.rs"]
        COUNTER["counterfactual.rs"] --> COUNTERV["counterfactual_verb.rs"]
        RETRIEVAL["retrieval_experiments.rs"] --> RETRIEVALV["retrieval_experiments_verb.rs"]
    end

    subgraph "Standalone cores"
        POLICY["policy_engine.rs"]
        CALIBRATION["confidence_calibration.rs"]
        OUTCOME["outcome_learning.rs"]
        CAUSAL["causal_discovery.rs"]
        TWIN["digital_twin.rs"]
        DREAMING["dreaming.rs"]
        MEETING["meeting_memory.rs"]
        PAGINATION["pagination_follower.rs"]
        REDTEAM["red_team.rs"]
        REGULATORY["regulatory_packs.rs"]
        TOLLFREE["toll_free_router.rs"]
        WEBRESEARCH["web_research.rs"]
    end

    style GLOSSARY fill:#2196f3,color:#fff
    style POLICY fill:#4caf50,color:#fff
    style REDTEAM fill:#ff9800,color:#fff
```

## Honesty Idioms

These recur across every module and are enforced by tests:

| Idiom | Example |
|-------|---------|
| Measured or null-with-reason | `impacted_tests: []` = consulted, `null` = not consulted |
| Counts must reconcile | `offered == shown + skipped`, `used + wasted <= predicted` |
| Denominators always printed | A single arm is `1/4`, never `100%` |
| Three-valued gates | `clean` / `stop-ship` / `inconclusive` |
| Fail-closed env parsing | Invalid `MEMNOTH_*` → error, never guess |
| Never invent a number | Zero calls → `Value::Null`, not a guessed rate |

## Notable Modules

- **glossary**: Three separated trust facts — `EvidenceTier` (provenance ceiling), `TermState` (author can never be their own verifier), `GlossaryScope` (scope is identity)
- **counterfactual**: Copy-on-write overlay forked at `ForkPoint`; trunk never mutated; promotion emits replay ops
- **retrieval_experiments**: 4 arms (Bm25, RRF k=60, WeightedFusion, Graph 2-hop); `decide` names best arm but refuses to claim a win without held-out split
- **expert_routing**: Route is an offer, not an assignment; no leaderboard ever computed; integer-based, no clocks
- **web_research**: Opt-in via `MEMNOTH_WEB_RESEARCH=1`; every URL through `net_guard` (SSRF)

---

**See also:** [docs/src/features.md](../../docs/src/features.md)
