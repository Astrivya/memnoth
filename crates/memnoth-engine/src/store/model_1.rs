/// Default busy timeout for [`MemoryEngine::open_with_options`]: five seconds of
/// waiting for another writer beats failing a write in a multi-surface process.
pub const DEFAULT_BUSY_TIMEOUT_MS: u64 = 5_000;
/// Knobs for opening a vault. One field today; a struct rather than a parameter
/// so adding the next knob is not a breaking change for every caller.
#[derive(Debug, Clone, Copy, Default)]
pub struct VaultOptions {
    /// Milliseconds to wait for a competing writer before failing.
    /// `None` → [`DEFAULT_BUSY_TIMEOUT_MS`].
    pub busy_timeout_ms: Option<u64>,
}
/// Which built-in retrieval arms fire for one query (R2). The ablation
/// contract for the 7-run matrix (full + one arm off per run): the sprint
/// harness holds everything else fixed and flips one flag. CE is
/// caller-side — skip the `rerank_with_ce` call for the no-CE run.
#[derive(Debug, Clone, Copy)]
pub struct ArmMask {
    /// arm 0: entity FTS (name/summary).
    pub entity_fts: bool,
    /// arm 1: observation FTS → owning entities.
    pub obs_fts: bool,
    /// arm 2: link-expansion graph arm (R2 additive scoring).
    pub graph: bool,
    /// arm 3: temporal-window arm (R2; fires only on temporal queries).
    pub temporal: bool,
    /// R1 micro-boosts (`micro_boost`, else neutral 1.0).
    pub boosts: bool,
}
impl ArmMask {
    /// Full pipeline: every arm + boosts (CE stays caller-side).
    pub fn full() -> Self {
        Self {
            entity_fts: true,
            obs_fts: true,
            graph: true,
            temporal: true,
            boosts: true,
        }
    }
    /// 7-run matrix preset: entity-FTS arm off.
    pub fn no_entity_fts() -> Self {
        Self {
            entity_fts: false,
            ..Self::full()
        }
    }
    /// 7-run matrix preset: observation arm off.
    pub fn no_obs_fts() -> Self {
        Self {
            obs_fts: false,
            ..Self::full()
        }
    }
    /// 7-run matrix preset: graph-expansion arm off.
    pub fn no_graph() -> Self {
        Self {
            graph: false,
            ..Self::full()
        }
    }
    /// 7-run matrix preset: temporal-window arm off.
    pub fn no_temporal() -> Self {
        Self {
            temporal: false,
            ..Self::full()
        }
    }
    /// 7-run matrix preset: micro-boosts neutral (1.0).
    pub fn no_boosts() -> Self {
        Self {
            boosts: false,
            ..Self::full()
        }
    }
}
impl Default for ArmMask {
    fn default() -> Self {
        Self::full()
    }
}
/// Component counts of a store snapshot, plus their combined total.
///
/// Produced by [`store_counts`]. Every field is `usize`; `total` is computed
/// with saturating addition so it never overflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreCounts {
    /// Beliefs held by the store.
    pub beliefs: usize,
    /// Episodes recorded by the store.
    pub episodes: usize,
    /// Edges recorded by the store.
    pub edges: usize,
    /// Saturating sum of the three component counts.
    pub total: usize,
}
/// A temporal property-graph vault.
///
/// # Audit destination
///
/// A vault journal is the system of record for its own changes; an audit
/// ledger is where those decisions are *delivered* so an outside party can read
/// them. Attach one with [`MemoryEngine::attach_audit`] and the engine emits an
/// event for every invalidation it performs (revoke, reopen, merge).
///
/// Delivery is deliberately **outside** the write path's success condition: the
/// belief has already committed to the journal by the time a sink is called, and
/// failing the operation afterwards would report an error for a change that did
/// happen. A destination outage is therefore counted in
/// [`MemoryEngine::audit_failures`] and never rolls back a belief. The mutex
/// keeps the engine `Send + Sync` for the surfaces that share one vault.
pub struct MemoryEngine {
    conn: Connection,
    audit: Mutex<Option<AuditLedger>>,
    audit_failures: AtomicU64,
}
/// One `memory_links` row as the temporal arm reads it: the link id, the two
/// endpoints, the kind, the optional reason, and when it was created.
pub type MemoryLinkRow = (i64, i64, i64, String, Option<String>, i64);
