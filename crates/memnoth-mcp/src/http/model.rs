const DEFAULT_BIND: &str = "127.0.0.1:7842";
/// Wall-clock budget for one HTTP request, counted from admission.
///
/// Each connection is served by its own task, so a stalled peer does not block
/// another. What it can still do is hold one task, one connection slot and one
/// byte reservation for ever, which is what this budget stops. It is the SSE
/// loop's deadline and the plain-JSON answer's timeout: when it expires the
/// request is cancelled and the client is told, instead of the engine working
/// for nobody. Ten minutes is longer than any legitimate tool call except a cold
/// repo-wide index, which is why long-running work is documented to go through
/// the Tasks extension. The whole-connection backstop in `serve_http` is this
/// budget plus the read and write budgets, so it can never preempt it.
const CONNECTION_BUDGET: std::time::Duration = std::time::Duration::from_secs(600);
/// Opt-in per-tenant vault isolation for the HTTP transport.
///
/// Set `MEMNOTH_MCP_TENANTS=on` and a request that carries a **verified**
/// principal (the `sub` claim of `hs256_user_jwt` / `rs256_zitadel_session`) is
/// served from `<vault dir>/tenants/<safe>-<hash>.db` instead of the shared
/// vault, so two principals sharing one server process cannot read each other's
/// memory. Coordination lands in the tenant vault too — both are opened from
/// the same path — so claims and messages are tenant-scoped as well.
///
/// **Off by default, deliberately.** Multi-tenant hosting changes where the
/// data lives; a deployment that silently relocated its vault is exactly the
/// surprise this crate's profile/reporting discipline exists to prevent. Open
/// mode (zero auth modes configured) and static-bearer mode (a shared secret
/// with no `sub`) have no principal to key on, so they keep the shared vault —
/// isolation needs an identity to isolate *by*, and inventing one would hand
/// every anonymous client the same bucket.
///
/// The file name is derived from the principal, never the principal verbatim: a
/// `sub` is attacker-influenced text and must not become a path. An
/// alphanumeric prefix is kept so an operator can tell the files apart, and a
/// hash makes the mapping stable across restarts — a per-process random name
/// would hand every restart an empty vault, which reads as data loss.
struct TenantVaults {
    enabled: bool,
    dir: PathBuf,
}
impl TenantVaults {
    /// `enabled` is combined with "is there a vault file at all": an in-memory
    /// server has nowhere to put a tenant vault, so tenancy stays off rather
    /// than failing per request.
    fn new(vault: Option<&Path>, enabled: bool) -> Self {
        let dir = vault
            .and_then(Path::parent)
            .map(|d| d.join("tenants"))
            .unwrap_or_else(|| PathBuf::from("tenants"));
        Self {
            enabled: enabled && vault.is_some(),
            dir,
        }
    }

