# bench/ — Reproducible Proof Benchmarks

`mn bench` — deterministic verify lanes, publication validators, and honest statistics. Model-free where possible; where a model is required it shells out to `mn ask`.

## Files

```
bench/
├── mod.rs                  Dispatcher + model-driven run lane (17 subcommands)
│
├── bench_trs.rs            Temporal Recall Suite verify
├── bench_kg.rs             Code Graph Suite verify
├── bench_handoff.rs        Handoff / freshness / isolation verify
├── bench_repoqa.rs         RepoQA code-retrieval diagnostic
├── bench_lme.rs            LongMemEval-S temporal diagnostic
├── bench_mts.rs            MTS-60 mechanical verifier
├── bench_mcp.rs            MCP protocol gates (5 gates)
├── bench_official.rs       Official external suite manifest registry
│
├── bench_proof.rs          Publication gate: required fields, citations
├── bench_locomo_artifact.rs  LoCoMo raw-run artifact validator
│
├── bench_stats.rs          Paired bootstrap CI, verdicts, refusals
├── bench_display.rs        Honest rendering of benchmark numbers
└── bench_display_verb.rs   CLI edge for display receipts
```

## Architecture

```mermaid
graph TD
    subgraph "Dispatcher"
        MOD["mod.rs<br/>BenchCommand enum<br/>17 subcommands"]
    end

    subgraph "Deterministic verify lanes (model-free)"
        TRS["bench_trs.rs"]
        KG["bench_kg.rs"]
        HANDOFF["bench_handoff.rs"]
        REPOQA["bench_repoqa.rs"]
        LME["bench_lme.rs"]
        MTS["bench_mts.rs"]
        MCP["bench_mcp.rs"]
        OFFICIAL["bench_official.rs"]
    end

    subgraph "Publication validators"
        PROOF["bench_proof.rs"]
        LOCOMO["bench_locomo_artifact.rs"]
    end

    subgraph "Statistics & rendering"
        STATS["bench_stats.rs<br/>bootstrap CI"]
        DISPLAY["bench_display.rs<br/>Observation::render()"]
        DISPLAY_VERB["bench_display_verb.rs"]
    end

    MOD --> TRS
    MOD --> KG
    MOD --> HANDOFF
    MOD --> REPOQA
    MOD --> LME
    MOD --> MTS
    MOD --> MCP
    MOD --> OFFICIAL
    MOD --> PROOF
    MOD --> LOCOMO
    MOD --> STATS
    MOD --> DISPLAY
    DISPLAY --> DISPLAY_VERB

    style MOD fill:#2196f3,color:#fff
    style TRS fill:#4caf50,color:#fff
    style KG fill:#4caf50,color:#fff
    style PROOF fill:#ff9800,color:#fff
    style STATS fill:#9c27b0,color:#fff
```

## Verify Lanes

Each lane: fixture → engine → hand-written ground truth → non-zero exit on regression.

| Lane | What it grades |
|------|----------------|
| `trs` | Temporal recall: two-clock answers against `expect` |
| `kg` | Code graph: def/refs/callers/callees/impact, precision tier reported |
| `handoff` | Session attach, receipt ledger, vault invariants |
| `repoqa` | Recall@10, MRR, latency on 21-symbol seed |
| `lme` | Five question classes: current, as-of, knowledge, why, change |
| `mts` | Patch applies, no forbidden file, deterministic tree (6 categories × 10 cases) |
| `mcp` | 5 gates: handshake, tools_list_stability, call_latency, read_only_denial, config_parity |
| `official` | Manifest registry for SWE-bench, Terminal-Bench, LongMemEval-V2, RULER, tau-bench |

## Honesty Rules

- `SUMMARY_LABEL` and `NOTE` constants pin derived diagnostics as non-official
- `UNKNOWN` sentinels never fold into `pass` or `fail`
- `bench_stats.rs`: `Verdict::Win` only when paired + held-out + bootstrap CI lower bound > 0
- `bench_display.rs`: refuses to publish without denominator, interval, and seed; never emits ordinal rank
- `reliability_ceiling(trials) = 3/n` at 95%

## Publication Gate

`bench_proof.rs` requires: `commit`, `dataset_sha256`, `model_version`, `reader_version`, `status`, `sample_size`, `trials`, `raw_score`, `uncertainty`, `failures`, `reproducibility`, `observed_at`. Violations carry `{ code, message, field, source }`.

`bench_locomo_artifact.rs` additionally requires `held_out` and `score_kind`, rejects `subset` + `official` and `unbacked_score`.

---

**See also:** [docs/src/bench.md](../../docs/src/bench.md) for the centralized deep-dive.
