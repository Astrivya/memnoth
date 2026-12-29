# kg/ — Code Graph

Deterministic line scanner over the working tree, stored in SQLite at `.memnoth/graph.db`. Answers "where is this declared" and "who mentions it" — honestly about its precision tier.

## Files

```
kg/
├── mod.rs            Façade: verb functions, report structs, re-exports (4,256 lines)
├── extract.rs        Language detection + symbol extraction (private)
├── store.rs          SQLite persistence: files, symbols, refs, meta, shards (private)
├── render.rs         Plain-text renderers for every verb (private, re-exported)
├── viz.rs            Offline local graph visualization (private, re-exported)
│
├── query_ir.rs       Typed symbol query IR: SymbolKind, QueryOp, SymbolQuery
├── semdiff.rs        Structural diff between two graph snapshots + receipt
├── oracle.rs         Breaking-change oracle: surface diff, gate decision
├── ownership.rs      Ownership inference: candidates, ranking, attestation, drift
├── drift.rs          Architecture drift alarms: 9 detectors, lifecycle, dedupe
├── causal.rs         Causal path claims: tiers, confounders, intervention plans
├── parcel.rs         Dependency-closed parcel planning
├── shards.rs         Sharded generations, coverage envelope, seam candidates
├── test_impact.rs    Test-impact prediction: BFS over caller adjacency
├── time_machine.rs   Past-commit graph answers: materialisation, continuity
└── resurrection.rs   Staged revival of proven-dead symbols
```

## Architecture

```mermaid
graph TD
    subgraph "Public surface"
        VERBS["mod.rs verb functions<br/>index, status, impact, search, …"]
        RENDER["render.rs<br/>render_index, render_status, …"]
        VIZ["viz.rs<br/>GraphVizReport"]
    end

    subgraph "Private infrastructure"
        EXTRACT["extract.rs<br/>line scanner"]
        STORE["store.rs<br/>SQLite: .memnoth/graph.db"]
    end

    subgraph "Pure-core modules (no I/O)"
        QIR["query_ir.rs"]
        SEMDIFF["semdiff.rs"]
        ORACLE["oracle.rs"]
        OWNERSHIP["ownership.rs"]
        DRIFT["drift.rs"]
        CAUSAL["causal.rs"]
        PARCEL["parcel.rs"]
        SHARDS["shards.rs"]
        TESTIMPACT["test_impact.rs"]
        TIMEMACHINE["time_machine.rs"]
        RESURRECTION["resurrection.rs"]
    end

    EXTRACT --> STORE
    STORE --> VERBS
    VERBS --> RENDER
    VERBS --> VIZ
    VERBS --> QIR
    VERBS --> SEMDIFF
    VERBS --> ORACLE
    VERBS --> OWNERSHIP
    VERBS --> DRIFT
    VERBS --> CAUSAL
    VERBS --> PARCEL
    VERBS --> SHARDS
    VERBS --> TESTIMPACT
    VERBS --> TIMEMACHINE
    VERBS --> RESURRECTION

    style VERBS fill:#2196f3,color:#fff
    style EXTRACT fill:#78909c,color:#fff
    style STORE fill:#78909c,color:#fff
    style QIR fill:#4caf50,color:#fff
    style SEMDIFF fill:#4caf50,color:#fff
    style ORACLE fill:#4caf50,color:#fff
```

## Verb Functions

All take `ctx: &AppContext` and return report structs. The `render_*` function formats them for terminal output.

| Verb | Function | Description |
|------|----------|-------------|
| `kg index` | `index()` | Scan working tree, populate graph.db |
| `kg status` | `status()` | Index freshness, coverage, staleness |
| `kg impact` | `impact()` | Blast radius of a symbol change |
| `kg search` | `search()` | Symbol search with precision floor |
| `kg explore` | `explore()` | Multi-hop exploration from a symbol |
| `kg refs` | `refs()` | All references to a symbol |
| `kg callers` | `callers()` | Direct inbound callers |
| `kg callees` | `callees()` | Direct outbound callees |
| `kg def` | `def()` | Definition lookup |
| `kg diff-impact` | `diff_impact()` | Impact of changed symbols |
| `kg callpath` | `callpath()` | Path between two symbols |
| `kg outline` | `outline()` | File/symbol outline |
| `kg tree` | `tree()` | Directory tree with symbol counts |
| `kg review` | `review()` | Changeset review summary |
| `kg tests-for` | `tests_for()` | Test coverage for a symbol |
| `kg owners` | `owners()` | Ownership inference results |
| `kg dead-code` | `dead_code()` | Unreachable symbols |
| `kg cycles` | `cycles()` | Import cycles |
| `kg hotspots` | `hotspots()` | Most-changed files |
| `kg unused-exports` | `unused_exports()` | Exports with no external consumers |
| `kg deps` | `deps()` | Import dependency edges |
| `kg query` | `query()` | Raw symbol query execution |

## Precision Honesty

`kg_precision()` takes the weakest of scanner tier and build capability. A lexical answer is never stamped `tree-sitter` or `lsp`. Every query result carries a `Precision` floor.

## Receipt Discipline

Several modules enforce `offered + skipped == total` by construction:

- `semdiff.rs` — skipped symbols are counted, never silently dropped
- `oracle.rs` — unverifiable symbols are listed as `SkipReason`
- `parcel.rs` — unresolvable edges are `SkippedEdge` with reasons
- `drift.rs` — deduplicated alarms are tracked separately

## Storage Schema

Six tables in `.memnoth/graph.db`, no foreign keys, no triggers:

| Table | Contents |
|-------|----------|
| `files` | Path, language, mtime, hash |
| `symbols` | Name, kind, line, container, exported |
| `refs` | Source symbol → target name, line |
| `calls` | Caller/callee symbols and paths, call-site path/line, resolution tier |
| `meta` | Schema version, index time, coverage |
| `shard_generations` | Per-shard index generation |

`SCHEMA_VERSION = 4` adds conservative resolved call sites. The index records a call only when lexical scope, same-file, or unique-name matching selects one declaration; ambiguous mentions remain in `refs`. Older graphs remain readable but need a full rebuild to publish call edges.

---

**See also:** [docs/src/kg.md](../../docs/src/kg.md) for the centralized deep-dive.
