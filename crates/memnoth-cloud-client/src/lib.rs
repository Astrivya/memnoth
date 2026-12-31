use reqwest::blocking::Client;
use reqwest::header::{AUTHORIZATION, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

pub mod error;
pub use error::{CloudError, CloudResult, RetryExhausted};
pub mod types;
pub use types::{
    ApiErrorResponse, ApiKeyInfo, ApprovedAccountKey, BatchIngestRequest, BatchIngestResponse,
    BillingEntitlements, ConnectionReceiptUpload, CreateKeyRequest, CreateKeyResponse, CreditGrant,
    CreditLedgerEntry, CreditsResponse, DeviceApproveResponse, DeviceAuthResponse, HeartbeatAck,
    HeartbeatRequest, IngestCounts, IngestEvent, InstanceCounts, Invite, InviteCreated,
    InvitesResponse, KeysResponse, McpTokenResponse, Me, Member, MemberAdded, MembersResponse,
    ModelInfo, ModelUsage, OkResponse, OrgEnvelope, OrgInfo, OrgSwitch, OrganizationInfo,
    OrganizationsResponse, PlaneStatus, ProjectEnvelope, ProjectGraphSyncRevision,
    ProjectGraphSyncStatus, ProjectInfo, ProjectSettings, ProjectUsage, ProjectsResponse,
    RevokeKeyResponse, SessionReport, SyncManifestAck, SyncManifestList, SyncManifestSummary,
    SyncObjectAck, Team, TeamDetail, TeamEnvelope, TeamMember, TeamProject, TeamsResponse,
    UpdateItem, UpdatesResponse, VaultBeliefCreateRequest, VaultBeliefDetail, VaultBeliefEnvelope,
    VaultBeliefList, VaultBeliefRetractRequest, VaultBeliefUpdateRequest, VaultImportRequest,
    VaultImportResult,
};

/// Encrypted-sync namespace selected for manifest/object routes.
///
/// `/api/v1/sync/manifests*` and `/api/v1/sync/objects/*` take optional
/// `project=<uuid>` or `team=<uuid>` query parameters, mutually exclusive.
/// [`SyncScope::Org`] omits both and keeps the legacy org-wide snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SyncScope {
    /// Legacy org-wide encrypted snapshot (no query parameter).
    #[default]
    Org,
    /// One project's encrypted snapshot namespace (`?project=<id>`).
    Project(String),
    /// One team's encrypted snapshot namespace (`?team=<id>`).
    Team(String),
}

impl SyncScope {
    /// Build a scope from optional CLI project/team ids, rejecting the pair.
    pub fn from_parts(project_id: Option<&str>, team_id: Option<&str>) -> CloudResult<Self> {
        let project = project_id.map(str::trim).filter(|value| !value.is_empty());
        let team = team_id.map(str::trim).filter(|value| !value.is_empty());
        match (project, team) {
            (Some(_), Some(_)) => Err(CloudError::ConfigError(
                "project and team sync scopes are mutually exclusive".into(),
            )),
            (Some(project), None) => Ok(Self::Project(project.to_string())),
            (None, Some(team)) => Ok(Self::Team(team.to_string())),
            (None, None) => Ok(Self::Org),
        }
    }

    /// Query parameter pairs this scope adds to a sync route.
    fn query_pairs(&self) -> CloudResult<Vec<(&'static str, String)>> {
        match self {
            Self::Org => Ok(Vec::new()),
            Self::Project(project) => {
                let project = project.trim();
                if project.is_empty() {
                    return Err(CloudError::ConfigError(
                        "sync project scope id is empty".into(),
                    ));
                }
                Ok(vec![("project", project.to_string())])
            }
            Self::Team(team) => {
                let team = team.trim();
                if team.is_empty() {
                    return Err(CloudError::ConfigError(
                        "sync team scope id is empty".into(),
                    ));
                }
                Ok(vec![("team", team.to_string())])
            }
        }
    }

    /// Whether this is the legacy org-wide scope.
    pub fn is_org(&self) -> bool {
        matches!(self, Self::Org)
    }

    /// Machine label for report fields.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Org => "org",
            Self::Project(_) => "project",
            Self::Team(_) => "team",
        }
    }

    /// Scope identifier, when scoped.
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Org => None,
            Self::Project(id) | Self::Team(id) => Some(id),
        }
    }

    /// Human label, safe to print in status/help output.
    pub fn label(&self) -> String {
        match self {
            Self::Org => "org-wide".to_string(),
            Self::Project(id) => format!("project {id}"),
            Self::Team(id) => format!("team {id}"),
        }
    }
}

/// Parameters for `GET /api/v1/vault/beliefs`.
///
/// `project` and `team` are separate scopes; callers should pass at most one.
/// The server validates membership and project access.
#[derive(Debug, Clone, Default)]
pub struct VaultBeliefListParams {
    pub project: Option<String>,
    pub team: Option<String>,
    pub query: Option<String>,
    pub status: Option<String>,
    pub limit: i64,
    pub offset: i64,
}

/// Response from GET /api/v1/models
/// Optional structured sections for a feedback report. Every field is omitted
/// from the wire when it is `None`; an empty section is not evidence.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FeedbackDetails {
    pub steps: Option<String>,
    pub expected: Option<String>,
    pub actual: Option<String>,
    /// `cli` | `tui` | `web` | `api`.
    pub surface: String,
    pub version: Option<String>,
    pub os: Option<String>,
    pub session_id: Option<String>,
    pub repo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub object: String,
    pub name: String,
    pub description: String,
}

/// Parameters for the usage API.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct UsageParams {
    /// Time range: "7d", "30d", "90d", "365d"
    pub range: Option<String>,
    /// Group by: "day", "model", "project"
    pub by: Option<String>,
    /// Since date in YYYY-MM-DD format
    pub since: Option<String>,
}

/// Response from GET /api/v1/usage
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageResponse {
    pub range: String,
    pub demo: bool,
    pub totals: UsageTotals,
    pub series: Vec<UsagePoint>,
    pub leaderboard: Vec<LeaderboardRow>,
    pub models: Vec<ModelRow>,
}

/// Aggregate usage totals.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageTotals {
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub tasks: i64,
    pub cost_usd: f64,
}

/// One day of usage series.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsagePoint {
    pub day: String,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cost_usd: f64,
    pub tasks: i64,
}

/// One row of per-user spend leaderboard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaderboardRow {
    pub email: String,
    pub name: String,
    pub spend_usd: f64,
    pub tokens: i64,
    pub tasks: i64,
}

/// One row of per-model breakdown.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRow {
    pub provider: String,
    pub model: String,
    pub tokens: i64,
    pub cost_usd: f64,
}

/// Local turn receipt from memnoth-session for reconciliation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalReceipt {
    pub at_ms: i64,
    pub total_tokens: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_micros: Option<u64>,
    pub model: String,
}

/// Local totals computed from receipts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalTotals {
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub tasks: usize,
    pub cost_usd: f64,
}

/// Delta between cloud and local.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageDelta {
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub tasks: i64,
    pub cost_usd: f64,
}

/// Reconciliation result between cloud and local receipts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reconciliation {
    pub cloud_totals: UsageTotals,
    pub local_totals: LocalTotals,
    pub delta: UsageDelta,
    pub matched: usize,
    pub unmatched_cloud: usize,
    pub unmatched_local: usize,
}

/// Request for accepting an invite.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcceptInviteRequest {
    /// The invite code in XXXX-XXXX format (hyphen optional).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The invite token from a join link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// Response from accepting an invite.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcceptInviteResponse {
    /// The organization ID that was joined.
    pub org_id: Uuid,
    /// The role assigned in the organization.
    pub role: String,
}

/// One person on a project's Sharing page (`GET /projects/{id}/access`).
///
/// `level` is the direct grant, if any; `effective` is what the union rule
/// (org role, direct grant, team grants, visibility default) produces — the
/// level the server will enforce. Both are spelled exactly as the control
/// plane reports them (`viewer` | `developer` | `admin`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessPerson {
    pub user_id: String,
    pub email: String,
    #[serde(default)]
    pub name: String,
    /// `owner` | `admin` | `billing` | `member` | `guest`.
    #[serde(default)]
    pub org_role: String,
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub effective: Option<String>,
}

/// One team on a project's Sharing page.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessTeam {
    pub team_id: String,
    pub name: String,
    #[serde(default)]
    pub member_count: i64,
    #[serde(default)]
    pub level: Option<String>,
    /// `none` when the team has no grant on this project.
    #[serde(default)]
    pub effective: String,
}

/// `GET /api/v1/projects/{id}/access`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectAccess {
    pub project_id: String,
    #[serde(default)]
    pub visibility: String,
    #[serde(default)]
    pub people: Vec<AccessPerson>,
    #[serde(default)]
    pub teams: Vec<AccessTeam>,
}

/// One row of `GET /api/v1/org/audit` — the tenant's own audit trail.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: String,
    #[serde(default)]
    pub actor_email: Option<String>,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub entity: String,
    #[serde(default)]
    pub entity_id: String,
    #[serde(default)]
    pub meta: serde_json::Value,
    /// RFC 3339, kept as text like the rest of this client's timestamps.
    pub at: String,
}

/// `GET /api/v1/org/audit`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrgAuditLog {
    #[serde(default)]
    pub entries: Vec<AuditEntry>,
}

/// One service account (`GET /api/v1/service-accounts`).
///
/// A machine identity in the org: it cannot sign in, only its keys
/// authenticate. `active` is false once revoked; the row stays listed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceAccountInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub live_keys: i64,
    #[serde(default)]
    pub last_used_at: Option<String>,
}

/// `GET /api/v1/service-accounts`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceAccountsResponse {
    #[serde(default)]
    pub service_accounts: Vec<ServiceAccountInfo>,
    #[serde(default)]
    pub demo: bool,
}

/// `POST /api/v1/service-accounts` — the account, before any token exists.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceAccountCreated {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub note: String,
}

/// `POST /api/v1/service-accounts/{id}/tokens` — the token, shown once.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceAccountToken {
    pub token: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub note: String,
}

// Telemetry is a **local** preference: the control plane has no endpoint for it,
// and the call this client used to make (`POST /telemetry/preferences`) answered
// 404 on every deployment. The setting lives in `config.toml`; see `mn telemetry`
// and `mn privacy`.

/// Device authorization request (POST /auth/device).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceAuthRequest {
    /// Client name for display purposes.
    pub client_name: String,
}

/// Response from GET /api/v1/models — the OpenAI-compatible envelope the cloud
/// serves, so a client can list models with the same parser it uses elsewhere.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelList {
    /// Models this account can select.
    pub data: Vec<ModelEntry>,
}

const DEFAULT_BASE_URL: &str = "https://memnoth.astrivya.ai/api/v1";

/// The variable that points this client at a different control plane.
///
/// It must be named somewhere a caller can find it, and the client must honour
/// it everywhere: `team.rs` and `teams.rs` have always read this variable, so a
/// staging plane accepted `mn team` requests while every other cloud command in
/// the same shell went to production. It is also the only way to point the CLI
/// at a plane on this machine, which is what makes an end-to-end check of these
/// endpoints possible at all.
const BASE_URL_ENV: &str = "MEMNOTH_CLOUD_URL";

/// Typed HTTP client for the memnoth cloud API.
#[derive(Debug, Clone)]
pub struct CloudClient {
    client: Client,
    base_url: Url,
    auth_token: Option<String>,
}

