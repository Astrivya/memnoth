//! Experimental StreamableHTTP transport for the memnoth MCP server (P1.4 spike).

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::{Profile, handle_message_for_profile};
use memnoth_coord::Coord;
use memnoth_engine::MemoryEngine;
use memnoth_mcp_auth::config::AuthConfig;
use memnoth_mcp_auth::metrics::{record_verify, render as render_metrics, set_jwks_cache_entries};
use memnoth_mcp_auth::{SharedAuthenticator, TEAM_VAULT_SCOPE, team_vault_tenant_key_for};
use serde_json::{Value, json};
use sha2::Digest;

const DEFAULT_BIND: &str = "127.0.0.1:7842";

/// Remote HTTP mode is a multi-user boundary. Local code/agent tools take
/// caller-selected filesystem paths (or execute against one server workspace),
/// so they cannot safely be exposed until every operation is project-scoped.
fn remote_mode_error(
    profile: Profile,
    has_user_principal_auth: bool,
    tenant_vaults_enabled: bool,
) -> Option<&'static str> {
    if matches!(
        profile,
        Profile::Code | Profile::Full | Profile::Agent | Profile::Memory
    ) {
        return Some(
            "remote MCP cannot use the code, memory, full, or agent profile: workspace graph, filesystem, and agent tools are not yet scoped to a caller-owned project",
        );
    }
    if has_user_principal_auth && !tenant_vaults_enabled {
        return Some(
            "remote MCP with per-user HS256 or RS256 tokens requires MEMNOTH_MCP_TENANTS=on and a file-backed vault",
        );
    }
    None
}

/// Wall-clock budget for a single HTTP connection.
///
/// The accept loop serves one connection at a time (the shared `MemoryEngine`
/// owns a rusqlite `Connection`, which is `!Sync`, so it cannot be borrowed
/// across spawned tasks). Without a budget, one peer that connects and then
/// sends nothing — or one that opens a request and stalls mid-body — holds the
/// loop forever and every other client waits behind it. Ten minutes is longer
/// than any legitimate tool call except a cold repo-wide index, which is why
/// long-running work is documented to go through the Tasks extension.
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

/// Restrict tenant vault files on Unix before SQLite opens them. The private
/// parent directory also protects SQLite WAL/SHM sidecars. Non-Unix platforms
/// retain their platform ACLs and rely on the deployment's data-directory ACL.
#[cfg(unix)]
fn secure_tenant_vault_path(path: &Path) -> Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let parent = path
        .parent()
        .context("tenant vault path has no parent directory")?;
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("restrict tenant directory {}", parent.display()))?;

    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("create private tenant vault {}", path.display()))?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("restrict tenant vault {}", path.display()))?;
    Ok(())
}

#[cfg(not(unix))]
fn secure_tenant_vault_path(_path: &Path) -> Result<()> {
    Ok(())
}

/// Run the MCP server over HTTP on loopback for the active profile.
///
/// Auth is composed from the `MEMNOTH_MCP_*` env vars (static bearer,
/// HS256 user JWT, ZITADEL RS256 session JWTs). Agent profile
/// requires at least one auth mode; any profile refuses a non-loopback
/// bind when zero modes are configured (never serves open).
pub async fn run_http_server(db_path: PathBuf) -> Result<()> {
    let profile = Profile::from_env()?;
    crate::kg_tools::configure_trusted_workspace(Some(&db_path))?;
    let bind = std::env::var("MEMNOTH_MCP_HTTP_BIND")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_BIND.to_string());

    // Read every auth mode from the environment once. Zero configured
    // modes means the server runs open — allowed on loopback only, and
    // never in agent mode.
    let config = AuthConfig::from_env();
    let has_user_principal_auth = config.hs256_secret.is_some()
        || config.zitadel_jwks_url.is_some()
        || config.zitadel_audience.is_some()
        || config.zitadel_issuer.is_some();
    let enabled = config.enabled_modes();
    let open = enabled.is_empty();
    let auth: SharedAuthenticator = config.build(true).context("failed to build auth")?;

    // Agent mode is HTTP-only and auth-gated: other agents drive memnoth
    // over this endpoint, so serving it open on loopback would let any local
    // process run prompts. Require at least one auth mode when the bridge
    // is attached.
    if profile == Profile::Agent && open {
        anyhow::bail!(
            "agent mode requires an auth mode (MEMNOTH_MCP_HTTP_TOKEN, \
             MEMNOTH_MCP_USER_TOKEN_SECRET, or MEMNOTH_MCP_ZITADEL_*): the agent_* \
             tools can submit prompts, so they must never be served unauthenticated"
        );
    }
    let agent = match profile {
        Profile::Agent => {
            let bridge = std::sync::Arc::new(crate::AgentBridge::from_env());
            bridge.spawn_reaper();
            Some(bridge)
        }
        _ => None,
    };

    let engine = memnoth_engine::open_vault(&db_path)?;
    let coord = Coord::open(&db_path)?;

    let listener = TcpListener::bind(&bind)
        .await
        .with_context(|| format!("failed to bind MCP HTTP server on {bind}"))?;
    let is_loopback = listener.local_addr()?.ip().is_loopback();
    if !is_loopback {
        let public_url = std::env::var(crate::oauth::PUBLIC_URL_ENV).unwrap_or_default();
        if !crate::oauth::valid_remote_public_url(&public_url) {
            anyhow::bail!(
                "remote MCP HTTP requires MEMNOTH_MCP_PUBLIC_URL to be an absolute HTTPS origin (for example https://mcp.example.com); OAuth discovery cannot safely use the request Host header"
            );
        }
        if let Some(reason) = remote_mode_error(
            profile,
            has_user_principal_auth,
            TenantVaults::from_env(Some(&db_path)).enabled(),
        ) {
            anyhow::bail!("{reason}");
        }
    }
    if open && !is_loopback {
        anyhow::bail!(
            "refusing to serve MCP HTTP without any auth mode on non-loopback address {bind}"
        );
    }
    let auth_label = if open {
        "loopback-only (no auth mode)".to_string()
    } else {
        let labels: Vec<&str> = enabled.iter().map(|m| m.as_str()).collect();
        format!("modes: {}", labels.join("+"))
    };
    eprintln!(
        "memnoth-mcp: HTTP transport listening on {bind} (auth {auth_label}, profile '{}'; set \
         MEMNOTH_MCP_HTTP_BIND / MEMNOTH_MCP_HTTP_TOKEN / MEMNOTH_MCP_USER_TOKEN_SECRET / \
         MEMNOTH_MCP_ZITADEL_AUDIENCE / MEMNOTH_MCP_PROFILE to change)",
        crate::profile_name(profile),
    );

    serve_http(
        engine,
        coord,
        profile,
        Some(&db_path),
        listener,
        auth,
        open,
        agent,
    )
    .await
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
    body: Vec<u8>,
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
    live: HashSet<String>,
}

/// Most live legacy sessions one server process tracks. A legacy initialize
/// beyond the cap evicts the oldest session rather than growing without bound.
const MAX_LEGACY_SESSIONS: usize = 1024;

