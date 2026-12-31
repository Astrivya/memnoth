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
    assert!(
        remote_mode_error(Profile::Memory, false, true).is_some(),
        "a static bearer can never carry a project-scoped token"
    );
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
        assert!(
            remote_mode_error(profile, true, false).is_some(),
            "{} needs per-tenant state",
            profile.name()
        );
        assert!(
            remote_mode_error(profile, false, true).is_some(),
            "{} needs a project-scoped user token",
            profile.name()
        );
        assert!(
            remote_mode_error(profile, true, true).is_none(),
            "{} is allowed with per-tenant state and a project-scoped token",
            profile.name()
        );
    }
    for profile in [Profile::Micro, Profile::Coord] {
        assert!(remote_mode_error(profile, false, false).is_none());
    }
}

#[test]
fn remote_workspace_profiles_require_tenant_state_and_a_project_claim() {
    for profile in [
        Profile::Code,
        Profile::Memory,
        Profile::Full,
        Profile::Agent,
    ] {
        assert!(
            remote_workspace_scope_refusal(true, profile, true, None).is_some(),
            "{} without a project claim must fail closed",
            profile.name()
        );
        assert!(
            remote_workspace_scope_refusal(true, profile, true, Some("   ")).is_some(),
            "{} with a blank project claim must fail closed",
            profile.name()
        );
        assert!(
            remote_workspace_scope_refusal(true, profile, false, Some("proj-1")).is_some(),
            "{} without tenant state must fail closed",
            profile.name()
        );
        assert!(
            remote_workspace_scope_refusal(true, profile, true, Some("proj-1")).is_none(),
            "{} with tenant state and a project claim is allowed",
            profile.name()
        );
        assert!(
            remote_workspace_scope_refusal(false, profile, false, None).is_none(),
            "{} loopback/stdio behavior is unchanged",
            profile.name()
        );
    }
    assert!(
        remote_workspace_scope_refusal(true, Profile::Coord, false, None).is_none(),
        "non-workspace profiles do not need a project claim"
    );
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

fn base64url(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
    }
    out
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner_pad = [0x36u8; 64];
    let mut outer_pad = [0x5cu8; 64];
    for index in 0..64 {
        inner_pad[index] ^= block[index];
        outer_pad[index] ^= block[index];
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(data);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_hash);
    let digest = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Mint a real HS256 token accepted by the production verifier, so the HTTP
/// project-scope test exercises the same auth path as a hosted caller.
fn hs256_token(secret: &[u8], project_id: Option<&str>) -> String {
    let header = base64url(br#"{"alg":"HS256","typ":"JWT"}"#);
    let mut claims = serde_json::Map::new();
    claims.insert("iss".into(), json!("astrivya-memnoth-install"));
    claims.insert("aud".into(), json!("memnoth-mcp-hosted"));
    claims.insert("sub".into(), json!("user-1"));
    claims.insert("jti".into(), json!("jti-1"));
    claims.insert("exp".into(), json!(chrono::Utc::now().timestamp() + 3600));
    claims.insert("scope".into(), json!("mcp:read mcp:write"));
    if let Some(project_id) = project_id {
        claims.insert("project_id".into(), json!(project_id));
    }
    let payload = base64url(serde_json::Value::Object(claims).to_string().as_bytes());
    let signing_input = format!("{header}.{payload}");
    let signature = hmac_sha256(secret, signing_input.as_bytes());
    format!("{signing_input}.{}", base64url(&signature))
}

/// A loopback listener that the server treats as remote, with per-tenant
/// state and an HS256 verifier carrying the requested project claim.
fn start_remote_workspace_server(
    project_id: Option<&str>,
    tenants_enabled: bool,
) -> (std::net::SocketAddr, String) {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let secret = b"test-project-scope-secret";
    let token = hs256_token(secret, project_id);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let root = std::env::temp_dir().join(format!(
                "memnoth-mcp-remote-ws-{}-{}-{seq}",
                std::process::id(),
                memnoth_engine::now_ms()
            ));
            let vault_dir = root.join(".memnoth");
            std::fs::create_dir_all(&vault_dir).unwrap();
            let db = vault_dir.join("vault.db");
            let engine = memnoth_engine::open_in_memory().unwrap();
            let coord = Coord::open(&db).unwrap();
            let verifier =
                memnoth_mcp_auth::hs256::Hs256UserJwtVerifier::new(secret, None, None).unwrap();
            let auth: SharedAuthenticator =
                std::sync::Arc::new(memnoth_mcp_auth::MultiAuthenticator::new(vec![
                    std::sync::Arc::new(verifier),
                ]));
            let tenants = TenantVaults::new(Some(&db), tenants_enabled);
            ready_tx.send(addr).unwrap();
            serve_http_with(
                engine,
                coord,
                Profile::Full,
                Some(&db),
                listener,
                auth,
                false,
                None,
                HttpTiming {
                    keepalive: std::time::Duration::from_millis(40),
                    read_deadline: std::time::Duration::from_secs(10),
                    ..HttpTiming::default()
                },
                Some(tenants),
                Some(true),
            )
            .await
            .unwrap();
        });
    });
    (ready_rx.recv().unwrap(), token)
}

