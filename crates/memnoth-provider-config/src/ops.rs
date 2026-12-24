/// Create a ProviderConfig from a KnownProvider
pub fn create_provider_config(known: &KnownProvider, name: Option<String>) -> ProviderConfig {
    ProviderConfig {
        name: name.unwrap_or_else(|| known.id.clone()),
        display_name: known.name.clone(),
        base_url: known.base_url.clone(),
        api_key: None,
        models_cache: Vec::new(),
        models_cache_updated: None,
        enabled: true,
        kind: known.kind.clone(),
        models_endpoint: known.models_endpoint.clone(),
    }
}