impl LegacySessions {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(LegacySessionState {
                order: VecDeque::new(),
                live: HashSet::new(),
            }),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut LegacySessionState) -> R) -> R {
        f(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Mint, record and return a fresh session id (128-bit digest, hex).
    fn mint(&self) -> String {
        let id = mint_legacy_session_id();
        self.with(|state| {
            state.order.push_back(id.clone());
            state.live.insert(id.clone());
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
        self.with(|state| state.live.contains(id))
    }

    /// Drop one session. `false` when the id was not live.
    fn remove(&self, id: &str) -> bool {
        self.with(|state| state.live.remove(id))
    }
}

fn mint_legacy_session_id() -> String {
    use std::io::Read;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mut input = Vec::with_capacity(48);
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let mut bytes = [0u8; 16];
        if file.read_exact(&mut bytes).is_ok() {
            input.extend_from_slice(&bytes);
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    input.extend_from_slice(&now.as_nanos().to_le_bytes());
    input.extend_from_slice(&std::process::id().to_le_bytes());
    input.extend_from_slice(&sequence.to_le_bytes());
    input.extend_from_slice(&(&SEQUENCE as *const AtomicU64 as usize).to_le_bytes());
    let digest = sha2::Sha256::digest(&input);
    digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The server's whole context is passed once, at startup: every value is a handle the listener
/// needs for its lifetime, and bundling them would only move the list.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve_http(
    engine: MemoryEngine,
    coord: Coord,
    profile: Profile,
    vault: Option<&Path>,
    listener: TcpListener,
    auth: SharedAuthenticator,
    open: bool,
    agent: Option<std::sync::Arc<crate::AgentBridge>>,
) -> Result<()> {
    let tenants = Arc::new(TenantVaults::from_env(vault));
    // One vault handle, and a `rusqlite::Connection` is `Send` but not `Sync`,
    // so the store cannot be shared by reference between tasks. The mutex is
    // held for the dispatch phase only — never while a request is being read,
    // which is what stops a stalled client from parking the server.
    let store: SharedStore = Arc::new(tokio::sync::Mutex::new((engine, coord)));
    // Legacy sessions live for this server's lifetime and are shared across
    // its connections, which is what lets a later request on a new
    // connection (every response here closes its connection) carry the id
    // a legacy `initialize` minted.
    let legacy_sessions = Arc::new(LegacySessions::new());
    // Owned, because each connection task outlives this borrow.
    let vault = vault.map(Path::to_path_buf);
    if tenants.enabled() {
        eprintln!(
            "memnoth-mcp: per-tenant vaults enabled (MEMNOTH_MCP_TENANTS) — vault dir {}",
            tenants.dir.display()
        );
    }
    loop {
        let (stream, _peer) = match listener.accept().await {
            Ok(conn) => conn,
            // A transient accept failure (EMFILE from a burst, ECONNABORTED
            // from a peer that vanished during the handshake) used to `?` out
            // of this loop and take the whole server down with it. Back off
            // briefly and keep serving; a persistently broken listener still
            // fails every iteration and is visible in the log.
            Err(e) => {
                eprintln!("memnoth-mcp: accept failed: {e}; retrying");
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                continue;
            }
        };
        let store = Arc::clone(&store);
        let legacy_sessions = Arc::clone(&legacy_sessions);
        let tenants = Arc::clone(&tenants);
        let auth = auth.clone();
        let agent = agent.clone();
        let vault = vault.clone();
        // One task per connection, so accepting and reading overlap: a client
        // that opens a socket and stalls no longer blocks everyone behind it.
        // Errors are logged from the task because there is no caller left to
        // return them to.
        tokio::spawn(async move {
            let served = tokio::time::timeout(
                CONNECTION_BUDGET,
                handle_connection(
                    &store,
                    profile,
                    vault.as_deref(),
                    stream,
                    &auth,
                    open,
                    agent.as_deref(),
                    &tenants,
                    &legacy_sessions,
                ),
            )
            .await;
            match served {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("memnoth-mcp: HTTP connection error: {e:#}"),
                Err(_) => eprintln!(
                    "memnoth-mcp: HTTP connection exceeded the {}s budget and was dropped",
                    CONNECTION_BUDGET.as_secs()
                ),
            }
        });
    }
}

/// The one vault handle every non-tenant request dispatches through.
///
/// `MemoryEngine` and `Coord` each own a `rusqlite::Connection`; a connection is
/// `Send` but not `Sync`, so the pair cannot be shared by reference between
/// connection tasks. The mutex is what lets one task own it for dispatch.
type SharedStore = Arc<tokio::sync::Mutex<(MemoryEngine, Coord)>>;

#[allow(clippy::too_many_arguments)]
async fn handle_connection(
    store: &SharedStore,
    profile: Profile,
    vault: Option<&Path>,
    stream: TcpStream,
    auth: &SharedAuthenticator,
    open: bool,
    agent: Option<&crate::AgentBridge>,
    tenants: &TenantVaults,
    legacy_sessions: &LegacySessions,
) -> Result<()> {
    let mut reader = BufReader::new(stream);
    let Some(request) = read_request(&mut reader).await? else {
        return Ok(());
    };

    // Open mode has no auth behind it, so the only thing keeping a web page
    // out is that its request must name this machine. DNS rebinding points an
    // attacker's name at 127.0.0.1: the page then sends `Host: attacker.example`
    // and a matching `Origin`, which the same-origin check below accepts. A
    // rebound page cannot forge a loopback `Host`, so refuse every other name
    // before anything — tools, metadata or metrics — is served.
    if open && !loopback_host(request.host.as_deref()) {
        return respond(
            reader,
            403,
            "Forbidden",
            &[],
            b"host not allowed: this unauthenticated loopback server answers only to localhost, 127.0.0.1 or [::1]",
        )
        .await;
    }

    // Prometheus scrape endpoint. Deliberately served before the auth
    // gate so the in-network scrape needs no bearer token; it only
    // exposes aggregate counters, never request bodies or tokens.
    if request.method == "GET" && request.path == "/metrics" {
        return handle_metrics(reader, auth).await;
    }

    // RFC 9728 protected-resource metadata, served before the auth gate for the
    // same reason as `/metrics` above: it is the document that tells a client
    // how to authenticate, so requiring authentication to read it is a loop.
    // The authorization spec makes this a MUST for an MCP server.
    if request.method == "GET"
        && (request.path == crate::oauth::METADATA_PATH
            || request.path == crate::oauth::METADATA_PATH_SUFFIXED)
    {
        let config = AuthConfig::from_env();
        let resource = crate::oauth::canonical_resource(
            std::env::var(crate::oauth::PUBLIC_URL_ENV).ok().as_deref(),
            request.host.as_deref().unwrap_or("localhost"),
        );
        return respond(
            reader,
            200,
            "OK",
            &[],
            crate::oauth::metadata(&config, &resource)
                .to_string()
                .as_bytes(),
        )
        .await;
    }

    // Open (loopback-only, zero auth modes configured) accepts every
    // request. Otherwise every request must pass the composed
    // authenticator; any AuthError is a 401 with no detail leaked.
    // Every verdict is recorded on the auth counter: an `Ok` as
    // `reason="allow"`, an `Err` as its failure reason.
    // The authenticated principal is carried into the dispatch: a multi-round
    // trip approval is signed to whoever asked, so another principal cannot
    // redeem it (SEP-2322).
    let mut principal: Option<String> = None;
    let mut scopes: Vec<String> = Vec::new();
    let mut project_id: Option<String> = None;
    let mut team_id: Option<String> = None;
    // A static bearer is the operator's own service secret, configured on this
    // server and predating scopes; it is not a narrowed user token. Treating
    // its empty scope list as "granted nothing" would break every existing
    // static-bearer deployment. A JWT with no scopes did grant nothing, and is
    // enforced.
    let mut static_bearer = false;
    let authorized = open
        || match auth.verify(request.authorization.as_deref()).await {
            Ok(ctx) => {
                record_verify(ctx.mode, None);
                principal = ctx.user_id.clone();
                scopes = ctx.scopes.clone();
                project_id = ctx.project_id.clone();
                team_id = ctx.team_id.clone();
                static_bearer = ctx.mode == memnoth_mcp_auth::AuthMode::StaticBearer;
                true
            }
            Err(e) => {
                record_verify(e.mode, Some(&e.reason));
                false
            }
        };
    if !authorized {
        // A 401 that does not point at the metadata document leaves a host with
        // nothing to act on, which is where an installation stops.
        let resource = crate::oauth::canonical_resource(
            std::env::var(crate::oauth::PUBLIC_URL_ENV).ok().as_deref(),
            request.host.as_deref().unwrap_or("localhost"),
        );
        let challenge = crate::oauth::www_authenticate(
            &crate::oauth::metadata_url(&resource),
            request.authorization.is_some(),
        );
        return respond_unauthorized(reader, &challenge).await;
    }

    if request.host.is_none() {
        return respond(reader, 403, "Forbidden", &[], b"missing Host header").await;
    }

    // A browser page on another origin must not be able to drive this
    // endpoint (DNS rebinding / cross-origin POSTs to loopback). Non-browser
    // clients send no `Origin` and are unaffected; a present `Origin` must
    // name this `Host` or be listed in `MEMNOTH_MCP_ALLOWED_ORIGINS`.
    if !origin_allowed(
        request.origin.as_deref(),
        request.host.as_deref(),
        &allowed_origins_from_env(),
    ) {
        let origin = request.origin.as_deref().unwrap_or_default();
        let id = serde_json::from_slice::<Value>(&request.body)
            .ok()
            .and_then(|body| body.get("id").cloned());
        let body = json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {
                "code": -32600,
                "message": format!("Forbidden Origin: {origin} is not the Host origin and is not allowlisted"),
            },
        });
        return respond(reader, 403, "Forbidden", &[], body.to_string().as_bytes()).await;
    }

    // Tenant scope (opt-in, `MEMNOTH_MCP_TENANTS`): a verified principal gets
    // its own vault *and* its own coordination room. Owned locally so the
    // borrow is for this request only, and opened per request so tenants never
    // contend for the shared store's lock.
    //
    // A token carrying `mcp:team-vault` routes to the shared team vault
    // instead of the per-sub one: with an explicit `team_id` claim that is
    // the selected team's key; a legacy token with no team id keeps the
    // org-keyed shared vault. Team scope without a selected team never
    // falls back to granting a tool from the unselected `team_ids` list.
    let scoped = tenants
        .team_key_for(principal.as_deref(), &scopes, team_id.as_deref())
        .or_else(|| tenants.key_for(principal.as_deref()));
    let mut tenant = match scoped.as_deref() {
        Some(key) => Some(tenants.open(key)?),
        None => None,
    };
    // Tenant mode opens a store per request, so it takes no lock. The shared
    // store is a single `Connection`: the lock is taken here — after the
    // request has been read — and dropped when `dispatch` returns.
    // `&mut`, not `&`: a shared reference to a `!Sync` store is not `Send`, and
    // these futures are spawned. `&mut T` only needs `T: Send`, which the
    // engine is (its `RefCell` is what removes `Sync`).
    let mut shared;
    let (req_engine, req_coord, req_vault): (&mut MemoryEngine, &mut Coord, Option<&Path>) =
        match &mut tenant {
            Some((t_engine, t_coord, t_path)) => (t_engine, t_coord, Some(t_path.as_path())),
            None => {
                shared = store.lock().await;
                // One `DerefMut`, then the two fields are split from it — two
                // separate `&mut shared.N` borrows would be rejected.
                let (engine, coord) = &mut *shared;
                (engine, coord, vault)
            }
        };

    // Open loopback and a static bearer have no OAuth boundary, so no scope can
    // be required of them; a user JWT carries exactly what its token granted.
    let granted = if open || static_bearer {
        None
    } else {
        Some(scopes.as_slice())
    };
    dispatch(
        req_engine,
        req_coord,
        profile,
        req_vault,
        reader,
        &request,
        agent,
        principal.as_deref(),
        granted,
        project_id.as_deref(),
        team_id.as_deref(),
        legacy_sessions,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn dispatch(
    engine: &mut MemoryEngine,
    coord: &mut Coord,
    profile: Profile,
    vault: Option<&Path>,
    reader: BufReader<TcpStream>,
    request: &HttpRequest,
    agent: Option<&crate::AgentBridge>,
    principal: Option<&str>,
    scopes: Option<&[String]>,
    project_id: Option<&str>,
    team_id: Option<&str>,
    legacy_sessions: &LegacySessions,
) -> Result<()> {
    let require_csrf = std::env::var("MEMNOTH_MCP_REQUIRE_CSRF").is_ok_and(|v| v == "1");
    if request.method == "POST" && !csrf_ok(require_csrf, request.csrf.as_deref()) {
        return respond(
            reader,
            403,
            "Forbidden",
            &[],
            b"missing X-Memnoth-Csrf: 1 (MEMNOTH_MCP_REQUIRE_CSRF=1)",
        )
        .await;
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/mcp") => {
            handle_post(
                engine,
                coord,
                profile,
                vault,
                reader,
                request,
                agent,
                principal,
                scopes,
                project_id,
                team_id,
                legacy_sessions,
            )
            .await
        }
        ("GET", "/mcp") => {
            // 2026-07-28 removed the GET endpoint (SEP-2575); server-to-client
            // change notifications now travel on `subscriptions/listen`, which
            // this server does not implement. 405 plus the real method list is
            // more useful to a debugging host than a stream that never emits.
            respond(
                reader,
                405,
                "Method Not Allowed",
                &[("Allow", "POST".into())],
                b"GET /mcp was removed in 2026-07-28; this server does not implement subscriptions/listen",
            )
            .await
        }
        // A DELETE naming a live legacy session terminates it. The stateless
        // modern transport has no session, so an unaccompanied DELETE (or one
        // naming a session this process never minted) keeps the 405.
        ("DELETE", "/mcp") => {
            if request
                .session_id
                .as_deref()
                .is_some_and(|id| legacy_sessions.remove(id))
            {
                respond(reader, 204, "No Content", &[], b"").await
            } else {
                respond(
                    reader,
                    405,
                    "Method Not Allowed",
                    &[("Allow", "POST".into())],
                    b"the stateless 2026-07-28 transport has no session to terminate",
                )
                .await
            }
        }
        _ => respond(reader, 404, "Not Found", &[], b"only /mcp is served").await,
    }
}

/// One request's dispatch: the shared state plus the request's own facts. All of it is borrowed
/// for the call, so a struct would be a temporary built only to be destructured again.
#[allow(clippy::too_many_arguments)]
async fn handle_post<W>(
    engine: &mut MemoryEngine,
    coord: &mut Coord,
    profile: Profile,
    vault: Option<&Path>,
    writer: W,
    request: &HttpRequest,
    agent: Option<&crate::AgentBridge>,
    principal: Option<&str>,
    scopes: Option<&[String]>,
    project_id: Option<&str>,
    team_id: Option<&str>,
    legacy_sessions: &LegacySessions,
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let message: Value = match serde_json::from_slice(&request.body) {
        Ok(v) => v,
        Err(_) => {
            let body = serde_json::json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {"code": -32700, "message": "Parse error: body is not valid JSON"},
            });
            return respond(writer, 400, "Bad Request", &[], body.to_string().as_bytes()).await;
        }
    };
    let body_method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    // Scope enforcement sits at the transport boundary, before any dispatcher
    // or plugin hook can see the call. A refusal is a 403 naming the exact
    // scope that would allow it, so the model can ask for the smallest grant
    // instead of retrying the same request.
    if body_method == "tools/call" {
        let tool = message
            .get("params")
            .and_then(|params| params.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(required) = denied_scope(tool, scopes, principal) {
            let resource = crate::oauth::canonical_resource(
                std::env::var(crate::oauth::PUBLIC_URL_ENV).ok().as_deref(),
                request.host.as_deref().unwrap_or("localhost"),
            );
            let challenge = crate::oauth::insufficient_scope(
                &crate::oauth::metadata_url(&resource),
                &[required.to_string()],
                &format!("tool `{tool}` requires scope `{required}`"),
            );
            let body = serde_json::json!({
                "jsonrpc": "2.0",
                "id": message.get("id").cloned().unwrap_or(Value::Null),
                "error": {
                    "code": -32001,
                    "message": format!("tool `{tool}` requires scope `{required}`"),
                },
            });
            return respond(
                writer,
                403,
                "Forbidden",
                &[("WWW-Authenticate", challenge)],
                body.to_string().as_bytes(),
            )
            .await;
        }
    }

    // Era detection for the HTTP binding: a modern request declares its version
    // on the request itself. Both spellings count, and if a client sends both
    // they have to agree — a proxy may add the header, and it must not be able
    // to change which revision we serve.
    let header_version = request.protocol_version.as_deref();
    let meta_version = message
        .get("params")
        .and_then(|params| params.get("_meta"))
        .and_then(|meta| meta.get(crate::META_PROTOCOL_VERSION))
        .and_then(Value::as_str);
    if let (Some(header), Some(meta)) = (header_version, meta_version)
        && header != meta
    {
        return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!(
                        "MCP-Protocol-Version header ({header}) disagrees with _meta protocolVersion ({meta})"
                    ),
                )
                .as_bytes(),
            )
            .await;
    }
    // The routing headers must agree with the body. This is the whole reason
    // `Mcp-Method`/`Mcp-Name` are useful — an intermediary can route without
    // parsing the body — and it is only safe if the server refuses a request
    // whose headers point somewhere other than the body. Values that are not
    // header-safe travel as `=?base64?…?=` sentinels and are decoded before
    // comparing; a malformed sentinel is a mismatch, not a raw compare.
    // Disagreeing (or undecodable) headers are always an error; missing ones
    // are refused for requests below, after the version checks.
    let decoded_method = match request.mcp_method.as_deref() {
        Some(raw) => match decode_header_value(raw) {
            Ok(value) => Some(value),
            Err(detail) => {
                return respond(
                    writer,
                    400,
                    "Bad Request",
                    &[],
                    header_mismatch(
                        message.get("id"),
                        format!("invalid Mcp-Method header: {detail}"),
                    )
                    .as_bytes(),
                )
                .await;
            }
        },
        None => None,
    };
    if let Some(header_method) = decoded_method.as_deref()
        && header_method != body_method.as_str()
    {
        return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!("Mcp-Method header ({header_method}) disagrees with the request body ({body_method})"),
                )
                .as_bytes(),
            )
            .await;
    }
    let decoded_name = match request.mcp_name.as_deref() {
        Some(raw) => match decode_header_value(raw) {
            Ok(value) => Some(value),
            Err(detail) => {
                return respond(
                    writer,
                    400,
                    "Bad Request",
                    &[],
                    header_mismatch(
                        message.get("id"),
                        format!("invalid Mcp-Name header: {detail}"),
                    )
                    .as_bytes(),
                )
                .await;
            }
        },
        None => None,
    };
    if let Some(header_name) = decoded_name.as_deref() {
        // `resources/read` names its target by `uri`; the other routed
        // methods name theirs by `name`.
        let body_name = message
            .get("params")
            .and_then(|params| {
                if body_method == "resources/read" {
                    params.get("uri")
                } else {
                    params.get("name")
                }
            })
            .and_then(Value::as_str)
            .unwrap_or_default();
        if header_name != body_name {
            return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!("Mcp-Name header ({header_name}) disagrees with the request body ({body_name})"),
                )
                .as_bytes(),
            )
            .await;
        }
    }

    // Era detection. A request that declares the modern revision (header or
    // `_meta`, already checked for agreement) stays on the stateless path
    // below, unchanged. Anything else is legacy-era traffic: an `initialize`
    // is answered by the same validation and result the stdio transport
    // uses, with a minted session id the client carries on later requests;
    // a later request naming a live session is served below with the modern
    // validators skipped and its reply downgraded to the legacy envelope.
    // A request naming a session this process did not mint (or has since
    // terminated or evicted) is refused 404, so a stale client re-runs
    // `initialize` instead of silently landing on the modern path.
    let declared = header_version.or(meta_version);
    let modern_declared =
        declared.is_some_and(|version| crate::MODERN_PROTOCOL_VERSIONS.contains(&version));
    let legacy_session = !modern_declared
        && request
            .session_id
            .as_deref()
            .is_some_and(|id| legacy_sessions.contains(id));
    if body_method == "initialize" && !modern_declared {
        // `legacy_initialize` answers `None` only for a notification-shaped
        // initialize (no request id); that falls through to the modern
        // validator like any other malformed modern request.
        if let Some(reply) = crate::legacy_initialize(&message) {
            if reply.get("result").is_some() {
                let session_id = legacy_sessions.mint();
                return respond(
                    writer,
                    200,
                    "OK",
                    &[("Mcp-Session-Id", session_id)],
                    reply.to_string().as_bytes(),
                )
                .await;
            }
            return respond(
                writer,
                400,
                "Bad Request",
                &[],
                reply.to_string().as_bytes(),
            )
            .await;
        }
    }
    if !modern_declared
        && !legacy_session
        && body_method != "initialize"
        && request.session_id.is_some()
    {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": message.get("id").cloned().unwrap_or(Value::Null),
            "error": {
                "code": -32601,
                "message": "unknown session: no live legacy session with this Mcp-Session-Id; send `initialize` to start a new one",
            },
        });
        return respond(writer, 404, "Not Found", &[], body.to_string().as_bytes()).await;
    }

    // Stateless: every request except the `server/discover` probe must
    // declare the named revision, in the `MCP-Protocol-Version` header or
    // `_meta` (they must agree, checked above). A declared but unsupported
    // revision is refused here as well as in the dispatcher, so a header-only
    // client cannot smuggle an unknown version past a meta-less body.
    // Authentication is enforced above this function. Legacy-session
    // requests are exempt from both declaration checks: they declared
    // their era at `initialize` and carry the session id instead. The
    // filter drops a legacy declaration for the unsupported check; the
    // missing-declaration check below guards on `legacy_session` itself.
    let declared = declared.filter(|_| !legacy_session);
    if let Some(version) = declared
        && !crate::MODERN_PROTOCOL_VERSIONS.contains(&version)
    {
        return respond(
            writer,
            400,
            "Bad Request",
            &[],
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": message.get("id").cloned().unwrap_or(Value::Null),
                "error": {
                    "code": crate::ERR_UNSUPPORTED_PROTOCOL_VERSION,
                    "message": "Unsupported protocol version",
                    "data": {
                        "supported": crate::MODERN_PROTOCOL_VERSIONS,
                        "requested": version,
                    },
                },
            })
            .to_string()
            .as_bytes(),
        )
        .await;
    }
    if !legacy_session && body_method != "server/discover" && declared.is_none() {
        return respond(
            writer,
            400,
            "Bad Request",
            &[],
            header_mismatch(
                message.get("id"),
                "missing MCP-Protocol-Version: declare the stateless 2026-07-28 revision (header or _meta); server/discover is the only request exempt".to_string(),
            )
            .as_bytes(),
        )
        .await;
    }
    // Unknown methods are a transport-level 404 carrying the JSON-RPC
    // `-32601` body, so a status-driven client can tell "no such method"
    // from "the call ran and failed". Notifications (no `id`) keep the
    // 202 path below. This runs before the missing-routing-header refusal
    // so an unknown method is never masked as a header problem.
    let is_request = message.get("id").is_some();
    if is_request && !is_known_http_method(&body_method) {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": message.get("id").cloned().unwrap_or(Value::Null),
            "error": {"code": -32601, "message": format!("method not found: {body_method}")},
        });
        return respond(writer, 404, "Not Found", &[], body.to_string().as_bytes()).await;
    }
    // A version-declaring request must carry the routing headers an
    // intermediary routes on: `Mcp-Method` on every request, `Mcp-Name` on
    // the methods that name a target. `server/discover` is the probe that
    // teaches the revision, so it stays exempt, as do notifications.
    // Legacy-session requests predate the routing headers and stay exempt
    // too; a mismatch in one they did send was already refused above.
    if !legacy_session && is_request && body_method != "server/discover" {
        if decoded_method.is_none() {
            return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!(
                        "missing Mcp-Method header: this request method ({body_method}) must be mirrored in Mcp-Method"
                    ),
                )
                .as_bytes(),
            )
            .await;
        }
        if matches!(
            body_method.as_str(),
            "tools/call" | "resources/read" | "prompts/get"
        ) && decoded_name.is_none()
        {
            return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!(
                        "missing Mcp-Name header: this request method ({body_method}) must mirror its target name in Mcp-Name"
                    ),
                )
                .as_bytes(),
            )
            .await;
        }
    }
    if body_method == "tools/call" {
        report_authenticated_call(request, principal, scopes, project_id, team_id);
    }

    // Agent tools are async and answered before the synchronous dispatcher.
    if let Some(reply) = crate::maybe_agent_response(profile, agent, &message).await {
        let reply = if legacy_session {
            crate::legacy_response(reply)
        } else {
            reply
        };
        return respond(writer, 200, "OK", &[], reply.to_string().as_bytes()).await;
    }

    let reply = match handle_message_for_profile(engine, coord, profile, message, principal, vault)
    {
        Some(reply) => reply,
        None => return respond(writer, 202, "Accepted", &[], b"").await,
    };
    let reply = if legacy_session {
        crate::legacy_response(reply)
    } else {
        reply
    };

    // Safety net for the unknown-method pre-check: if the dispatcher ever
    // reports `-32601` for a method this transport let through, it still
    // travels as a 404, never as a 200 that looks like transport success.
    let unknown_method = reply
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Value::as_i64)
        == Some(-32601);
    if unknown_method {
        return respond(writer, 404, "Not Found", &[], reply.to_string().as_bytes()).await;
    }

    respond(writer, 200, "OK", &[], reply.to_string().as_bytes()).await
}