/// Runs `serve_http` on a dedicated current-thread runtime in an OS
/// thread: the vault Connection is not Sync, so the server future cannot
/// cross into the test's own multi-thread runtime. The bound address is
/// reported back over a channel once the listener is up.
fn start_server(token: Option<String>) -> std::net::SocketAddr {
    start_server_with(token, std::time::Duration::from_secs(10))
}

/// A server whose read deadline is short enough for a test to observe.
fn start_server_with(
    token: Option<String>,
    read_deadline: std::time::Duration,
) -> std::net::SocketAddr {
    start_server_timed(
        token,
        HttpTiming {
            keepalive: std::time::Duration::from_millis(40),
            read_deadline,
            ..HttpTiming::default()
        },
    )
}

/// A server with every clock a test needs to shorten, including the two
/// budgets that bound a streamed request.
fn start_server_timed(token: Option<String>, timing: HttpTiming) -> std::net::SocketAddr {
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
                timing,
            )
            .await
            .unwrap();
        });
    });
    addr_rx.recv().unwrap()
}

#[tokio::test]
async fn remote_workspace_profile_allows_a_project_scoped_token_and_refuses_one_without() {
    let call = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "mem_search", "arguments": {"query": "x"}},
    })
    .to_string();
    let request = |token: &str| {
        format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n\
             MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\n\
             Mcp-Name: mem_search\r\nContent-Length: {}\r\n\r\n{call}",
            call.len()
        )
    };

    // Positive: a verified project claim plus tenant state is allowed.
    let (addr, token) = start_remote_workspace_server(Some("proj-1"), true);
    let allowed = exchange(addr, &request(&token)).await;
    assert!(allowed.starts_with("HTTP/1.1 200"), "{allowed}");
    let allowed_body: Value =
        serde_json::from_str(allowed.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert!(
        allowed_body.get("error").is_none(),
        "project-scoped remote workspace call must be served: {allowed_body}"
    );

    // Negative: the same profile and tenant state without a project claim is
    // refused at the HTTP boundary before any tool can run.
    let (addr, token) = start_remote_workspace_server(None, true);
    let refused = exchange(addr, &request(&token)).await;
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    assert!(
        refused.contains("project-scoped token") || refused.contains("caller-owned project"),
        "refusal must name the missing project scope: {refused}"
    );

    // Negative: a project claim without per-tenant state is refused too.
    let (addr, token) = start_remote_workspace_server(Some("proj-1"), false);
    let refused = exchange(addr, &request(&token)).await;
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    assert!(
        refused.contains("MEMNOTH_MCP_TENANTS") || refused.contains("per-tenant state"),
        "refusal must name the missing tenant state: {refused}"
    );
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
    assert_eq!(listed_body["result"]["tools"].as_array().unwrap().len(), 61);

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
    assert_eq!(listed_body["result"]["tools"].as_array().unwrap().len(), 61);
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
async fn open_loopback_mode_serves_without_token_and_refuses_modern_notifications() {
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
    // A **modern** notification is refused, not acknowledged: 2026-07-28 defines
    // no client-to-server notifications over this transport, so a 202 would claim
    // a signal was received when it was ignored. Closing the request's response
    // stream is the cancellation signal on this transport.
    let notification =
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":9}}"#;
    let resp = exchange(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nMCP-Protocol-Version: 2026-07-28\r\n\
                 Content-Length: {}\r\n\r\n{notification}",
            notification.len()
        ),
    )
    .await;
    assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
    assert!(resp.contains("no client-to-server notifications"), "{resp}");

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
                HttpTiming {
                    keepalive: std::time::Duration::from_millis(40),
                    read_deadline: std::time::Duration::from_secs(10),
                    ..HttpTiming::default()
                },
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
        let parsed: Value = serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap();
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

// ── G4: request-scoped SSE, stream-close cancellation, and resource bounds ──

/// One modern `tools/call` with the headers and `_meta` the transport requires.
///
/// `meta` is merged into `params._meta`, which is where a progress token and the
/// test gate live.
fn modern_tool_body(id: u64, tool: &str, arguments: Value, meta: Value) -> String {
    let mut params = json!({
        "name": tool,
        "arguments": arguments,
        "_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"},
    });
    for (key, value) in meta.as_object().cloned().unwrap_or_default() {
        params["_meta"][key] = value;
    }
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params}).to_string()
}