impl CloudClient {
    /// Create a new cloud client with the default base URL.
    ///
    /// Deliberately ignores `MEMNOTH_CLOUD_URL`: a constructor whose host
    /// depends on the environment makes every test that asserts a URL read the
    /// developer's shell. [`CloudClient::from_env`] is the command-facing one.
    pub fn new() -> CloudResult<Self> {
        Self::with_base_url(DEFAULT_BASE_URL)
    }

    /// Create the client a command should use: `MEMNOTH_CLOUD_URL` when it is
    /// set, the hosted plane otherwise.
    ///
    /// This is what points the CLI at a staging — or a local — plane. It has to
    /// be honoured by every command, because `team.rs` and `teams.rs` have
    /// always read the variable: honouring it in two modules and ignoring it
    /// everywhere else meant `mn team` reached the plane an operator named while
    /// `mn sync` and `mn usage` in the same shell reached production.
    pub fn from_env() -> CloudResult<Self> {
        match std::env::var(BASE_URL_ENV)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
        {
            Some(base) => Self::with_base_url(&base),
            None => Self::new(),
        }
    }

    /// Create a new cloud client with a custom base URL.
    ///
    /// Accepts either an API base (`…/api/v1`) or a deployment root (`https://plane.example`),
    /// because both are what an operator reasonably pastes into [`BASE_URL_ENV`]
    /// and this client appends bare paths (`get("projects")`). A root was joined
    /// as `…/projects`, which the router does not serve: every cloud verb except
    /// the few that pass an absolute path (`/api/v1/me` in `auth.rs`) answered
    /// 404, so `mn projects list` said "not found" against a plane that was
    /// working fine.
    pub fn with_base_url(base_url: &str) -> CloudResult<Self> {
        let mut base_url =
            Url::parse(base_url).map_err(|e| CloudError::InvalidUrl(e.to_string()))?;

        // Base-URL validation (security hardening, kept minimal here — the
        // shared helper is `memnoth::net_guard::validate_cloud_base`):
        // embedded credentials are refused, and the scheme must be https,
        // except http to a literal loopback host (the local-dev plane).
        // `MEMNOTH_CLOUD_URL` arrives from the environment, which a folder
        // `.env` must never be able to steer (see the CLI's denylist).
        if !base_url.username().is_empty() || base_url.password().is_some() {
            return Err(CloudError::InvalidUrl(
                "URLs with embedded credentials are refused; send the token in a header"
                    .to_string(),
            ));
        }
        let loopback = base_url.host_str().is_some_and(|host| {
            let host = host.to_ascii_lowercase();
            host == "localhost"
                || host.ends_with(".localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        match base_url.scheme() {
            "https" => {}
            "http" if loopback => {}
            other => {
                return Err(CloudError::InvalidUrl(format!(
                    "cloud base scheme {other:?} is refused; use https, or http to a loopback host"
                )));
            }
        }

        // The API lives under `/api/v1`. Append it when the caller gave a root
        // or a wider prefix, keep it when they already named it.
        let path = base_url.path().trim_end_matches('/').to_string();
        let path = if path.ends_with("/api/v1") {
            path
        } else {
            format!("{path}/api/v1")
        };

        // The trailing slash is what makes `join("models")` append rather than
        // replace the last segment; `join("/")` would also throw away `/api/v1`
        // and land every request on the web router.
        base_url.set_path(&format!("{path}/"));

        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        Ok(Self {
            client,
            base_url,
            auth_token: None,
        })
    }

    /// The resolved base this client appends paths to, always ending in `/`.
    ///
    /// Resolved, not echoed: [`CloudClient::with_base_url`] adds `/api/v1` when
    /// it was not given, so this is the URL a request is actually built from.
    pub fn base_url(&self) -> &Url {
        &self.base_url
    }

    /// Set the authentication token.
    pub fn set_auth_token(&mut self, token: String) {
        self.auth_token = Some(token);
    }

    /// Clear the authentication token.
    pub fn clear_auth_token(&mut self) {
        self.auth_token = None;
    }

    /// Build request headers with auth if available.
    fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("Accept", HeaderValue::from_static("application/json"));
        headers.insert("Content-Type", HeaderValue::from_static("application/json"));
        // The API refuses writes without this marker. It exists to stop a
        // browser from issuing state-changing requests on a user's behalf; a
        // CLI has no ambient cookie session to abuse, and the server asks for
        // the literal marker, so every client request carries it.
        headers.insert("x-memnoth-csrf", HeaderValue::from_static("1"));
        if let Some(token) = &self.auth_token
            && let Ok(value) = HeaderValue::from_str(&format!("Bearer {}", token))
        {
            headers.insert(AUTHORIZATION, value);
        }
        headers
    }

    /// GET /api/v1/models
    pub fn models(&self) -> CloudResult<ModelList> {
        let url = self
            .base_url
            .join("models")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        let response = self
            .client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        Self::handle_response(response)
    }
    /// POST /api/v1/auth/device - Start device authorization flow.
    pub fn device_auth(&self, request: DeviceAuthRequest) -> CloudResult<DeviceAuthResponse> {
        let url = self
            .base_url
            .join("auth/device")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;

        let response = self
            .client
            .post(url)
            .headers(self.headers())
            .json(&request)
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        Self::handle_response(response)
    }

    /// POST /api/v1/auth/token — poll for the key an approval minted.
    ///
    /// The 200 body is the account contract (`api_key`, `account_id`, `email`,
    /// `tier`, `status`), not an OAuth token envelope.
    pub fn device_token(&self, device_code: &str) -> CloudResult<ApprovedAccountKey> {
        let url = self
            .base_url
            .join("auth/token")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;

        let body = serde_json::json!({ "device_code": device_code });

        let response = self
            .client
            .post(url)
            .headers(self.headers())
            .json(&body)
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        Self::handle_response(response)
    }

    /// GET /api/v1/me — who this credential is (subject, org, roles).
    pub fn me(&self) -> CloudResult<Me> {
        let url = self
            .base_url
            .join("me")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;

        let response = self
            .client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        Self::handle_response(response)
    }

    /// GET /api/v1/org — the tenant's identity.
    ///
    /// The server wraps it as `{"org": {…}}`; callers want the org, so the
    /// envelope stops here rather than in every command.
    pub fn org(&self) -> CloudResult<OrgInfo> {
        let envelope: OrgEnvelope = Self::handle_response(self.get("org")?)?;
        Ok(envelope.org)
    }

    /// GET /api/v1/billing/entitlements — the live plan ceilings.
    pub fn entitlements(&self) -> CloudResult<BillingEntitlements> {
        Self::handle_response(self.get("billing/entitlements")?)
    }

    /// GET — one request with the standard headers, no decoding.
    fn get(&self, path: &str) -> CloudResult<reqwest::blocking::Response> {
        let url = self
            .base_url
            .join(path)
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        self.client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))
    }

    /// POST — one request with the standard headers and a JSON body.
    fn post<T: Serialize>(&self, path: &str, body: &T) -> CloudResult<reqwest::blocking::Response> {
        let url = self
            .base_url
            .join(path)
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        self.client
            .post(url)
            .headers(self.headers())
            .json(body)
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))
    }

    /// PATCH — the partial update the org and project routes take.
    fn patch<T: Serialize>(
        &self,
        path: &str,
        body: &T,
    ) -> CloudResult<reqwest::blocking::Response> {
        let url = self
            .base_url
            .join(path)
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        self.client
            .patch(url)
            .headers(self.headers())
            .json(body)
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))
    }

    /// DELETE — no body; the caller only needs to know whether it was refused.
    fn delete(&self, path: &str) -> CloudResult<reqwest::blocking::Response> {
        let url = self
            .base_url
            .join(path)
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        self.client
            .delete(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))
    }

    /// Expect success and ignore the body.
    ///
    /// The delete routes answer `204` and the two writes in `org.rs` answer
    /// `{ "ok": true }`; neither is a shape worth a type, but a refusal still has
    /// to become the same typed error every other call produces.
    fn expect_ok(response: reqwest::blocking::Response) -> CloudResult<()> {
        let status = response.status();
        let text = response
            .text()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        if status.is_success() {
            Ok(())
        } else {
            Err(Self::status_to_error(status, text))
        }
    }

    /// DELETE /api/v1/keys/current - Revoke current API key.
    pub fn revoke_current_key(&self) -> CloudResult<()> {
        let url = self
            .base_url
            .join("keys/current")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;

        let response = self
            .client
            .delete(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        let status = response.status();
        if status.is_success() {
            Ok(())
        } else {
            let text = response
                .text()
                .map_err(|e| CloudError::NetworkError(e.to_string()))?;
            Err(Self::status_to_error(status, text))
        }
    }

    fn status_to_error(status: reqwest::StatusCode, text: String) -> CloudError {
        match status.as_u16() {
            401 => CloudError::AuthError(text),
            402 => CloudError::CreditsExhausted(text),
            404 => CloudError::NotFound(text),
            429 => CloudError::RateLimited {
                retry_after_secs: 60,
                message: text,
            },
            500..=599 => CloudError::Transient {
                status: status.as_u16(),
                message: text,
            },
            _ => CloudError::ClientError {
                status: status.as_u16(),
                message: text,
            },
        }
    }

    /// GET /api/v1/usage
    pub fn usage(&self, params: UsageParams) -> CloudResult<UsageResponse> {
        let mut url = self
            .base_url
            .join("usage")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;

        if let Some(range) = params.range {
            url.query_pairs_mut().append_pair("range", &range);
        }
        if let Some(by) = params.by {
            url.query_pairs_mut().append_pair("by", &by);
        }
        if let Some(since) = params.since {
            url.query_pairs_mut().append_pair("since", &since);
        }

        let response = self
            .client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        Self::handle_response(response)
    }

    /// Handle API response, converting errors appropriately.
    fn handle_response<T: for<'de> Deserialize<'de>>(
        response: reqwest::blocking::Response,
    ) -> CloudResult<T> {
        let status = response.status();
        let headers = response.headers().clone();
        let text = response
            .text()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        if status.is_success() {
            serde_json::from_str(&text).map_err(|e| CloudError::SerializationError(e.to_string()))
        } else {
            match status.as_u16() {
                401 => Err(CloudError::AuthError(text)),
                402 => Err(CloudError::CreditsExhausted(text)),
                404 => Err(CloudError::NotFound(text)),
                429 => {
                    let retry_after = headers
                        .get("Retry-After")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse().ok());
                    Err(CloudError::RateLimited {
                        retry_after_secs: retry_after.unwrap_or(60),
                        message: text,
                    })
                }
                500..=599 => Err(CloudError::Transient {
                    status: status.as_u16(),
                    message: text,
                }),
                _ => Err(CloudError::ClientError {
                    status: status.as_u16(),
                    message: text,
                }),
            }
        }
    }
}

impl Default for CloudClient {
    fn default() -> Self {
        Self::new().expect("default cloud client")
    }
}

/// The `Content-Range` value for one resumable chunk:
/// `bytes <first>-<last>/<total>` (`/` before the total, never `-`).
fn content_range_header(offset: u64, chunk_len: u64, total: u64) -> String {
    let last = offset.saturating_add(chunk_len).saturating_sub(1);
    format!("bytes {offset}-{last}/{total}")
}

