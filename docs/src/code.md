# code/ — Centralized Reference

Deep-dive companion to [src/code/README.md](../../src/code/README.md).

## Four Strands

```mermaid
graph TD
    subgraph "1. Workspace execution"
        WT["worktree.rs<br/>memnoth_worktree crate"]
        WT --> BATCH["batch / parallel tasks"]
    end

    subgraph "2. Indexing pipeline"
        II["incremental_index.rs<br/>pure policy"]
        IIW["incremental_index_wire.rs<br/>persistence"]
        LSP["lsp_diag.rs<br/>post-edit feedback"]
        II --> IIW
    end

    subgraph "3. Cloud graph sync"
        PGS["project_graph_sync.rs<br/>encrypt / push / pull / restore"]
    end

    subgraph "4. Honesty / conformance"
        SC["symbol_conformance.rs"]
        SQIR["symbol_query_ir.rs"]
        HCM["harness_compat_matrix.rs"]
        MONO["monorepo_sharding.rs"]
        TWIN["cross_editor_twin.rs"]
        EXIT["exit_ramp_import.rs"]
    end

    GC["graph_compression.rs<br/>feature-gated"]

    style WT fill:#2196f3,color:#fff
    style II fill:#4caf50,color:#fff
    style PGS fill:#ff9800,color:#fff
    style SC fill:#9c27b0,color:#fff
```

## Incremental Index Details

| Concept | Implementation |
|---------|---------------|
| Fingerprint | BLAKE3 `Fingerprint([u8; 32])` |
| File identity | Stable `FileId(pub u64)` across renames |
| Invalidation | Dependency-driven |
| Branch support | Copy-on-write `BranchOverlay` |
| Integrity | Merkle `root_hash()` over `(path, fingerprint)` pairs |
| Cache | Fail-closed: damaged cache = error, never silent rebuild |

## Project Graph Sync

| Property | Value |
|----------|-------|
| Magic | `b"MNKG\0\0\0\x01"` |
| Max size | 64 MiB |
| Refusals | `TamperedCiphertext`, `AuthenticationFailed`, `WrongProject`, `InvariantViolation` |
| Import gate | Compiled by `#[path]` from `memnoth-engine` |
| ACLs | Enforced server-side |

## Graph Compression (Feature-Gated)

```toml
[features]
graph-compression = []
```

- Writes only a sidecar: `<store>.compact`, magic `MNTHCMP1`
- Never touches `graph.db`
- Two-step safety: `CompactConfig::enabled` (off by default) → `try_enable()` → `check_compatibility()`
- Experiments: `partition_by_scope`, `CompactIndex` (u32/u16 IDs), `MmapView`, delta snapshots

## Conformance Layer Schemas

| Module | Schema | Standalone? |
|--------|--------|-------------|
| `symbol_query_ir.rs` | `mn-symbol-query-ir/1` | Yes (std-only) |
| `symbol_conformance_verb.rs` | `mn-interchange-conformance/1` | No |
| `harness_compat_matrix.rs` | `mn-harness-compat/1` | Yes |
| `harness_compat_matrix_verb.rs` | `mn-harness-compat-report/1` | No |
| `monorepo_sharding.rs` | `mn-monorepo-sharding/1` | Yes (std-only) |
| `cross_editor_twin.rs` | `mn-cross-editor-twin/1` | Yes (std-only) |

## Supported Languages (monorepo_sharding)

```
cpp, go, java, javascript, python, ruby, rust, typescript
```

Unknown languages named, never folded into coverage numbers.

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/code/README.md](../../src/code/README.md)