/// Best-effort org metric for authenticated user tokens. The payload is
/// deliberately independent of the tool name, arguments, result, and principal.
fn report_authenticated_call(
    request: &HttpRequest,
    principal: Option<&str>,
    scopes: Option<&[String]>,
    project_id: Option<&str>,
    team_id: Option<&str>,
) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if !principal.is_some_and(|value| !value.is_empty()) {
        return;
    }
    let Some(scopes) = scopes else {
        return;
    };
    if !scopes
        .iter()
        .any(|scope| matches!(scope.as_str(), "mcp:read" | "mcp:write"))
    {
        return;
    }
    let Some(authorization) = request.authorization.clone() else {
        return;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let event_id = format!(
        "mcp-{}-{now}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let base = std::env::var("MEMNOTH_CLOUD_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "https://memnoth.astrivya.ai/api/v1".to_string());
    let base = base.trim_end_matches('/');
    let endpoint = if base.ends_with("/api/v1") {
        format!("{base}/ingest/batch")
    } else {
        format!("{base}/api/v1/ingest/batch")
    };
    let headers = match cloud_ingest_headers(&authorization) {
        Ok(headers) => headers,
        Err(_) => {
            tracing::warn!("MCP cloud usage report skipped: invalid authorization header");
            return;
        }
    };
    let event = mcp_tool_call_event(&event_id, now, project_id, team_id);
    tokio::spawn(async move {
        let client = CLIENT.get_or_init(reqwest::Client::new).clone();
        let payload = serde_json::json!({
            "events": [event]
        });
        // Retry transient failures with a stable event id: the ingest lane
        // deduplicates by (org, event_id), so retries are safe and a lost
        // response cannot double-charge or double-count.
        let mut last_status: Option<u16> = None;
        for attempt in 0..3u64 {
            match client
                .post(&endpoint)
                .headers(headers.clone())
                .timeout(std::time::Duration::from_secs(3))
                .json(&payload)
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => return,
                Ok(response) => {
                    let status = response.status().as_u16();
                    last_status = Some(status);
                    // 4xx other than 408/429 is a permanent refusal; retrying
                    // cannot fix a malformed or unauthorized event.
                    if (400..500).contains(&status) && status != 408 && status != 429 {
                        tracing::warn!(status, event_id, "MCP cloud usage report rejected");
                        return;
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        attempt,
                        event_id,
                        "MCP cloud usage report failed to reach cloud: {error}"
                    );
                }
            }
            let delay = std::time::Duration::from_millis(150 * (1u64 << attempt));
            tokio::time::sleep(delay).await;
        }
        tracing::error!(
            status = last_status.unwrap_or(0),
            event_id,
            "MCP cloud usage report dropped after retries"
        );
    });
}

/// One `mcp_tool_call` report event: attribution ids only when the verified
/// token carried them, never tool arguments, content, or credentials.
fn mcp_tool_call_event(
    event_id: &str,
    now: u64,
    project_id: Option<&str>,
    team_id: Option<&str>,
) -> Value {
    let mut event = json!({
        "event_id": event_id,
        "kind": "mcp_tool_call",
        "surface": "mcp",
        "at_ms": now,
    });
    if let Some(project_id) = project_id.map(str::trim).filter(|value| !value.is_empty()) {
        event["project_id"] = json!(project_id);
    }
    if let Some(team_id) = team_id.map(str::trim).filter(|value| !value.is_empty()) {
        event["team_id"] = json!(team_id);
    }
    event
}

fn cloud_ingest_headers(
    authorization: &str,
) -> Result<reqwest::header::HeaderMap, reqwest::header::InvalidHeaderValue> {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::AUTHORIZATION,
        reqwest::header::HeaderValue::from_str(authorization)?,
    );
    headers.insert(
        reqwest::header::HeaderName::from_static("x-memnoth-csrf"),
        reqwest::header::HeaderValue::from_static("1"),
    );
    Ok(headers)
}

/// Optional same-origin proof for browser-driven callers. Opt-in only: an
/// ordinary MCP client authenticates with a bearer and never has a cookie to
/// confuse, so requiring this by default would break every host for no gain.
fn csrf_ok(required: bool, header: Option<&str>) -> bool {
    !required || header == Some("1")
}

/// Split the `MEMNOTH_MCP_ALLOWED_ORIGINS` comma list. Entries are full
/// origins (`https://app.example`) or bare authorities (`app.example:8443`).
fn parse_allowed_origins(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.trim_end_matches('/').to_string())
        .collect()
}

fn allowed_origins_from_env() -> Vec<String> {
    match std::env::var("MEMNOTH_MCP_ALLOWED_ORIGINS") {
        Ok(value) => parse_allowed_origins(&value),
        Err(_) => Vec::new(),
    }
}

