# context/ — Runtime Context & Assembly

Where everything lives on disk, resolved once. Plus the context-assembly features: compile/verify cores, compaction accounting, PDF extraction, and Wave-6 feature modules.

## Files

```
context/
├── mod.rs                  AppContext, Config, session mode, MCP resolution (1,761 lines)
│
├── context_compile.rs      Pure lowering core: task → compile plan
├── context_compile_verb.rs CLI front end for the compile core
├── unified.rs              Unified cited context: mn context search/remember/explain/pack/stale
├── context_verify.rs       Pure receipt verification: prefix identity (496 lines)
├── context_verify_verb.rs  mn context verify wiring (422 lines)
├── compaction_loss.rs      Compaction loss accounting per event (2,013 lines)
├── pdf_text.rs             PDF text layer extraction (488 lines)
├── local_wiki.rs           Publish gate: cited + accepted only (304 lines)
├── memory_admin.rs         Fact scope promotion ladder (208 lines)
├── memory_compiler.rs      Compiler receipt from measured counts (138 lines)
└── context_access_audit.rs Who read which context (91 lines)
```

## Architecture

```mermaid
graph TD
    subgraph "Runtime context"
        APPCTX["AppContext<br/>root, vault, graph, sessions, config"]
        CONFIG["Config<br/>mcp_url, profile, provider, sync, ui"]
        SESSIONMODE["SessionMode<br/>Normal / Incognito / IncognitoStrict"]
    end

    subgraph "Compile / Verify"
        COMPILE["context_compile.rs<br/>pure core"]
        COMPILEV["context_compile_verb.rs<br/>CLI wiring"]
        VERIFY["context_verify.rs<br/>pure core"]
        VERIFYV["context_verify_verb.rs<br/>CLI wiring"]
    end

    subgraph "Accounting"
        COMPACTION["compaction_loss.rs<br/>per-event partition"]
        PDF["pdf_text.rs<br/>text layer reader"]
    end

    subgraph "Wave-6 features"
        WIKI["local_wiki.rs<br/>publish gate"]
        ADMIN["memory_admin.rs<br/>draft → reviewed → promoted"]
        COMPILER["memory_compiler.rs<br/>receipt"]
        ACCESS["context_access_audit.rs<br/>access log"]
    end

    APPCTX --> CONFIG
    COMPILE --> COMPILEV
    VERIFY --> VERIFYV

    style APPCTX fill:#2196f3,color:#fff
    style COMPILE fill:#4caf50,color:#fff
    style VERIFY fill:#4caf50,color:#fff
```

## AppContext

"Everything a command needs to know about the machine it is on." Resolved once at startup.

| Field | Default | Override |
|-------|---------|----------|
| `root` | cwd | `--root` |
| `vault_path` | `~/.memnoth/vault.db` | `--vault` |
| `graph_path` | `<root>/.memnoth/graph.db` | — |
| `sessions_dir` | `~/.memnoth/sessions/` | — |
| `config_path` | `~/.memnoth/config.toml` | — |
| `namespace` | `"default"` | `--namespace` |
| `mcp_binary` | resolved from env/beside/path | `MEMNOTH_MCP_BIN` |

Key methods: `open_vault()`, `mcp_token()`, `auth_token()`, `coord_path()`, `ensure_home()`, `denied_tools()`.

## Config

Never holds a secret. Sections: `provider`, `sync`, `privacy`, `ui`, `onboarding`, `tools`, `update`.

## Pure Core + Verb Pattern

| Pure Core | Verb Wiring | What the verb adds |
|-----------|-------------|--------------------|
| `context_compile.rs` | `context_compile_verb.rs` | File/session reads, `run(&Args) -> Result<Value>` |
| `context_verify.rs` | `context_verify_verb.rs` | Session tape reads, `redaction_closed` invariant |

## Honesty Rules

- `context_compile`: `offered == shown + skipped` — every offer is a load receipt
- `context_verify`: mismatch is a failure, never a warning; content-free report (hashes/counts/labels only)
- `compaction_loss`: every number is measured or explicitly null with a reason
- `memory_compiler`: refuses empty/mismatched model; no percentages invented
- `local_wiki`: every input page leaves exactly one receipt; `counts_reconcile` invariant

---

**See also:** [docs/src/context.md](../../docs/src/context.md)