    fn from_env(vault: Option<&Path>) -> Self {
        let on = std::env::var("MEMNOTH_MCP_TENANTS")
            .map(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "on" | "1" | "true" | "yes"
                )
            })
            .unwrap_or(false);
        Self::new(vault, on)
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    /// The vault path for one principal. Deterministic for a given principal,
    /// and safe for any input: the stem keeps only alphanumerics/dash/underscore
    /// (capped), so `../../etc/passwd` cannot escape the tenants directory, and
    /// the hash carries the identity that the sanitized stem may have dropped.
    fn path_for(&self, principal: &str) -> PathBuf {
        let digest = sha2::Sha256::digest(principal.as_bytes());
        let hash = digest[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        self.path_for_hash(principal, &hash)
    }

    /// Previous releases used `DefaultHasher` for the filename suffix. Keep
    /// this only as a migration source; it must never be used for new paths.
    fn legacy_path_for(&self, principal: &str) -> PathBuf {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        principal.hash(&mut hasher);
        self.path_for_hash(principal, &format!("{:016x}", hasher.finish()))
    }

    fn path_for_hash(&self, principal: &str, hash: &str) -> PathBuf {
        let stem: String = principal
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(24)
            .collect();
        let stem = if stem.is_empty() {
            "tenant".to_string()
        } else {
            stem
        };
        self.dir.join(format!("{stem}-{hash}.db"))
    }

    /// `None` when tenancy is off or this request has no usable principal —
    /// both cases mean "serve the shared vault", which is the pre-existing
    /// behaviour.
    fn key_for(&self, principal: Option<&str>) -> Option<String> {
        if !self.enabled {
            return None;
        }
        principal
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
    }

    /// The org-keyed shared vault a `mcp:team-vault` token routes to, instead
    /// of the per-sub vault: teammates in one org share one hosted team vault,
    /// or one vault per selected team when the token carries an explicit
    /// `team_id` claim (see [`team_vault_tenant_key_for`]).
    ///
    /// Requires tenancy on, a real principal, the team-vault scope and an
    /// `org:` scope in the token. A legacy token with no `team_id` keeps the
    /// org-shared key; an explicit team id routes to that team's own key.
    fn team_key_for(
        &self,
        principal: Option<&str>,
        scopes: &[String],
        team_id: Option<&str>,
    ) -> Option<String> {
        if !self.enabled {
            return None;
        }
        principal.map(str::trim).filter(|p| !p.is_empty())?;
        team_vault_tenant_key_for(scopes, team_id)
    }

    /// Open (or create) one tenant's vault + coordination room.
    /// Opened per request rather than cached: the vault `Connection` is not
    /// `Sync`, so a cache would mean holding a lock across an `await` for the
    /// whole request. The cost is one SQLite open (all schema statements are
    /// `IF NOT EXISTS`) on the opt-in multi-tenant path only; if a profile ever
    /// shows that mattering, the fix is a small pool of handles, not a redesign.
    fn open(&self, principal: &str) -> Result<(MemoryEngine, Coord, PathBuf)> {
        let path = self.path_for(principal);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create tenant dir {}", parent.display()))?;
        }
        let legacy = self.legacy_path_for(principal);
        if !path.exists() && legacy.exists() {
            // Same-directory rename is atomic. Concurrent first opens may race:
            // one moves the legacy file; the other can proceed once the new
            // path exists. Never replace an already-created destination.
            match std::fs::rename(&legacy, &path) {
                Ok(()) => {}
                Err(_error) if path.exists() => {}
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!(
                            "migrate tenant vault {} to stable path {}",
                            legacy.display(),
                            path.display()
                        )
                    });
                }
            }
        }
        secure_tenant_vault_path(&path)?;
        let engine = memnoth_engine::open_vault(&path)
            .with_context(|| format!("open tenant vault {}", path.display()))?;
        let coord = Coord::open(&path)
            .with_context(|| format!("open tenant coordination room {}", path.display()))?;
        Ok((engine, coord, path))
    }
}
struct HttpRequest {
    method: String,
    path: String,
    host: Option<String>,
    authorization: Option<String>,
    /// `MCP-Protocol-Version`: required on every request except
    /// `server/discover`, which is the probe that teaches it.
    protocol_version: Option<String>,
    /// `Mcp-Method` / `Mcp-Name`: the routing headers added by the 2026-07-28
    /// revision (SEP-2243), validated against the body in `handle_post`.
    mcp_method: Option<String>,
    mcp_name: Option<String>,
    /// `Mcp-Session-Id`: only a legacy `initialize` mints one. Modern
    /// stateless requests carry none, and one presented here is honoured
    /// only while it names a live legacy session (see `LegacySessions`).
    session_id: Option<String>,
    /// `Origin`: browser callers send it, non-browser clients do not. A
    /// present value that is neither the `Host` origin nor allowlisted is
    /// refused before dispatch (see `origin_allowed`).
    origin: Option<String>,
    /// `X-Memnoth-Csrf`, required only when the operator opts in with
    /// `MEMNOTH_MCP_REQUIRE_CSRF=1`. Bearer-only MCP clients are unaffected by
    /// the default; browser-driven callers can be forced to prove same-origin.
    csrf: Option<String>,
    /// `Accept`: what response shapes the client can read. Drives the choice
    /// between a single JSON body and a request-scoped SSE stream.
    accept: Option<String>,
    body: Vec<u8>,
    /// The share of the in-flight body budget this request's bytes hold. Never
    /// read: holding it is the point, because dropping it with the request is
    /// what returns the bytes to the budget on every exit path.
    _body_budget: Option<tokio::sync::OwnedSemaphorePermit>,
}
/// Live legacy sessions, minted by a legacy HTTP `initialize` and recognised
/// on later requests that carry the id back. Bounded: minting past the cap
/// evicts the oldest session, whose next request then reads as unknown.
///
/// A session id is not a credential in this transport: every request still
/// passes the authenticator before dispatch, so the id only selects the
/// legacy response envelope. It is nevertheless derived from OS entropy
/// where the platform exposes it (time, pid and a counter are mixed in on
/// every platform) and hashed, so ids are neither sequential nor guessable
/// from a neighbouring one.
struct LegacySessions {
    state: std::sync::Mutex<LegacySessionState>,
}
struct LegacySessionState {
    order: VecDeque<String>,
    /// Live session ids mapped to whether that client declared
    /// `capabilities.elicitation` during `initialize`.
    live: std::collections::HashMap<String, bool>,
}
/// Most live legacy sessions one server process tracks. A legacy initialize
/// beyond the cap evicts the oldest session rather than growing without bound.
const MAX_LEGACY_SESSIONS: usize = 1024;
impl LegacySessions {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(LegacySessionState {
                order: VecDeque::new(),
                live: std::collections::HashMap::new(),
            }),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut LegacySessionState) -> R) -> R {
        f(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Mint, record and return a fresh session id (128-bit digest, hex).
    fn mint(&self, elicitation: bool) -> String {
        let id = mint_legacy_session_id();
        self.with(|state| {
            state.order.push_back(id.clone());
            state.live.insert(id.clone(), elicitation);
            while state.live.len() > MAX_LEGACY_SESSIONS {
                let Some(oldest) = state.order.pop_front() else {
                    break;
                };
                state.live.remove(&oldest);
            }
        });
        id
    }

    fn contains(&self, id: &str) -> bool {
        self.with(|state| state.live.contains_key(id))
    }

    fn declares_elicitation(&self, id: &str) -> bool {
        self.with(|state| state.live.get(id).copied().unwrap_or(false))
    }

    /// Drop one session. `false` when the id was not live.
    fn remove(&self, id: &str) -> bool {
        self.with(|state| state.live.remove(id).is_some())
    }
}

/// Pending server-initiated HTTP legacy elicitation requests.
///
/// The client receives `elicitation/create` on the request's SSE stream and
/// posts its JSON-RPC response back to the same `/mcp` endpoint with the legacy
/// session header; this map routes that response to the waiting worker.
struct HttpElicitations {
    next: std::sync::atomic::AtomicU64,
    waiting:
        std::sync::Mutex<std::collections::HashMap<String, std::sync::mpsc::SyncSender<Value>>>,
}

impl HttpElicitations {
    fn new() -> Self {
        Self {
            next: std::sync::atomic::AtomicU64::new(1),
            waiting: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn register(&self, id: String, tx: std::sync::mpsc::SyncSender<Value>) {
        self.waiting
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, tx);
    }

    fn remove(&self, id: &str) {
        self.waiting
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id);
    }

    /// Route a client's response to a pending server request. `true` when the
    /// id matched a waiting elicitation.
    fn complete(&self, message: &Value) -> bool {
        if message.get("method").is_some() {
            return false;
        }
        let Some(id) = message.get("id").and_then(Value::as_str) else {
            return false;
        };
        let waiter = self
            .waiting
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id);
        match waiter {
            Some(waiter) => {
                let _ = waiter.send(message.clone());
                true
            }
            None => false,
        }
    }

}

