/// Length of a hex-encoded SHA-256 digest. Asserted by the tests below.
#[cfg(test)]
const HASH_HEX_LEN: usize = 64;
/// One audited action.
///
/// `seq` and the two hash fields make the event part of a chain; the rest is
/// the decision itself. `at` is supplied by the caller so a ledger is
/// deterministic in tests.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AuditEvent {
    /// 1-based position in the chain.
    pub seq: u64,
    /// Wall-clock milliseconds since the epoch.
    pub at: i64,
    /// Who/what performed the action (agent id, surface, user). Part of the
    /// seal: changing the actor after the fact must break the chain, otherwise
    /// an audit line cannot answer "who did this" honestly.
    #[serde(default = "default_actor")]
    pub actor: String,
    /// What happened, e.g. `entity.forget`, `entity.merge`, `vault.checkpoint`.
    pub action: String,
    /// What it happened to. Redacted before sealing.
    pub target: String,
    /// `applied`, `skipped`, `denied`, `failed`.
    pub outcome: String,
    /// Structured detail. Redacted before sealing.
    pub detail: Value,
    /// Hash of the previous event (`""` for the first event in a chain).
    pub prev: String,
    /// This event's hash.
    pub hash: String,
}
impl AuditEvent {
    /// Recompute this event's hash from its fields. Equal means the fields and
    /// the hash agree; `false` means the event was edited after sealing.
    pub fn hash_matches(&self) -> bool {
        let detail = serde_json::to_string(&self.detail).unwrap_or_default();
        seal_hash_with_actor(
            self.seq,
            self.at,
            &self.actor,
            &self.action,
            &self.target,
            &self.outcome,
            &detail,
            &self.prev,
        ) == self.hash
    }
}
/// Somewhere an audit event can be delivered.
pub trait AuditSink: Send {
    /// Deliver one event. Called after it has been sealed.
    fn record(&mut self, event: &AuditEvent) -> Result<()>;
    /// A short name for diagnostics (`file`, `memory`, `callback`).
    fn name(&self) -> &'static str;
}
/// Append-only JSONL destination: one event per line, flushed per write.
pub struct JsonlFileSink {
    path: PathBuf,
    file: File,
}
impl JsonlFileSink {
    /// Open (creating if needed) `path` for appending, creating parent dirs.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create audit dir {}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("open audit log {}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            file,
        })
    }

    /// Where this sink writes.
    pub fn path(&self) -> &Path {
        &self.path
    }
}
impl AuditSink for JsonlFileSink {
    fn record(&mut self, event: &AuditEvent) -> Result<()> {
        let line = serde_json::to_string(event)?;
        // Flush per event: an acknowledged decision must be on disk before the
        // caller is told it happened.
        writeln!(self.file, "{line}")?;
        self.file.flush()?;
        Ok(())
    }

    fn name(&self) -> &'static str {
        "file"
    }
}
/// In-memory destination, for tests and for a caller that wants the events to
/// inspect rather than to persist.
#[derive(Default)]
pub struct MemorySink {
    /// Events received, in order.
    pub events: Vec<AuditEvent>,
}
impl AuditSink for MemorySink {
    fn record(&mut self, event: &AuditEvent) -> Result<()> {
        self.events.push(event.clone());
        Ok(())
    }

    fn name(&self) -> &'static str {
        "memory"
    }
}
/// Destination that forwards each event to a caller-supplied function — the
/// seam for a webhook, a socket or an OTel exporter without an HTTP dependency
/// in this crate.
pub struct CallbackSink<F: FnMut(&AuditEvent) -> Result<()> + Send> {
    f: F,
}
impl<F: FnMut(&AuditEvent) -> Result<()> + Send> CallbackSink<F> {
    /// Wrap `f` as a sink.
    pub fn new(f: F) -> Self {
        Self { f }
    }
}
impl<F: FnMut(&AuditEvent) -> Result<()> + Send> AuditSink for CallbackSink<F> {
    fn record(&mut self, event: &AuditEvent) -> Result<()> {
        (self.f)(event)
    }

