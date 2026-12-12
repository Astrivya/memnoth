//! Known model provider registry for memnoth CLI.
//!
//! This crate provides a static registry of all major model providers with their
//! configuration details. Used by the `connect` and `models` commands for provider
//! selection, authentication, and model discovery.

use serde::{Deserialize, Serialize};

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

fn serialize_capabilities<S>(caps: &&'static [Capability], ser: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let slice: &[Capability] = caps;
    slice.serialize(ser)
}

fn serialize_default_models<S>(models: &&'static [&'static str], ser: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let slice: &[&str] = models;
    slice.serialize(ser)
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

/// All known model providers.
///
/// This is the single source of truth for provider configuration used by
/// the `connect` command (provider selection, auth setup) and the `models`
/// command (model discovery, filtering).
pub const KNOWN_PROVIDERS: &[Provider] = &[
    Provider {
        name: "openai",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::ImageGeneration,
            Capability::AudioTranscription,
            Capability::AudioGeneration,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::FineTuning,
        ],
        default_models: &[
            "gpt-4o",
            "gpt-4o-mini",
            "gpt-4-turbo",
            "gpt-3.5-turbo",
            "o1-preview",
            "o1-mini",
        ],
        pricing_url: "https://openai.com/pricing",
        requires_api_key: true,
        api_key_env_var: "OPENAI_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "anthropic",
        wire_format: WireFormat::Anthropic,
        alt_key_env_var: None,
        is_local: false,

        display_name: "Anthropic",
        // The runtime appends `/v1/messages`. A base ending in `/v1` produced
        // `/v1/v1/messages`, so the base is the origin and the catalogue path is
        // the explicit `/v1/models` override below.
        base_url: "https://api.anthropic.com",
        models_endpoint: "/v1/models",
        auth_header_format: AuthHeaderFormat::XApiKey,
        capabilities: &[
            Capability::Chat,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
        ],
        // Keep this aligned with `Kind::default_model()` in the CLI: a preset
        // that names a different first model makes `doctor` and `/models`
        // disagree about what a fresh session will actually send.
        default_models: &[
            "claude-sonnet-4-5",
            "claude-opus-4-1",
            "claude-haiku-4-5",
            "claude-3-5-sonnet-20241022",
            "claude-3-5-haiku-20241022",
        ],
        pricing_url: "https://www.anthropic.com/pricing",
        requires_api_key: true,
        api_key_env_var: "ANTHROPIC_API_KEY",
        context_window: 200_000,
    },
    Provider {
        name: "deepseek",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::ToolCalling,
            Capability::Streaming,
        ],
        default_models: &["deepseek-chat", "deepseek-coder"],
        pricing_url: "https://www.deepseek.com/pricing",
        requires_api_key: true,
        api_key_env_var: "DEEPSEEK_API_KEY",
        context_window: 64_000,
    },
    Provider {
        name: "kilo",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: Some("KILOCODE_API_KEY"),
        is_local: false,

        display_name: "Kilo Gateway",
        base_url: "https://ai-gateway.kilo.ai/api/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::ImageGeneration,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::Gateway,
            Capability::OpenAICompatible,
        ],
        default_models: &[
            "anthropic/claude-sonnet-4.5",
            "inclusionai/ling-3.0-flash-vl:free",
            "google/gemini-flash-1.5",
            "anthropic/claude-3.5-sonnet",
            "openai/gpt-4o",
            "meta-llama/llama-3.1-405b-instruct",
        ],
        pricing_url: "https://kilo.ai/docs/gateway",
        requires_api_key: true,
        api_key_env_var: "KILO_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "google",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "Google (Vertex AI / AI Studio)",
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::ApiKey,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::AudioTranscription,
            Capability::AudioGeneration,
        ],
        default_models: &[
            "gemini-1.5-pro",
            "gemini-1.5-flash",
            "gemini-1.0-pro",
            "gemini-2.0-flash-exp",
        ],
        pricing_url: "https://ai.google.dev/pricing",
        requires_api_key: true,
        api_key_env_var: "GOOGLE_API_KEY",
        context_window: 1_000_000,
    },
    Provider {
        name: "cohere",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "Cohere",
        base_url: "https://api.cohere.ai/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::FineTuning,
        ],
        default_models: &[
            "command-r-plus",
            "command-r",
            "command-light",
            "embed-english-v3.0",
            "embed-multilingual-v3.0",
        ],
        pricing_url: "https://cohere.com/pricing",
        requires_api_key: true,
        api_key_env_var: "COHERE_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "mistral",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "Mistral AI",
        base_url: "https://api.mistral.ai/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::FineTuning,
        ],
        // Current first-party ids. The retired aliases live in
        // `DEPRECATED_MODELS` so a stale id in a catalogue or a hand-edit is
        // filtered instead of offered as a working route.
        default_models: &[
            "mistral-large-4-0",
            "mistral-small-latest",
            "ministral-8b-latest",
            "ministral-3b-latest",
            "codestral-latest",
        ],
        pricing_url: "https://mistral.ai/pricing",
        requires_api_key: true,
        api_key_env_var: "MISTRAL_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "opencode-console",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "OpenCode Console (pay as you go)",
        base_url: "https://opencode.ai/inference",
        models_endpoint: "/v1/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::Gateway,
            Capability::OpenAICompatible,
        ],
        // Curated ids live under the gateway's `opencode/` namespace. The live
        // catalogue is authoritative; these only give `/models` something
        // honest to show before the first request completes.
        default_models: &["opencode/gpt-4.1", "opencode/gpt-4.1-mini", "opencode/o3"],
        pricing_url: "https://opencode.ai/docs/zen",
        requires_api_key: true,
        // Shared with `opencode-go`: one key, two lanes. The credential is
        // stored under `provider_api_key_opencode`, not once per preset.
        api_key_env_var: "OPENCODE_API_KEY",
        context_window: 200_000,
    },
    Provider {
        name: "opencode-go",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "OpenCode Go (included usage)",
        base_url: "https://opencode.ai/inference/go",
        models_endpoint: "/v1/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::Gateway,
            Capability::OpenAICompatible,
        ],
        default_models: &["opencode-go/gpt-4.1", "opencode-go/gpt-4.1-mini"],
        pricing_url: "https://opencode.ai/docs/go",
        requires_api_key: true,
        api_key_env_var: "OPENCODE_API_KEY",
        context_window: 200_000,
    },
    Provider {
        name: "command-code",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: Some("COMMAND_CODE_API_KEY"),
        is_local: false,

        display_name: "Command Code Provider",
        base_url: "https://api.commandcode.ai/provider/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::Gateway,
            Capability::OpenAICompatible,
        ],
        default_models: &["gpt-4.1", "gpt-4.1-mini", "o3"],
        pricing_url: "https://api.commandcode.ai/pricing",
        requires_api_key: true,
        api_key_env_var: "CMD_API_KEY",
        context_window: 200_000,
    },
    Provider {
        name: "groq",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::OpenAICompatible,
        ],
        default_models: &[
            "llama-3.3-70b-versatile",
            "llama-3.1-70b-versatile",
            "llama-3.1-8b-instant",
            "mixtral-8x7b-32768",
            "gemma2-9b-it",
        ],
        pricing_url: "https://groq.com/pricing",
        requires_api_key: true,
        api_key_env_var: "GROQ_API_KEY",
        context_window: 131_072,
    },
    Provider {
        name: "together",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "Together AI",
        base_url: "https://api.together.xyz/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::ImageGeneration,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::OpenAICompatible,
            Capability::FineTuning,
        ],
        default_models: &[
            "meta-llama/Llama-3.3-70B-Instruct-Turbo",
            "meta-llama/Llama-3.1-70B-Instruct-Turbo",
            "meta-llama/Llama-3.1-8B-Instruct-Turbo",
            "mistralai/Mixtral-8x7B-Instruct-v0.1",
            "Qwen/Qwen2.5-72B-Instruct-Turbo",
        ],
        pricing_url: "https://www.together.ai/pricing",
        requires_api_key: true,
        api_key_env_var: "TOGETHER_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "perplexity",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "Perplexity",
        base_url: "https://api.perplexity.ai",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Streaming,
            Capability::OpenAICompatible,
        ],
        default_models: &[
            "llama-3.1-sonar-large-128k-online",
            "llama-3.1-sonar-small-128k-online",
            "llama-3.1-sonar-large-128k-chat",
            "llama-3.1-sonar-small-128k-chat",
        ],
        pricing_url: "https://www.perplexity.ai/pricing",
        requires_api_key: true,
        api_key_env_var: "PERPLEXITY_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "openrouter",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::ImageGeneration,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::Gateway,
            Capability::OpenAICompatible,
        ],
        default_models: &[
            "inclusionai/ling-3.0-flash-vl:free",
            "google/gemini-flash-1.5",
            "anthropic/claude-3.5-sonnet",
            "openai/gpt-4o",
            "meta-llama/llama-3.1-405b-instruct",
            "qwen/qwen-2.5-72b-instruct",
        ],
        pricing_url: "https://openrouter.ai/pricing",
        requires_api_key: true,
        api_key_env_var: "OPENROUTER_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "fireworks",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "Fireworks AI",
        base_url: "https://api.fireworks.ai/inference/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::ImageGeneration,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::OpenAICompatible,
            Capability::FineTuning,
        ],
        default_models: &[
            "accounts/fireworks/models/llama-v3p3-70b-instruct",
            "accounts/fireworks/models/llama-v3p1-70b-instruct",
            "accounts/fireworks/models/mixtral-8x7b-instruct",
            "accounts/fireworks/models/firefunction-v2",
        ],
        pricing_url: "https://fireworks.ai/pricing",
        requires_api_key: true,
        api_key_env_var: "FIREWORKS_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "replicate",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,

        display_name: "Replicate",
        base_url: "https://api.replicate.com/v1",
        models_endpoint: "/models",
        auth_header_format: AuthHeaderFormat::Bearer,
        capabilities: &[
            Capability::Chat,
            Capability::ImageGeneration,
            Capability::AudioTranscription,
            Capability::AudioGeneration,
            Capability::Gateway,
        ],
        default_models: &[
            "meta/llama-3.1-70b-instruct",
            "meta/llama-3.1-8b-instruct",
            "mistralai/mixtral-8x7b-instruct-v0.1",
            "black-forest-labs/flux-schnell",
            "stability-ai/sdxl",
        ],
        pricing_url: "https://replicate.com/pricing",
        requires_api_key: true,
        api_key_env_var: "REPLICATE_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "ollama",
        display_name: "Ollama (local)",
        base_url: "http://localhost:11434/v1",
        models_endpoint: "/models",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: true,
        auth_header_format: AuthHeaderFormat::None,
        capabilities: &[
            Capability::Chat,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::OpenAICompatible,
        ],
        default_models: &["llama3.1", "qwen2.5", "mistral"],
        pricing_url: "https://ollama.com",
        requires_api_key: false,
        api_key_env_var: "",
        context_window: 131_072,
    },
    Provider {
        name: "lmstudio",
        display_name: "LM Studio (local)",
        base_url: "http://localhost:1234/v1",
        models_endpoint: "/models",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: true,
        auth_header_format: AuthHeaderFormat::None,
        capabilities: &[
            Capability::Chat,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::OpenAICompatible,
        ],
        default_models: &["local-model"],
        pricing_url: "https://lmstudio.ai",
        requires_api_key: false,
        api_key_env_var: "",
        context_window: 131_072,
    },
    Provider {
        name: "vllm",
        display_name: "vLLM (local router)",
        base_url: "http://localhost:8000/v1",
        models_endpoint: "/models",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: true,
        auth_header_format: AuthHeaderFormat::None,
        capabilities: &[
            Capability::Chat,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::OpenAICompatible,
        ],
        default_models: &["meta-llama/Llama-3.1-8B-Instruct"],
        pricing_url: "https://docs.vllm.ai",
        requires_api_key: false,
        api_key_env_var: "",
        context_window: 131_072,
    },
    Provider {
        name: "localai",
        display_name: "LocalAI (local)",
        base_url: "http://localhost:8080/v1",
        models_endpoint: "/models",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: true,
        auth_header_format: AuthHeaderFormat::None,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::OpenAICompatible,
        ],
        default_models: &["llama3.1"],
        pricing_url: "https://localai.io",
        requires_api_key: false,
        api_key_env_var: "",
        context_window: 131_072,
    },
    Provider {
        name: "litellm",
        display_name: "LiteLLM (local router)",
        base_url: "http://localhost:4000/v1",
        models_endpoint: "/models",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: true,
        auth_header_format: AuthHeaderFormat::None,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::Gateway,
            Capability::OpenAICompatible,
        ],
        default_models: &["gpt-4o"],
        pricing_url: "https://docs.litellm.ai",
        requires_api_key: false,
        api_key_env_var: "LITELLM_API_KEY",
        context_window: 128_000,
    },
    Provider {
        name: "llamacpp",
        display_name: "llama.cpp (local)",
        base_url: "http://localhost:8080/v1",
        models_endpoint: "/models",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: true,
        auth_header_format: AuthHeaderFormat::None,
        capabilities: &[
            Capability::Chat,
            Capability::ToolCalling,
            Capability::Streaming,
            Capability::OpenAICompatible,
        ],
        default_models: &["local-model"],
        pricing_url: "https://github.com/ggml-org/llama.cpp",
        requires_api_key: false,
        api_key_env_var: "",
        context_window: 131_072,
    },
    Provider {
        name: "azure",
        display_name: "Azure OpenAI",
        base_url: "https://{resource}.openai.azure.com",
        models_endpoint: "/openai/models?api-version=2024-02-01",
        wire_format: WireFormat::OpenAi,
        alt_key_env_var: None,
        is_local: false,
        auth_header_format: AuthHeaderFormat::ApiKey,
        capabilities: &[
            Capability::Chat,
            Capability::Embeddings,
            Capability::Vision,
            Capability::ToolCalling,
            Capability::Streaming,
        ],
        default_models: &["gpt-4o"],
        pricing_url: "https://azure.microsoft.com/pricing/details/cognitive-services/openai-service/",
        requires_api_key: true,
        api_key_env_var: "AZURE_OPENAI_API_KEY",
        context_window: 128_000,
    },
];

