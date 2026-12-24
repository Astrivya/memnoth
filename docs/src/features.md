# features/ — Centralized Reference

Deep-dive companion to [src/features/README.md](../../src/features/README.md).

## Module Taxonomy

```mermaid
graph TD
    subgraph "Core + Verb pairs"
        G["glossary.rs"] --> GV["glossary_verb.rs"]
        E["expert_routing.rs"] --> EV["expert_routing_verb.rs"]
        C["counterfactual.rs"] --> CV["counterfactual_verb.rs"]
        R["retrieval_experiments.rs"] --> RV["retrieval_experiments_verb.rs"]
    end

    subgraph "Standalone pure cores"
        P["policy_engine.rs"]
        CC["confidence_calibration.rs"]
        OL["outcome_learning.rs"]
        CD["causal_discovery.rs"]
        DT["digital_twin.rs"]
        DR["dreaming.rs"]
        MM["meeting_memory.rs"]
        PF["pagination_follower.rs"]
        RT["red_team.rs"]
        RP["regulatory_packs.rs"]
        TR["toll_free_router.rs"]
    end

    subgraph "I/O features"
        WR["web_research.rs"]
    end

    style G fill:#2196f3,color:#fff
    style P fill:#4caf50,color:#fff
    style WR fill:#ff9800,color:#fff
```

## Honesty Idioms Reference

| Idiom | Example module | Example |
|-------|---------------|---------|
| Measured or null-with-reason | `counterfactual` | `impacted_tests: null` = not consulted |
| Counts reconcile | `retrieval_experiments` | `present/declared` coverage: `1/4` not `100%` |
| Denominators printed | `confidence_calibration` | Wilson interval per stratum |
| Three-valued gates | `red_team` | `clean` / `stop-ship` / `inconclusive` |
| Fail-closed | `web_research` | Invalid URL → refuse, never fetch |
| Never invent numbers | `cloud_ops` | Zero calls → `Value::Null` |

## Key Module Details

### Glossary

Three separated trust facts:

| Fact | Type | Rule |
|------|------|------|
| Provenance ceiling | `EvidenceTier` | How far back evidence reaches |
| Who vouches | `TermState` | Author can never be their own verifier |
| Scope | `GlossaryScope` | Scope is identity |

### Counterfactual

- Copy-on-write overlay forked at `ForkPoint`
- Trunk never mutated
- Promotion emits replay ops, never row copies
- `detect_conflicts()` with `Severity` ranking

### Retrieval Experiments

Four arms under one `Budget`:

| Arm | Method |
|-----|--------|
| `Bm25` | BM25 scoring |
| `Rrf` | Reciprocal rank fusion (k=60) |
| `WeightedFusion` | Calibrated weights |
| `Graph` | 2-hop graph traversal |

`decide()` names best arm but refuses to claim a win without held-out split.

### Expert Routing

- Route is an offer, not an assignment
- No leaderboard ever computed
- Integer-based weights, no clocks
- Consent-aware: candidate disclosed only with consent

### Policy Engine

Ordered, deterministic procedure. Malformed policy fails closed for mutating actions, allows reads.

## Schema Constants

| Module | Schema |
|--------|--------|
| `glossary_verb` | `mn-glossary/1` |
| `counterfactual` | `mn-counterfactual/1` |
| `counterfactual_verb` | `mn-counterfactual-receipt/1` |
| `retrieval_experiments_verb` | `mn-retrieval-experiment/1` |
| `outcome_learning` | `mn-outcome-learning/1` |
| `causal_discovery` | `mn-causal-discovery/1` |
| `digital_twin` | `mn-digital-twin/1` |
| `dreaming` | `mn-dreaming/1` |
| `meeting_memory` | `mn-meeting-memory/1` |
| `pagination_follower` | `mn-pagination-follower/1` |
| `red_team` | `mn-red-team/1` |
| `regulatory_packs` | `mn-regulatory-evidence-pack/1` |
| `toll_free_router` | `mn-toll-free-router/1` |

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/features/README.md](../../src/features/README.md)
