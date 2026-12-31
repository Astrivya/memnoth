# bench/ — Centralized Reference

Deep-dive companion to [src/bench/README.md](../../src/bench/README.md).

## Subcommand Map

```
mn bench
├── run                     Model-driven benchmark (shells out to mn ask)
├── scoreboard              Display scoreboard from --output file
├── ablation                Ablation matrix
├── trs-verify              Temporal Recall Suite
├── kg-verify               Code Graph Suite
├── handoff-verify          Handoff / freshness / isolation
├── repoqa-verify           RepoQA code-retrieval
├── lme-verify              LongMemEval-S temporal
├── mts-verify              MTS-60 mechanical
├── official-verify         Official external suite validation
├── mcp-verify              MCP protocol gates
├── locomo-verify           LoCoMo artifact validation
├── proof                   Publication gate
├── display                 Display receipt
└── interchange-conformance Memory interchange conformance
```

## Ablation Matrix Honesty

The 32-cell ablation matrix (memory, subagents, repo map, compute, cache) tracks
each cell as `Pending`, `Running`, `Done`, `Failed` or `OutOfScope`. No
scoreboard JSON is committed in this repository, so the default matrix marks all
32 cells `OutOfScope` with a recorded reason (`OUT_OF_SCOPE_REASON`) rather than
claiming they were measured. A live `mn bench run --ablation` commits only the
full-pipeline cell it actually measured; the rest stay out of scope. `mn bench
ablation` reports the done/pending/failed/out-of-scope counts and lists every
pending, failed and out-of-scope cell with its reason.

## Deterministic Verify Lane Pattern

Every lane follows the same structure:

```
1. Seed fixture (in-memory vault / graph store / temp checkout)
2. Run operation (engine query / kg verb / MCP call)
3. Compare against hand-written expect values
4. Report CaseResult { pass/fail, detail }
5. Non-zero exit on regression
```

| Lane | Fixture | Ground truth |
|------|---------|--------------|
| `trs` | In-memory vault from committed JSON | Two-clock `expect` values |
| `kg` | Graph store from seed sources | Symbol reference expectations |
| `handoff` | Session + receipt ledger | Invariant checks |
| `repoqa` | 21-symbol seed | Recall@10, MRR |
| `lme` | Temporal vault | Five question classes |
| `mts` | Temp checkout + committed patch | 6 categories × 10 cases |
| `mcp` | Fresh temp vault + spawned server | 5 protocol gates |

## Publication Validators

### bench_proof.rs

Required fields: `commit`, `dataset_sha256`, `model_version`, `reader_version`, `status`, `sample_size`, `trials`, `raw_score`, `uncertainty`, `failures`, `reproducibility`, `observed_at`.

Violation: `{ code, message, field, source }`

### bench_locomo_artifact.rs

Additional: `held_out`, `score_kind`. Rejects: `subset` + `official`, `unbacked_score`.

## Statistics (bench_stats.rs)

```
Verdict::Win  ⇔  paired ∧ held-out ∧ bootstrap CI lower bound > 0
```

| Constant | Default |
|----------|---------|
| `DEFAULT_N_RUNS` | 3 |
| `DEFAULT_BOOTSTRAP` | 10,000 |
| `DEFAULT_CI_LEVEL` | 0.95 |

`Refusal` variants: missing data, non-finite values, incomplete runs (labelled).

## Display Honesty (bench_display.rs)

- Refuses to publish without denominator, interval, and seed
- Never emits ordinal rank
- `reliability_ceiling(trials) = 3/n` at 95%
- Every receipt stamped with `LABEL = "derived diagnostic, not official score"`
- `official_score: null` in all receipts

## Test Counts

| File | Inline tests |
|------|-------------|
| `bench_display.rs` | 28 test modules (one per helper family) |
| `bench_stats.rs` | ~15 |
| `bench_mcp.rs` | ~25 |
| `bench_proof.rs` | validation tests |
| All others | 3–10 each |

Integration twins: `tests/bench_*.rs` (14 files).

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/bench/README.md](../../src/bench/README.md)