/// Returns a provider by its internal name (case-insensitive).
pub fn provider_by_name(name: &str) -> Option<&'static Provider> {
    KNOWN_PROVIDERS
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

/// Resolve a preset by its canonical name or one of its aliases.
///
/// `zen` and `opencode-zen` are the old spellings of `opencode-console`. They
/// are accepted at config and CLI boundaries, but the canonical name is always
/// written back so a receipt has one identity per preset.
pub fn resolve_alias(name: &str) -> Option<&'static Provider> {
    let name = name.trim();
    if let Some(provider) = provider_by_name(name) {
        return Some(provider);
    }
    PRESET_EXTRAS
        .iter()
        .find(|extra| {
            extra
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(name))
        })
        .and_then(|extra| provider_by_name(extra.name))
}

/// The extra facts a preset carries, when it carries any.
///
/// Aliases resolve to their canonical preset, so `extras_for("ZEN")` is the
/// Console row, not `None`.
pub fn extras_for(name: &str) -> Option<&'static PresetExtras> {
    let canonical = resolve_alias(name).map(|provider| provider.name);
    PRESET_EXTRAS
        .iter()
        .find(|extra| extra.name.eq_ignore_ascii_case(name.trim()) || canonical == Some(extra.name))
}

/// The keyring account a preset's credential is stored under.
///
/// The two OpenCode lanes share one slot on purpose: two slots would let a
/// person store different keys and have them swap lanes silently.
pub fn credential_slot(name: &str) -> &str {
    extras_for(name)
        .map(|extra| extra.credential_slot)
        .unwrap_or_else(|| {
            resolve_alias(name)
                .map(|provider| provider.name)
                .unwrap_or(name)
        })
}