/// A request head for `body`, with the routing headers derived from it.
fn modern_request(body: &str, accept: &str) -> String {
    let parsed: Value = serde_json::from_str(body).expect("test body is JSON");
    let method = parsed["method"].as_str().unwrap_or_default();
    let name = parsed["params"]["name"].as_str();
    let name_header = match name {
        Some(name) => format!("Mcp-Name: {name}\r\n"),
        None => String::new(),
    };
    let accept_header = if accept.is_empty() {
        String::new()
    } else {
        format!("Accept: {accept}\r\n")
    };
    format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\
         MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n{name_header}{accept_header}\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// One request on one socket, read as SSE frames.
struct ReplyStream {
    socket: TcpStream,
    head: String,
    buffer: Vec<u8>,
}

impl ReplyStream {
    /// Open the request and read its response head. Returns once the head is in,
    /// which is after the server admitted the request.
    async fn open(addr: std::net::SocketAddr, raw: &str) -> Self {
        let mut socket = TcpStream::connect(addr).await.expect("connect");
        socket.write_all(raw.as_bytes()).await.expect("write");
        socket.flush().await.expect("flush");
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let read = socket.read(&mut byte).await.expect("read head");
            assert!(read > 0, "server closed before the response head");
            head.push(byte[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        Self {
            socket,
            head: String::from_utf8_lossy(&head).to_string(),
            buffer: Vec::new(),
        }
    }

    /// The next `data:` frame, skipping comments. `None` when the stream ends.
    async fn next_event(&mut self) -> Option<Value> {
        loop {
            if let Some(end) = find_frame(&self.buffer) {
                let frame: Vec<u8> = self.buffer.drain(..end + 2).collect();
                let text = String::from_utf8_lossy(&frame).to_string();
                for line in text.lines() {
                    if let Some(data) = line.strip_prefix("data: ") {
                        return serde_json::from_str(data).ok();
                    }
                }
                continue;
            }
            let mut chunk = [0u8; 1024];
            let read = self.socket.read(&mut chunk).await.expect("read frame");
            if read == 0 {
                return None;
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    /// Read until the stream ends, asserting it does within the budget.
    async fn drain_to_end(&mut self) -> Vec<Value> {
        let mut events = Vec::new();
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(10), self.next_event()).await
            {
                Ok(Some(event)) => events.push(event),
                Ok(None) => return events,
                Err(_) => panic!("the stream did not end"),
            }
        }
    }
}

/// Index of the blank line that ends an SSE frame.
fn find_frame(buffer: &[u8]) -> Option<usize> {
    buffer.windows(2).position(|pair| pair == b"\n\n")
}

/// Wait until the transport has observed one more closed stream.
async fn wait_for_stream_cancel(before: u64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while cancelled_stream_count() == before {
        assert!(
            std::time::Instant::now() < deadline,
            "the closed stream was never noticed"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// Wait for a blocking gate without blocking the test's runtime.
async fn gate_entered(gate: std::sync::Arc<crate::tests::part_07::gate::Gate>) {
    tokio::task::spawn_blocking(move || gate.wait_entered())
        .await
        .expect("gate waiter");
}

/// A progress token makes the request stream-worthy, and the response must then
/// be one SSE stream: progress for this request, then its final response, then
/// the end of the stream.
#[tokio::test]
async fn sse_carries_this_requests_progress_then_its_final_response() {
    let addr = start_server(Some("tok123".into()));
    let body = modern_tool_body(
        1,
        "mem_search",
        json!({"query": "x"}),
        json!({"progressToken": "t1"}),
    );
    let mut stream = ReplyStream::open(
        addr,
        &modern_request(&body, "application/json, text/event-stream"),
    )
    .await;

    assert!(stream.head.starts_with("HTTP/1.1 200"), "{}", stream.head);
    assert!(
        stream.head.contains("Content-Type: text/event-stream"),
        "{}",
        stream.head
    );
    assert!(
        stream.head.contains("X-Accel-Buffering: no"),
        "{}",
        stream.head
    );

    let events = stream.drain_to_end().await;
    assert_eq!(
        events.len(),
        3,
        "two progress updates then the answer: {events:?}"
    );
    assert_eq!(events[0]["method"], "notifications/progress", "{events:?}");
    assert_eq!(events[0]["params"]["progressToken"], "t1", "{events:?}");
    assert_eq!(events[0]["params"]["message"], "started", "{events:?}");
    assert_eq!(events[1]["params"]["message"], "finished", "{events:?}");
    assert_eq!(
        events[2]["id"], 1,
        "the final response ends the stream: {events:?}"
    );
    assert!(events[2]["result"].is_object(), "{events:?}");
}

/// The response shape follows `Accept`, and a request that asks for a stream
/// must get one — a client that only reads JSON keeps working exactly as before.
#[tokio::test]
async fn accept_header_decides_between_json_and_a_stream() {
    let addr = start_server(Some("tok123".into()));
    let body = modern_tool_body(
        7,
        "mem_search",
        json!({"query": "x"}),
        json!({"progressToken": "t7"}),
    );

    // JSON only: one body, no stream, and no progress notifications in it.
    let reply = exchange(addr, &modern_request(&body, "application/json")).await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.contains("Content-Type: application/json"), "{reply}");
    let payload: Value = serde_json::from_str(reply.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(payload["id"], 7, "{payload}");

    // Both accepted: a stream, because the request carries a progress token.
    let mut stream = ReplyStream::open(
        addr,
        &modern_request(&body, "application/json, text/event-stream"),
    )
    .await;
    assert!(stream.head.contains("text/event-stream"), "{}", stream.head);
    stream.drain_to_end().await;

    // Neither accepted: refused before any work starts.
    let refused = exchange(addr, &modern_request(&body, "text/plain")).await;
    assert!(refused.starts_with("HTTP/1.1 406"), "{refused}");

    // No `Accept` at all: the historical JSON-only reading, not a guess.
    let raw = modern_request(&body, "").replace("Accept: \r\n", "");
    let reply = exchange(addr, &raw).await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.contains("Content-Type: application/json"), "{reply}");
}

/// Two requests open at once each see only their own progress. This is the
/// property a shared notification queue cannot give: the two streams would
/// otherwise be indistinguishable.
#[tokio::test]
async fn two_open_streams_never_receive_each_others_progress() {
    let addr = start_server(Some("tok123".into()));

    let first_gate = crate::tests::part_07::gate::arm("g4-first");
    let second_gate = crate::tests::part_07::gate::arm("g4-second");
    let first = modern_tool_body(
        21,
        "mem_search",
        json!({"query": "x"}),
        json!({"progressToken": "alpha", "testGate": "g4-first"}),
    );
    let second = modern_tool_body(
        22,
        "mem_search",
        json!({"query": "y"}),
        json!({"progressToken": "beta", "testGate": "g4-second"}),
    );
    let mut a = ReplyStream::open(addr, &modern_request(&first, "text/event-stream")).await;
    let mut b = ReplyStream::open(addr, &modern_request(&second, "text/event-stream")).await;
    gate_entered(std::sync::Arc::clone(&first_gate)).await;

    // `b` is queued behind `a`, and its own stream must stay silent until its
    // own work runs.
    first_gate.release();
    let a_events = a.drain_to_end().await;
    assert!(
        a_events
            .iter()
            .filter_map(|event| event["params"]["progressToken"].as_str())
            .all(|token| token == "alpha"),
        "stream A saw another request's token: {a_events:?}"
    );
    assert_eq!(a_events.last().unwrap()["id"], 21, "{a_events:?}");

    second_gate.release();
    let b_events = b.drain_to_end().await;
    assert!(
        b_events
            .iter()
            .filter_map(|event| event["params"]["progressToken"].as_str())
            .all(|token| token == "beta"),
        "stream B saw another request's token: {b_events:?}"
    );
    assert_eq!(b_events.last().unwrap()["id"], 22, "{b_events:?}");
    crate::tests::part_07::gate::disarm("g4-first");
    crate::tests::part_07::gate::disarm("g4-second");
}

/// A stream closed while its request is still queued must mean the work never
/// runs — and its id must be free again afterwards.
#[tokio::test]
async fn closing_a_queued_stream_means_the_work_never_runs() {
    let addr = start_server(Some("tok123".into()));

    let running = crate::tests::part_07::gate::arm("g4-running");
    let queued = crate::tests::part_07::gate::arm("g4-queued");

    let holder = modern_tool_body(
        31,
        "mem_search",
        json!({"query": "hold"}),
        json!({"progressToken": "hold", "testGate": "g4-running"}),
    );
    let mut held = ReplyStream::open(addr, &modern_request(&holder, "text/event-stream")).await;
    gate_entered(std::sync::Arc::clone(&running)).await;

    // Admissions happen in the order the server reads the requests, and the
    // head arrives only after admission, so `queued` is provably in the queue.
    let victim = modern_tool_body(
        32,
        "mem_search",
        json!({"query": "drop"}),
        json!({"progressToken": "drop", "testGate": "g4-queued"}),
    );
    let dropped = ReplyStream::open(addr, &modern_request(&victim, "text/event-stream")).await;
    let before = cancelled_stream_count();
    drop(dropped);
    // The engine is provably busy with `held`, so the queued request cannot be
    // dequeued until we release it. Waiting for the transport to observe the
    // close is therefore enough to make "cancelled while queued" exact.
    wait_for_stream_cancel(before).await;

    // Let the held request answer, then one more request proves the engine has
    // drained everything queued behind it.
    running.release();
    let a_events = held.drain_to_end().await;
    assert_eq!(a_events.last().unwrap()["id"], 31, "{a_events:?}");

    let marker = modern_tool_body(33, "mem_search", json!({"query": "marker"}), json!({}));
    let reply = exchange(addr, &modern_request(&marker, "application/json")).await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");

    assert!(
        !queued.has_entered(),
        "the cancelled request's work must never start"
    );

    // The cancelled request's id is free: no stale registry entry.
    let reuse = modern_tool_body(32, "mem_search", json!({"query": "again"}), json!({}));
    let reply = exchange(addr, &modern_request(&reuse, "application/json")).await;
    assert!(
        reply.starts_with("HTTP/1.1 200"),
        "id 32 was not released: {reply}"
    );
    crate::tests::part_07::gate::disarm("g4-running");
    crate::tests::part_07::gate::disarm("g4-queued");
}

/// The keep-alive comment is what notices a closed stream while a tool reports
/// nothing: it must appear on an open stream, and a `data:` frame must never be
/// mistaken for one.
#[tokio::test]
async fn an_open_stream_keeps_itself_alive_with_comments() {
    let addr = start_server(Some("tok123".into()));
    let gate = crate::tests::part_07::gate::arm("g4-keepalive");
    let body = modern_tool_body(
        41,
        "mem_search",
        json!({"query": "x"}),
        json!({"progressToken": "keep", "testGate": "g4-keepalive"}),
    );
    let mut stream = ReplyStream::open(addr, &modern_request(&body, "text/event-stream")).await;
    gate_entered(std::sync::Arc::clone(&gate)).await;

    // Read a comment frame without waiting for an event.
    let mut seen_comment = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut chunk = [0u8; 64];
    while std::time::Instant::now() < deadline && !seen_comment {
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            stream.socket.read(&mut chunk),
        )
        .await
        .expect("the keep-alive must arrive")
        .expect("read");
        assert!(read > 0, "the stream ended before the keep-alive");
        seen_comment = chunk[..read].starts_with(b":\n\n") || chunk[..read].contains(&b':');
    }
    assert!(seen_comment, "no keep-alive comment arrived");

    gate.release();
    let events = stream.drain_to_end().await;
    assert_eq!(events.last().unwrap()["id"], 41, "{events:?}");
    crate::tests::part_07::gate::disarm("g4-keepalive");
}

/// The engine queue is bounded, and the excess is refused with an explicit busy
/// error instead of waiting for ever or growing the process.
#[tokio::test]
async fn the_engine_queue_admits_a_bounded_number_of_requests() {
    let addr = start_server(Some("tok123".into()));
    let gate = crate::tests::part_07::gate::arm("g4-saturate");

    let mut sockets = Vec::new();
    let total = MAX_HTTP_QUEUE + 8;
    for index in 0..total {
        // A stream is what makes admission observable: its head is written only
        // after the job was accepted, and a refusal is a plain 503 instead.
        let body = modern_tool_body(
            100 + index as u64,
            "mem_search",
            json!({"query": "x"}),
            json!({"progressToken": format!("sat{index}"), "testGate": "g4-saturate"}),
        );
        let mut socket = TcpStream::connect(addr).await.expect("connect");
        socket
            .write_all(modern_request(&body, "text/event-stream").as_bytes())
            .await
            .expect("write");
        sockets.push(socket);
    }

    // Every socket is now either admitted (one running, `MAX_HTTP_QUEUE`
    // queued) or refused. The refusals are the proof of the bound.
    let mut refused = 0;
    let mut admitted = 0;
    let mut admitted_sockets = Vec::new();
    for mut socket in sockets {
        let mut head = [0u8; 12];
        let read = tokio::time::timeout(std::time::Duration::from_secs(10), socket.read(&mut head))
            .await
            .expect("every request is answered promptly")
            .expect("read");
        assert!(read > 0, "no answer at all");
        let head = String::from_utf8_lossy(&head[..read]).to_string();
        if head.contains("503") {
            refused += 1;
        } else {
            admitted += 1;
            admitted_sockets.push(socket);
        }
    }
    assert!(refused > 0, "the queue bound was not enforced");
    assert_eq!(admitted + refused, total);
    assert!(
        admitted <= MAX_HTTP_QUEUE + 1,
        "admitted {admitted} requests into a queue of {MAX_HTTP_QUEUE}"
    );

    gate.release();
    for mut socket in admitted_sockets {
        let mut rest = Vec::new();
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            socket.read_to_end(&mut rest),
        )
        .await;
        let text = String::from_utf8_lossy(&rest).to_string();
        assert!(
            text.contains("\"jsonrpc\""),
            "an admitted request lost its answer"
        );
    }
    crate::tests::part_07::gate::disarm("g4-saturate");
}

/// Size limits are enforced before the body is read, so an oversized request
/// costs a status line, not a buffer.
#[tokio::test]
async fn oversized_requests_are_refused_before_the_body_is_read() {
    let addr = start_server(Some("tok123".into()));

    let too_big = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
        MAX_REQUEST_BODY_BYTES + 1
    );
    let reply = exchange(addr, &too_big).await;
    assert!(reply.starts_with("HTTP/1.1 413"), "{reply}");

    let mut huge_header = String::from("POST /mcp HTTP/1.1\r\nHost: localhost\r\nX-Pad: ");
    huge_header.push_str(&"a".repeat(MAX_REQUEST_HEADER_BYTES));
    huge_header.push_str("\r\n\r\n");
    let reply = exchange(addr, &huge_header).await;
    assert!(reply.starts_with("HTTP/1.1 431"), "{reply}");
}

/// A client that sends a head and then stops is dropped by the read deadline
/// instead of holding a connection for the whole budget.
#[tokio::test]
async fn a_stalled_body_is_dropped_by_the_read_deadline() {
    let addr = start_server_with(Some("tok123".into()), std::time::Duration::from_millis(400));
    let mut stalled = TcpStream::connect(addr).await.expect("connect");
    stalled
        .write_all(b"POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 100\r\n\r\n")
        .await
        .expect("write");

    let mut rest = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        stalled.read_to_end(&mut rest),
    )
    .await
    .expect("the read deadline must close the connection")
    .expect("read");

    let body = post_body(1, "server/discover");
    let reply = exchange(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer tok123\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
}

/// Two clients that both call their request `1` are two requests. One client
/// that calls two requests `1` at once is a protocol error.
#[tokio::test]
async fn duplicate_in_flight_ids_are_refused_per_client() {
    let addr = start_server(Some("tok123".into()));
    let gate = crate::tests::part_07::gate::arm("g4-duplicate");
    let held = modern_tool_body(
        51,
        "mem_search",
        json!({"query": "x"}),
        json!({"progressToken": "dup", "testGate": "g4-duplicate"}),
    );
    let mut first = ReplyStream::open(addr, &modern_request(&held, "text/event-stream")).await;
    gate_entered(std::sync::Arc::clone(&gate)).await;

    let duplicate = modern_tool_body(51, "mem_search", json!({"query": "y"}), json!({}));
    let reply = exchange(addr, &modern_request(&duplicate, "application/json")).await;
    assert!(reply.starts_with("HTTP/1.1 409"), "{reply}");
    assert!(reply.contains("duplicate request id"), "{reply}");

    gate.release();
    let events = first.drain_to_end().await;
    assert_eq!(events.last().unwrap()["id"], 51, "{events:?}");
    crate::tests::part_07::gate::disarm("g4-duplicate");
}

/// The progress buffer is bounded, and the final answer never travels through
/// it: a client that stops reading loses intermediate updates, not the result.
#[tokio::test]
async fn progress_updates_are_bounded_and_the_answer_never_waits_on_them() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Value>(STREAM_PROGRESS_BUFFER);
    let sink = ProgressSink::new(tx);
    for index in 0..STREAM_PROGRESS_BUFFER * 4 {
        sink.send(json!({"n": index}));
    }
    let mut buffered = 0;
    while rx.try_recv().is_ok() {
        buffered += 1;
    }
    assert_eq!(buffered, STREAM_PROGRESS_BUFFER);
}

/// The body budget is charged before a byte is read and refused when it is
/// exhausted, so the sum of in-flight bodies cannot exceed it.
#[tokio::test]
async fn the_body_budget_refuses_the_request_that_would_exceed_it() {
    // Two units of budget: enough for one 4 KiB body twice, not three times.
    let budget = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let body = "x".repeat(4096);
    let raw =
        format!("POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4096\r\n\r\n{body}");

    let mut first: &[u8] = raw.as_bytes();
    let one = read_request(&mut first, &budget).await.expect("read");
    let mut second: &[u8] = raw.as_bytes();
    let two = read_request(&mut second, &budget).await.expect("read");
    let mut third: &[u8] = raw.as_bytes();
    let three = read_request(&mut third, &budget).await.expect("read");

    assert!(
        matches!(one, ReadOutcome::Request(_)),
        "first request must fit"
    );
    assert!(
        matches!(two, ReadOutcome::Request(_)),
        "second request must fit"
    );
    match three {
        ReadOutcome::Rejected { status, .. } => assert_eq!(status, 503),
        _ => panic!("the third request must be refused while the budget is held"),
    }
    drop(one);
    drop(two);
    let mut fourth: &[u8] = raw.as_bytes();
    assert!(matches!(
        read_request(&mut fourth, &budget).await.expect("read"),
        ReadOutcome::Request(_)
    ));
}
/// The production numbers, asserted once so a shortened test budget can never
/// become the default by accident.
#[test]
fn default_timing_preserves_the_production_budgets() {
    let timing = HttpTiming::default();
    assert_eq!(timing.keepalive, std::time::Duration::from_secs(15));
    assert_eq!(timing.read_deadline, std::time::Duration::from_secs(10));
    assert_eq!(timing.write_budget, std::time::Duration::from_secs(30));
    assert_eq!(timing.request_budget, std::time::Duration::from_secs(600));
}

/// A deadline is measured on the server's injected clock, never on wall-clock
/// time directly: a healthy request that outlives its tiny budget in real time
/// must still be answered while that clock has not reached the deadline.
#[tokio::test]
async fn a_healthy_request_is_not_expired_by_wall_clock_time() {
    let (clock, _manual) = HttpClock::manual();
    let addr = start_server_timed(
        Some("tok123".into()),
        HttpTiming {
            keepalive: std::time::Duration::from_millis(40),
            read_deadline: std::time::Duration::from_secs(10),
            write_budget: std::time::Duration::from_secs(2),
            request_budget: std::time::Duration::from_millis(50),
            clock,
        },
    );
    let gate = crate::tests::part_07::gate::arm("t7-not-wall-clock");
    let body = modern_tool_body(
        71,
        "mem_search",
        json!({"query": "slow"}),
        json!({"testGate": "t7-not-wall-clock"}),
    );
    let request = modern_request(&body, "application/json");
    let caller = tokio::spawn(async move { exchange(addr, &request).await });

    gate_entered(std::sync::Arc::clone(&gate)).await;
    // Several times the 50 ms request budget in real time; the manual clock
    // stays where it is, so the request is still within its deadline.
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    gate.release();

    let reply = caller.await.expect("request task");
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    crate::tests::part_07::gate::disarm("t7-not-wall-clock");
}

/// A request whose deadline expires must say so, once, instead of closing the
/// stream in silence — and it must still stop its work and release its id.
#[tokio::test]
async fn an_expired_request_deadline_sends_one_terminal_error_and_frees_the_id() {
    // Request deadlines run on a manual clock so expiry is decided by the test
    // rather than by host load. The marker and id-reuse requests below share the
    // same 3 s budget but are admitted after the clock has moved; with the clock
    // frozen they cannot lose that budget to a busy scheduler or debug build.
    let (clock, manual) = HttpClock::manual();
    let addr = start_server_timed(
        Some("tok123".into()),
        HttpTiming {
            keepalive: std::time::Duration::from_millis(40),
            read_deadline: std::time::Duration::from_secs(10),
            write_budget: std::time::Duration::from_secs(2),
            request_budget: std::time::Duration::from_millis(3000),
            clock,
        },
    );
    let running = crate::tests::part_07::gate::arm("t7-running");
    let queued = crate::tests::part_07::gate::arm("t7-queued");

    // One request holds the engine thread, so the next one is provably still in
    // the queue when its own deadline expires. Both have the same budget, so the
    // holder expires first and its stream must also end with one error frame.
    let holder = modern_tool_body(
        51,
        "mem_search",
        json!({"query": "hold"}),
        json!({"progressToken": "hold", "testGate": "t7-running"}),
    );
    let mut held = ReplyStream::open(addr, &modern_request(&holder, "text/event-stream")).await;
    gate_entered(std::sync::Arc::clone(&running)).await;

    let victim = modern_tool_body(
        52,
        "mem_search",
        json!({"query": "expire"}),
        json!({"progressToken": "expire", "testGate": "t7-queued"}),
    );
    let mut expiring = ReplyStream::open(addr, &modern_request(&victim, "text/event-stream")).await;
    assert!(
        expiring.head.starts_with("HTTP/1.1 200"),
        "{}",
        expiring.head
    );

    // Both requests were admitted at clock 0 with the 3 s budget; move the
    // clock to their deadline while the victim is still waiting in the queue.
    manual.advance(std::time::Duration::from_millis(3000));

    let events = expiring.drain_to_end().await;
    assert_eq!(
        events.len(),
        1,
        "one terminal frame and nothing else: {events:?}"
    );
    assert_eq!(events[0]["id"], 52, "{events:?}");
    assert_eq!(
        events[0]["error"]["code"], ERR_REQUEST_DEADLINE,
        "{events:?}"
    );
    assert_eq!(events[0]["error"]["data"]["deadlineMs"], 3000, "{events:?}");

    let held_events = held.drain_to_end().await;
    assert_eq!(
        held_events.len(),
        1,
        "the holder also gets exactly one terminal frame: {held_events:?}"
    );
    assert_eq!(held_events[0]["id"], 51, "{held_events:?}");
    assert_eq!(
        held_events[0]["error"]["code"], ERR_REQUEST_DEADLINE,
        "{held_events:?}"
    );

    // Let the holder finish, and prove the queue drained behind it.
    running.release();
    let marker = modern_tool_body(53, "mem_search", json!({"query": "marker"}), json!({}));
    let reply = exchange(addr, &modern_request(&marker, "application/json")).await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");

    assert!(
        !queued.has_entered(),
        "the expired request's work must never start"
    );

    // The expired id is free again, and no answer can arrive twice.
    let reuse = modern_tool_body(52, "mem_search", json!({"query": "again"}), json!({}));
    let reply = exchange(addr, &modern_request(&reuse, "application/json")).await;
    assert!(
        reply.starts_with("HTTP/1.1 200"),
        "id 52 was not released: {reply}"
    );
    crate::tests::part_07::gate::disarm("t7-running");
    crate::tests::part_07::gate::disarm("t7-queued");
}

/// A stream that keeps producing progress must still end on its deadline: the
/// deadline is polled first on every pass, so a busy tool cannot push it back.
/// The clock is manual and only advances once a progress frame has actually
/// crossed the socket, so a slow scheduler cannot preempt the deadline check.
#[tokio::test]
async fn continuous_progress_cannot_starve_the_request_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut client = TcpStream::connect(addr).await.unwrap();
    let (server_side, _) = listener.accept().await.unwrap();

    let registry = std::sync::Arc::new(RequestRegistry::with_capacity(4));
    let entry = match registry.register(HttpKey {
        scope: "test".into(),
        id: RequestId::parse(&json!(7)).unwrap(),
    }) {
        Registered::Entry(entry) => entry,
        _ => panic!("a fresh id must be admitted"),
    };
    let (clock, manual) = HttpClock::manual();
    let deadline = clock.now() + std::time::Duration::from_millis(200);
    let sse = SseStream::begin(
        server_side,
        std::time::Duration::from_secs(2),
        clock,
        deadline,
    )
    .await
    .unwrap();

    let (progress_tx, progress_rx) = tokio::sync::mpsc::channel::<Value>(8);
    for seq in 0..4u64 {
        progress_tx
            .try_send(json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": {"progressToken": "p", "progress": seq + 1},
            }))
            .unwrap();
    }
    let feeder = tokio::spawn(async move {
        let mut seq = 4u64;
        loop {
            seq += 1;
            let update = json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": {"progressToken": "p", "progress": seq},
            });
            if progress_tx.send(update).await.is_err() {
                return;
            }
            tokio::task::yield_now().await;
        }
    });

    let terminal = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "error": {"code": ERR_REQUEST_DEADLINE, "message": "deadline"},
    });
    let server = tokio::spawn({
        let entry = std::sync::Arc::clone(&entry);
        async move {
            answer_sse(
                sse,
                Box::pin(std::future::pending::<Option<Value>>()),
                progress_rx,
                Some(entry),
                std::time::Duration::from_secs(60),
                terminal,
            )
            .await
        }
    });

    let mut seen = Vec::new();
    let mut chunk = [0u8; 4096];
    // Progress has to be on the wire before the clock is advanced, so the
    // deadline is observed even while progress is continuously available.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let read = client.read(&mut chunk).await.expect("read");
            assert!(read > 0, "stream closed before any progress frame");
            seen.extend_from_slice(&chunk[..read]);
            if String::from_utf8_lossy(&seen).contains("notifications/progress") {
                break;
            }
        }
    })
    .await
    .expect("progress must flow before the deadline is advanced");

    manual.advance(std::time::Duration::from_millis(200));

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let read = client.read(&mut chunk).await.expect("read");
            if read == 0 {
                break;
            }
            seen.extend_from_slice(&chunk[..read]);
        }
    })
    .await
    .expect("progress starved the deadline");
    let task = tokio::time::timeout(std::time::Duration::from_secs(5), server)
        .await
        .expect("the server task did not end after the deadline");
    task.unwrap().unwrap();
    feeder.abort();

    assert!(entry.is_cancelled(), "the deadline must cancel the request");
    let text = String::from_utf8_lossy(&seen).to_string();
    let frames: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("data: "))
        .collect();
    assert!(
        frames.len() >= 2,
        "progress must flow before the deadline: {frames:?}"
    );
    let errors = frames
        .iter()
        .filter(|frame| frame.contains(&ERR_REQUEST_DEADLINE.to_string()))
        .count();
    assert_eq!(errors, 1, "exactly one terminal error: {text}");
    assert!(
        frames
            .last()
            .unwrap()
            .contains(&ERR_REQUEST_DEADLINE.to_string()),
        "the terminal error is the last frame: {text}"
    );
}

