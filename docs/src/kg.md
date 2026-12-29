# kg/ — Centralized Reference

Deep-dive companion to [src/kg/README.md](../../src/kg/README.md).

## Data Flow

```mermaid
graph LR
    SRC["Source files"] --> EXTRACT["extract.rs<br/>line scanner"]
    EXTRACT --> STORE["store.rs<br/>SQLite: .memnoth/graph.db"]
    STORE --> VERBS["mod.rs<br/>23 verb functions"]
    VERBS --> RENDER["render.rs<br/>24 render_* functions"]
    VERBS --> VIZ["viz.rs<br/>GraphVizReport"]
    VERBS --> PURE["11 pure-core modules"]

    style EXTRACT fill:#78909c,color:#fff
    style STORE fill:#78909c,color:#fff
    style VERBS fill:#2196f3,color:#fff
    style PURE fill:#4caf50,color:#fff
```

## SQLite Schema

Six tables, no foreign keys, no triggers. `SCHEMA_VERSION = 4`.

| Table | Columns |
|-------|---------|
| `files` | path, language, mtime, hash |
| `symbols` | name, kind, line, end_line, container, exported |
| `refs` | source_symbol, target_name, line |
| `calls` | caller/callee symbols and paths, call-site path/line, resolution tier |
| `meta` | key, value (schema version, index time, coverage) |
| `shard_generations` | shard_id, generation |

The line scanner records a resolved call only when lexical scope, same-file, or unique-name matching identifies one declaration. Ambiguous and non-call-shaped references remain available in `refs`. Older graph files remain readable; rebuild with `memnoth kg index --full` to materialize call edges.

## Precision Model

```rust
fn kg_precision() -> Precision {
    // Takes weakest of scanner tier and build capability
    // A lexical answer is never stamped tree-sitter/lsp
}
```

Every query result carries a `Precision` floor. The `Precision` type comes from `memnoth_codegraph::precision`.

## Pure-Core Modules (No I/O)

| Module | Lines | Purpose |
|--------|-------|---------|
| `query_ir.rs` | 1,461 | Typed query IR: `SymbolKind`, `QueryOp`, `SymbolQuery` |
| `semdiff.rs` | 990 | Structural diff + SHA-256 receipt |
| `oracle.rs` | 1,997 | Breaking-change gate: pass/fail/unknown (exit 0/2/5) |
| `ownership.rs` | 1,775 | Candidate ranking, attestation, drift detection |
| `drift.rs` | 2,761 | 9 detectors, alarm lifecycle, dedupe |
| `causal.rs` | 1,031 | Tier recomputation from evidence, not narrative |
| `parcel.rs` | 1,343 | Dependency-closed planning |
| `shards.rs` | 839 | Coverage envelope, seam candidates |
| `test_impact.rs` | 1,100 | BFS prediction, fail-closed fallback |
| `time_machine.rs` | 2,322 | Past-commit answers, materialisation tiers |
| `resurrection.rs` | 882 | Staged revival: owner-gated promotion |

## Receipt Invariants

| Module | Invariant |
|--------|-----------|
| `semdiff.rs` | `offered + skipped == total` |
| `oracle.rs` | Unverifiable symbols listed as `SkipReason` |
| `parcel.rs` | Unresolvable edges are `SkippedEdge` with reasons |
| `drift.rs` | Deduplicated alarms tracked separately |
| `resurrection.rs` | Owner-gated: approver ≠ proposer |

## Drift Detectors (9)

```
detect_undeclared_edge          detect_forbidden_edge
detect_moved_governed_symbol    detect_superseded_decision
detect_missing_declared_edge    detect_introduced_cycle
detect_split_or_merge           detect_review_due_passed
detect_stale_index
```

## Causal Tiers

```
Correlated → PlausiblePath → CausationSupported → Refuted / Insufficient
```

Tier is recomputed from evidence, never from narrative confidence.

## Test Counts

| File | Tests |
|------|-------|
| `mod.rs` | ~60 |
| `drift.rs` | ~40 |
| `time_machine.rs` | ~30 |
| `oracle.rs` | ~30 |
| `ownership.rs` | ~25 |
| `query_ir.rs` | ~20 |
| Others | 10–20 each |

**Total: 297 test attributes across 16 files.**

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/kg/README.md](../../src/kg/README.md)