impl CloudClient {
    /// Accept an invite using a code.
    pub fn accept_invite(&self, code: &str) -> CloudResult<AcceptInviteResponse> {
        let url = self
            .base_url
            .join("invites/accept")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;

        let request_body = AcceptInviteRequest {
            code: Some(code.to_string()),
            token: None,
        };

        let response = self
            .client
            .post(url)
            .headers(self.headers())
            .json(&request_body)
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        Self::handle_response(response)
    }
    /// POST /api/v1/ingest/batch - Send one surface's queued events.
    ///
    /// The plane deduplicates on `(org, event_id)`, so a batch that is retried
    /// after a timeout is a no-op and answers with `duplicates` instead of a
    /// second copy of every event.
    pub fn ingest_batch(&self, request: &BatchIngestRequest) -> CloudResult<BatchIngestResponse> {
        Self::handle_response(self.post("ingest/batch", request)?)
    }

    /// Build one sync route URL with the scope query parameter(s) applied.
    fn scoped_sync_url(&self, path: &str, scope: &SyncScope) -> CloudResult<Url> {
        let mut url = self
            .base_url
            .join(path)
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        let scope_pairs = scope.query_pairs()?;
        if !scope_pairs.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in scope_pairs {
                pairs.append_pair(name, &value);
            }
        }
        Ok(url)
    }

    /// GET /api/v1/sync/manifests?since=… — manifest metadata, never plaintext.
    ///
    /// Legacy org-wide snapshot; use [`Self::sync_manifests_scoped`] for a
    /// project or team namespace.
    pub fn sync_manifests(&self, since: u64) -> CloudResult<SyncManifestList> {
        self.sync_manifests_scoped(since, &SyncScope::Org)
    }

    /// GET /api/v1/sync/manifests?since=…[&project=…|&team=…] — scoped metadata.
    pub fn sync_manifests_scoped(
        &self,
        since: u64,
        scope: &SyncScope,
    ) -> CloudResult<SyncManifestList> {
        let mut url = self.scoped_sync_url("sync/manifests", scope)?;
        url.query_pairs_mut()
            .append_pair("since", &since.to_string());
        let response = self
            .client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_response(response)
    }

    /// GET /api/v1/sync/manifests/{version} — the encrypted envelope.
    pub fn sync_manifest(&self, version: u64) -> CloudResult<Vec<u8>> {
        self.sync_manifest_scoped(version, &SyncScope::Org)
    }

    /// GET /api/v1/sync/manifests/{version}[?project=…|?team=…].
    pub fn sync_manifest_scoped(&self, version: u64, scope: &SyncScope) -> CloudResult<Vec<u8>> {
        let url = self.scoped_sync_url(&format!("sync/manifests/{version}"), scope)?;
        let response = self
            .client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_bytes(response)
    }

    /// PUT /api/v1/sync/manifests/{version} — store one encrypted envelope.
    ///
    /// The version is the client's generation. The server refuses a second body
    /// at the same version, which is why a retry must reuse its ciphertext.
    pub fn put_sync_manifest(
        &self,
        version: u64,
        ciphertext: &[u8],
        ciphertext_hash: &str,
    ) -> CloudResult<SyncManifestAck> {
        self.put_sync_manifest_scoped(version, ciphertext, ciphertext_hash, &SyncScope::Org)
    }

    /// PUT /api/v1/sync/manifests/{version}[?project=…|?team=…].
    pub fn put_sync_manifest_scoped(
        &self,
        version: u64,
        ciphertext: &[u8],
        ciphertext_hash: &str,
        scope: &SyncScope,
    ) -> CloudResult<SyncManifestAck> {
        let url = self.scoped_sync_url(&format!("sync/manifests/{version}"), scope)?;
        let mut headers = self.headers();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        headers.insert(
            "x-memnoth-ciphertext-hash",
            HeaderValue::from_str(ciphertext_hash)
                .map_err(|e| CloudError::ConfigError(e.to_string()))?,
        );
        let response = self
            .client
            .put(url)
            .headers(headers)
            .body(ciphertext.to_vec())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_response(response)
    }

    /// GET /api/v1/sync/objects/{hash} — one encrypted object.
    pub fn sync_object(&self, hash: &str) -> CloudResult<Vec<u8>> {
        self.sync_object_scoped(hash, &SyncScope::Org)
    }

    /// GET /api/v1/sync/objects/{hash}[?project=…|?team=…].
    pub fn sync_object_scoped(&self, hash: &str, scope: &SyncScope) -> CloudResult<Vec<u8>> {
        let url = self.scoped_sync_url(&format!("sync/objects/{hash}"), scope)?;
        let response = self
            .client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_bytes(response)
    }

    /// PUT /api/v1/sync/objects/{hash} — one complete encrypted object.
    pub fn put_sync_object(&self, hash: &str, ciphertext: &[u8]) -> CloudResult<SyncObjectAck> {
        self.put_sync_object_scoped(hash, ciphertext, &SyncScope::Org)
    }

    /// PUT /api/v1/sync/objects/{hash}[?project=…|?team=…] — one complete object.
    pub fn put_sync_object_scoped(
        &self,
        hash: &str,
        ciphertext: &[u8],
        scope: &SyncScope,
    ) -> CloudResult<SyncObjectAck> {
        let url = self.scoped_sync_url(&format!("sync/objects/{hash}"), scope)?;
        let mut headers = self.headers();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        let response = self
            .client
            .put(url)
            .headers(headers)
            .body(ciphertext.to_vec())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_response(response)
    }

    /// PUT one resumable prefix of an object.
    ///
    /// `offset` is the first byte in `chunk`; `total` is the full envelope size.
    /// The server answers `complete: false` until the last byte lands.
    pub fn put_sync_object_range(
        &self,
        hash: &str,
        chunk: &[u8],
        offset: u64,
        total: u64,
    ) -> CloudResult<SyncObjectAck> {
        self.put_sync_object_range_scoped(hash, chunk, offset, total, &SyncScope::Org)
    }

    /// PUT one resumable prefix of an object in a scoped namespace.
    pub fn put_sync_object_range_scoped(
        &self,
        hash: &str,
        chunk: &[u8],
        offset: u64,
        total: u64,
        scope: &SyncScope,
    ) -> CloudResult<SyncObjectAck> {
        let url = self.scoped_sync_url(&format!("sync/objects/{hash}"), scope)?;
        let mut headers = self.headers();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        headers.insert(
            CONTENT_RANGE,
            HeaderValue::from_str(&content_range_header(offset, chunk.len() as u64, total))
                .map_err(|e| CloudError::ConfigError(e.to_string()))?,
        );
        let response = self
            .client
            .put(url)
            .headers(headers)
            .body(chunk.to_vec())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_response(response)
    }

    /// HEAD /api/v1/sync/objects/{hash} — how many bytes the server already has.
    ///
    /// A completed object reports its size; a partial upload reports the next
    /// offset. `0` means the object is absent. This is what lets a retry resume
    /// instead of either restarting or guessing.
    pub fn sync_object_offset(&self, hash: &str) -> CloudResult<u64> {
        self.sync_object_offset_scoped(hash, &SyncScope::Org)
    }

    /// HEAD /api/v1/sync/objects/{hash}[?project=…|?team=…].
    pub fn sync_object_offset_scoped(&self, hash: &str, scope: &SyncScope) -> CloudResult<u64> {
        let url = self.scoped_sync_url(&format!("sync/objects/{hash}"), scope)?;
        let response = self
            .client
            .head(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(0);
        }
        if !response.status().is_success() {
            let status = response.status();
            let text = response
                .text()
                .map_err(|e| CloudError::NetworkError(e.to_string()))?;
            return Err(CloudError::from_response(status.as_u16(), text, None));
        }
        Ok(response
            .headers()
            .get("x-memnoth-upload-offset")
            .or_else(|| response.headers().get("x-memnoth-size-bytes"))
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok())
            .unwrap_or(0))
    }

    /// Read encrypted graph snapshot metadata for a project.
    pub fn project_graph_sync_status(
        &self,
        project_id: &str,
    ) -> CloudResult<ProjectGraphSyncStatus> {
        let response = self.get(&format!("projects/{project_id}/graph-sync"))?;
        Self::handle_response(response)
    }

    /// Reserve a durable project-scoped revision before creating an encrypted graph snapshot.
    pub fn reserve_project_graph_sync_revision(
        &self,
        project_id: &str,
    ) -> CloudResult<ProjectGraphSyncRevision> {
        let response = self.post(
            &format!("projects/{project_id}/graph-sync/revisions"),
            &serde_json::json!({}),
        )?;
        Self::handle_response(response)
    }

    /// Download a versioned encrypted graph snapshot.
    pub fn project_graph_sync_snapshot(
        &self,
        project_id: &str,
        version: i64,
    ) -> CloudResult<Vec<u8>> {
        let response = self.get(&format!("projects/{project_id}/graph-sync/{version}"))?;
        Self::handle_bytes(response)
    }

    /// Upload a complete encrypted graph snapshot using compare-and-swap.
    pub fn put_project_graph_sync_snapshot(
        &self,
        project_id: &str,
        base_version: i64,
        ciphertext: &[u8],
        ciphertext_hash: &str,
        graph_revision: i64,
    ) -> CloudResult<ProjectGraphSyncStatus> {
        if graph_revision <= 0 {
            return Err(CloudError::ConfigError(
                "graph snapshot revision must be positive".into(),
            ));
        }
        let url = self
            .base_url
            .join(&format!("projects/{project_id}/graph-sync"))
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        let mut headers = self.headers();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        headers.insert(
            "x-memnoth-ciphertext-hash",
            HeaderValue::from_str(ciphertext_hash)
                .map_err(|e| CloudError::ConfigError(e.to_string()))?,
        );
        headers.insert(
            "x-memnoth-base-version",
            HeaderValue::from_str(&base_version.to_string())
                .map_err(|e| CloudError::ConfigError(e.to_string()))?,
        );
        headers.insert(
            "x-memnoth-graph-revision",
            HeaderValue::from_str(&graph_revision.to_string())
                .map_err(|e| CloudError::ConfigError(e.to_string()))?,
        );
        let response = self
            .client
            .put(url)
            .headers(headers)
            .body(ciphertext.to_vec())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_response(response)
    }

    /// Purge the current encrypted graph snapshot (project admin required).
    pub fn purge_project_graph_sync(
        &self,
        project_id: &str,
    ) -> CloudResult<crate::types::OkResponse> {
        let url = self
            .base_url
            .join(&format!("projects/{project_id}/graph-sync"))
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        let response = self
            .client
            .delete(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_response(response)
    }

    /// Read a binary response, mapping an error body through the same table as
    /// every JSON route.
    fn handle_bytes(response: reqwest::blocking::Response) -> CloudResult<Vec<u8>> {
        let status = response.status();
        let bytes = response
            .bytes()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        if status.is_success() {
            Ok(bytes.to_vec())
        } else {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Err(CloudError::from_response(status.as_u16(), text, None))
        }
    }

    /// POST /api/v1/sessions - record (or update) one session row.
    ///
    /// The dashboard reads these rows: this is what puts a local conversation on
    /// the console's Sessions page, and closing it is what rolls its tokens into
    /// the usage charts. The plane upserts on `id`, so a session is reported
    /// opened, then updated as it runs, then closed — the same id every time.
    pub fn record_session(&self, session: &SessionReport) -> CloudResult<OkResponse> {
        Self::handle_response(self.post("sessions", session)?)
    }

    /// GET /api/v1/sessions — every row this credential can see.
    ///
    /// The console's Sessions page and this call read the same rows, which is
    /// what makes "what is still unassigned" answerable from a terminal.
    pub fn sessions(&self) -> CloudResult<types::SessionsResponse> {
        Self::handle_response(self.get("sessions")?)
    }

    /// PATCH /api/v1/sessions/{id} — file a session under a project, or unfile it.
    ///
    /// The row is the same one the console's assign button writes: attribution
    /// is one fact, not two surfaces with an opinion each.
    pub fn assign_session(&self, id: &str, project: Option<&str>) -> CloudResult<OkResponse> {
        let body = serde_json::json!({ "project_id": project });
        Self::handle_response(self.patch(&format!("sessions/{id}"), &body)?)
    }

    /// POST /api/v1/sessions/{id}/rename — move a session row to the new local
    /// id and display name after a TUI rename.
    ///
    /// A local session's id is its file name, so renaming the conversation
    /// changes both fields on the same row; history, totals and project filing
    /// stay where they were.
    pub fn rename_session(&self, id: &str, new_id: &str, name: &str) -> CloudResult<OkResponse> {
        let body = serde_json::json!({ "id": new_id, "name": name });
        Self::handle_response(self.post(&format!("sessions/{id}/rename"), &body)?)
    }

    /// GET /api/v1/vault/beliefs — the org's console-visible belief vault.
    ///
    /// Kept as the stable three-argument read; use [`Self::vault_beliefs_page`]
    /// when filtering by status or paging beyond one response, and
    /// [`Self::vault_beliefs_with_params`] for team scope.
    pub fn vault_beliefs(
        &self,
        project: Option<&str>,
        query: Option<&str>,
        limit: i64,
    ) -> CloudResult<VaultBeliefList> {
        self.vault_beliefs_page(project, query, None, limit, 0)
    }

    /// GET /api/v1/vault/beliefs — one page with optional status filtering.
    ///
    /// `status` is `open` or `retracted`; `offset` is zero-based. The server
    /// still owns validation and caps, so an unknown status comes back as a
    /// typed client error rather than being silently rewritten here.
    pub fn vault_beliefs_page(
        &self,
        project: Option<&str>,
        query: Option<&str>,
        status: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> CloudResult<VaultBeliefList> {
        self.vault_beliefs_with_params(&VaultBeliefListParams {
            project: project.map(str::to_string),
            query: query.map(str::to_string),
            status: status.map(str::to_string),
            limit,
            offset,
            ..VaultBeliefListParams::default()
        })
    }

    /// GET /api/v1/vault/beliefs — one page with an explicit project or team
    /// scope. `team` narrows the read to that team's beliefs; omit both for
    /// the org projection.
    pub fn vault_beliefs_with_params(
        &self,
        params: &VaultBeliefListParams,
    ) -> CloudResult<VaultBeliefList> {
        let mut url = self
            .base_url
            .join("vault/beliefs")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            if let Some(project) = params.project.as_deref() {
                pairs.append_pair("project", project);
            }
            if let Some(team) = params.team.as_deref() {
                pairs.append_pair("team", team);
            }
            if let Some(query) = params.query.as_deref() {
                pairs.append_pair("q", query);
            }
            if let Some(status) = params.status.as_deref() {
                pairs.append_pair("status", status);
            }
            pairs.append_pair("limit", &params.limit.to_string());
            if params.offset > 0 {
                pairs.append_pair("offset", &params.offset.to_string());
            }
        }
        let response = self
            .client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_response(response)
    }

    /// GET /api/v1/vault/beliefs/{id} — one belief and its revision history.
    pub fn vault_belief(&self, id: &str) -> CloudResult<VaultBeliefDetail> {
        Self::handle_response(self.get(&format!("vault/beliefs/{id}"))?)
    }

    /// POST /api/v1/vault/beliefs/import — validate and idempotently push beliefs.
    pub fn import_vault_beliefs(
        &self,
        request: &VaultImportRequest,
    ) -> CloudResult<VaultImportResult> {
        Self::handle_response(self.post("vault/beliefs/import", request)?)
    }

    /// POST /api/v1/vault/beliefs — create one belief from the CLI.
    ///
    /// The body is passed through as JSON so callers can include optional
    /// fields such as `team_id`; [`Self::create_vault_belief_request`] is the
    /// typed form that omits absent optional fields.
    pub fn create_vault_belief(
        &self,
        request: &serde_json::Value,
    ) -> CloudResult<VaultBeliefEnvelope> {
        Self::handle_response(self.post("vault/beliefs", request)?)
    }

    /// POST /api/v1/vault/beliefs — create one belief from a typed request,
    /// including optional `project_id` or `team_id` scope.
    pub fn create_vault_belief_request(
        &self,
        request: &VaultBeliefCreateRequest,
    ) -> CloudResult<VaultBeliefEnvelope> {
        Self::handle_response(self.post("vault/beliefs", request)?)
    }

    /// PATCH /api/v1/vault/beliefs/{id} — supersede fields at an expected revision.
    pub fn update_vault_belief(
        &self,
        id: &str,
        request: &VaultBeliefUpdateRequest,
    ) -> CloudResult<VaultBeliefEnvelope> {
        Self::handle_response(self.patch(&format!("vault/beliefs/{id}"), request)?)
    }

    /// DELETE /api/v1/vault/beliefs/{id} — soft-retract at an expected revision.
    pub fn retract_vault_belief(
        &self,
        id: &str,
        request: &VaultBeliefRetractRequest,
    ) -> CloudResult<VaultBeliefEnvelope> {
        let url = self
            .base_url
            .join(&format!("vault/beliefs/{id}"))
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        let response = self
            .client
            .delete(url)
            .headers(self.headers())
            .json(request)
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_response(response)
    }

    /// POST /api/v1/instances/heartbeat - say this machine is alive.
    ///
    /// `/api/v1/status` counts instances, and an instance only exists because it
    /// beat: without this the console can report every session as history and
    /// never say that the machine that ran it is still there.
    pub fn heartbeat(&self, beat: &HeartbeatRequest) -> CloudResult<HeartbeatAck> {
        Self::handle_response(self.post("instances/heartbeat", beat)?)
    }

    /// GET /api/v1/status - live, stale and known instances plus ingest totals.
    pub fn status(&self) -> CloudResult<PlaneStatus> {
        Self::handle_response(self.get("status")?)
    }

    /// POST /api/v1/feedback — one message against an org, for the operator queue.
    ///
    /// Returns the server's reply as it sent it: the filer reads `id`, the
    /// operator console reads the row. Through this client rather than a
    /// hand-built request because the route is a **mutating** one, and a write
    /// without the `x-memnoth-csrf` marker is refused `403` before it is read —
    /// which is what every `mn feedback send` did.
    pub fn feedback(
        &self,
        message: &str,
        category: &str,
        include_context: bool,
        intent: &str,
        visibility: &str,
    ) -> CloudResult<serde_json::Value> {
        let body = serde_json::json!({
            "message": message,
            "category": category,
            "include_context": include_context,
            "intent": intent,
            "visibility": visibility,
        });
        Self::handle_response(self.post("feedback", &body)?)
    }

    /// POST /api/v1/feedback with the structured fields the reviewer reads.
    ///
    /// `feedback` above is kept as the small, stable call; this one names the
    /// sections explicitly and omits a field the person did not fill instead of
    /// sending an empty string that looks like an answer.
    pub fn feedback_with_details(
        &self,
        message: &str,
        intent: &str,
        visibility: &str,
        details: &FeedbackDetails,
    ) -> CloudResult<serde_json::Value> {
        let mut body = serde_json::json!({
            "message": message,
            "intent": intent,
            "visibility": visibility,
            "surface": details.surface,
        });
        if let Some(value) = &details.steps {
            body["steps"] = serde_json::json!(value);
        }
        if let Some(value) = &details.expected {
            body["expected"] = serde_json::json!(value);
        }
        if let Some(value) = &details.actual {
            body["actual"] = serde_json::json!(value);
        }
        if let Some(value) = &details.version {
            body["version"] = serde_json::json!(value);
        }
        if let Some(value) = &details.os {
            body["os"] = serde_json::json!(value);
        }
        if let Some(value) = &details.session_id {
            body["session_id"] = serde_json::json!(value);
        }
        if let Some(value) = &details.repo {
            body["repo"] = serde_json::json!(value);
        }
        Self::handle_response(self.post("feedback", &body)?)
    }

    /// GET /api/v1/credits - Get credits balance, grants, and expiry.
    pub fn credits(&self) -> CloudResult<CreditsResponse> {
        let url = self
            .base_url
            .join("credits")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;

        let response = self
            .client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;

        Self::handle_response(response)
    }

    /// POST /api/v1/mcp/connection-receipts — record one local verification.
    ///
    /// Idempotent on the receipt id. The server echoes the stored receipt, so a
    /// caller can tell an upload succeeded without a second read.
    pub fn upload_connection_receipt(
        &self,
        receipt: &ConnectionReceiptUpload,
    ) -> CloudResult<ConnectionReceiptUpload> {
        Self::handle_response(self.post("mcp/connection-receipts", receipt)?)
    }

    /// POST /api/v1/mcp/snapshots — upload one non-sensitive `/mcps`
    /// context snapshot (all host rows plus local server names/state).
    pub fn upload_mcp_context_snapshot(
        &self,
        snapshot: &types::McpContextSnapshotUpload,
    ) -> CloudResult<types::McpContextSnapshotUpload> {
        Self::handle_response(self.post("mcp/snapshots", snapshot)?)
    }

    /// POST /api/v1/mcp/usage — upload daily MCP usage dimension aggregates.
    pub fn sync_mcp_usage(
        &self,
        upload: &types::McpUsageUpload,
    ) -> CloudResult<types::McpUsageUploadResult> {
        Self::handle_response(self.post("mcp/usage", upload)?)
    }

    /// GET /api/v1/mcp/actions?device=…&status=pending — desired local actions.
    pub fn mcp_actions(
        &self,
        device: Option<&str>,
        status: Option<&str>,
    ) -> CloudResult<types::McpActionsResponse> {
        let mut query = Vec::new();
        if let Some(device) = device.filter(|value| !value.trim().is_empty()) {
            query.push(format!("device={}", urlencoding(device)));
        }
        if let Some(status) = status.filter(|value| !value.trim().is_empty()) {
            query.push(format!("status={}", urlencoding(status)));
        }
        let path = if query.is_empty() {
            "mcp/actions".to_string()
        } else {
            format!("mcp/actions?{}", query.join("&"))
        };
        Self::handle_response(self.get(&path)?)
    }

    /// POST /api/v1/mcp/actions/{id}/result — report local apply outcome.
    pub fn complete_mcp_action(
        &self,
        id: &str,
        result: &types::McpActionResultRequest,
    ) -> CloudResult<types::WireMcpAction> {
        let path = format!("mcp/actions/{}/result", urlencoding(id));
        Self::handle_response(self.post(&path, result)?)
    }

    /// POST /api/v1/mcp/devices/connect-code — mint a one-time pairing code.
    pub fn create_mcp_connect_code(
        &self,
        project: Option<&str>,
    ) -> CloudResult<types::McpConnectCodeResponse> {
        let request = types::McpConnectCodeRequest {
            project: project
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        };
        Self::handle_response(self.post("mcp/devices/connect-code", &request)?)
    }

    /// GET /api/v1/mcp/devices/connect-code/{code} — poll a pairing code.
    pub fn mcp_connect_code_status(
        &self,
        code: &str,
    ) -> CloudResult<types::McpConnectCodeStatusResponse> {
        let path = format!("mcp/devices/connect-code/{}", urlencoding(code));
        Self::handle_response(self.get(&path)?)
    }

    /// POST /api/v1/mcp/devices/claim — pair this computer with a code.
    pub fn claim_mcp_device(
        &self,
        request: &types::McpDeviceClaimRequest,
    ) -> CloudResult<types::McpDevice> {
        Self::handle_response(self.post("mcp/devices/claim", request)?)
    }

    /// POST /api/v1/mcp/devices/register — pair this computer while signed in.
    pub fn register_mcp_device(
        &self,
        request: &types::McpDeviceRegisterRequest,
    ) -> CloudResult<types::McpDevice> {
        Self::handle_response(self.post("mcp/devices/register", request)?)
    }

    /// POST /api/v1/mcp/devices/heartbeat — keep one paired computer online.
    pub fn heartbeat_mcp_device(
        &self,
        request: &types::McpDeviceHeartbeatRequest,
    ) -> CloudResult<types::McpDevice> {
        Self::handle_response(self.post("mcp/devices/heartbeat", request)?)
    }

    /// DELETE /api/v1/mcp/devices/{device_key} — unpair one computer.
    pub fn delete_mcp_device(&self, device_key: &str) -> CloudResult<serde_json::Value> {
        let path = format!("mcp/devices/{}", urlencoding(device_key));
        Self::handle_response(self.delete(&path)?)
    }

    /// GET /api/v1/orgs — every org this credential can see.
    pub fn organizations(&self) -> CloudResult<OrganizationsResponse> {
        Self::handle_response(self.get("orgs")?)
    }

    /// POST /api/v1/auth/session/org - set the active organization for this
    /// credential.
    ///
    /// Personal device-flow keys can switch between the organizations their
    /// account belongs to. An org-scoped key may still be refused with 403;
    /// the CLI surfaces that refusal instead of retrying with another key.
    pub fn switch_org(&self, slug: &str) -> CloudResult<OrgSwitch> {
        Self::handle_response(self.post("auth/session/org", &serde_json::json!({ "org": slug }))?)
    }

    /// GET /api/v1/projects
    pub fn projects(&self) -> CloudResult<ProjectsResponse> {
        Self::handle_response(self.get("projects")?)
    }

    /// POST /api/v1/projects
    pub fn create_project(&self, name: &str, visibility: Option<&str>) -> CloudResult<ProjectInfo> {
        let body = serde_json::json!({ "name": name, "visibility": visibility });
        let envelope: ProjectEnvelope = Self::handle_response(self.post("projects", &body)?)?;
        Ok(envelope.project)
    }

    /// GET /api/v1/api-keys — keys without their secrets.
    pub fn api_keys(&self) -> CloudResult<KeysResponse> {
        Self::handle_response(self.get("api-keys")?)
    }

    /// GET /api/v1/keys/current — the key that made this call, without its
    /// secret. The server's `expires_at` here is the deadline it enforces.
    pub fn current_key(&self) -> CloudResult<ApiKeyInfo> {
        Self::handle_response(self.get("keys/current")?)
    }

    /// POST /api/v1/api-keys — mint a key. The response carries it once.
    pub fn create_key(&self, request: CreateKeyRequest) -> CloudResult<CreateKeyResponse> {
        Self::handle_response(self.post("api-keys", &request)?)
    }

    /// POST /api/v1/api-keys/{id}/revoke
    pub fn revoke_key(&self, id: &str) -> CloudResult<RevokeKeyResponse> {
        let response = self.post(&format!("api-keys/{id}/revoke"), &serde_json::json!({}))?;
        Self::handle_response(response)
    }

    /// POST /api/v1/mcp/token — a short-lived bearer for the hosted MCP endpoint.
    ///
    /// The legacy empty-body call stays valid. Use
    /// [`Self::mcp_token_with_context`] when the token should carry selected
    /// project and/or team claims.
    pub fn mcp_token(&self) -> CloudResult<McpTokenResponse> {
        self.mcp_token_with_context(None, None)
    }

    /// POST /api/v1/mcp/token with optional project/team context.
    ///
    /// Absent context fields are omitted from the JSON body; supplying neither
    /// posts `{}` exactly as [`Self::mcp_token`] always has.
    pub fn mcp_token_with_context(
        &self,
        project_id: Option<&str>,
        team_id: Option<&str>,
    ) -> CloudResult<McpTokenResponse> {
        let mut body = serde_json::Map::new();
        if let Some(project_id) = project_id.map(str::trim).filter(|value| !value.is_empty()) {
            body.insert("project_id".into(), serde_json::json!(project_id));
        }
        if let Some(team_id) = team_id.map(str::trim).filter(|value| !value.is_empty()) {
            body.insert("team_id".into(), serde_json::json!(team_id));
        }
        Self::handle_response(self.post("mcp/token", &serde_json::Value::Object(body))?)
    }

    /// PATCH /api/v1/projects/{id} — rename, or change who can see it.
    pub fn rename_project(&self, id: &str, name: &str) -> CloudResult<ProjectInfo> {
        let body = serde_json::json!({ "name": name });
        let envelope: ProjectEnvelope =
            Self::handle_response(self.patch(&format!("projects/{id}"), &body)?)?;
        Ok(envelope.project)
    }

    /// DELETE /api/v1/projects/{id} — the sessions it held survive, unassigned.
    pub fn delete_project(&self, id: &str) -> CloudResult<()> {
        Self::expect_ok(self.delete(&format!("projects/{id}"))?)
    }

    /// POST /api/v1/api-keys/revoke-all — every live key in the org, at once.
    ///
    /// An owner/admin action on the server; the refusal is reported verbatim.
    pub fn revoke_all_keys(&self) -> CloudResult<RevokeKeyResponse> {
        Self::handle_response(self.post("api-keys/revoke-all", &serde_json::json!({}))?)
    }

    /// GET /api/v1/members — the org's roster (an admin read).
    pub fn members(&self) -> CloudResult<MembersResponse> {
        Self::handle_response(self.get("members")?)
    }

    /// POST /api/v1/orgs/members — add an existing account to the org by email.
    ///
    /// It does not create an account: the server answers 404 for an address that
    /// has never signed in. `create_invite` is the route that can bring someone new.
    pub fn add_member(&self, email: &str, role: Option<&str>) -> CloudResult<MemberAdded> {
        let body = serde_json::json!({ "email": email, "role": role });
        Self::handle_response(self.post("orgs/members", &body)?)
    }

    /// PATCH /api/v1/orgs/members/{user_id} — set a member's org role.
    pub fn set_member_role(&self, user_id: &str, role: &str) -> CloudResult<()> {
        let body = serde_json::json!({ "role": role });
        Self::expect_ok(self.patch(&format!("orgs/members/{user_id}"), &body)?)
    }

    /// DELETE /api/v1/orgs/members/{user_id} — removal takes their grants and
    /// keys with it, so this answers 204 and nothing else.
    pub fn remove_member(&self, user_id: &str) -> CloudResult<()> {
        Self::expect_ok(self.delete(&format!("orgs/members/{user_id}"))?)
    }

    /// GET /api/v1/orgs/invites — pending invites only, never a credential.
    pub fn invites(&self) -> CloudResult<InvitesResponse> {
        Self::handle_response(self.get("orgs/invites")?)
    }

    /// POST /api/v1/orgs/invites — mint an invite and report how it was delivered.
    pub fn create_invite(&self, email: &str, role: Option<&str>) -> CloudResult<InviteCreated> {
        let body = serde_json::json!({ "email": email, "role": role });
        Self::handle_response(self.post("orgs/invites", &body)?)
    }

    /// DELETE /api/v1/orgs/invites/{id} — withdraw one pending invite.
    pub fn withdraw_invite(&self, id: &str) -> CloudResult<()> {
        Self::expect_ok(self.delete(&format!("orgs/invites/{id}"))?)
    }

    /// PATCH /api/v1/org — rename the tenant (owner or admin).
    pub fn rename_org(&self, name: &str) -> CloudResult<OrgInfo> {
        let body = serde_json::json!({ "name": name });
        let envelope: OrgEnvelope = Self::handle_response(self.patch("org", &body)?)?;
        Ok(envelope.org)
    }

    /// GET /api/v1/teams — the org's groups, with the caller's own membership
    /// and management rights on each row.
    pub fn teams(&self) -> CloudResult<TeamsResponse> {
        Self::handle_response(self.get("teams")?)
    }

    /// POST /api/v1/teams — any member may start one; they own it.
    pub fn create_team(&self, name: &str) -> CloudResult<Team> {
        let body = serde_json::json!({ "name": name });
        let envelope: TeamEnvelope = Self::handle_response(self.post("teams", &body)?)?;
        Ok(envelope.team)
    }

    /// GET /api/v1/teams/{id} — one team, its people and the projects it reaches.
    pub fn team(&self, id: &str) -> CloudResult<TeamDetail> {
        Self::handle_response(self.get(&format!("teams/{id}"))?)
    }

    /// PATCH /api/v1/teams/{id} — rename a team (creator or org admin).
    ///
    /// The server answers with the full detail, so a rename leaves the caller
    /// looking at exactly what the org now holds.
    pub fn rename_team(&self, id: &str, name: &str) -> CloudResult<TeamDetail> {
        let body = serde_json::json!({ "name": name });
        Self::handle_response(self.patch(&format!("teams/{id}"), &body)?)
    }

    /// DELETE /api/v1/teams/{id} — creator or org admin. Memberships go with
    /// it; the projects themselves are untouched.
    pub fn delete_team(&self, id: &str) -> CloudResult<OkResponse> {
        Self::handle_response(self.delete(&format!("teams/{id}"))?)
    }

    /// POST /api/v1/teams/{id}/members — add an org member by email.
    ///
    /// The server resolves the email; an address that is not in the org gets
    /// the same refusal as one with no account, so this cannot probe the roster.
    pub fn add_team_member(&self, id: &str, email: &str) -> CloudResult<TeamDetail> {
        let body = serde_json::json!({ "email": email });
        Self::handle_response(self.post(&format!("teams/{id}/members"), &body)?)
    }

    /// DELETE /api/v1/teams/{id}/members/{user_id} — leave, or be removed.
    pub fn remove_team_member(&self, id: &str, user_id: &str) -> CloudResult<TeamDetail> {
        Self::handle_response(self.delete(&format!("teams/{id}/members/{user_id}"))?)
    }

    /// GET /api/v1/projects/{id}/access — who reaches a project, and at what
    /// effective level under the union rule.
    pub fn project_access(&self, id: &str) -> CloudResult<ProjectAccess> {
        Self::handle_response(self.get(&format!("projects/{id}/access"))?)
    }

    /// POST /api/v1/projects/{id}/access — grant a person or a team exactly
    /// one level. Exactly one of `user_id` / `team_id` must be set; the server
    /// refuses both-or-neither, and so does this client, before the round trip.
    pub fn grant_project_access(
        &self,
        id: &str,
        user_id: Option<&str>,
        team_id: Option<&str>,
        level: &str,
    ) -> CloudResult<OkResponse> {
        match (user_id, team_id) {
            (Some(_), None) | (None, Some(_)) => {}
            _ => {
                return Err(CloudError::ConfigError(
                    "grant exactly one of user_id or team_id".into(),
                ));
            }
        }
        let body = serde_json::json!({
            "user_id": user_id,
            "team_id": team_id,
            "level": level,
        });
        Self::handle_response(self.post(&format!("projects/{id}/access"), &body)?)
    }

    /// DELETE /api/v1/projects/{id}/access/{kind}/{subject} — revoke one grant.
    ///
    /// `kind` is `users` or `teams`, as the route spells it. Idempotent on the
    /// server: revoking a grant that is already gone is still success.
    pub fn revoke_project_access(
        &self,
        id: &str,
        kind: &str,
        subject: &str,
    ) -> CloudResult<OkResponse> {
        if !matches!(kind, "users" | "teams") {
            return Err(CloudError::ConfigError(
                "kind must be `users` or `teams`".into(),
            ));
        }
        Self::handle_response(self.delete(&format!("projects/{id}/access/{kind}/{subject}"))?)
    }

    /// PATCH /api/v1/projects/{id} with only `visibility` — who can see the
    /// project without a grant (`org` | `restricted`).
    pub fn set_project_visibility(&self, id: &str, visibility: &str) -> CloudResult<ProjectInfo> {
        let body = serde_json::json!({ "visibility": visibility });
        let envelope: ProjectEnvelope =
            Self::handle_response(self.patch(&format!("projects/{id}"), &body)?)?;
        Ok(envelope.project)
    }

    /// POST /api/v1/orgs/invites with `role: "guest"` — an invite that reaches
    /// exactly one project at one level.
    ///
    /// The server requires both fields for a guest and forbids them for any
    /// other role, so this is a separate call from `create_invite` rather than
    /// two optional parameters on it.
    pub fn create_guest_invite(
        &self,
        email: &str,
        project_id: &str,
        access_level: &str,
    ) -> CloudResult<InviteCreated> {
        let body = serde_json::json!({
            "email": email,
            "role": "guest",
            "project_id": project_id,
            "access_level": access_level,
        });
        Self::handle_response(self.post("orgs/invites", &body)?)
    }

    /// GET /api/v1/org/audit — the tenant's audit trail (admin, paid plan).
    ///
    /// `action` is exact-match on the writer's vocabulary; an unknown action
    /// returns an empty list rather than a guess.
    pub fn org_audit(&self, limit: Option<i64>, action: Option<&str>) -> CloudResult<OrgAuditLog> {
        let mut url = self
            .base_url
            .join("org/audit")
            .map_err(|e| CloudError::InvalidUrl(e.to_string()))?;
        if let Some(limit) = limit {
            url.query_pairs_mut()
                .append_pair("limit", &limit.to_string());
        }
        if let Some(action) = action {
            url.query_pairs_mut().append_pair("action", action);
        }
        let response = self
            .client
            .get(url)
            .headers(self.headers())
            .send()
            .map_err(|e| CloudError::NetworkError(e.to_string()))?;
        Self::handle_response(response)
    }

    /// GET /api/v1/service-accounts — the org's machine identities.
    pub fn service_accounts(&self) -> CloudResult<ServiceAccountsResponse> {
        Self::handle_response(self.get("service-accounts")?)
    }

    /// POST /api/v1/service-accounts — create one (owner or admin).
    ///
    /// `role` is `member` (default) or `admin`; the server refuses `owner`.
    /// No token exists until `mint_service_account_token` is called.
    pub fn create_service_account(
        &self,
        name: &str,
        role: Option<&str>,
    ) -> CloudResult<ServiceAccountCreated> {
        let body = serde_json::json!({ "name": name, "role": role });
        Self::handle_response(self.post("service-accounts", &body)?)
    }

    /// DELETE /api/v1/service-accounts/{id} — revoke every key, then deactivate.
    ///
    /// Answers `{"revoked_keys": n}`; the count is the server's own.
    pub fn revoke_service_account(&self, id: &str) -> CloudResult<serde_json::Value> {
        Self::handle_response(self.delete(&format!("service-accounts/{id}"))?)
    }

    /// POST /api/v1/service-accounts/{id}/tokens — mint a key. Shown once.
    ///
    /// `scope` is `read` (the server default) or `write`; `project_id` binds
    /// the key to one project the caller administers.
    pub fn mint_service_account_token(
        &self,
        id: &str,
        name: Option<&str>,
        scope: Option<&str>,
        project_id: Option<&str>,
    ) -> CloudResult<ServiceAccountToken> {
        let body = serde_json::json!({
            "name": name,
            "scope": scope,
            "project_id": project_id,
        });
        Self::handle_response(self.post(&format!("service-accounts/{id}/tokens"), &body)?)
    }

    /// GET /api/v1/updates — the org's recent activity, newest first.
    pub fn updates(&self, limit: Option<i64>) -> CloudResult<UpdatesResponse> {
        let path = match limit {
            Some(limit) => format!("updates?limit={limit}"),
            None => "updates".to_string(),
        };
        Self::handle_response(self.get(&path)?)
    }

    fn compute_local_totals(receipts: &[LocalReceipt]) -> LocalTotals {
        let mut tokens_in: u64 = 0;
        let mut tokens_out: u64 = 0;
        let mut cost_micros: u64 = 0;

        for r in receipts {
            tokens_in += r.input_tokens;
            tokens_out += r.output_tokens;
            if let Some(c) = r.cost_micros {
                cost_micros += c;
            }
        }

        LocalTotals {
            tokens_in,
            tokens_out,
            tasks: receipts.len(),
            cost_usd: cost_micros as f64 / 1_000_000.0,
        }
    }

    /// Reconcile cloud usage with local receipts.
    pub fn reconcile(
        &self,
        params: UsageParams,
        local_receipts: Vec<LocalReceipt>,
    ) -> CloudResult<Reconciliation> {
        let cloud = self.usage(params)?;
        let local_totals = Self::compute_local_totals(&local_receipts);

        // Simple matching: match by timestamp proximity (within 5 minutes)
        let matched = 0;

        // For now, just compare totals using the new API structure
        let delta = UsageDelta {
            tokens_in: cloud.totals.tokens_in - local_totals.tokens_in as i64,
            tokens_out: cloud.totals.tokens_out - local_totals.tokens_out as i64,
            tasks: cloud.totals.tasks - local_totals.tasks as i64,
            cost_usd: cloud.totals.cost_usd - local_totals.cost_usd,
        };

        Ok(Reconciliation {
            cloud_totals: UsageTotals {
                tokens_in: cloud.totals.tokens_in,
                tokens_out: cloud.totals.tokens_out,
                tasks: cloud.totals.tasks,
                cost_usd: cloud.totals.cost_usd,
            },
            local_totals,
            delta,
            matched,
            unmatched_cloud: 0,
            unmatched_local: local_receipts.len(),
        })
    }
}