/// Legacy HTTP elicitation bridge: sends the server-initiated request on the
/// request's SSE stream and blocks the engine worker until the client posts its
/// answer back.
struct HttpLegacyElicit {
    sink: ProgressSink,
    pending: Arc<HttpElicitations>,
}

impl crate::mrtr::LegacyElicit for HttpLegacyElicit {
    fn elicit(&self, params: &Value) -> bool {
        let id = format!(
            "memnoth-elicit-{}",
            self.pending
                .next
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.pending.register(id.clone(), tx);
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": crate::mrtr::ELICIT_METHOD,
            "params": params,
        });
        self.sink.send(request);
        let timeout = std::env::var(crate::legacy_elicit::TIMEOUT_ENV)
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|ms| *ms > 0)
            .map(std::time::Duration::from_millis)
            .unwrap_or(std::time::Duration::from_secs(300));
        let response = match rx.recv_timeout(timeout) {
            Ok(response) => response,
            Err(_) => {
                self.pending.remove(&id);
                return false;
            }
        };
        crate::legacy_elicit::legacy_accepts(&response)
    }
}
/// The identity of one in-flight HTTP request.
///
/// A JSON-RPC id is unique per *client*, not per server, so the principal (or
/// the legacy session) is part of the key: two clients that both use id `1` are
/// two requests, and refusing the second as a duplicate of the first would be a
/// cross-tenant bug.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct HttpKey {
    /// The verified principal, or the legacy session id, or `anonymous`.
    scope: String,
    id: RequestId,
}

