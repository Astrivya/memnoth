# evidence/ — Centralized Reference

Deep-dive companion to [src/evidence/README.md](../../src/evidence/README.md).

## Dependency Tiers

```mermaid
graph TD
    subgraph "Tier 1: std-only"
        LEDGER["ledger.rs"]
        PROOFSUM["proof_summaries.rs"]
        FORGET["forget_proof.rs"]
        PACKS["evidence_packs.rs"]
        TRUSTS["data_trusts.rs"]
    end

    subgraph "Tier 2: sha2/serde"
        PROVENANCE["evidence_links_verb.rs"]
        SELECTIVE["selective_disclosure.rs"]
    end

    subgraph "Tier 3: engine-wired"
        RECEIPT["receipt.rs"]
        AUDIT["audit_cmd.rs"]
        LINKS["evidence_links.rs"]
    end

    RECEIPT --> AUDIT
    LINKS --> PROVENANCE
    RECEIPT --> PROOFSUM

    style RECEIPT fill:#e91e63,color:#fff
    style LEDGER fill:#4caf50,color:#fff
    style PROVENANCE fill:#ff9800,color:#fff
```

## Receipt Flow

```mermaid
graph LR
    COMMIT["git commit"] --> HOOK["post-commit hook"]
    HOOK --> WRITE["receipt::write(ctx, commit)"]
    WRITE --> FILE[".memnoth/receipts/<sha>.json"]
    FILE --> VERIFY["receipt::verify(ctx, commit)"]
    VERIFY --> RENDER["receipt::render(&Receipt)"]

    style WRITE fill:#2196f3,color:#fff
```

## Receipt Fields

| Field | Rule |
|-------|------|
| `impacted_tests` | `[]` = graph consulted, `null` = not consulted |
| `beliefs` | `Belief::unknown` — never a plausible substitute |
| `approval` | Who allowed it |
| `verification` | Checks that actually ran |

Idempotent. Bound to full commit id. Moved/amended commit = named failure, not crash.

## Audit Chain

```
AuditEvent[0] → sha256 → AuditEvent[1] → sha256 → ... → AuditEvent[N]
```

- `audit_cmd.rs` reads the hash-chained JSONL journal
- Verifies the chain
- Export is a copy, not a conversion

## Ledger Rules (mn-ledger/1)

| Rule | Enforcement |
|------|-------------|
| Replay is inert | First admitted entry per `ref_id` wins |
| Refund voids spend | Can never mint credit |
| Balance never negative | `apply` refuses |

Kinds: `grant` / `debit` / `refund` (aliases: `credit` / `spend` / `void`).

## Evidence Links

- Links append-only (`MemoryEngine::add_memory_link`)
- Review queue is review-not-repair
- Enqueue idempotent per `(source, observed_revision)`

## Provenance Chain

```
SourceIdentity[] → seal_link → ChainLink[] → hash-chained → ProvenanceChain
```

Verification states: `verified` / `truncated` / `fork` / `broken` / `empty`.

"Hashes bind bodies; they do not prove authorship."

## Selective Disclosure

- Revealed claims carry values
- Hidden claims: SHA-256 commitments + root hash
- `verify` recomputes
- **A commitment is not encryption** — guessable values can be tested

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/evidence/README.md](../../src/evidence/README.md)