/// Query/path-segment encoding for the small MCP action client calls.
fn urlencoding(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_client_creation() {
        let client = CloudClient::new().unwrap();
        assert_eq!(
            client.base_url.as_str(),
            "https://memnoth.astrivya.ai/api/v1/"
        );
    }

    #[test]
    fn test_client_custom_base_url() {
        let client = CloudClient::with_base_url("https://custom.example.com/api/v1").unwrap();
        assert_eq!(
            client.base_url.as_str(),
            "https://custom.example.com/api/v1/"
        );
    }

    #[test]
    fn cloud_base_must_be_https_or_loopback_without_credentials() {
        assert!(CloudClient::with_base_url("https://plane.example").is_ok());
        assert!(CloudClient::with_base_url("http://127.0.0.1:8790").is_ok());
        assert!(CloudClient::with_base_url("http://localhost:8790").is_ok());
        // Plain http to a remote host would send the account key in clear.
        assert!(CloudClient::with_base_url("http://plane.example").is_err());
        assert!(CloudClient::with_base_url("http://192.168.1.10:8790").is_err());
        assert!(CloudClient::with_base_url("https://user:secret@plane.example").is_err());
        assert!(CloudClient::with_base_url("ftp://plane.example").is_err());
    }

    #[test]
    fn test_usage_params_default() {
        let params = UsageParams::default();
        assert!(params.range.is_none());
        assert!(params.by.is_none());
        assert!(params.since.is_none());
    }

    #[test]
    fn rename_session_posts_the_new_id_and_name_to_the_rename_route() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/api/v1/sessions/chat-3/rename")
            .match_header("authorization", "Bearer test-token")
            .match_header("content-type", "application/json")
            .match_body(mockito::Matcher::JsonString(
                r#"{"id":"chat-3renamcheck","name":"chat-3renamcheck"}"#.to_string(),
            ))
            .with_status(200)
            .with_body(r#"{"ok":true}"#)
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let answer = client
            .rename_session("chat-3", "chat-3renamcheck", "chat-3renamcheck")
            .expect("rename succeeds");

        assert!(answer.ok);
        mock.assert();
    }

    #[test]
    fn content_range_header_uses_slash_before_the_total() {
        assert_eq!(
            content_range_header(0, 4_194_304, 8_388_608),
            "bytes 0-4194303/8388608"
        );
        assert_eq!(
            content_range_header(4_194_304, 4_194_304, 8_388_608),
            "bytes 4194304-8388607/8388608"
        );
        assert_eq!(content_range_header(5, 1, 6), "bytes 5-5/6");
    }

    #[test]
    fn ranged_object_put_sends_slash_content_range_on_the_wire() {
        let mut server = mockito::Server::new();
        let hash = "a".repeat(64);
        let mock = server
            .mock("PUT", format!("/api/v1/sync/objects/{hash}").as_str())
            .match_header("content-type", "application/octet-stream")
            .match_header("content-range", "bytes 4-7/12")
            .match_body(b"data".to_vec())
            .with_status(202)
            .with_body(format!(
                r#"{{"content_hash":"{hash}","size_bytes":12,"complete":false,"offset":8}}"#
            ))
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let ack = client.put_sync_object_range(&hash, b"data", 4, 12).unwrap();

        assert_eq!(ack.offset, 8);
        assert!(!ack.complete);
        mock.assert();
    }

    #[test]
    fn sync_scope_rejects_project_and_team_together() {
        assert_eq!(SyncScope::from_parts(None, None).unwrap(), SyncScope::Org);
        assert_eq!(
            SyncScope::from_parts(Some("  "), Some("")).unwrap(),
            SyncScope::Org
        );
        assert_eq!(
            SyncScope::from_parts(Some("p1"), None).unwrap(),
            SyncScope::Project("p1".into())
        );
        assert_eq!(
            SyncScope::from_parts(None, Some("t1")).unwrap(),
            SyncScope::Team("t1".into())
        );
        let error = SyncScope::from_parts(Some("p1"), Some("t1")).unwrap_err();
        assert!(error.to_string().contains("mutually exclusive"), "{error}");
        assert!(matches!(
            SyncScope::Project(" ".into()).query_pairs(),
            Err(CloudError::ConfigError(_))
        ));
    }

    #[test]
    fn scoped_sync_routes_append_project_or_team_query_params() {
        let mut server = mockito::Server::new();
        let project = "11111111-1111-4111-8111-111111111111";
        let team = "22222222-2222-4222-8222-222222222222";
        let hash = "a".repeat(64);
        let list_mock = server
            .mock(
                "GET",
                format!("/api/v1/sync/manifests?project={project}&since=5").as_str(),
            )
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(r#"{"manifests":[]}"#)
            .create();
        let manifest_mock = server
            .mock(
                "GET",
                format!("/api/v1/sync/manifests/3?team={team}").as_str(),
            )
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(b"ciphertext")
            .create();
        let put_manifest_mock = server
            .mock(
                "PUT",
                format!("/api/v1/sync/manifests/4?project={project}").as_str(),
            )
            .match_header("content-type", "application/octet-stream")
            .match_header("x-memnoth-ciphertext-hash", hash.as_str())
            .match_body(b"manifest".to_vec())
            .with_status(201)
            .with_body(format!(
                r#"{{"manifest":{{"version":4,"ciphertext_hash":"{hash}","size_bytes":8,"created_at":"2026-12-23T00:00:00Z"}}}}"#
            ))
            .create();
        let object_mock = server
            .mock(
                "GET",
                format!("/api/v1/sync/objects/{hash}?team={team}").as_str(),
            )
            .with_status(200)
            .with_body(b"object")
            .create();
        let range_mock = server
            .mock(
                "PUT",
                format!("/api/v1/sync/objects/{hash}?project={project}").as_str(),
            )
            .match_header("content-range", "bytes 4-7/12")
            .match_body(b"data".to_vec())
            .with_status(202)
            .with_body(format!(
                r#"{{"content_hash":"{hash}","size_bytes":12,"complete":false,"offset":8}}"#
            ))
            .create();
        let head_mock = server
            .mock(
                "HEAD",
                format!("/api/v1/sync/objects/{hash}?team={team}").as_str(),
            )
            .with_status(200)
            .with_header("x-memnoth-upload-offset", "8")
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let project_scope = SyncScope::Project(project.to_string());
        let team_scope = SyncScope::Team(team.to_string());
        assert!(
            client
                .sync_manifests_scoped(5, &project_scope)
                .unwrap()
                .manifests
                .is_empty()
        );
        assert_eq!(
            client.sync_manifest_scoped(3, &team_scope).unwrap(),
            b"ciphertext"
        );
        assert_eq!(
            client
                .put_sync_manifest_scoped(4, b"manifest", &hash, &project_scope)
                .unwrap()
                .manifest
                .version,
            4
        );
        assert_eq!(
            client.sync_object_scoped(&hash, &team_scope).unwrap(),
            b"object"
        );
        assert_eq!(
            client
                .put_sync_object_range_scoped(&hash, b"data", 4, 12, &project_scope)
                .unwrap()
                .offset,
            8
        );
        assert_eq!(
            client
                .sync_object_offset_scoped(&hash, &team_scope)
                .unwrap(),
            8
        );
        list_mock.assert();
        manifest_mock.assert();
        put_manifest_mock.assert();
        object_mock.assert();
        range_mock.assert();
        head_mock.assert();
    }

    #[test]
    fn legacy_sync_routes_keep_the_org_query_shape() {
        let mut server = mockito::Server::new();
        let list_mock = server
            .mock("GET", "/api/v1/sync/manifests?since=9")
            .with_status(200)
            .with_body(r#"{"manifests":[]}"#)
            .create();
        let put_manifest_mock = server
            .mock("PUT", "/api/v1/sync/manifests/2")
            .with_status(201)
            .with_body(
                r#"{"manifest":{"version":2,"ciphertext_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size_bytes":1,"created_at":"2026-12-23T00:00:00Z"}}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());
        assert!(client.sync_manifests(9).unwrap().manifests.is_empty());
        assert_eq!(
            client
                .put_sync_manifest(2, b"x", &"a".repeat(64))
                .unwrap()
                .manifest
                .version,
            2
        );
        list_mock.assert();
        put_manifest_mock.assert();
    }

    #[test]
    fn current_key_reads_the_enforced_deadline_from_the_keys_endpoint() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/api/v1/keys/current")
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(
                r#"{
                    "id":"key_01","name":"CLI sign-in 2026-12-20","prefix":"mn_live_abcd",
                    "scope":"read+write","project_id":null,
                    "created_at":"2026-12-20T10:00:00Z","last_used_at":null,"revoked_at":null,
                    "expires_at":"2027-01-19T10:00:00Z"
                }"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let key = client.current_key().unwrap();
        assert_eq!(key.id, "key_01");
        assert_eq!(key.expires_at.as_deref(), Some("2027-01-19T10:00:00Z"));
        mock.assert();
    }

    #[test]
    fn updates_asks_for_the_limit_and_reads_the_feed() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/api/v1/updates?limit=4")
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(
                r#"{"updates":[{"kind":"session","what":"Finished a session","who":"sam@example.com","at":"2026-12-01T09:00:00Z"}]}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let feed = client.updates(Some(4)).unwrap();

        assert_eq!(feed.updates.len(), 1);
        assert_eq!(feed.updates[0].who, "sam@example.com");
        assert_eq!(feed.updates[0].at, "2026-12-01T09:00:00Z");
        mock.assert();
    }

    #[test]
    fn graph_snapshot_put_sends_ciphertext_hash_and_cas_version() {
        let mut server = mockito::Server::new();
        let project = "c9e6b28b-7906-4321-b843-72f60db8aafd";
        let body = b"encrypted graph";
        let hash = "a".repeat(64);
        let mock = server
            .mock("PUT", format!("/api/v1/projects/{project}/graph-sync").as_str())
            .match_header("content-type", "application/octet-stream")
            .match_header("x-memnoth-ciphertext-hash", hash.as_str())
            .match_header("x-memnoth-base-version", "4")
            .match_header("x-memnoth-graph-revision", "7")
            .match_body(body.to_vec())
            .with_status(200)
            .with_body(format!(
                r#"{{"project_id":"{project}","version":5,"ciphertext_hash":"{hash}","size_bytes":15,"updated_at":"2026-11-17T10:00:00Z"}}"#
            ))
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let status = client
            .put_project_graph_sync_snapshot(project, 4, body, &hash, 7)
            .unwrap();
        assert_eq!(status.version, 5);
        mock.assert();
    }

    #[test]
    fn graph_revision_is_reserved_from_project_endpoint() {
        let mut server = mockito::Server::new();
        let project = "c9e6b28b-7906-4321-b843-72f60db8aafd";
        let mock = server
            .mock(
                "POST",
                format!("/api/v1/projects/{project}/graph-sync/revisions").as_str(),
            )
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(format!(r#"{{"project_id":"{project}","revision":19}}"#))
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let reservation = client.reserve_project_graph_sync_revision(project).unwrap();

        assert_eq!(reservation.project_id, project);
        assert_eq!(reservation.revision, 19);
        mock.assert();
    }

    #[test]
    fn stale_graph_revision_replay_is_a_conflict() {
        let mut server = mockito::Server::new();
        let project = "c9e6b28b-7906-4321-b843-72f60db8aafd";
        let body = b"old encrypted graph";
        let hash = "b".repeat(64);
        let mock = server
            .mock(
                "PUT",
                format!("/api/v1/projects/{project}/graph-sync").as_str(),
            )
            .match_header("x-memnoth-graph-revision", "3")
            .match_header("x-memnoth-base-version", "1")
            .match_body(body.to_vec())
            .with_status(409)
            .with_body("graph snapshot revision is stale")
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let error = client
            .put_project_graph_sync_snapshot(project, 1, body, &hash, 3)
            .unwrap_err();

        assert!(matches!(error, CloudError::ClientError { status: 409, .. }));
        mock.assert();
    }

    #[test]
    fn rename_team_patches_the_name_and_reads_the_detail_back() {
        let mut server = mockito::Server::new();
        let team = "4f2a9c10-0000-4000-8000-000000000003";
        let mock = server
            .mock("PATCH", format!("/api/v1/teams/{team}").as_str())
            .match_header("authorization", "Bearer test-token")
            .match_body(serde_json::json!({ "name": "platform-core" }).to_string().as_str())
            .with_status(200)
            .with_body(format!(
                r#"{{"team":{{"id":"{team}","name":"platform-core","project_count":0,"member_count":1,"is_member":true,"can_manage":true,"created_by":null,"created_by_email":null,"created_at":"2026-03-01T00:00:00Z"}},"members":[],"projects":[],"can_manage":true}}"#
            ))
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let detail = client.rename_team(team, "platform-core").unwrap();

        assert_eq!(detail.team.name, "platform-core");
        assert!(detail.can_manage);
        mock.assert();
    }

    #[test]
    fn project_access_parses_grant_and_effective_levels() {
        let mut server = mockito::Server::new();
        let project = "c9e6b28b-7906-4321-b843-72f60db8aafd";
        let mock = server
            .mock("GET", format!("/api/v1/projects/{project}/access").as_str())
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(format!(
                r#"{{"project_id":"{project}","visibility":"restricted","people":[{{"user_id":"u1","email":"dev@example.com","name":"Dev","org_role":"member","level":"viewer","effective":"developer"}}],"teams":[{{"team_id":"t1","name":"platform","member_count":3,"level":"developer","effective":"developer"}}]}}"#
            ))
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let access = client.project_access(project).unwrap();

        assert_eq!(access.visibility, "restricted");
        assert_eq!(access.people[0].level.as_deref(), Some("viewer"));
        assert_eq!(access.people[0].effective.as_deref(), Some("developer"));
        assert_eq!(access.teams[0].effective, "developer");
        mock.assert();
    }

    #[test]
    fn grant_project_access_refuses_both_or_neither_subject_locally() {
        let client = CloudClient::with_base_url("https://plane.example").unwrap();
        assert!(
            client
                .grant_project_access("p1", Some("u1"), Some("t1"), "viewer")
                .is_err()
        );
        assert!(
            client
                .grant_project_access("p1", None, None, "viewer")
                .is_err()
        );
        assert!(client.revoke_project_access("p1", "people", "u1").is_err());
    }

    #[test]
    fn org_audit_asks_with_limit_and_action_and_reads_entries() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/api/v1/org/audit?limit=5&action=project.created")
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(
                r#"{"entries":[{"id":"a1","actor_email":"owner@example.com","action":"project.created","entity":"project","entity_id":"p1","meta":{"name":"payments"},"at":"2026-12-01T09:00:00Z"}]}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let log = client.org_audit(Some(5), Some("project.created")).unwrap();

        assert_eq!(log.entries.len(), 1);
        assert_eq!(log.entries[0].action, "project.created");
        assert_eq!(log.entries[0].meta["name"], "payments");
        mock.assert();
    }

    #[test]
    fn switch_org_posts_the_slug_and_reads_the_new_selection() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/api/v1/auth/session/org")
            .match_header("authorization", "Bearer test-token")
            .match_header("content-type", "application/json")
            .match_body(mockito::Matcher::JsonString(
                r#"{"org":"memnoth"}"#.to_string(),
            ))
            .with_status(200)
            .with_body(r#"{"slug":"memnoth","role":"owner"}"#)
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let switched = client.switch_org("memnoth").expect("switch succeeds");

        assert_eq!(switched.slug, "memnoth");
        assert_eq!(switched.role, "owner");
        mock.assert();
    }

    #[test]
    fn switch_org_refusal_stays_a_403_client_error() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/api/v1/auth/session/org")
            .with_status(403)
            .with_body(r#"{"error":"an API key cannot switch organizations"}"#)
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let error = client
            .switch_org("memnoth")
            .expect_err("org-scoped key refused");

        assert!(matches!(error, CloudError::ClientError { status: 403, .. }));
        mock.assert();
    }

    #[test]
    fn service_account_token_mint_reads_the_one_time_secret() {
        let mut server = mockito::Server::new();
        let account = "6f1c2b7a-0000-4000-8000-000000000009";
        let mock = server
            .mock(
                "POST",
                format!("/api/v1/service-accounts/{account}/tokens").as_str(),
            )
            .match_header("authorization", "Bearer test-token")
            .with_status(201)
            .with_body(
                r#"{"token":"mnn_svc_secret","scope":"read","prefix":"0123abcd","project_id":null,"note":"only time"}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let minted = client
            .mint_service_account_token(account, None, None, None)
            .unwrap();

        assert_eq!(minted.token, "mnn_svc_secret");
        assert_eq!(minted.scope, "read");
        mock.assert();
    }

    #[test]
    fn vault_list_page_sends_status_limit_and_offset() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock(
                "GET",
                "/api/v1/vault/beliefs?project=p1&q=auth&status=open&limit=2&offset=4",
            )
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(r#"{"beliefs":[],"total":9,"limit":2,"offset":4}"#)
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let list = client
            .vault_beliefs_page(Some("p1"), Some("auth"), Some("open"), 2, 4)
            .unwrap();

        assert_eq!(list.total, 9);
        assert_eq!(list.limit, 2);
        assert_eq!(list.offset, 4);
        mock.assert();
    }

    #[test]
    fn vault_beliefs_legacy_call_does_not_send_status_or_offset() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("GET", "/api/v1/vault/beliefs?project=p1&q=auth&limit=10")
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(r#"{"beliefs":[],"total":0,"limit":10,"offset":0}"#)
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let list = client.vault_beliefs(Some("p1"), Some("auth"), 10).unwrap();

        assert_eq!(list.total, 0);
        mock.assert();
    }

    #[test]
    fn vault_update_patches_expected_revision_and_reads_new_revision() {
        let mut server = mockito::Server::new();
        let request = VaultBeliefUpdateRequest {
            expected_revision: 3,
            content: Some("new text".into()),
            reason: Some("corrected".into()),
            ..VaultBeliefUpdateRequest::default()
        };
        let body = serde_json::to_string(&request).unwrap();
        let mock = server
            .mock("PATCH", "/api/v1/vault/beliefs/vbl_1")
            .match_header("authorization", "Bearer test-token")
            .match_header("content-type", "application/json")
            .match_body(body.as_str())
            .with_status(200)
            .with_body(
                r#"{"belief":{"id":"vbl_1","project_id":null,"project_name":null,"entity_name":"auth","entity_kind":"concept","content":"new text","kind":"fact","confidence":0.9,"status":"open","revision":4,"valid_from":"2026-12-01T00:00:00Z","recorded_at":"2026-12-01T00:00:00Z","updated_at":"2026-12-02T00:00:00Z","source":"web","source_ref":null,"content_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","provenance":{},"created_by_email":null,"updated_by_email":"dev@example.com"}}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let updated = client.update_vault_belief("vbl_1", &request).unwrap();

        assert_eq!(updated.belief.revision, 4);
        assert_eq!(updated.belief.content, "new text");
        mock.assert();
    }

    #[test]
    fn vault_team_list_sends_team_param_and_reads_team_fields() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock(
                "GET",
                "/api/v1/vault/beliefs?team=team_1&limit=25&offset=5",
            )
            .match_header("authorization", "Bearer test-token")
            .with_status(200)
            .with_body(
                r#"{"beliefs":[{"id":"vbl_1","project_id":null,"project_name":null,"team_id":"team_1","team_name":"platform","entity_name":"deploy","entity_kind":"concept","content":"manual deploys","kind":"decision","confidence":0.9,"status":"open","revision":1,"valid_from":"2026-12-01T00:00:00Z","recorded_at":"2026-12-01T00:00:00Z","updated_at":"2026-12-02T00:00:00Z","source":"cli","source_ref":null,"content_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","provenance":{},"created_by_email":null,"updated_by_email":null}],"total":1,"limit":25,"offset":5}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let list = client
            .vault_beliefs_with_params(&crate::VaultBeliefListParams {
                team: Some("team_1".into()),
                limit: 25,
                offset: 5,
                ..crate::VaultBeliefListParams::default()
            })
            .unwrap();

        assert_eq!(list.beliefs[0].team_id.as_deref(), Some("team_1"));
        assert_eq!(list.beliefs[0].team_name.as_deref(), Some("platform"));
        mock.assert();
    }

    #[test]
    fn vault_import_sends_team_id_and_parse_result_team_fields() {
        let mut server = mockito::Server::new();
        let request = VaultImportRequest {
            team_id: Some("team_1".into()),
            items: vec![crate::types::VaultImportItem {
                entity_name: "deploy".into(),
                content: "manual deploys".into(),
                ..crate::types::VaultImportItem::default()
            }],
            ..VaultImportRequest::default()
        };
        let body = serde_json::to_string(&request).unwrap();
        let mock = server
            .mock("POST", "/api/v1/vault/beliefs/import")
            .match_header("authorization", "Bearer test-token")
            .match_header("content-type", "application/json")
            .match_body(body.as_str())
            .with_status(200)
            .with_body(
                r#"{"dry_run":false,"created":1,"duplicates":0,"invalid":0,"errors":[],"beliefs":[{"id":"vbl_1","project_id":null,"project_name":null,"team_id":"team_1","team_name":"platform","entity_name":"deploy","entity_kind":"concept","content":"manual deploys","kind":"fact","confidence":0.9,"status":"open","revision":1,"valid_from":"2026-12-01T00:00:00Z","recorded_at":"2026-12-01T00:00:00Z","updated_at":"2026-12-02T00:00:00Z","source":"cli","source_ref":null,"content_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","provenance":{},"created_by_email":null,"updated_by_email":null}]}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let result = client.import_vault_beliefs(&request).unwrap();

        assert_eq!(result.created, 1);
        assert_eq!(result.beliefs[0].team_id.as_deref(), Some("team_1"));
        assert_eq!(result.beliefs[0].team_name.as_deref(), Some("platform"));
        mock.assert();
    }

    #[test]
    fn vault_create_typed_request_sends_team_id() {
        let mut server = mockito::Server::new();
        let request = VaultBeliefCreateRequest {
            team_id: Some("team_1".into()),
            entity_name: "deploy".into(),
            content: "manual deploys".into(),
            ..VaultBeliefCreateRequest::default()
        };
        let body = serde_json::to_string(&request).unwrap();
        let mock = server
            .mock("POST", "/api/v1/vault/beliefs")
            .match_header("authorization", "Bearer test-token")
            .match_header("content-type", "application/json")
            .match_body(body.as_str())
            .with_status(200)
            .with_body(
                r#"{"belief":{"id":"vbl_1","project_id":null,"project_name":null,"team_id":"team_1","team_name":"platform","entity_name":"deploy","entity_kind":"concept","content":"manual deploys","kind":"fact","confidence":0.9,"status":"open","revision":1,"valid_from":"2026-12-01T00:00:00Z","recorded_at":"2026-12-01T00:00:00Z","updated_at":"2026-12-02T00:00:00Z","source":"web","source_ref":null,"content_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","provenance":{},"created_by_email":null,"updated_by_email":null}}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let created = client.create_vault_belief_request(&request).unwrap();

        assert_eq!(created.belief.team_id.as_deref(), Some("team_1"));
        assert_eq!(created.belief.team_name.as_deref(), Some("platform"));
        mock.assert();
    }

    #[test]
    fn mcp_token_legacy_call_posts_an_empty_object() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/api/v1/mcp/token")
            .match_header("authorization", "Bearer test-token")
            .match_header("content-type", "application/json")
            .match_body("{}")
            .with_status(200)
            .with_body(
                r#"{"token":"mcp-token","endpoint":"https://memnoth.astrivya.ai/mcp","expires_at":"2026-12-23T12:00:00Z"}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let minted = client.mcp_token().unwrap();

        assert_eq!(minted.token, "mcp-token");
        assert_eq!(minted.endpoint, "https://memnoth.astrivya.ai/mcp");
        mock.assert();
    }

    #[test]
    fn mcp_token_with_context_omits_absent_fields() {
        let mut server = mockito::Server::new();
        let project = server
            .mock("POST", "/api/v1/mcp/token")
            .match_header("authorization", "Bearer test-token")
            .match_body(r#"{"project_id":"p1"}"#)
            .with_status(200)
            .with_body(
                r#"{"token":"project-token","endpoint":"https://memnoth.astrivya.ai/mcp","expires_at":"2026-12-23T12:00:00Z"}"#,
            )
            .create();
        let team = server
            .mock("POST", "/api/v1/mcp/token")
            .match_header("authorization", "Bearer test-token")
            .match_body(r#"{"team_id":"team_1"}"#)
            .with_status(200)
            .with_body(
                r#"{"token":"team-token","endpoint":"https://memnoth.astrivya.ai/mcp","expires_at":"2026-12-23T12:00:00Z"}"#,
            )
            .create();
        let both = server
            .mock("POST", "/api/v1/mcp/token")
            .match_header("authorization", "Bearer test-token")
            .match_body(r#"{"project_id":"p1","team_id":"team_1"}"#)
            .with_status(200)
            .with_body(
                r#"{"token":"scoped-token","endpoint":"https://memnoth.astrivya.ai/mcp","expires_at":"2026-12-23T12:00:00Z"}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        assert_eq!(
            client
                .mcp_token_with_context(Some("p1"), None)
                .unwrap()
                .token,
            "project-token"
        );
        assert_eq!(
            client
                .mcp_token_with_context(None, Some("team_1"))
                .unwrap()
                .token,
            "team-token"
        );
        assert_eq!(
            client
                .mcp_token_with_context(Some("p1"), Some("team_1"))
                .unwrap()
                .token,
            "scoped-token"
        );
        project.assert();
        team.assert();
        both.assert();
    }

    #[test]
    fn vault_retract_sends_delete_with_expected_revision_and_reason() {
        let mut server = mockito::Server::new();
        let request = VaultBeliefRetractRequest {
            expected_revision: 4,
            reason: Some("superseded".into()),
        };
        let body = serde_json::to_string(&request).unwrap();
        let mock = server
            .mock("DELETE", "/api/v1/vault/beliefs/vbl_1")
            .match_header("authorization", "Bearer test-token")
            .match_header("content-type", "application/json")
            .match_body(body.as_str())
            .with_status(200)
            .with_body(
                r#"{"belief":{"id":"vbl_1","project_id":null,"project_name":null,"entity_name":"auth","entity_kind":"concept","content":"new text","kind":"fact","confidence":0.9,"status":"retracted","revision":5,"valid_from":"2026-12-01T00:00:00Z","recorded_at":"2026-12-01T00:00:00Z","updated_at":"2026-12-02T00:00:00Z","source":"web","source_ref":null,"content_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","provenance":{},"created_by_email":null,"updated_by_email":"dev@example.com"}}"#,
            )
            .create();
        let mut client = CloudClient::with_base_url(&server.url()).unwrap();
        client.set_auth_token("test-token".into());

        let retracted = client.retract_vault_belief("vbl_1", &request).unwrap();

        assert_eq!(retracted.belief.status, "retracted");
        assert_eq!(retracted.belief.revision, 5);
        mock.assert();
    }
}
#[cfg(test)]
mod tests_wire;
