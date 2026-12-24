# evidence/ — Proof, Receipts, Audit

Everything that lets a claim be checked later: commit receipts, hash-chained audit trail, typed evidence links, provenance chain, ledger semantics, proof-carrying summaries.

## Files

```
evidence/
├── mod.rs                    Module declarations (10 pub mod)
│
├── receipt.rs                mn-receipt/1: what changed, who allowed it (1,115 lines)
├── audit_cmd.rs              mn audit: hash-chained journal verification (655 lines)
├── evidence_links.rs         Typed evidence_for links + review queue (435 lines)
├── evidence_links_verb.rs    Provenance chain: seal + verify offline (411 lines)
├── ledger.rs                 Hosted credits ledger: grant/debit/refund (351 lines)
├── proof_summaries.rs        Proof-carrying summaries with drill-down (346 lines)
├── forget_proof.rs           Forget verification: probe named surfaces (245 lines)
├── evidence_packs.rs         Enterprise evidence pack pilot gate (204 lines)
├── data_trusts.rs            Data trusts charter gate (165 lines)
└── selective_disclosure.rs   Reveal claims, commit to the rest (156 lines)
```

## Architecture

```mermaid
graph TD
    subgraph "Engine-wired"
        RECEIPT["receipt.rs<br/>mn-receipt/1"]
        AUDIT["audit_cmd.rs<br/>mn-audit/1"]
        LINKS["evidence_links.rs<br/>evidence_for + review queue"]
    end

    subgraph "sha2/serde only"
        PROVENANCE["evidence_links_verb.rs<br/>mn-provenance/1"]
        SELECTIVE["selective_disclosure.rs<br/>mn-selective-disclosure/1"]
    end

    subgraph "std-only"
        LEDGER["ledger.rs<br/>mn-ledger/1"]
        PROOFSUM["proof_summaries.rs<br/>mn-proof-summaries/1"]
        FORGET["forget_proof.rs<br/>mn-forget-verification/1"]
        PACKS["evidence_packs.rs<br/>mn-evidence-packs/1"]
        TRUSTS["data_trusts.rs<br/>mn-data-trusts/1"]
    end

    RECEIPT --> AUDIT
    LINKS --> PROVENANCE
    RECEIPT --> PROOFSUM

    style RECEIPT fill:#e91e63,color:#fff
    style AUDIT fill:#e91e63,color:#fff
    style LEDGER fill:#4caf50,color:#fff
```

## Receipt Discipline

Every module stamps `SCHEMA: &str = "mn-*/1"` and emits a JSON receipt. Three dependency tiers:

| Tier | Modules | Dependencies |
|------|---------|-------------|
| std-only | `ledger`, `proof_summaries`, `forget_proof`, `evidence_packs`, `data_trusts` | `std` only |
| sha2/serde | `selective_disclosure`, `evidence_links_verb` | `sha2`, `serde` |
| engine-wired | `receipt`, `audit_cmd`, `evidence_links` | `memnoth_engine`, `AppContext` |

## Key Invariants

| Module | Invariant |
|--------|-----------|
| `receipt.rs` | Every field is measured or explicitly `null` with a reason |
| `audit_cmd.rs` | Export is a copy, not a conversion |
| `evidence_links.rs` | Links append-only; review queue is review-not-repair |
| `ledger.rs` | Replay is inert; refund voids spend; balance never negative |
| `proof_summaries.rs` | `drill` re-derives the digest — post-hoc edits are detected |
| `forget_proof.rs` | One receipt per input surface; omissions visible as gaps |
| `selective_disclosure.rs` | Commitment is not encryption — guessable values can be tested |

---

**See also:** [docs/src/evidence.md](../../docs/src/evidence.md)
