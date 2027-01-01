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
    assert_eq!(KNOWN_PROVIDERS.len(), 25);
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
fn meta_and_nvidia_presets_have_the_documented_shapes() {
    let meta = resolve_alias("muse").expect("muse alias");
    assert_eq!(meta.name, "meta");
    assert_eq!(meta.display_name, "Meta Model API");
    assert_eq!(meta.base_url, "https://api.meta.ai/v1");
    assert_eq!(meta.models_endpoint, "/models");
    assert_eq!(meta.wire_format, WireFormat::OpenAi);
    assert_eq!(meta.auth_header_format, AuthHeaderFormat::Bearer);
    assert_eq!(meta.api_key_env_var, "MODEL_API_KEY");
    assert_eq!(meta.context_window, 1_048_576);
    assert_eq!(meta.default_models[0], "muse-wonder-1.0");
    assert!(meta.has_capability(Capability::Vision));
    assert!(meta.has_capability(Capability::ToolCalling));
    assert!(meta.has_capability(Capability::OpenAICompatible));
    let nvidia = resolve_alias("nim").expect("nim alias");
    assert_eq!(nvidia.name, "nvidia");
    assert_eq!(nvidia.display_name, "NVIDIA NIM");
    assert_eq!(nvidia.base_url, "https://integrate.api.nvidia.com/v1");
    assert_eq!(nvidia.models_endpoint, "/models");
    assert_eq!(nvidia.api_key_env_var, "NVIDIA_API_KEY");
    assert_eq!(nvidia.wire_format, WireFormat::OpenAi);
    assert!(nvidia.has_capability(Capability::Embeddings));
    assert!(nvidia.has_capability(Capability::ToolCalling));
    assert!(nvidia.has_capability(Capability::Streaming));
    assert!(nvidia.has_capability(Capability::OpenAICompatible));
}

#[test]
fn test_serialize_provider() {
    let provider = provider_by_name("openai").unwrap();
    let json = serde_json::to_string(provider).expect("should serialize");
    assert!(json.contains("openai"));
    assert!(json.contains("OpenAI"));
    assert!(json.contains("gpt-4o"));
}