/// The authority of an origin or `Host` value, lowercased, with any
/// userinfo and a default port removed. `None` when there is no authority
/// (for example the opaque origin `null`, which never matches).
fn normalized_authority(value: &str, scheme: Option<&str>) -> Option<String> {
    let authority = match value.split_once("://") {
        Some((_, rest)) => rest.split('/').next().unwrap_or_default(),
        None => value.split('/').next().unwrap_or_default(),
    };
    let authority = authority.rsplit('@').next().unwrap_or_default().trim();
    if authority.is_empty() {
        return None;
    }
    let mut authority = authority.to_ascii_lowercase();
    if let Some(stripped) = authority.strip_suffix('.') {
        authority = stripped.to_string();
    }
    let default_ports: &[&str] = match scheme {
        Some("http") => &[":80"],
        Some("https") => &[":443"],
        // A bare `Host` carries no scheme; either default port is noise.
        _ => &[":80", ":443"],
    };
    for default_port in default_ports {
        if let Some(stripped) = authority.strip_suffix(default_port) {
            // Only strip a default port when something precedes it.
            if !stripped.is_empty() {
                authority = stripped.to_string();
            }
        }
    }
    Some(authority)
}

/// Whether a `Host` header names this machine by a loopback name:
/// `localhost`, an IPv4 address in `127.0.0.0/8`, or `[::1]`, each with or
/// without a port. A missing `Host` is refused: HTTP/1.0 may omit it, a
/// rebinding attack cannot, so refusing costs nothing. Mirrors the guard
/// `mn serve` applies (`src/serve.rs`).
fn loopback_host(host: Option<&str>) -> bool {
    let Some(host) = host.map(str::trim).filter(|h| !h.is_empty()) else {
        return false;
    };
    let name = if let Some(rest) = host.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, port)) if port.is_empty() || port.starts_with(':') => inner,
            _ => return false,
        }
    } else {
        match host.rsplit_once(':') {
            Some((head, port)) if port.chars().all(|c| c.is_ascii_digit()) => head,
            _ => host,
        }
    };
    name.eq_ignore_ascii_case("localhost")
        || name == "::1"
        || name.eq_ignore_ascii_case("0:0:0:0:0:0:0:1")
        || name.strip_prefix("127.").is_some_and(|rest| {
            let parts: Vec<&str> = rest.split('.').collect();
            parts.len() == 3 && parts.iter().all(|part| part.parse::<u8>().is_ok())
        })
}

/// Whether a request's `Origin` may drive this endpoint.
///
/// Absent `Origin` means a non-browser client and is always allowed. A
/// present `Origin` must either be listed in `allowed` (full origin or
/// bare authority) or its authority must equal the `Host` authority, which
/// is the same-origin case (`http://localhost:7842` against
/// `Host: localhost:7842`). Anything else — cross-origin pages, opaque
/// `null` origins, unparseable values, a missing `Host` — is refused.
fn origin_allowed(origin: Option<&str>, host: Option<&str>, allowed: &[String]) -> bool {
    let Some(origin) = origin.map(str::trim).filter(|o| !o.is_empty()) else {
        return true;
    };
    let origin = origin.trim_end_matches('/');
    let (scheme, _) = origin
        .split_once("://")
        .map(|(scheme, rest)| (scheme.to_ascii_lowercase(), rest))
        .unwrap_or_default();
    let scheme = if scheme.is_empty() {
        None
    } else {
        Some(scheme.as_str())
    };
    let Some(authority) = normalized_authority(origin, scheme) else {
        return false;
    };
    for entry in allowed {
        let entry = entry.trim().trim_end_matches('/');
        if entry.is_empty() {
            continue;
        }
        let (entry_scheme, _) = entry
            .split_once("://")
            .map(|(scheme, rest)| (scheme.to_ascii_lowercase(), rest))
            .unwrap_or_default();
        let entry_scheme = if entry_scheme.is_empty() {
            None
        } else {
            Some(entry_scheme.as_str())
        };
        if let Some(entry_authority) = normalized_authority(entry, entry_scheme)
            && entry_authority == authority
            && (entry_scheme.is_none() || entry_scheme == scheme)
        {
            return true;
        }
    }
    match host.and_then(|host| normalized_authority(host.trim(), None)) {
        Some(host_authority) => host_authority == authority,
        None => false,
    }
}

/// The scope that would allow this call, when the presented token lacks it.
///
/// `None` means there is nothing to refuse: an unknown tool (the dispatcher
/// reports it), or a transport with no OAuth boundary (`scopes == None`,
/// which is stdio, open loopback and the static bearer). On an authenticated
/// transport a known read tool still needs a read grant — `mcp:read` or
/// `mcp:write` — and a mutating tool needs its exact scope. `Some(scope)` is
/// a refusal that names the smallest grant that fixes it.
fn denied_scope(
    tool: &str,
    scopes: Option<&[String]>,
    principal: Option<&str>,
) -> Option<&'static str> {
    // Team tools read a shared vault. A static bearer has no per-user identity,
    // so "which teammate did this?" would be unanswerable; refuse fail-closed
    // even when a long-lived token carries the scope. This gate is stricter
    // than the read grant below, and the mint pairs the team scope with
    // `mcp:read`, so it stays the only check these two tools need.
    if matches!(tool, "mem_search_team" | "vault_asof_team") {
        let granted = scopes?;
        return (principal.is_none() || !granted.iter().any(|scope| scope == TEAM_VAULT_SCOPE))
            .then_some(TEAM_VAULT_SCOPE);
    }
    let granted = scopes?;
    if let Some(required) = crate::required_scope(tool) {
        return (!granted.iter().any(|scope| scope == required)).then_some(required);
    }
    // No mutating scope: a registered read-only tool, the `kg_more` hatch
    // that reaches read tools by name, or a name nothing owns. Only the
    // first two are this gate's business — an unknown tool is the
    // dispatcher's error to report, not a scope refusal.
    let is_known_read = crate::is_registered_tool(tool) || tool == "kg_more";
    if is_known_read
        && !granted
            .iter()
            .any(|scope| matches!(scope.as_str(), "mcp:read" | "mcp:write"))
    {
        return Some("mcp:read");
    }
    None
}

async fn read_request<R>(reader: &mut R) -> Result<Option<HttpRequest>>
where
    R: AsyncReadExt + Unpin,
{
    let mut raw: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_subslice(&raw, b"\r\n\r\n") {
            break pos + 4;
        }
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            return Ok(None);
        }
        raw.extend_from_slice(&chunk[..read]);
        if raw.len() > 1024 * 1024 {
            anyhow::bail!("request headers exceed 1 MiB");
        }
    };

    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_ascii_uppercase();
    let path = parts.next().unwrap_or_default().to_string();

    let mut host = None;
    let mut authorization = None;
    let mut protocol_version = None;
    let mut mcp_method = None;
    let mut mcp_name = None;
    let mut session_id = None;
    let mut origin = None;
    let mut csrf = None;
    let mut content_length = 0usize;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        match name.as_str() {
            "host" => host = Some(value.to_string()),
            "authorization" => authorization = Some(value.to_string()),
            "mcp-protocol-version" => protocol_version = Some(value.to_string()),
            "mcp-method" => mcp_method = Some(value.to_string()),
            "mcp-name" => mcp_name = Some(value.to_string()),
            "mcp-session-id" => session_id = Some(value.to_string()),
            "origin" => origin = Some(value.to_string()),
            "x-memnoth-csrf" => csrf = Some(value.to_string()),
            "content-length" => {
                content_length = value.parse().unwrap_or(usize::MAX);
                if content_length > 8 * 1024 * 1024 {
                    anyhow::bail!("request body exceeds 8 MiB");
                }
            }
            _ => {}
        }
    }

    let mut body = raw[header_end..].to_vec();
    while body.len() < content_length {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length.min(body.len()));

    Ok(Some(HttpRequest {
        method,
        path,
        host,
        authorization,
        protocol_version,
        mcp_method,
        mcp_name,
        session_id,
        origin,
        csrf,
        body,
    }))
}

/// Methods the dispatcher (`handle_message_for_profile`) implements.
/// Mirrors its match arms; the `-32601` mapping in `handle_post` is the
/// safety net if this list and the dispatcher ever drift apart.
fn is_known_http_method(method: &str) -> bool {
    matches!(
        method,
        "ping"
            | "server/discover"
            | "tools/list"
            | "tools/call"
            | "prompts/list"
            | "prompts/get"
            | "completion/complete"
            | "resources/list"
            | "resources/templates/list"
            | "resources/read"
            | "tasks/get"
            | "tasks/update"
            | "tasks/cancel"
    )
}

/// Decode a routing-header value. Values that are not header-safe travel
/// as `=?base64?…?=` sentinels; everything else is used verbatim. A
/// malformed or undecodable sentinel is an error the caller reports as a
/// header mismatch — never a raw comparison that quietly disagrees.
fn decode_header_value(value: &str) -> std::result::Result<String, String> {
    let value = value.trim();
    if value.len() < 11 || !value.to_ascii_lowercase().starts_with("=?base64?") {
        return Ok(value.to_string());
    }
    if !value.ends_with("?=") {
        return Err("malformed =?base64?…?= sentinel (missing closing ?=)".to_string());
    }
    let payload = &value[9..value.len() - 2];
    let bytes = base64_decode(payload)?;
    String::from_utf8(bytes).map_err(|_| "sentinel payload is not valid UTF-8".to_string())
}

/// Standard-alphabet Base64, padding optional on input (conforming senders
/// pad; a short final group without padding is unambiguous). Implemented
/// here because this crate carries no Base64 dependency for one header.
fn base64_decode(input: &str) -> std::result::Result<Vec<u8>, String> {
    if input.is_empty() {
        return Err("empty base64 payload".to_string());
    }
    let bytes = input.as_bytes();
    let mut end = bytes.len();
    let mut padding = 0usize;
    while end > 0 && bytes[end - 1] == b'=' {
        padding += 1;
        end -= 1;
    }
    if padding > 2 {
        return Err("too much base64 padding".to_string());
    }
    if bytes[..end].contains(&b'=') {
        return Err("misplaced base64 padding".to_string());
    }
    if padding > 0 && !bytes.len().is_multiple_of(4) {
        return Err("padded base64 length is not a multiple of 4".to_string());
    }
    let data = &bytes[..end];
    if data.len() % 4 == 1 {
        return Err("invalid base64 length".to_string());
    }
    // Canonical padding: one `=` completes a 3-char group, two complete a
    // 2-char group; unpadded input may end in either short group.
    let rem = data.len() % 4;
    if (padding == 1 && rem != 3) || (padding == 2 && rem != 2) {
        return Err("base64 padding does not match the payload length".to_string());
    }
    fn val(byte: u8) -> std::result::Result<u32, String> {
        match byte {
            b'A'..=b'Z' => Ok(u32::from(byte - b'A')),
            b'a'..=b'z' => Ok(u32::from(byte - b'a') + 26),
            b'0'..=b'9' => Ok(u32::from(byte - b'0') + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            other => Err(format!("invalid base64 character {:?}", other as char)),
        }
    }
    let mut out = Vec::with_capacity(data.len() * 3 / 4 + 3);
    let (groups, remainder) = data.as_chunks::<4>();
    for group in groups {
        let n = (val(group[0])? << 18)
            | (val(group[1])? << 12)
            | (val(group[2])? << 6)
            | val(group[3])?;
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
        out.push(n as u8);
    }
    match remainder {
        [] => {}
        [a, b] => {
            let n = (val(*a)? << 18) | (val(*b)? << 12);
            out.push((n >> 16) as u8);
        }
        [a, b, c] => {
            let n = (val(*a)? << 18) | (val(*b)? << 12) | (val(*c)? << 6);
            out.push((n >> 16) as u8);
            out.push((n >> 8) as u8);
        }
        _ => return Err("invalid base64 length".to_string()),
    }
    Ok(out)
}

/// A JSON-RPC error for a request whose headers disagree with its body.
///
/// `HeaderMismatch` is reserved at `-32020` by the 2026-07-28 error-code
/// allocation (the MCP half of the server-error range, `-32020..-32099`).
/// It travels with HTTP `400` — the status-keyed era detection modern
/// clients run depends on a mismatch never looking like transport success.
fn header_mismatch(id: Option<&Value>, detail: String) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id.cloned().unwrap_or(Value::Null),
        "error": {
            "code": crate::ERR_HEADER_MISMATCH,
            "message": "Header mismatch",
            "data": {"detail": detail},
        },
    })
    .to_string()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// 401 with an RFC 6750 / RFC 9728 challenge. The challenge is built by the