/// How this preset bills. Unknown names are pay-as-you-go by default: that is
/// the ordinary shape of a first-party API key.
pub fn billing_for(name: &str) -> Billing {
    extras_for(name)
        .map(|extra| extra.billing)
        .unwrap_or(Billing::Payg)
}

/// Plans and their allowances for a preset, empty when it has no plan ladder.
pub fn plans_for(name: &str) -> &'static [PlanMetadata] {
    extras_for(name).map(|extra| extra.plans).unwrap_or(&[])
}

/// Headers a preset needs beyond the credential.
pub fn required_headers(name: &str) -> &'static [RequiredHeader] {
    extras_for(name).map(|extra| extra.headers).unwrap_or(&[])
}

/// A usage-check endpoint for an included-allowance plan, when one exists.
pub fn usage_endpoint(name: &str) -> Option<&'static str> {
    extras_for(name).and_then(|extra| extra.usage_endpoint)
}

/// Whether a model id is a deprecated spelling that must not be offered.
pub fn is_deprecated_model(id: &str) -> bool {
    let id = id.trim().to_ascii_lowercase();
    let tail = id.rsplit('/').next().unwrap_or(&id);
    DEPRECATED_MODELS.iter().any(|deprecated| {
        id == *deprecated || tail == *deprecated || tail.starts_with(&format!("{deprecated}:"))
    })
}

