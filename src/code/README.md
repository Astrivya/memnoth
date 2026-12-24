# code/ — Indexing, Worktree, Conformance

Four strands: workspace execution (git worktrees), incremental indexing, cloud graph sync, and the honesty/conformance layer.

## Files

```
code/
├── mod.rs                      Module declarations (15 pub mod)
│
├── worktree.rs                 create, list, clean, prune, diff, batch, parallel
├── incremental_index.rs        Pure policy: BLAKE3 fingerprints, Merkle root (53 KB)
├── incremental_index_wire.rs   Persistence edge: checksummed cache
├── lsp_diag.rs                 Post-edit diagnostics (bounded, opt-in)
├── project_graph_sync.rs       Client-encrypted project-scoped snapshots (68 KB)
├── graph_compression.rs        Feature-gated compact storage experiment (69 KB)
│
├── symbol_conformance.rs       Per-language symbol conformance grading
├── symbol_conformance_verb.rs  Memory interchange conformance verb
├── symbol_query_ir.rs          One query shape for every legacy kg verb
├── harness_compat_matrix.rs    Reader/validator for harness-compat.json
├── harness_compat_matrix_verb.rs  Wired host × feature report
├── monorepo_sharding.rs        Language coverage matrix
├── cross_editor_twin.rs        Byte-exact cross-editor receipt comparison
└── exit_ramp_import.rs         Heuristic importer with secret quarantine
```

## Architecture

```mermaid
graph TD
    subgraph "Workspace execution"
        WT["worktree.rs<br/>memnoth_worktree"]
    end

    subgraph "Indexing pipeline"
        II["incremental_index.rs<br/>pure policy"]
        IIW["incremental_index_wire.rs<br/>persistence"]
        LSP["lsp_diag.rs<br/>post-edit feedback"]
    end

    subgraph "Cloud sync"
        PGS["project_graph_sync.rs<br/>encrypt/push/pull/restore"]
    end

    subgraph "Honesty / conformance"
        SC["symbol_conformance.rs"]
        SCV["symbol_conformance_verb.rs"]
        SQIR["symbol_query_ir.rs"]
        HCM["harness_compat_matrix.rs"]
        HCMV["harness_compat_matrix_verb.rs"]
        MONO["monorepo_sharding.rs"]
        TWIN["cross_editor_twin.rs"]
        EXIT["exit_ramp_import.rs"]
    end

    subgraph "Feature-gated"
        GC["graph_compression.rs<br/>#[cfg(feature = graph-compression)]"]
    end

    WT --> MEMNOTH_WORKTREE["memnoth_worktree crate"]
    II --> IIW
    PGS --> CLOUD["memnoth_cloud_client"]
    SC --> SQIR
    HCM --> HCMV

    style WT fill:#2196f3,color:#fff
    style II fill:#4caf50,color:#fff
    style PGS fill:#ff9800,color:#fff
    style SC fill:#9c27b0,color:#fff
    style GC fill:#78909c,color:#fff
```

## Paired Pattern: Pure Core + Wired Edge

Several modules follow a two-file pattern:

| Pure Core | Wired Edge | What the edge adds |
|-----------|------------|--------------------|
| `incremental_index.rs` | `incremental_index_wire.rs` | Checksummed cache at `.memnoth/incremental-index.json` |
| `harness_compat_matrix.rs` | `harness_compat_matrix_verb.rs` | CLI args, report struct, `run(&Args) -> Result<Value>` |
| `symbol_conformance.rs` | `symbol_conformance_verb.rs` | Vault subject, `run(&Args) -> Result<Value>` |

The pure cores are `std`-only, define their own mini-JSON `enum Value`, and are tested standalone via `#[path]` inclusion in external test files.

## Incremental Index

BLAKE3 `Fingerprint` re-hash before trust. Stable `FileId` across renames. Dependency-driven invalidation. Copy-on-write `BranchOverlay`. Merkle `root_hash()` over `(path, fingerprint)` pairs. Fail-closed cache: damaged cache = error, never silent rebuild.

## Project Graph Sync

Client-encrypted, project-scoped code graph snapshots:

- `SNAPSHOT_MAGIC = b"MNKG\0\0\0\x01"`, max 64 MiB
- `SnapshotRefusal::{TamperedCiphertext, AuthenticationFailed, WrongProject, InvariantViolation}`
- Compiles the engine's import gate by `#[path]` inclusion
- Project ACLs enforced server-side

## Graph Compression (Feature-Gated)

`#[cfg(feature = "graph-compression")]`. Writes only a sidecar (`<store>.compact`, magic `MNTHCMP1`), never touches `graph.db`. Two-step safety: `CompactConfig::enabled` (off by default) then `try_enable` round-trips through `check_compatibility`.

Experiments: `partition_by_scope`, `CompactIndex` (u32 node IDs / u16 scope IDs), `MmapView` zero-copy reads, delta snapshots.

## Conformance Layer

| Module | Schema | Purpose |
|--------|--------|---------|
| `symbol_conformance.rs` | — | Per-language grading against oracle ground truth |
| `symbol_conformance_verb.rs` | `mn-interchange-conformance/1` | Memory interchange: pass/fail/unknown |
| `symbol_query_ir.rs` | `mn-symbol-query-ir/1` | One query shape for def/refs/callers/callees/impact/tests_for/explore |
| `harness_compat_matrix.rs` | `mn-harness-compat/1` | Reader for `contract/harness-compat.json` |
| `monorepo_sharding.rs` | `mn-monorepo-sharding/1` | 8 tree-sitter languages, coverage matrix |
| `cross_editor_twin.rs` | `mn-cross-editor-twin/1` | Byte-exact receipt comparison |
| `exit_ramp_import.rs` | — | Secret-field-name quarantine, `offered == imported + quarantined + skipped` |

All enforce: `unknown` never folds into `pass` or `fail`; denominators travel with every figure.

---

**See also:** [docs/src/code.md](../../docs/src/code.md) for the centralized deep-dive.