    fn name(&self) -> &'static str {
        "callback"
    }
}
/// Fan-out to several destinations. Every sink is attempted; the first error is
/// returned after the others have been given their copy, so one broken
/// destination cannot silently swallow the record.
pub struct TeeSink {
    sinks: Vec<Box<dyn AuditSink>>,
}
impl TeeSink {
    /// Build a fan-out sink.
    pub fn new(sinks: Vec<Box<dyn AuditSink>>) -> Self {
        Self { sinks }
    }
}
impl AuditSink for TeeSink {
    fn record(&mut self, event: &AuditEvent) -> Result<()> {
        let mut first_err = None;
        for sink in &mut self.sinks {
            if let Err(e) = sink.record(event)
                && first_err.is_none()
            {
                first_err = Some(e);
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn name(&self) -> &'static str {
        "tee"
    }
}
/// The producer side: seals events, advances the chain, fans out to sinks.
///
/// A ledger holds the chain head (`seq`, `last_hash`) so events stay linked
/// whether or not the process that produced them is still running —
/// [`AuditLedger::resume`] picks the head back up from an existing file.
pub struct AuditLedger {
    sinks: Vec<Box<dyn AuditSink>>,
    seq: u64,
    last_hash: String,
    /// Actor recorded on events (agent id, surface, user).
    actor: String,
}
impl AuditLedger {
    /// A fresh ledger with no sinks and an empty chain.
    pub fn new() -> Self {
        Self {
            sinks: Vec::new(),
            seq: 0,
            last_hash: String::new(),
            actor: "memnoth".to_string(),
        }
    }

    /// A ledger that appends to `path` and continues an existing chain there.
    ///
    /// A tampered log is refused, not silently continued: resuming from a
    /// broken head would let a new event launder the corrupted chain by
    /// pointing at the last (possibly edited) hash as though it were valid.
    pub fn resume(path: &Path) -> Result<Self> {
        if path.exists() {
            let verdict = verify_log(path)?;
            if !verdict.ok {
                anyhow::bail!(
                    "refusing to resume tampered audit log {}: seq {:?}: {}",
                    path.display(),
                    verdict.first_bad_seq,
                    verdict
                        .reason
                        .unwrap_or_else(|| "invalid chain".to_string())
                );
            }
        }
        let state = read_chain(path)?;
        let mut ledger = Self::new();
        ledger.add_sink(Box::new(JsonlFileSink::open(path)?));
        ledger.seq = state.events;
        ledger.last_hash = state.last_hash;
        Ok(ledger)
    }

    /// Attach a destination.
    pub fn add_sink(&mut self, sink: Box<dyn AuditSink>) -> &mut Self {
        self.sinks.push(sink);
        self
    }

    /// Set the actor stamped on subsequent events.
    pub fn set_actor(&mut self, actor: &str) -> &mut Self {
        self.actor = actor.to_string();
        self
    }

    /// Events emitted by this ledger so far.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Current chain head hash (empty before the first event).
    pub fn head(&self) -> &str {
        &self.last_hash
    }

    /// Seal and deliver one event. Target and detail are redacted first.
    ///
    /// The chain advances even with no sinks attached, so a caller can run
    /// without destinations and later resume into a file that continues from the
    /// same head only if that head was persisted — see [`AuditLedger::resume`].
    pub fn emit(
        &mut self,
        action: &str,
        target: &str,
        outcome: &str,
        detail: Value,
        at: i64,
    ) -> Result<AuditEvent> {
        let target = redact(target);
        let detail = redact_value(&detail);
        let detail_json = serde_json::to_string(&detail)?;
        let seq = self.seq + 1;
        let actor = redact(&self.actor);
        let hash = seal_hash_with_actor(
            seq,
            at,
            &actor,
            action,
            &target,
            outcome,
            &detail_json,
            &self.last_hash,
        );
        let event = AuditEvent {
            seq,
            at,
            actor,
            action: action.to_string(),
            target,
            outcome: outcome.to_string(),
            detail,
            prev: self.last_hash.clone(),
            hash: hash.clone(),
        };
        // Every destination is attempted, and the chain advances regardless:
        // one unreachable destination must not rewind the ledger's position or
        // replay an event under a second sequence number. The first failure is
        // returned after the others have their copy.
        let mut first_err = None;
        for sink in &mut self.sinks {
            if let Err(e) = sink.record(&event)
                && first_err.is_none()
            {
                first_err = Some(e);
            }
        }
        self.seq = seq;
        self.last_hash = hash;
        match first_err {
            Some(e) => Err(e.context(format!("audit delivery failed for seq {seq}"))),
            None => Ok(event),
        }
    }

    /// The actor this ledger stamps on events.
    pub fn actor(&self) -> &str {
        &self.actor
    }
}
impl Default for AuditLedger {
    fn default() -> Self {
        Self::new()
    }
}
/// State recovered from an existing log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainState {
    /// Number of events read.
    pub events: u64,
    /// Hash of the last event (empty for an empty log).
    pub last_hash: String,
}
/// Result of verifying an audit log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditVerification {
    /// Events read.
    pub events: u64,
    /// `true` when every event's hash matches and every link is intact.
    pub ok: bool,
    /// Sequence number of the first event that fails, when `ok == false`.
    pub first_bad_seq: Option<u64>,
    /// Why it failed.
    pub reason: Option<String>,
}