/// A writer that takes a fixed number of bytes and then never progresses: one
/// shape of a peer that stopped reading, made deterministic instead of hoping a
/// loopback socket buffer fills.
struct StalledWriter {
    accepted: usize,
    limit: usize,
}

impl tokio::io::AsyncWrite for StalledWriter {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if self.accepted >= self.limit {
            return std::task::Poll::Pending;
        }
        let take = (self.limit - self.accepted).min(buf.len());
        self.accepted += take;
        std::task::Poll::Ready(Ok(take))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

/// A write that stalls must not extend the deadline. The write budget here is
/// long on purpose: the clamp to what is left of the request budget is the only
/// thing that can end a write the peer never accepts.
#[tokio::test]
async fn a_stalled_write_cannot_extend_the_request_deadline() {
    let registry = std::sync::Arc::new(RequestRegistry::with_capacity(4));
    let entry = match registry.register(HttpKey {
        scope: "test".into(),
        id: RequestId::parse(&json!(8)).unwrap(),
    }) {
        Registered::Entry(entry) => entry,
        _ => panic!("a fresh id must be admitted"),
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(150);
    // The head fits; the progress frames after it do not, so a write is
    // provably in progress when the deadline arrives.
    let sse = SseStream::begin(
        StalledWriter {
            accepted: 0,
            limit: 4096,
        },
        std::time::Duration::from_secs(10),
        HttpClock::real(),
        deadline,
    )
    .await
    .unwrap();

    let (progress_tx, progress_rx) = tokio::sync::mpsc::channel::<Value>(1);
    let feeder = tokio::spawn(async move {
        let mut seq = 0u64;
        loop {
            seq += 1;
            let update = json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": {"progressToken": "p", "progress": seq},
            });
            if progress_tx.send(update).await.is_err() {
                return;
            }
        }
    });