/// Returns the default context window for a model, if it is listed in any
/// provider's default model list.
pub fn context_window_for(model: &str) -> Option<u32> {
    KNOWN_PROVIDERS
        .iter()
        .find(|p| p.default_models.contains(&model))
        .map(|p| p.context_window)
}

/// Returns all providers that support a given capability.
pub fn providers_with_capability(cap: Capability) -> Vec<&'static Provider> {
    KNOWN_PROVIDERS
        .iter()
        .filter(|p| p.has_capability(cap))
        .collect()
}

/// Returns all provider names as a slice of strings.
pub fn provider_names() -> Vec<&'static str> {
    KNOWN_PROVIDERS.iter().map(|p| p.name).collect()
}

/// Returns all provider display names as a slice of strings.
pub fn provider_display_names() -> Vec<&'static str> {
    KNOWN_PROVIDERS.iter().map(|p| p.display_name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_known_providers_not_empty() {
        assert!(!KNOWN_PROVIDERS.is_empty());
    }

    #[test]
    fn test_provider_by_name_found() {
        let provider = provider_by_name("openai").expect("openai should exist");
        assert_eq!(provider.name, "openai");
        assert_eq!(provider.display_name, "OpenAI");
    }

    #[test]
    fn test_provider_by_name_case_insensitive() {
        let provider = provider_by_name("OPENAI").expect("openai should exist");
        assert_eq!(provider.name, "openai");
    }

    #[test]
    fn test_provider_by_name_not_found() {
        assert!(provider_by_name("nonexistent").is_none());
    }

    #[test]
    fn test_all_providers_have_unique_names() {
        let mut names = std::collections::HashSet::new();
        for p in KNOWN_PROVIDERS {
            assert!(names.insert(p.name), "duplicate provider name: {}", p.name);
        }
    }

    #[test]
    fn test_all_providers_have_base_url() {
        for p in KNOWN_PROVIDERS {
            assert!(
                !p.base_url.is_empty(),
                "provider {} has empty base_url",
                p.name
            );
            assert!(
                p.base_url.starts_with("https://")
                    || (p.is_local && p.base_url.starts_with("http://localhost")),
                "provider {} base_url must be https, or loopback http for a local provider",
                p.name
            );
        }
    }

    #[test]
    fn test_all_providers_have_models_endpoint() {
        for p in KNOWN_PROVIDERS {
            assert!(
                !p.models_endpoint.is_empty(),
                "provider {} has empty models_endpoint",
                p.name
            );
            assert!(
                p.models_endpoint.starts_with('/'),
                "provider {} models_endpoint must start with /",
                p.name
            );
        }
    }

    #[test]
    fn test_all_providers_have_default_models() {
        for p in KNOWN_PROVIDERS {
            assert!(
                !p.default_models.is_empty(),
                "provider {} has no default models",
                p.name
            );
        }
    }

    #[test]
    fn test_all_providers_have_pricing_url() {
        for p in KNOWN_PROVIDERS {
            assert!(
                !p.pricing_url.is_empty(),
                "provider {} has empty pricing_url",
                p.name
            );
            assert!(
                p.pricing_url.starts_with("https://"),
                "provider {} pricing_url must be https",
                p.name
            );
        }
    }

    #[test]
    fn test_all_providers_have_api_key_env_var() {
        for p in KNOWN_PROVIDERS {
            if p.requires_api_key {
                assert!(
                    !p.api_key_env_var.is_empty(),
                    "provider {} requires API key but has no env var",
                    p.name
                );
            }
        }
    }

    #[test]
    fn test_provider_models_url() {
        let provider = provider_by_name("openai").unwrap();
        assert_eq!(provider.models_url(), "https://api.openai.com/v1/models");
    }

    #[test]
    fn test_provider_has_capability() {
        let provider = provider_by_name("openai").unwrap();
        assert!(provider.has_capability(Capability::Chat));
        assert!(provider.has_capability(Capability::Vision));
        assert!(!provider.has_capability(Capability::Gateway));
    }

    #[test]
    fn test_providers_with_capability() {
        let chat_providers = providers_with_capability(Capability::Chat);
        assert!(!chat_providers.is_empty());
        for p in chat_providers {
            assert!(p.has_capability(Capability::Chat));
        }
    }

    #[test]
    fn test_auth_header_format() {
        let provider = provider_by_name("openai").unwrap();
        assert_eq!(provider.auth_header_format.header_name(), "Authorization");
        assert_eq!(provider.auth_header_format.value_prefix(), "Bearer ");
        assert_eq!(
            provider.auth_header_value("test-token"),
            "Bearer test-token"
        );
    }

    #[test]
    fn test_provider_display_names() {
        let names = provider_display_names();
        assert!(names.contains(&"OpenAI"));
        assert!(names.contains(&"Anthropic"));
        assert!(names.contains(&"DeepSeek"));
    }

    #[test]
    fn test_expected_provider_count() {
        // The standard catalogue: hosted providers plus the local routers people
        // actually run. Adding a preset is a deliberate change to this number.
        assert_eq!(KNOWN_PROVIDERS.len(), 23);
    }

    #[test]
    fn anthropic_base_url_does_not_duplicate_the_api_version() {
        let anthropic = provider_by_name("anthropic").unwrap();
        assert_eq!(anthropic.base_url, "https://api.anthropic.com");
        assert_eq!(anthropic.models_endpoint, "/v1/models");
        assert_eq!(
            anthropic.models_url(),
            "https://api.anthropic.com/v1/models"
        );
        assert_eq!(
            anthropic.default_models.first().copied(),
            Some("claude-sonnet-4-5")
        );
    }

    #[test]
    fn opencode_and_command_code_presets_have_the_documented_shapes() {
        for name in ["opencode-console", "opencode-go", "command-code"] {
            let preset = provider_by_name(name).unwrap();
            assert_eq!(preset.wire_format, WireFormat::OpenAi);
            assert_eq!(preset.auth_header_format, AuthHeaderFormat::Bearer);
            assert!(preset.has_capability(Capability::Gateway));
            assert!(preset.has_capability(Capability::OpenAICompatible));
        }
        let console = provider_by_name("opencode-console").unwrap();
        assert_eq!(console.base_url, "https://opencode.ai/inference");
        assert_eq!(console.models_endpoint, "/v1/models");
        assert_eq!(
            console.models_url(),
            "https://opencode.ai/inference/v1/models"
        );
        assert_eq!(console.api_key_env_var, "OPENCODE_API_KEY");
        let go = provider_by_name("opencode-go").unwrap();
        assert_eq!(go.base_url, "https://opencode.ai/inference/go");
        assert_eq!(go.models_endpoint, "/v1/models");
        assert_eq!(go.api_key_env_var, "OPENCODE_API_KEY");
        let command_code = provider_by_name("command-code").unwrap();
        assert_eq!(
            command_code.base_url,
            "https://api.commandcode.ai/provider/v1"
        );
        assert_eq!(command_code.models_endpoint, "/models");
        assert_eq!(command_code.api_key_env_var, "CMD_API_KEY");
        assert_eq!(command_code.alt_key_env_var, Some("COMMAND_CODE_API_KEY"));
    }

    #[test]
    fn aliases_point_at_the_console_preset_only() {
        for alias in ["zen", "opencode-zen", "OPENCODE-CONSOLE"] {
            assert_eq!(
                resolve_alias(alias).map(|preset| preset.name),
                Some("opencode-console"),
                "{alias} must resolve to the Console lane"
            );
        }
        assert!(resolve_alias("opencode-go").is_some());
        assert!(resolve_alias("nope").is_none());
    }

    #[test]
    fn shared_credential_slot_and_plan_metadata_are_explicit() {
        assert_eq!(credential_slot("opencode-console"), "opencode");
        assert_eq!(credential_slot("opencode-go"), "opencode");
        assert_eq!(credential_slot("command-code"), "command_code");
        assert_eq!(credential_slot("ZEN"), "opencode");
        assert_eq!(credential_slot(" OpenCode-Zen "), "opencode");
        assert_eq!(credential_slot("OPENAI"), "openai");
        assert_eq!(billing_for("opencode-console"), Billing::Payg);
        assert_eq!(billing_for("opencode-go"), Billing::IncludedUsage);
        assert_eq!(billing_for("command-code"), Billing::Payg);
        assert_eq!(billing_for("mistral"), Billing::Payg);
        assert_eq!(billing_for("zen"), Billing::Payg);
        assert_eq!(
            extras_for("mistral").map(|extra| extra.billing),
            Some(Billing::Payg)
        );
        assert_eq!(
            extras_for("OPENCODE-ZEN").map(|extra| extra.name),
            Some("opencode-console")
        );
        assert_eq!(plans_for("opencode-go").len(), 3);
        let names: Vec<_> = plans_for("opencode-go")
            .iter()
            .map(|plan| plan.name)
            .collect();
        assert_eq!(names, ["go", "go-plus", "go-teams"]);
        assert_eq!(
            usage_endpoint("opencode-go"),
            Some("/inference/go/v1/usage")
        );
        assert!(usage_endpoint("opencode-console").is_none());
    }

    #[test]
    fn required_headers_distinguish_session_and_zdr() {
        let go = required_headers("opencode-go");
        assert_eq!(go.len(), 1);
        assert_eq!(go[0].name, "x-opencode-session");
        assert!(go[0].from_session_id);
        assert!(!go[0].optional);
        assert!(required_headers("opencode-console").is_empty());
        let zdr = required_headers("command-code");
        assert_eq!(zdr[0].name, "x-cmd-zdr");
        assert!(zdr[0].optional);
        assert!(!zdr[0].from_session_id);
    }

    #[test]
    fn deprecated_mistral_ids_are_filtered_but_current_ones_are_not() {
        let mistral = provider_by_name("mistral").unwrap();
        for id in mistral.default_models {
            assert!(!is_deprecated_model(id), "{id} is in the current catalogue");
        }
        for id in [
            "mistral-large-latest",
            "mistral-medium-latest",
            "MISTRAL-TINY",
            "openrouter/mistral-large-latest",
            "open-mixtral-8x7b",
        ] {
            assert!(is_deprecated_model(id), "{id} should be filtered");
        }
        assert!(!is_deprecated_model("mistral-large-4-0"));
        assert!(!is_deprecated_model("mistral-small-latest"));
        assert!(!is_deprecated_model("ministral-8b-latest"));
    }

    #[test]
    fn test_serialize_provider() {
        let provider = provider_by_name("openai").unwrap();
        let json = serde_json::to_string(provider).expect("should serialize");
        assert!(json.contains("openai"));
        assert!(json.contains("OpenAI"));
        assert!(json.contains("gpt-4o"));
    }
}
