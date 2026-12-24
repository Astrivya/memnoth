/// Get the list of known providers with default configurations.
///
/// This used to be a second hand-maintained list beside
/// `memnoth-provider-registry::KNOWN_PROVIDERS`, and it had already drifted
/// (it called Anthropic `.../v1` while the runtime appended `/v1/messages`).
/// The registry is now the only source; the custom endpoint is the one row that
/// is not a preset, so it is appended here.
pub fn known_providers() -> Vec<KnownProvider> {
    let mut providers: Vec<KnownProvider> = memnoth_provider_registry::KNOWN_PROVIDERS
        .iter()
        .map(|preset| KnownProvider {
            id: preset.name.to_string(),
            name: preset.display_name.to_string(),
            kind: preset.wire_format.name().to_string(),
            base_url: preset.base_url.to_string(),
            models_endpoint: Some(preset.models_endpoint.to_string()),
            is_custom: false,
        })
        .collect();
    providers.push(KnownProvider {
        id: "custom".to_string(),
        name: "Custom OpenAI-Compatible".to_string(),
        kind: "openai".to_string(),
        base_url: String::new(),
        models_endpoint: Some("/models".to_string()),
        is_custom: true,
    });
    providers
}
/// Build the full models URL for a provider
pub fn models_url(config: &ProviderConfig) -> Option<String> {
    config.models_endpoint.as_ref().map(|endpoint| {
        let base = config.base_url.trim_end_matches('/');
        let endpoint = endpoint.trim_start_matches('/');
        format!("{}/{}", base, endpoint)
    })
}
/// Build the chat completions URL for a provider
pub fn chat_url(config: &ProviderConfig) -> String {
    let base = config.base_url.trim_end_matches('/');
    match config.kind.as_str() {
        "anthropic" => format!("{}/v1/messages", base),
        "ollama" => format!("{}/api/chat", base),
        _ => format!("{}/chat/completions", base), // OpenAI-compatible
    }
}