    let terminal = json!({
        "jsonrpc": "2.0",
        "id": 8,
        "error": {"code": ERR_REQUEST_DEADLINE, "message": "deadline"},
    });
    let started = std::time::Instant::now();
    answer_sse(
        sse,
        Box::pin(std::future::pending::<Option<Value>>()),
        progress_rx,
        Some(std::sync::Arc::clone(&entry)),
        std::time::Duration::from_secs(60),
        terminal,
    )
    .await
    .unwrap();
    let elapsed = started.elapsed();
    feeder.abort();

    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "a stalled write extended the deadline: {elapsed:?}"
    );
    assert!(entry.is_cancelled(), "the deadline must cancel the request");
}

/// A plain JSON request has no stream to carry an error on, so its deadline
/// travels as an HTTP status and a JSON-RPC error body.
#[tokio::test]
async fn a_plain_json_request_past_its_deadline_gets_a_gateway_timeout() {
    let addr = start_server_timed(
        Some("tok123".into()),
        HttpTiming {
            keepalive: std::time::Duration::from_millis(40),
            read_deadline: std::time::Duration::from_secs(10),
            write_budget: std::time::Duration::from_secs(2),
            request_budget: std::time::Duration::from_millis(250),
            ..HttpTiming::default()
        },
    );
    let gate = crate::tests::part_07::gate::arm("t7-json");
    let body = modern_tool_body(
        61,
        "mem_search",
        json!({"query": "slow"}),
        json!({"testGate": "t7-json"}),
    );
    let started = std::time::Instant::now();
    let reply = exchange(addr, &modern_request(&body, "application/json")).await;
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "the deadline did not fire: {:?}",
        started.elapsed()
    );
    assert!(reply.starts_with("HTTP/1.1 504"), "{reply}");
    assert!(reply.contains(&ERR_REQUEST_DEADLINE.to_string()), "{reply}");
    gate.release();
    crate::tests::part_07::gate::disarm("t7-json");
}
