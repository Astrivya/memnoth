/// Authentication header format for a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthHeaderFormat {
    /// `Authorization: Bearer <token>`
    Bearer,
    /// `Authorization: Token <token>`
    Token,
    /// `x-api-key: <token>`
    XApiKey,
    /// `api-key: <token>`
    ApiKey,
    /// No auth header at all: a local server that needs no credential.
    None,
    /// Custom header name (stored as the header name itself)
    Custom(&'static str),
}
impl AuthHeaderFormat {
    /// Returns the header name for this auth format.
    pub fn header_name(&self) -> &'static str {
        match self {
            AuthHeaderFormat::Bearer => "Authorization",
            AuthHeaderFormat::Token => "Authorization",
            AuthHeaderFormat::XApiKey => "x-api-key",
            AuthHeaderFormat::ApiKey => "api-key",
            AuthHeaderFormat::None => "",
            AuthHeaderFormat::Custom(name) => name,
        }
    }

    /// The stable config spelling of this auth style.
    ///
    /// Written into `[provider] auth_style` by `mn connect add` and read back by
    /// the runtime, so a preset and a hand-edited config use the same words.
    pub fn style_name(&self) -> &'static str {
        match self {
            AuthHeaderFormat::Bearer => "bearer",
            AuthHeaderFormat::Token => "token",
            AuthHeaderFormat::XApiKey => "x-api-key",
            AuthHeaderFormat::ApiKey => "api-key",
            AuthHeaderFormat::None => "none",
            AuthHeaderFormat::Custom(name) => name,
        }
    }

    /// Returns the header value prefix (e.g., "Bearer " for Bearer auth).
    pub fn value_prefix(&self) -> &'static str {
        match self {
            AuthHeaderFormat::Bearer => "Bearer ",
            AuthHeaderFormat::Token => "Token ",
            AuthHeaderFormat::XApiKey => "",
            AuthHeaderFormat::ApiKey => "",
            AuthHeaderFormat::None => "",
            AuthHeaderFormat::Custom(_) => "",
        }
    }
}
/// The wire protocol a preset speaks. This is the only thing that changes how
/// a request is built; the preset name is the identity, not the wire shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireFormat {
    Anthropic,
    OpenAi,
}
impl WireFormat {
    pub fn name(self) -> &'static str {
        match self {
            WireFormat::Anthropic => "anthropic",
            WireFormat::OpenAi => "openai",
        }
    }
}
/// Provider capability flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// Supports chat/completion endpoint
    Chat,
    /// Supports embeddings endpoint
    Embeddings,
    /// Supports image generation
    ImageGeneration,
    /// Supports audio transcription (speech-to-text)
    AudioTranscription,
    /// Supports audio generation (text-to-speech)
    AudioGeneration,
    /// Supports vision/multimodal inputs
    Vision,
    /// Supports function/tool calling
    ToolCalling,
    /// Supports streaming responses
    Streaming,
    /// Supports fine-tuning
    FineTuning,
    /// Provider is an OpenAI-compatible gateway
    OpenAICompatible,
    /// Provider is a proxy/gateway aggregator
    Gateway,
}
/// How a preset bills the person who configured it.
///
/// This is a fact about the vendor, not about memnoth: we never resell model
/// inference or touch the cloud credit ledger for a BYOK preset. `Payg` means
/// per-token charges the vendor reports; `IncludedUsage` means an allowance
/// with its own caps, where a per-token price would be a made-up number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Billing {
    Payg,
    IncludedUsage,
}
impl Billing {
    pub fn name(self) -> &'static str {
        match self {
            Billing::Payg => "payg",
            Billing::IncludedUsage => "included_usage",
        }
    }
}
/// A plan sold under one preset. Plans are metadata, not presets: they share
/// URL, key, wire and identity, and differ only in allowance and seats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanMetadata {
    pub name: &'static str,
    pub label: &'static str,
    pub allowance: &'static str,
}
/// A header a preset needs on a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequiredHeader {
    pub name: &'static str,
    /// Where the value comes from, shown in `doctor` and `/connect`.
    pub description: &'static str,
    /// `x-cmd-zdr` is an opt-in; the session header is mandatory on Go.
    pub optional: bool,
    /// Derived from the current session id rather than pasted into config.
    pub from_session_id: bool,
}
/// Facts a preset carries that a wire shape cannot express.
///
/// Kept beside the catalogue rather than in `Provider` so a gateway alias,
/// shared key slot or plan does not have to be repeated on every catalogue row.
#[derive(Debug, Clone, Copy)]
pub struct PresetExtras {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    /// Credential account (without the `provider_api_key_` prefix) used by
    /// every preset that shares a key.
    pub credential_slot: &'static str,
    pub billing: Billing,
    pub plans: &'static [PlanMetadata],
    pub headers: &'static [RequiredHeader],
    /// Usage endpoint for an included-allowance plan.
    pub usage_endpoint: Option<&'static str>,
}
const OPENCODE_PLANS: &[PlanMetadata] = &[
    PlanMetadata {
        name: "go",
        label: "Go",
        allowance: "included monthly allowance with rolling 5-hour and weekly caps",
    },
    PlanMetadata {
        name: "go-plus",
        label: "Go Plus",
        allowance: "larger included allowance and higher caps",
    },
    PlanMetadata {
        name: "go-teams",
        label: "Go Teams",
        allowance: "team seats with a shared included allowance",
    },
];
const OPENCODE_HEADERS: &[RequiredHeader] = &[RequiredHeader {
    name: "x-opencode-session",
    description: "derived from this session's id; required on every Go request",
    optional: false,
    from_session_id: true,
}];
const COMMAND_CODE_HEADERS: &[RequiredHeader] = &[RequiredHeader {
    name: "x-cmd-zdr",
    description: "opt in to zero-data-retention where the endpoint supports it",
    optional: true,
    from_session_id: false,
}];
const PRESET_EXTRAS: &[PresetExtras] = &[
    PresetExtras {
        name: "mistral",
        aliases: &[],
        credential_slot: "mistral",
        billing: Billing::Payg,
        plans: &[],
        headers: &[],
        usage_endpoint: None,
    },
    PresetExtras {
        name: "opencode-console",
        aliases: &["zen", "opencode-zen"],
        credential_slot: "opencode",
        billing: Billing::Payg,
        plans: &[],
        headers: &[],
        usage_endpoint: None,
    },
    PresetExtras {
        name: "opencode-go",
        aliases: &[],
        credential_slot: "opencode",
        billing: Billing::IncludedUsage,
        plans: OPENCODE_PLANS,
        headers: OPENCODE_HEADERS,
        usage_endpoint: Some("/inference/go/v1/usage"),
    },
    PresetExtras {
        name: "command-code",
        aliases: &[],
        credential_slot: "command_code",
        billing: Billing::Payg,
        plans: &[],
        headers: COMMAND_CODE_HEADERS,
        usage_endpoint: None,
    },
    PresetExtras {
        name: "meta",
        aliases: &["muse"],
        credential_slot: "meta",
        billing: Billing::Payg,
        plans: &[],
        headers: &[],
        usage_endpoint: None,
    },
    PresetExtras {
        name: "nvidia",
        aliases: &["nim"],
        credential_slot: "nvidia",
        billing: Billing::Payg,
        plans: &[],
        headers: &[],
        usage_endpoint: None,
    },
];
/// Old model ids that are still served by a stale catalogue but must not be
/// offered as working routes. Matching is exact so `mistral-small-latest`
/// (current) is never caught by an old `mistral-large-latest` rule.
const DEPRECATED_MODELS: &[&str] = &[
    "mistral-large-latest",
    "mistral-medium-latest",
    "mistral-tiny",
    "mistral-small-2402",
    "mistral-large-2402",
    "mistral-large-2407",
    "mistral-large-2411",
    "open-mistral-7b",
    "open-mixtral-8x7b",
    "open-mixtral-8x22b",
];
/// Known model provider configuration.
///
/// This struct is serialized for introspection but not deserialized —
/// the registry is a compile-time constant.
#[derive(Debug, Clone, Serialize)]
pub struct Provider {
    /// Internal provider name (lowercase, no spaces)
    pub name: &'static str,
    /// Human-readable display name
    pub display_name: &'static str,
    /// Base URL for API requests
    pub base_url: &'static str,
    /// Models list endpoint path (relative to base_url)
    pub models_endpoint: &'static str,
    /// Wire protocol: what the runtime actually sends on the request.
    pub wire_format: WireFormat,
    /// A second spelling for the same key, if the provider's own tools use one.
    pub alt_key_env_var: Option<&'static str>,
    /// A server on this machine; keyless and plain http are the default here.
    pub is_local: bool,
    /// Authentication header format
    pub auth_header_format: AuthHeaderFormat,
    /// Capabilities supported by this provider
    #[serde(serialize_with = "serialize_capabilities")]
    pub capabilities: &'static [Capability],
    /// Default/recommended models for this provider
    #[serde(serialize_with = "serialize_default_models")]
    pub default_models: &'static [&'static str],
    /// URL to pricing page
    pub pricing_url: &'static str,
    /// Whether this provider requires an API key (some local providers don't)
    pub requires_api_key: bool,
    /// Environment variable name for the API key
    pub api_key_env_var: &'static str,
    /// Default model context window in tokens
    pub context_window: u32,
}
impl Provider {
    /// Returns the full models endpoint URL.
    pub fn models_url(&self) -> String {
        format!(
            "{}{}",
            self.base_url.trim_end_matches('/'),
            self.models_endpoint
        )
    }

    /// Checks if the provider supports a given capability.
    pub fn has_capability(&self, cap: Capability) -> bool {
        self.capabilities.contains(&cap)
    }

    /// Returns the Authorization header value for a given token.
    pub fn auth_header_value(&self, token: &str) -> String {
        format!("{}{}", self.auth_header_format.value_prefix(), token)
    }
}