type HttpRegistry = RequestRegistry<HttpKey>;

/// The answer of one admitted request: `Some` is the JSON-RPC response, `None`
/// means the request was cancelled before it could commit one.
type AnswerFuture = std::pin::Pin<Box<dyn std::future::Future<Output = Option<Value>> + Send>>;

/// Most TCP connections this server serves at once, counting connections that
/// are still sending their request. The accept loop stops taking new ones while
/// the limit is reached, so the surplus waits in the listening socket's backlog
/// instead of turning into tasks and buffers here.
const MAX_HTTP_CONNECTIONS: usize = 64;
/// Most requests queued in front of the shared engine. A full queue refuses the
/// request with an explicit busy error rather than blocking a connection task
/// or growing without bound.
const MAX_HTTP_QUEUE: usize = 32;
/// Most requests in flight at once, across every client. Equal to the connection
/// bound: a request cannot be admitted without a connection to answer on.
const MAX_HTTP_IN_FLIGHT: usize = MAX_HTTP_CONNECTIONS;
/// Aggregate bytes of request bodies in flight. Charged in units of
/// [`HTTP_BUDGET_UNIT`] when the body is about to be read, returned when the
/// request is dropped.
const MAX_HTTP_INFLIGHT_BYTES: usize = 32 * 1024 * 1024;
const HTTP_BUDGET_UNIT: usize = 4096;
/// Largest request body accepted; a larger `Content-Length` is refused with 413
/// before a byte of body is read.
const MAX_REQUEST_BODY_BYTES: usize = 8 * 1024 * 1024;
/// Largest request head accepted; a larger one is refused with 431.
const MAX_REQUEST_HEADER_BYTES: usize = 1024 * 1024;
/// Time allowed to send the whole request head and body. This is the slowloris
/// bound: a client that opens a connection and stalls holds nothing past it.
const REQUEST_READ_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
/// Time allowed for one write to a streaming client. A reader that stops
/// draining its socket is cancelled after this, not left to pin a task.
const STREAM_WRITE_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
/// The error code of a request whose own deadline expired on the server.
///
/// The 2026-07-28 revision partitions the JSON-RPC server-error range: new
/// implementations must not allocate in `-32000..-32019`, must not emit an
/// undefined code from `-32020..-32099`, and should put codes for purposes the
/// specification does not define outside `-32768..-32000`. `-31000` is the last
/// case, so no client can read it as a protocol error defined elsewhere. The
/// `message` names the budget and `data.deadlineMs` repeats it as a number, so a
/// host can show a retry hint without parsing prose.
const ERR_REQUEST_DEADLINE: i64 = -31000;
/// Most progress events buffered for one stream. Small on purpose: a client that
/// cannot keep up loses intermediate progress updates, never the final answer,
/// which travels on its own one-shot channel.
const STREAM_PROGRESS_BUFFER: usize = 8;
/// Default interval of the SSE keep-alive comment. It is also the worst-case
/// delay before a closed stream is noticed while a tool reports nothing.
const DEFAULT_STREAM_KEEPALIVE: std::time::Duration = std::time::Duration::from_secs(15);