/// caller because it needs the request's host to name the metadata document,
/// and a bare `Bearer` would be a dead end for a client that has no token yet.
async fn respond_unauthorized<W>(writer: W, challenge: &str) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    respond(
        writer,
        401,
        "Unauthorized",
        &[("WWW-Authenticate", challenge.to_string())],
        b"missing or invalid bearer token",
    )
    .await
}

async fn respond<W>(
    mut writer: W,
    status: u16,
    reason: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut response = format!("HTTP/1.1 {status} {reason}\r\n");
    // Default to JSON; callers may pass their own Content-Type (the
    // /metrics endpoint serves text/plain exposition).
    if !headers
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case("content-type"))
    {
        response.push_str("Content-Type: application/json\r\n");
    }
    response.push_str("Connection: close\r\n");
    for (name, value) in headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    writer.write_all(response.as_bytes()).await?;
    writer.write_all(body).await?;
    writer.flush().await?;
    Ok(())
}

/// `GET /metrics` — Prometheus text exposition. Refreshes the JWKS
/// cache-size gauge from the live verifier (only RS256 modes report a
/// cache), then renders the auth counters. 204 when the metric registry
/// is empty (prometheus feature disabled in the binary).
async fn handle_metrics<W>(writer: W, auth: &SharedAuthenticator) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    if let Some(entries) = auth.jwks_cache_entries() {
        set_jwks_cache_entries(entries);
    }
    let body = render_metrics();
    if body.is_empty() {
        return respond(writer, 204, "No Content", &[], b"").await;
    }
    respond(
        writer,
        200,
        "OK",
        &[(
            "Content-Type",
            "text/plain; version=0.0.4; charset=utf-8".into(),
        )],
        body.as_bytes(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cloud_metric_posts_include_bearer_and_csrf_headers() {
        let headers = cloud_ingest_headers("Bearer test-token").unwrap();
        assert_eq!(headers[reqwest::header::AUTHORIZATION], "Bearer test-token");
        assert_eq!(headers["x-memnoth-csrf"], "1");
    }

    #[test]
    fn remote_mcp_requires_isolated_state_for_every_user_jwt_mode() {
        assert!(remote_mode_error(Profile::Memory, true, false).is_some());
        assert!(remote_mode_error(Profile::Coord, true, true).is_none());
        assert!(remote_mode_error(Profile::Memory, false, false).is_some());
    }

    #[test]
    fn remote_mcp_refuses_profiles_with_unscoped_workspace_or_agent_tools() {
        for profile in [
            Profile::Code,
            Profile::Memory,
            Profile::Full,
            Profile::Agent,
        ] {
            assert!(
                remote_mode_error(profile, false, false).is_some(),
                "{} must not be exposed on a shared remote filesystem",
                profile.name()
            );
        }
        for profile in [Profile::Micro, Profile::Coord] {
            assert!(remote_mode_error(profile, false, false).is_none());
        }
    }

    #[test]
    fn csrf_is_opt_in_and_exact_when_required() {
        assert!(csrf_ok(false, None));
        assert!(!csrf_ok(true, None));
        assert!(!csrf_ok(true, Some("0")));
        assert!(csrf_ok(true, Some("1")));
    }

    #[test]
    fn loopback_host_accepts_only_names_for_this_machine() {
        for host in [
            "localhost",
            "LocalHost:7842",
            "127.0.0.1",
            "127.0.0.1:7842",
            "127.1.2.3:80",
            "[::1]",
            "[::1]:7842",
            " localhost ",
        ] {
            assert!(loopback_host(Some(host)), "{host} should be loopback");
        }
        for host in [
            "evil.example",
            "evil.example:7842",
            "localhost.evil.example",
            "127.0.0.1.evil.example",
            "127.0.0.1:7842.evil.example",
            "127.1",
            "128.0.0.1",
            "0.0.0.0",
            "[::1].evil.example",
            "[::2]:7842",
            "",
            "   ",
        ] {
            assert!(!loopback_host(Some(host)), "{host:?} must be refused");
        }
        assert!(!loopback_host(None), "a missing Host must be refused");
    }

    #[test]
    fn origin_absent_same_host_or_allowlisted_is_allowed_other_origins_are_not() {
        let none: &[String] = &[];
        // Non-browser clients send no Origin: allowed untouched.
        assert!(origin_allowed(None, Some("localhost:7842"), none));
        assert!(origin_allowed(Some("  "), Some("localhost:7842"), none));
        // Same-origin: the Origin authority is the Host authority.
        assert!(origin_allowed(
            Some("http://localhost:7842"),
            Some("localhost:7842"),
            none
        ));
        assert!(origin_allowed(
            Some("https://mcp.example.com"),
            Some("mcp.example.com"),
            none
        ));
        // A default port spelled out is still the same origin.
        assert!(origin_allowed(
            Some("https://mcp.example.com:443"),
            Some("mcp.example.com"),
            none
        ));
        // Cross-origin browser pages, opaque origins, and unparseable
        // values never reach dispatch.
        assert!(!origin_allowed(
            Some("https://evil.example"),
            Some("localhost:7842"),
            none
        ));
        assert!(!origin_allowed(
            Some("http://localhost:3000"),
            Some("localhost:7842"),
            none
        ));
        assert!(!origin_allowed(Some("null"), Some("localhost:7842"), none));
        assert!(!origin_allowed(Some("http://localhost:7842"), None, none));
        // The allowlist admits a named origin or a bare authority, still
        // scheme-checked when the entry carries a scheme.
        let allowed = parse_allowed_origins(" https://app.example:8443 , dev.internal:9000,");
        assert_eq!(allowed.len(), 2);
        assert!(origin_allowed(
            Some("https://app.example:8443"),
            Some("localhost:7842"),
            &allowed
        ));
        assert!(!origin_allowed(
            Some("http://app.example:8443"),
            Some("localhost:7842"),
            &allowed
        ));
        assert!(origin_allowed(
            Some("http://dev.internal:9000"),
            Some("localhost:7842"),
            &allowed
        ));
    }

    #[test]
    fn routing_header_values_decode_base64_sentinels_and_reject_malformed_ones() {
        // Plain values pass through; sentinel values decode before compare.
        assert_eq!(decode_header_value("tools/list").unwrap(), "tools/list");
        assert_eq!(
            decode_header_value("=?base64?dG9vbHMvbGlzdA==?=").unwrap(),
            "tools/list"
        );
        assert_eq!(
            decode_header_value("=?BASE64?bWVtb3J5Oi8vY2Fmw6k=?=").unwrap(),
            "memory://café"
        );
        // Unpadded payloads decode too.
        assert_eq!(decode_header_value("=?base64?Y2Fmw6k?=").unwrap(), "café");
        // Malformed sentinels are errors, never raw compares.
        assert!(decode_header_value("=?base64?bWVtX3NlYXJjaA===").is_err());
        assert!(decode_header_value("=?base64?!!!not-base64!!!?=").is_err());
        assert!(decode_header_value("=?base64??=").is_err());
        assert!(decode_header_value("=?base64?===?=").is_err());
        // A sentinel decoding to invalid UTF-8 is an error.
        assert!(decode_header_value("=?base64?/w==?=").is_err());
    }

    #[test]
    fn an_authenticated_transport_requires_the_scope_the_tool_needs() {
        let none: &[String] = &[];
        let read = vec!["mcp:read".to_string()];
        let write = vec!["mcp:write".to_string()];
        // A read still needs a read grant on an authenticated transport: a
        // verified token carrying neither `mcp:read` nor `mcp:write` reads
        // nothing, and the refusal names the smallest grant that fixes it.
        assert_eq!(
            denied_scope("mem_search", Some(none), Some("user-1")),
            Some("mcp:read")
        );
        assert_eq!(
            denied_scope("mem_search", Some(&read), Some("user-1")),
            None
        );
        assert_eq!(
            denied_scope("mem_search", Some(&write), Some("user-1")),
            None,
            "the write tier satisfies a read"
        );
        assert_eq!(
            denied_scope("kg_more", Some(none), Some("user-1")),
            Some("mcp:read"),
            "the hatch that reaches read tools by name needs the read grant too"
        );
        assert_eq!(
            denied_scope("mem_add_fact", None, None),
            None,
            "stdio has no OAuth boundary to enforce"
        );
        assert_eq!(
            denied_scope("mem_add_fact", Some(none), Some("user-1")),
            Some("mcp:write"),
            "a write without scope fails closed and names the scope"
        );
        assert_eq!(
            denied_scope("mem_add_fact", Some(&write), Some("user-1")),
            None
        );
        assert_eq!(
            denied_scope("mem_add_fact", Some(&read), Some("user-1")),
            Some("mcp:write"),
            "the read tier never satisfies a write"
        );
        assert_eq!(
            denied_scope("not_a_tool", Some(none), Some("user-1")),
            None,
            "unknown tools are the dispatcher's error, not a scope refusal"
        );
    }

    #[test]
    fn agent_tools_need_the_write_scope_on_an_authenticated_transport() {
        // These tools dispatch through the bridge after this check, so the
        // registry row is the only thing standing between a read-only
        // bearer and a harness session. Every member of the family needs
        // the write tier.
        let none: &[String] = &[];
        let read = vec!["mcp:read".to_string()];
        let write = vec!["mcp:write".to_string()];
        for tool in crate::agent::AGENT_TOOLS {
            assert_eq!(
                denied_scope(tool, Some(none), Some("user-1")),
                Some("mcp:write"),
                "{tool} without any scope"
            );
            assert_eq!(
                denied_scope(tool, Some(&read), Some("user-1")),
                Some("mcp:write"),
                "{tool} with only the read tier"
            );
            assert_eq!(denied_scope(tool, Some(&write), Some("user-1")), None);
            assert_eq!(
                denied_scope(tool, None, None),
                None,
                "{tool} on a transport with no OAuth boundary"
            );
        }
    }

    #[test]
    fn team_vault_tools_need_a_per_user_token_with_the_team_scope() {
        let none: &[String] = &[];
        let team = vec![TEAM_VAULT_SCOPE.to_string()];
        assert_eq!(
            denied_scope("mem_search_team", Some(&team), None),
            Some(TEAM_VAULT_SCOPE),
            "a static bearer has no attributable teammate"
        );
        assert_eq!(
            denied_scope("mem_search_team", Some(none), Some("user-1")),
            Some(TEAM_VAULT_SCOPE),
            "a user token without the team scope is refused even if it lists team memberships"
        );
        assert_eq!(
            denied_scope("vault_asof_team", Some(&team), Some("user-1")),
            None,
            "legacy and explicit selected-team tokens carry the same team scope gate"
        );
    }

    fn setup() -> (MemoryEngine, Coord, PathBuf) {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let db = std::env::temp_dir().join(format!(
            "memnoth-mcp-http-test-{}-{}-{seq}.db",
            std::process::id(),
            memnoth_engine::now_ms()
        ));
        (
            memnoth_engine::open_in_memory().unwrap(),
            Coord::open(&db).unwrap(),
            db,
        )
    }

    /// Multi-tenancy is a security property, so the test asserts the property
    /// itself — two principals writing to their own vaults cannot see each
    /// other's rows — rather than that a config flag was read.
    #[test]
    fn tenant_vaults_isolate_two_principals_and_never_let_a_path_escape() {
        // Include the timestamp: stale temp directories can outlive a test
        // process and Windows may later reuse its PID, making the test read a
        // previous run's SQLite rows.
        let root = std::env::temp_dir().join(format!(
            "memnoth-mcp-tenants-{}-{}",
            std::process::id(),
            memnoth_engine::now_ms()
        ));
        let base = root.join("vault.db");
        let tenants = TenantVaults::new(Some(&base), true);
        assert!(tenants.enabled(), "a file-backed vault can host tenants");

        // Same principal → same path (stable across restarts, because a fresh
        // name per process would read as data loss); different → different.
        let alice = tenants.path_for("user-alice");
        assert_eq!(alice, tenants.path_for("user-alice"));
        assert_eq!(
            alice.file_name().unwrap(),
            "user-alice-0e7b8c3e3b7f94ed81538a568a6408c6.db",
            "the tenant path is a stable on-disk mapping"
        );
        assert_ne!(alice, tenants.path_for("user-bob"));

        // A hostile `sub` is sanitized: it cannot traverse out of the tenants
        // directory, and two principals that sanitize to the same stem still
        // land in different files (the hash carries the identity).
        let hostile = tenants.path_for("../../../../etc/passwd");
        assert_eq!(hostile.parent(), alice.parent(), "{hostile:?}");
        assert!(
            !hostile.to_string_lossy().contains(".."),
            "a principal must never become a path traversal: {hostile:?}"
        );
        assert_ne!(tenants.path_for("a/b"), tenants.path_for("ab"));

        // Isolation, proved at the data level: write in alice's vault, read
        // bob's — the fact must not be there.
        // Simulate a vault created by the old DefaultHasher mapping, then open
        // it through the new stable path. Existing data must migrate in place.
        let legacy_path = tenants.legacy_path_for("user-alice");
        std::fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        let legacy_engine = memnoth_engine::open_vault(&legacy_path).unwrap();
        let legacy_coord = Coord::open(&legacy_path).unwrap();
        let now = memnoth_engine::now_ms();
        let legacy_entity = legacy_engine
            .add_entity(memnoth_engine::EntityKind::Other, "legacy-secret", 0.9, now)
            .unwrap();
        legacy_engine
            .add_observation(
                legacy_entity,
                "preserved across migration",
                "fact",
                0.9,
                now,
            )
            .unwrap();
        drop(legacy_engine);
        drop(legacy_coord);

        let (alice_engine, _alice_coord, alice_path) = tenants.open("user-alice").unwrap();
        assert!(
            !legacy_path.exists(),
            "legacy path is moved after migration"
        );
        assert!(
            alice_path.exists(),
            "stable path contains the existing vault"
        );
        assert_eq!(
            alice_engine
                .find_entities_by_name("legacy-secret", now)
                .unwrap()
                .len(),
            1,
            "migration preserves the principal's existing data"
        );
        let bob = tenants.open("user-bob").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(
                std::fs::metadata(alice.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700,
                "tenant directory must be private"
            );
            assert_eq!(
                std::fs::metadata(&alice).unwrap().permissions().mode() & 0o777,
                0o600,
                "tenant vault must be private"
            );
        }
        let now = memnoth_engine::now_ms();
        let entity = alice_engine
            .add_entity(memnoth_engine::EntityKind::Other, "alice-secret", 0.9, now)
            .unwrap();
        alice_engine
            .add_observation(entity, "alice's private fact", "fact", 0.9, now)
            .unwrap();
        assert!(
            bob.0
                .find_entities_by_name("alice-secret", now)
                .unwrap()
                .is_empty(),
            "a second principal must not see the first principal's memory"
        );
        assert_eq!(
            alice_engine
                .find_entities_by_name("alice-secret", now)
                .unwrap()
                .len(),
            1,
            "and the owner still sees their own"
        );

        // Off by default, and no identity means no isolation (open mode /
        // shared-secret bearer have no `sub` to key on).
        let disabled = TenantVaults::new(Some(&base), false);
        assert!(!disabled.enabled());
        assert_eq!(disabled.key_for(Some("user-alice")), None);
        assert_eq!(tenants.key_for(None), None, "no principal, no tenant");
        assert_eq!(
            tenants.key_for(Some("  ")),
            None,
            "blank is not an identity"
        );
        assert_eq!(
            TenantVaults::new(None, true).key_for(Some("user-alice")),
            None,
            "an in-memory server has nowhere to isolate to"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_team_vault_token_routes_to_the_org_team_key_not_the_sub() {
        let root = std::env::temp_dir().join(format!(
            "memnoth-mcp-teamkey-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as i64)
                .unwrap_or(0)
        ));
        let base = root.join("vault.db");
        let tenants = TenantVaults::new(Some(&base), true);
        let team_scopes = vec![
            "org:acme".to_string(),
            "mcp:read".to_string(),
            TEAM_VAULT_SCOPE.to_string(),
        ];
        // Same org, two different subs: one shared team vault key for legacy
        // tokens with no selected team.
        assert_eq!(
            tenants
                .team_key_for(Some("user-alice"), &team_scopes, None)
                .as_deref(),
            Some("org:acme+team")
        );
        assert_eq!(
            tenants
                .team_key_for(Some("user-bob"), &team_scopes, None)
                .as_deref(),
            Some("org:acme+team"),
            "legacy teammates share the org team vault, not a per-sub file"
        );
        // An explicit selected team routes each team to its own tenant key,
        // still shared by teammates on the same team and distinct from the
        // personal tenant vault.
        assert_eq!(
            tenants
                .team_key_for(Some("user-alice"), &team_scopes, Some("team-a"))
                .as_deref(),
            Some("org:acme+team:team-a")
        );
        assert_eq!(
            tenants
                .team_key_for(Some("user-bob"), &team_scopes, Some("team-a"))
                .as_deref(),
            Some("org:acme+team:team-a"),
            "members of team-a share team-a's vault"
        );
        assert_ne!(
            tenants.team_key_for(Some("user-alice"), &team_scopes, Some("team-a")),
            tenants.team_key_for(Some("user-alice"), &team_scopes, Some("team-b")),
            "two selected teams in one org never share a tenant file"
        );
        assert_ne!(
            tenants.path_for("org:acme+team:team-a"),
            tenants.path_for("user-alice"),
            "the team vault is a different file from the personal tenant vault"
        );
        assert_ne!(
            tenants.path_for("org:acme+team:team-a"),
            tenants.path_for("org:acme+team:team-b"),
            "per-team tenant vaults are distinct paths"
        );
        // Without the team scope there is no team routing even when a team id
        // is present or the membership list is non-empty; tenancy off routes
        // nowhere.
        assert_eq!(
            tenants.team_key_for(Some("user-alice"), &["org:acme".to_string()], None),
            None
        );
        assert_eq!(
            tenants.team_key_for(
                Some("user-alice"),
                &["org:acme".to_string()],
                Some("team-a")
            ),
            None,
            "a selected team alone must not grant team-vault routing without the scope"
        );
        assert_eq!(
            TenantVaults::new(Some(&base), false).team_key_for(
                Some("user-alice"),
                &team_scopes,
                Some("team-a")
            ),
            None
        );
        assert_eq!(
            tenants.team_key_for(None, &team_scopes, Some("team-a")),
            None
        );
    }

    #[test]
    fn tool_call_report_event_carries_optional_context_without_tool_data() {
        let event = mcp_tool_call_event("evt-1", 42, Some("proj-1"), Some("team-1"));
        assert_eq!(event["event_id"], "evt-1");
        assert_eq!(event["kind"], "mcp_tool_call");
        assert_eq!(event["surface"], "mcp");
        assert_eq!(event["at_ms"], 42);
        assert_eq!(event["project_id"], "proj-1");
        assert_eq!(event["team_id"], "team-1");
        assert!(event.get("arguments").is_none());
        assert!(event.get("content").is_none());
        assert!(event.get("token").is_none());

        let legacy = mcp_tool_call_event("evt-2", 43, None, None);
        assert!(legacy.get("project_id").is_none());
        assert!(legacy.get("team_id").is_none());
        let only_project = mcp_tool_call_event("evt-3", 44, Some("proj-1"), None);
        assert_eq!(only_project["project_id"], "proj-1");
        assert!(only_project.get("team_id").is_none());
    }

    /// `Some(token)` builds a static-bearer authenticator (closed mode);
    /// `None` builds an empty authenticator (open mode).
    fn test_auth(token: Option<String>) -> (SharedAuthenticator, bool) {
        let open = token.is_none();
        let auth = match token {
            Some(t) => {
                let v = memnoth_mcp_auth::StaticBearerVerifier::new(t).expect("non-empty token");
                std::sync::Arc::new(memnoth_mcp_auth::MultiAuthenticator::new(vec![
                    std::sync::Arc::new(v),
                ]))
            }
            None => std::sync::Arc::new(memnoth_mcp_auth::MultiAuthenticator::new(vec![])),
        };
        (auth, open)
    }

    /// Runs `serve_http` on a dedicated current-thread runtime in an OS
    /// thread: the vault Connection is not Sync, so the server future cannot
    /// cross into the test's own multi-thread runtime. The bound address is
    /// reported back over a channel once the listener is up.
    fn start_server(token: Option<String>) -> std::net::SocketAddr {
        let (addr_tx, addr_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let (engine, coord, _db) = setup();
                let (auth, open) = test_auth(token);
                addr_tx.send(addr).unwrap();
                serve_http(
                    engine,
                    coord,
                    Profile::Full,
                    Some(&_db),
                    listener,
                    auth,
                    open,
                    None,
                )
                .await
                .unwrap();
            });
        });
        addr_rx.recv().unwrap()
    }

    /// The accept loop must not wait for one connection to finish. A client
    /// that sends headers and then stalls is the shape of a hung host, and it
    /// used to hold every other client off until the 600 s budget expired —
    /// the 5 s timeout here is what turns that regression into a failure
    /// instead of a hang.
    #[tokio::test]
    async fn a_stalled_client_does_not_block_the_next_connection() {
        let addr = start_server(Some("tok123".into()));

        // A: headers only, no body — the server parks in `read_request`.
        let mut stalled = TcpStream::connect(addr).await.unwrap();
        stalled
            .write_all(b"POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 64\r\n\r\n")
            .await
            .unwrap();
        stalled.flush().await.unwrap();

        // B: a complete request on its own connection, answered while A is
        // still open and unfinished.
        let body = post_body(1, "server/discover");
        let answered = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            exchange(
                addr,
                &format!(
                    "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\
                     Content-Length: {}\r\n\r\n{body}",
                    body.len()
                ),
            ),
        )
        .await
        .expect("a stalled client must not delay the next connection");
        assert!(answered.starts_with("HTTP/1.1 200"), "{answered}");

        drop(stalled);
    }

    /// One raw HTTP exchange against the spike server; returns the full
    /// response text so assertions can cover status line, headers, and body.
    async fn exchange(addr: std::net::SocketAddr, raw: &str) -> String {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(raw.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        String::from_utf8_lossy(&response).to_string()
    }

    fn post_body(id: u64, method: &str) -> String {
        serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method}).to_string()
    }

    /// `/metrics` is served WITHOUT a bearer token (Prometheus scrapes
    /// it from inside the compose network) and carries the auth
    /// counter, while `/mcp` stays gated. The earlier 401 in this test
    /// is what populates the counter the scrape then exposes.
    #[tokio::test]
    async fn metrics_endpoint_is_public_and_exposes_auth_counter() {
        let addr = start_server(Some("tok123".into()));

        // One denied attempt so the counter has a series to render.
        let denied = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer nope\r\n\
                 Content-Length: {}\r\n\r\n{}",
                post_body(1, "server/discover").len(),
                post_body(1, "server/discover")
            ),
        )
        .await;
        assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");

        // No Authorization header at all: still 200 + counter text.
        let out = exchange(addr, "GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert!(out.starts_with("HTTP/1.1 200"), "{out}");
        assert!(
            out.to_ascii_lowercase()
                .contains("content-type: text/plain"),
            "metrics must be text/plain: {out}"
        );
        assert!(out.contains("memnoth_mcp_auth_total"), "{out}");
        assert!(out.contains("mode=\"static\""), "{out}");
        assert!(out.contains("reason=\"bad_static_token\""), "{out}");

        // A good token still counts as an allow on the counter.
        let ok_raw = post_body(2, "server/discover");
        let ok = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\
                 Content-Length: {}\r\n\r\n{ok_raw}",
                ok_raw.len()
            ),
        )
        .await;
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        let after = exchange(addr, "GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert!(after.contains("reason=\"allow\""), "{after}");

        // And /mcp without a token is still refused (the public escape
        // hatch is exactly the /metrics path, nothing else).
        let gated = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{}",
                post_body(3, "server/discover").len(),
                post_body(3, "server/discover")
            ),
        )
        .await;
        assert!(gated.starts_with("HTTP/1.1 401"), "{gated}");
    }

    #[tokio::test]
    async fn stateless_discover_needs_no_version_and_everything_else_declares_it() {
        let addr = start_server(Some("tok123".into()));

        // Wrong token is rejected before anything else matters.
        let bad_auth = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer nope\r\nContent-Length: {}\r\n\r\n{}",
                post_body(1, "server/discover").len(),
                post_body(1, "server/discover")
            ),
        )
        .await;
        assert!(bad_auth.starts_with("HTTP/1.1 401"), "{bad_auth}");

        // server/discover is the probe: no version declaration needed, and no
        // session id is issued -- there is no session in this revision.
        let discover_raw = post_body(2, "server/discover");
        let discover = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\nContent-Length: {}\r\n\r\n{discover_raw}",
                discover_raw.len()
            ),
        )
        .await;
        assert!(discover.starts_with("HTTP/1.1 200"), "{discover}");
        assert!(
            !discover.to_ascii_lowercase().contains("mcp-session-id:"),
            "stateless: no session id may be issued: {discover}"
        );
        let body = discover.split("\r\n\r\n").nth(1).unwrap();
        let parsed: Value = serde_json::from_str(body).unwrap();
        assert_eq!(parsed["result"]["protocolVersions"], json!(["2026-07-28"]));
        // Pinning the exact shape stops a later change from quietly claiming
        // listChanged: true without a change detector behind it.
        assert_eq!(
            parsed["result"]["capabilities"]["resources"],
            json!({"listChanged": false, "subscribe": false})
        );

        // Any other request without the named version is refused.
        let no_version = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\nContent-Length: {}\r\n\r\n{}",
                post_body(3, "tools/list").len(),
                post_body(3, "tools/list")
            ),
        )
        .await;
        assert!(no_version.starts_with("HTTP/1.1 400"), "{no_version}");

        // Declaring 2026-07-28 in the header serves the full tool surface.
        let list_raw = post_body(4, "tools/list");
        let listed = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\nMCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/list\r\nContent-Length: {}\r\n\r\n{list_raw}",
                list_raw.len()
            ),
        )
        .await;
        assert!(listed.starts_with("HTTP/1.1 200"), "{listed}");
        let listed_body: Value =
            serde_json::from_str(listed.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(listed_body["result"]["tools"].as_array().unwrap().len(), 51);

        // The legacy handshake is not served even with a valid version.
        let legacy_raw = post_body(5, "initialize");
        let legacy = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\nMCP-Protocol-Version: 2026-07-28\r\nContent-Length: {}\r\n\r\n{legacy_raw}",
                legacy_raw.len()
            ),
        )
        .await;
        assert!(legacy.starts_with("HTTP/1.1 404"), "{legacy}");
        let legacy_body: Value =
            serde_json::from_str(legacy.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(legacy_body["error"]["code"], -32601);

        // GET is refused per spec when no SSE stream is offered.
        let get = exchange(
            addr,
            "GET /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\r\n",
        )
        .await;
        assert!(get.starts_with("HTTP/1.1 405"), "{get}");

        // DELETE: there is no session to terminate in a stateless transport.
        let del = exchange(
            addr,
            "DELETE /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\nContent-Length: 0\r\n\r\n",
        )
        .await;
        assert!(del.starts_with("HTTP/1.1 405"), "{del}");
    }

    /// Legacy-era HTTP: a plain `initialize` (no modern version declaration
    /// and no routing headers) is answered the way stdio answers it, mints
    /// a session id, and later requests naming that id are served in the
    /// legacy envelope until DELETE terminates the session.
    #[tokio::test]
    async fn legacy_initialize_over_http_mints_a_session_and_serves_legacy_responses() {
        let addr = start_server(Some("tok123".into()));
        let auth = "Host: localhost\r\nAuthorization: Bearer tok123\r\n";

        let init_body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "legacy-fixture", "version": "1.0"},
            },
        })
        .to_string();
        let init = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}Content-Length: {}\r\n\r\n{init_body}",
                init_body.len()
            ),
        )
        .await;
        assert!(init.starts_with("HTTP/1.1 200"), "{init}");
        let session_id = init
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("mcp-session-id")
                    .then(|| value.trim().to_string())
            })
            .expect("legacy initialize must mint a session id");
        assert_eq!(session_id.len(), 32, "128-bit hex id: {session_id}");
        let parsed: Value = serde_json::from_str(init.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(parsed["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(parsed["result"]["serverInfo"]["name"], "memnoth");
        assert!(parsed["result"]["capabilities"]["tools"].is_object());
        assert!(
            parsed["result"]["instructions"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert!(parsed["result"].get("resultType").is_none());
        assert!(parsed["result"].get("_meta").is_none());

        // The initialized notification naming the session is acknowledged.
        let notification = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}Mcp-Session-Id: {session_id}\r\n\
                 Content-Length: {}\r\n\r\n{notification}",
                notification.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 202"), "{resp}");

        // tools/list under the session needs no modern declaration and comes
        // back in the legacy envelope: no modern-only result fields.
        let list_raw = post_body(2, "tools/list");
        let listed = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}Mcp-Session-Id: {session_id}\r\n\
                 Content-Length: {}\r\n\r\n{list_raw}",
                list_raw.len()
            ),
        )
        .await;
        assert!(listed.starts_with("HTTP/1.1 200"), "{listed}");
        let listed_body: Value =
            serde_json::from_str(listed.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(listed_body["result"]["tools"].as_array().unwrap().len(), 51);
        for field in ["resultType", "_meta", "ttlMs", "cacheScope"] {
            assert!(
                listed_body["result"].get(field).is_none(),
                "legacy result must not carry {field}: {listed_body}"
            );
        }

        // Declaring the legacy era in the header instead of only in the
        // params is the same branch, and mints a different session.
        let init2 = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}MCP-Protocol-Version: 2025-11-25\r\n\
                 Content-Length: {}\r\n\r\n{init_body}",
                init_body.len()
            ),
        )
        .await;
        assert!(init2.starts_with("HTTP/1.1 200"), "{init2}");
        let second_id = init2
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("mcp-session-id")
                    .then(|| value.trim().to_string())
            })
            .expect("second legacy initialize must mint a session id");
        assert_ne!(second_id, session_id);

        // DELETE terminates the session; reuse after that is an unknown
        // session (404), not a silent fall-through to the modern path.
        let del = exchange(
            addr,
            &format!(
                "DELETE /mcp HTTP/1.1\r\n{auth}Mcp-Session-Id: {session_id}\r\nContent-Length: 0\r\n\r\n"
            ),
        )
        .await;
        assert!(del.starts_with("HTTP/1.1 204"), "{del}");
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}Mcp-Session-Id: {session_id}\r\n\
                 Content-Length: {}\r\n\r\n{list_raw}",
                list_raw.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 404"), "{resp}");
    }

    /// A malformed legacy `initialize` gets the same JSON-RPC refusal stdio
    /// returns, carried as HTTP 400, and mints no session.
    #[tokio::test]
    async fn legacy_initialize_missing_client_info_is_400_without_a_session() {
        let addr = start_server(Some("tok123".into()));
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
            },
        })
        .to_string();
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        assert!(
            !resp.to_ascii_lowercase().contains("mcp-session-id:"),
            "a refused initialize must not mint a session: {resp}"
        );
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(parsed["error"]["code"], -32602, "{parsed}");
    }

    #[tokio::test]
    async fn open_loopback_mode_serves_without_token_and_notifications_get_202() {
        let addr = start_server(None);

        // A notification carries no id and declares no version: refused.
        let notification = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{notification}",
                notification.len()
            ),
        )
        .await;
        assert!(
            resp.starts_with("HTTP/1.1 400"),
            "notification without a declared version must be rejected: {resp}"
        );

        let init = r#"{"jsonrpc":"2.0","id":9,"method":"server/discover","params":{}}"#;
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{init}",
                init.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        let notification = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nMCP-Protocol-Version: 2026-07-28\r\n\
                 Content-Length: {}\r\n\r\n{notification}",
                notification.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 202"), "{resp}");

        let garbage = "not json";
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nMCP-Protocol-Version: 2026-07-28\r\n\
                 Content-Length: {}\r\n\r\n{garbage}",
                garbage.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
    }

    /// Starts the HTTP server in agent mode (Profile::Agent + bridge) on its
    /// own current-thread runtime thread — the vault Connection is not Sync,
    /// so the serve future cannot cross into the test's runtime.
    fn start_agent_server(
        token: Option<String>,
        api_socket: std::path::PathBuf,
    ) -> std::net::SocketAddr {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (addr_tx, addr_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let db = std::env::temp_dir().join(format!(
                    "memnoth-mcp-agent-http-{}-{}-{seq}.db",
                    std::process::id(),
                    memnoth_engine::now_ms()
                ));
                let engine = memnoth_engine::open_vault(&db).unwrap();
                let coord = crate::Coord::open(&db).unwrap();
                let (auth, open) = test_auth(token);
                let agent = Some(std::sync::Arc::new(crate::AgentBridge::new(api_socket)));
                addr_tx.send(addr).unwrap();
                serve_http(
                    engine,
                    coord,
                    Profile::Agent,
                    Some(&db),
                    listener,
                    auth,
                    open,
                    agent,
                )
                .await
                .unwrap();
            });
        });
        addr_rx.recv().unwrap()
    }

    #[tokio::test]
    async fn agent_mode_over_http_is_bearer_gated_and_drives_sessions() {
        let api = crate::agent::tests::spawn_fake_api().await;
        let addr = start_agent_server(Some("agent-tok".into()), api);

        // Discover with the bearer token; the Agent profile lists exactly
        // the agent tools. Later requests declare the named version.
        let init_body = r#"{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{}}"#;
        let init = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer agent-tok\r\n\
                 Content-Length: {}\r\n\r\n{init_body}",
                init_body.len()
            ),
        )
        .await;
        assert!(init.starts_with("HTTP/1.1 200"), "{init}");
        let list_body = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let listed = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer agent-tok\r\n\
                 MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/list\r\nContent-Length: {}\r\n\r\n{list_body}",
                list_body.len()
            ),
        )
        .await;
        let listed_json: Value =
            serde_json::from_str(listed.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let names: Vec<&str> = listed_json["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), 6, "{names:?}");

        // Unauthorized: a missing or wrong bearer never reaches the bridge.
        let create_body = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"agent_session_new","arguments":{"cwd":"/tmp/p"}}}"#;
        for auth in ["", "Authorization: Bearer wrong\r\n"] {
            let resp = exchange(
                addr,
                &format!(
                    "POST /mcp HTTP/1.1\r\nHost: localhost\r\n{auth}MCP-Protocol-Version: 2026-07-28\r\n\
                     Mcp-Method: tools/call\r\nMcp-Name: agent_session_new\r\n\
                     Content-Length: {}\r\n\r\n{create_body}",
                    create_body.len()
                ),
            )
            .await;
            assert!(resp.starts_with("HTTP/1.1 401"), "{resp}");
        }

        // Authorized: the tool call flows HTTP → dispatcher → harness bridge.
        let created = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer agent-tok\r\n\
                 MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\nMcp-Name: agent_session_new\r\n\
                 Content-Length: {}\r\n\r\n{create_body}",
                create_body.len()
            ),
        )
        .await;
        assert!(created.starts_with("HTTP/1.1 200"), "{created}");
        let body: Value = serde_json::from_str(created.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let text = body["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("s-1"), "{text}");
    }

    /// A modern request carries its own protocol version and needs neither a
    /// handshake nor a session — which is the entire point of the 2026-07-28
    /// revision. Before this, a migrated host could not talk to us at all.
    #[tokio::test]
    async fn modern_request_is_served_statelessly_without_a_session() {
        let addr = start_server(Some("tok123".into()));
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}},
        })
        .to_string();
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\
                 MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/list\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(parsed["result"]["resultType"], "complete");
        assert_eq!(parsed["result"]["cacheScope"], "private");
        assert!(
            !resp.to_ascii_lowercase().contains("mcp-session-id:"),
            "a stateless request must not be handed a session: {resp}"
        );
    }

    /// The routing headers exist so an intermediary can route without parsing
    /// the body. That is only safe if a disagreement is refused rather than
    /// served against whichever handler the body happens to name.
    #[tokio::test]
    async fn header_mismatch_is_refused_with_the_reserved_code() {
        let addr = start_server(Some("tok123".into()));
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/list",
            "params": {}
        })
        .to_string();
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\
                 MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(parsed["error"]["code"], -32020);
        assert_eq!(parsed["error"]["message"], "Header mismatch");
        assert!(
            parsed.get("result").is_none(),
            "a refused request must not also carry a result: {parsed}"
        );
    }

    #[tokio::test]
    async fn version_and_routing_header_failures_carry_http_status_and_json_rpc_code() {
        let addr = start_server(Some("tok123".into()));
        let auth = "Host: localhost\r\nAuthorization: Bearer tok123\r\n";

        // Unsupported declared version: 400 (not 200) with -32022 and the
        // supported list, so a probing client can correct and retry.
        let body = post_body(1, "tools/list");
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}MCP-Protocol-Version: 2025-06-18\r\nMcp-Method: tools/list\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(parsed["error"]["code"], -32022, "{parsed}");
        assert_eq!(parsed["error"]["data"]["supported"], json!(["2026-07-28"]));
        assert_eq!(parsed["error"]["data"]["requested"], "2025-06-18");

        // Header and `_meta` versions that disagree: 400 with -32020.
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2025-06-18"}},
        })
        .to_string();
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/list\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(parsed["error"]["code"], -32020, "{parsed}");

        // A request that declares the version but carries no Mcp-Method
        // cannot be routed by an intermediary: 400 with -32020 as JSON-RPC,
        // not plain text.
        let body = post_body(3, "tools/list");
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}MCP-Protocol-Version: 2026-07-28\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(parsed["error"]["code"], -32020, "{parsed}");
        assert!(
            parsed["error"]["data"]["detail"]
                .as_str()
                .unwrap()
                .contains("missing Mcp-Method"),
            "{parsed}"
        );

        // tools/call additionally requires Mcp-Name.
        let call = |id: u64| {
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": "mem_search", "arguments": {"query": "x"}},
            })
            .to_string()
        };
        let body = call(4);
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(parsed["error"]["code"], -32020, "{parsed}");
        assert!(
            parsed["error"]["data"]["detail"]
                .as_str()
                .unwrap()
                .contains("missing Mcp-Name"),
            "{parsed}"
        );

        // A present-but-wrong Mcp-Name is a mismatch (400/-32020), and a
        // malformed sentinel is invalid rather than a raw comparison.
        for (id, route_name) in [
            (5, "mem_add_fact".to_string()),
            (6, "=?base64?!!!not-base64!!!?=".to_string()),
        ] {
            let body = call(id);
            let resp = exchange(
                addr,
                &format!(
                    "POST /mcp HTTP/1.1\r\n{auth}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\nMcp-Name: {route_name}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                ),
            )
            .await;
            assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
            let parsed: Value =
                serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(parsed["error"]["code"], -32020, "{parsed}");
        }

        // A sentinel-encoded Mcp-Name decodes before comparing, so a
        // conforming non-ASCII target (`mem_search` here is ASCII, the
        // encoding is the same) is served.
        let body = call(7);
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\nMcp-Name: =?base64?bWVtX3NlYXJjaA==?=\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert!(parsed.get("result").is_some(), "{parsed}");

        // The same decode applies to a non-ASCII resources/read URI, which
        // travels in the body as `uri`, not `name`.
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "resources/read",
            "params": {"uri": "memory://café"},
        })
        .to_string();
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: resources/read\r\nMcp-Name: =?base64?bWVtb3J5Oi8vY2Fmw6k=?=\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_ne!(parsed["error"]["code"], -32020, "{parsed}");

        // Unknown method: 404 (not 200, not plain text) with -32601.
        let body = post_body(9, "bogus/method");
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\n{auth}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: bogus/method\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 404"), "{resp}");
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(parsed["error"]["code"], -32601, "{parsed}");
        assert!(
            parsed["error"]["message"]
                .as_str()
                .unwrap()
                .contains("bogus/method"),
            "{parsed}"
        );
    }

    #[tokio::test]
    async fn cross_origin_browser_origin_is_forbidden_but_same_origin_is_served() {
        let addr = start_server(None);
        let body = post_body(1, "server/discover");
        let send = |addr: std::net::SocketAddr, host: &str, origin: Option<&str>, body: String| {
            let origin = match origin {
                Some(origin) => format!("Origin: {origin}\r\n"),
                None => String::new(),
            };
            let raw = format!(
                "POST /mcp HTTP/1.1\r\nHost: {host}\r\n{origin}Content-Length: {}\r\n\r\n{body}",
                body.len()
            );
            async move { exchange(addr, &raw).await }
        };

        // No Origin (a non-browser client): served.
        let resp = send(addr, "localhost", None, body.clone()).await;
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        // Same-origin: served.
        let resp = send(addr, "localhost", Some("http://localhost"), body.clone()).await;
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        let resp = send(
            addr,
            "127.0.0.1:7842",
            Some("http://127.0.0.1:7842"),
            body.clone(),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        // Cross-origin browser page: refused before dispatch.
        let resp = send(
            addr,
            "localhost",
            Some("https://evil.example"),
            body.clone(),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");
        assert!(resp.contains("Forbidden Origin"), "{resp}");
        // A different loopback port is still a different origin unless the
        // operator allowlists it.
        let resp = send(addr, "localhost:7842", Some("http://localhost:3000"), body).await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");
    }

    /// DNS rebinding: an attacker's name resolves to 127.0.0.1, so the page's
    /// `Host` and `Origin` both carry that name and agree with each other. On
    /// the open (no-auth) server that must be refused before any tool runs;
    /// before the fix this request listed and called every tool.
    #[tokio::test]
    async fn open_server_refuses_a_rebound_host_even_when_origin_matches_it() {
        let addr = start_server(None);
        let send = |host: &str, origin: Option<&str>, raw_path: &str, body: String| {
            let origin = origin
                .map(|origin| format!("Origin: {origin}\r\n"))
                .unwrap_or_default();
            let raw = if body.is_empty() {
                format!("GET {raw_path} HTTP/1.1\r\nHost: {host}\r\n{origin}\r\n")
            } else {
                format!(
                    "POST {raw_path} HTTP/1.1\r\nHost: {host}\r\n{origin}Content-Length: {}\r\n\r\n{body}",
                    body.len()
                )
            };
            async move { exchange(addr, &raw).await }
        };
        let body = post_body(1, "server/discover");

        // The rebinding shape: Host and Origin agree, both attacker-owned.
        let resp = send(
            "evil.example:7842",
            Some("http://evil.example:7842"),
            "/mcp",
            body.clone(),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");
        assert!(resp.contains("host not allowed"), "{resp}");
        // No Origin at all does not help a foreign Host either.
        let resp = send("evil.example", None, "/mcp", body.clone()).await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");
        // A name that merely starts like a loopback address is still foreign.
        let resp = send("127.0.0.1.evil.example", None, "/mcp", body.clone()).await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");
        // The pre-auth endpoints are covered too: nothing is served to a
        // rebound name.
        let resp = send("evil.example", None, "/metrics", String::new()).await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");
        let resp = send(
            "evil.example",
            None,
            crate::oauth::METADATA_PATH,
            String::new(),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");

        // Sanity: every loopback spelling is still served, so the refusals
        // above are caused by the Host and not by a dead server.
        for host in [
            "localhost",
            "LOCALHOST:7842",
            "127.0.0.1:7842",
            "[::1]:7842",
        ] {
            let resp = send(host, None, "/mcp", body.clone()).await;
            assert!(resp.starts_with("HTTP/1.1 200"), "{host}: {resp}");
        }
    }

    /// An authenticated server keeps answering to any Host: a remote
    /// deployment behind a proxy has its own name, and the bearer is what
    /// keeps a rebound page out there.
    #[tokio::test]
    async fn authenticated_server_still_answers_to_its_own_name() {
        let addr = start_server(Some("tok123".into()));
        let body = post_body(1, "server/discover");
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: mcp.example.com\r\nAuthorization: Bearer tok123\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    }

    /// Legacy clients keep the handshake *and* the session requirement. Adding
    /// the modern flow must not quietly make the server stateless for everyone.
    #[tokio::test]
    async fn request_without_the_named_version_is_refused() {
        let addr = start_server(Some("tok123".into()));
        let body = post_body(1, "tools/list");
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        assert!(resp.contains("MCP-Protocol-Version"), "{resp}");
    }

    /// `GET /mcp` was removed by the revision, and `subscriptions/listen` is not
    /// implemented, so the honest answer is 405 plus the methods that do work.
    #[tokio::test]
    async fn get_mcp_reports_the_removed_endpoint() {
        let addr = start_server(Some("tok123".into()));
        let resp = exchange(
            addr,
            "GET /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\r\n",
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 405"), "{resp}");
        assert!(resp.contains("subscriptions/listen"), "{resp}");
    }

    /// POST a JSON-RPC body as a modern client and parse the JSON-RPC reply.
    /// Mirrors the routing headers the server now requires, derived from the
    /// body itself so callers do not repeat them.
    async fn post_modern(addr: std::net::SocketAddr, body: &str) -> Value {
        let parsed_body: Value = serde_json::from_str(body).unwrap();
        let method = parsed_body["method"].as_str().unwrap_or_default();
        let routed_name = match method {
            "tools/call" | "prompts/get" => parsed_body["params"]["name"].as_str(),
            "resources/read" => parsed_body["params"]["uri"].as_str(),
            _ => None,
        };
        let name_header = match routed_name {
            Some(name) => format!("Mcp-Name: {name}\r\n"),
            None => String::new(),
        };
        let resp = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\
                 MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n{name_header}\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap()
    }

    /// The authorization spec makes RFC 9728 metadata a MUST for an MCP server,
    /// and it must be readable without a token: it is the document that tells a
    /// client where to get one.
    #[tokio::test]
    async fn protected_resource_metadata_is_served_without_a_token() {
        let addr = start_server(Some("tok123".into()));
        // Both spellings: the bare RFC 9728 path and the path-suffixed form for
        // a resource that lives at /mcp. Hosts probe either.
        for path in [
            "/.well-known/oauth-protected-resource",
            "/.well-known/oauth-protected-resource/mcp",
        ] {
            let resp = exchange(
                addr,
                &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
            )
            .await;
            assert!(resp.starts_with("HTTP/1.1 200"), "{path}: {resp}");
            let body: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(
                body["resource"], "http://localhost/mcp",
                "the document must name this server's canonical URI: {body}"
            );
            assert_eq!(body["bearer_methods_supported"][0], "header");
            if let Some(servers) = body.get("authorization_servers") {
                assert!(servers.is_array(), "{body}");
            }
            if let Some(scopes) = body.get("scopes_supported") {
                assert!(scopes.is_array(), "{body}");
            }
        }
    }

    /// A 401 with a bare `Bearer` is a dead end: the host has no token and no
    /// idea where to get one. The challenge has to carry the discovery pointer.
    #[tokio::test]
    async fn unauthorized_requests_are_told_where_to_get_a_token() {
        let addr = start_server(Some("tok123".into()));
        let body = post_body(1, "server/discover");

        let rejected = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer nope\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(rejected.starts_with("HTTP/1.1 401"), "{rejected}");
        assert!(
            rejected.contains("resource_metadata=\"http://localhost"),
            "{rejected}"
        );
        assert!(
            rejected.contains("error=\"invalid_token\""),
            "a token that was presented and rejected says so: {rejected}"
        );

        // No token at all is a different message — claiming `invalid_token` for
        // an absent token sends the client down the wrong path.
        let missing = exchange(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(missing.starts_with("HTTP/1.1 401"), "{missing}");
        assert!(missing.contains("resource_metadata="), "{missing}");
        assert!(!missing.contains("invalid_token"), "{missing}");
    }

    /// The whole MRTR write path over the real transport: ask, then retry the
    /// same call with the answers and the echoed state.
    #[tokio::test]
    async fn a_bulk_write_asks_for_approval_and_runs_once_approved() {
        let addr = start_server(Some("tok123".into()));
        let target = std::env::temp_dir().join(format!(
            "memnoth-mcp-mrtr-{}-{}",
            std::process::id(),
            memnoth_engine::now_ms()
        ));
        std::fs::create_dir_all(&target).unwrap();
        let path = target.to_string_lossy().to_string();

        let call = |id: i64, extra: Value| {
            let mut params = serde_json::json!({
                "name": "mem_ingest",
                "arguments": {"path": path},
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {"elicitation": {}}
                }
            });
            for (key, value) in extra.as_object().cloned().unwrap_or_default() {
                params[key] = value;
            }
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params})
                .to_string()
        };

        let first = post_modern(addr, &call(11, json!({}))).await;
        assert_eq!(first["result"]["resultType"], "input_required", "{first}");
        assert!(
            first["result"]["content"].is_null(),
            "an interim result must not be dressed up as a tool result: {first}"
        );
        let request = &first["result"]["inputRequests"]["confirm_bulk_write"];
        assert_eq!(request["method"], "elicitation/create", "{first}");
        assert_eq!(request["params"]["mode"], "form", "{first}");
        assert!(
            request["params"]["message"]
                .as_str()
                .unwrap()
                .contains(&path),
            "the prompt must name the target it is about to write: {first}"
        );
        let state = first["result"]["requestState"]
            .as_str()
            .unwrap()
            .to_string();

        // Independently re-issued: new id, same arguments, the answers, the
        // state echoed byte-for-byte.
        let retry = call(
            12,
            json!({
                "requestState": state,
                "inputResponses": {
                    "confirm_bulk_write": {"action": "accept", "content": {"confirm": true}}
                }
            }),
        );
        let done = post_modern(addr, &retry).await;
        assert_eq!(done["result"]["resultType"], "complete", "{done}");
        assert!(
            done["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("files_seen"),
            "an approved write actually runs: {done}"
        );
    }
}
