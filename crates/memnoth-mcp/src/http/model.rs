const DEFAULT_BIND: &str = "127.0.0.1:7842";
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
/// The one vault handle every non-tenant request dispatches through.
///
/// `MemoryEngine` and `Coord` each own a `rusqlite::Connection`; a connection is
/// `Send` but not `Sync`, so the pair cannot be shared by reference between
/// connection tasks. The mutex is what lets one task own it for dispatch.
type SharedStore = Arc<tokio::sync::Mutex<(MemoryEngine, Coord)>>;