/// The clock that drives request deadlines.
///
/// Production always reads wall-clock time. A test can inject a manual clock
/// whose time only moves when the test advances it, so a request's deadline
/// expires when the test chooses and a healthy request cannot lose its budget
/// to host load or unrelated tests.
#[derive(Clone)]
pub(crate) struct HttpClock {
    #[cfg(test)]
    manual: Option<Arc<ManualClock>>,
}

impl std::fmt::Debug for HttpClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpClock").finish_non_exhaustive()
    }
}

#[cfg(test)]
struct ManualClock {
    base: tokio::time::Instant,
    elapsed_ms: std::sync::atomic::AtomicU64,
    updates: tokio::sync::watch::Sender<u64>,
}

/// Test handle for advancing the manual clock shared with one server.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ManualClockHandle(Arc<ManualClock>);

#[cfg(test)]
impl ManualClockHandle {
    pub(crate) fn advance(&self, by: std::time::Duration) {
        let delta = by.as_millis() as u64;
        let previous = self
            .0
            .elapsed_ms
            .fetch_add(delta, std::sync::atomic::Ordering::AcqRel);
        self.0.updates.send_replace(previous + delta);
    }
}

impl HttpClock {
    pub(crate) fn real() -> Self {
        Self {
            #[cfg(test)]
            manual: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn manual() -> (Self, ManualClockHandle) {
        let (updates, _) = tokio::sync::watch::channel(0u64);
        let manual = Arc::new(ManualClock {
            base: tokio::time::Instant::now(),
            elapsed_ms: std::sync::atomic::AtomicU64::new(0),
            updates,
        });
        (
            Self {
                manual: Some(Arc::clone(&manual)),
            },
            ManualClockHandle(manual),
        )
    }

    fn now(&self) -> tokio::time::Instant {
        #[cfg(test)]
        if let Some(manual) = &self.manual {
            return manual.base
                + std::time::Duration::from_millis(
                    manual.elapsed_ms.load(std::sync::atomic::Ordering::Acquire),
                );
        }
        tokio::time::Instant::now()
    }

    async fn sleep_until(&self, deadline: tokio::time::Instant) {
        #[cfg(test)]
        if let Some(manual) = &self.manual {
            let mut updates = manual.updates.subscribe();
            while self.now() < deadline {
                if updates.changed().await.is_err() {
                    return;
                }
            }
            return;
        }
        tokio::time::sleep_until(deadline).await;
    }

    /// Run `future` until `deadline`, returning `Err(())` when the clock reaches
    /// it first.
    async fn timeout_at<F: std::future::Future>(
        &self,
        deadline: tokio::time::Instant,
        future: F,
    ) -> std::result::Result<F::Output, ()> {
        #[cfg(test)]
        if self.manual.is_some() {
            tokio::pin!(future);
            // Same preference as `tokio::time::timeout_at`: an answer that is
            // ready when the clock reaches the deadline still wins.
            return tokio::select! {
                biased;
                output = &mut future => Ok(output),
                _ = self.sleep_until(deadline) => Err(()),
            };
        }
        tokio::time::timeout_at(deadline, future)
            .await
            .map_err(|_| ())
    }
}

/// The two clocks an operator may want to tune, and a test has to be able to
/// shorten without touching another server's.
///
/// Per server rather than process-wide: a test that needs a 400 ms read deadline
/// must not impose it on a server another test is using, and a global would make
/// these tests depend on each other's ordering.
#[derive(Clone, Debug)]
pub(crate) struct HttpTiming {
    /// How often an open stream writes its keep-alive comment.
    keepalive: std::time::Duration,
    /// How long a client has to send its whole request.
    read_deadline: std::time::Duration,
    /// How long one SSE frame write may take before the peer is treated as
    /// gone. Also the budget of the one terminal frame a deadline may send.
    write_budget: std::time::Duration,
    /// The whole-request deadline, counted from admission. It bounds queued
    /// work, engine work and every write that follows, so a request can never
    /// hold a connection past this.
    request_budget: std::time::Duration,
    /// The clock request deadlines are measured on. Production uses wall-clock
    /// time; tests may inject a manual clock.
    clock: HttpClock,
}

/// Streams cancelled because the client closed them. Test-only: it is how a test
/// waits for the transport to *observe* a close before it asserts what the
/// observation caused, instead of racing a sleep against a keep-alive tick.
#[cfg(test)]
static CANCELLED_STREAMS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
fn cancelled_stream_count() -> u64 {
    CANCELLED_STREAMS.load(std::sync::atomic::Ordering::Relaxed)
}

impl Default for HttpTiming {
    fn default() -> Self {
        Self {
            keepalive: DEFAULT_STREAM_KEEPALIVE,
            read_deadline: REQUEST_READ_DEADLINE,
            write_budget: STREAM_WRITE_BUDGET,
            request_budget: CONNECTION_BUDGET,
            clock: HttpClock::real(),
        }
    }
}

impl HttpTiming {
    /// Operator settings from the environment, with the documented defaults.
    fn from_env() -> Self {
        let keepalive = std::env::var("MEMNOTH_MCP_HTTP_SSE_KEEPALIVE_MS")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|ms| *ms > 0)
            .map(std::time::Duration::from_millis)
            .unwrap_or(DEFAULT_STREAM_KEEPALIVE);
        Self {
            keepalive,
            ..Self::default()
        }
    }
}

/// What reading one request produced.
enum ReadOutcome {
    /// The peer closed before sending anything.
    Closed,
    /// A complete request, ready for the checks in `handle_connection`. Boxed
    /// so the refusal variant does not carry a request-sized footprint.
    Request(Box<HttpRequest>),
    /// Refused while reading. The caller answers with this status and closes.
    Rejected {
        status: u16,
        reason: &'static str,
        message: String,
    },
}

/// Everything a connection task needs, built once by `serve_http`.
struct ServerContext {
    profile: Profile,
    auth: SharedAuthenticator,
    open: bool,
    /// True when the listener binds a non-loopback address; workspace-bearing
    /// profiles then require per-tenant state and a project-scoped token.
    remote: bool,
    agent: Option<Arc<crate::AgentBridge>>,
    tenants: TenantVaults,
    legacy_sessions: LegacySessions,
    http_elicitations: Arc<HttpElicitations>,
    /// In-flight request ids, keyed by client scope and JSON-RPC id.
    registry: Arc<HttpRegistry>,
    /// The thread that owns the shared vault, with its bounded queue.
    engines: EngineQueue,
    /// The keep-alive interval and the read deadline this server uses.
    timing: HttpTiming,
    /// Accepted connections, including the ones still sending a request.
    connections: Arc<tokio::sync::Semaphore>,
    /// Aggregate request-body bytes, charged per request.
    body_budget: Arc<tokio::sync::Semaphore>,
}
