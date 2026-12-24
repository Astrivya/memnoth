use super::*;
use tempfile::TempDir;

#[tokio::test]
async fn test_provider_config_manager() {
    let temp_dir = TempDir::new().unwrap();
    let config_path = temp_dir.path().join("providers.toml");
    let credential_store = MultiCredentialStore::new(vec![memnoth_auth::CredentialStore::File(
        memnoth_auth::FileCredentialStore::at_path(temp_dir.path().join("credentials"))
            .await
            .unwrap(),
    )]);
    let manager = ProviderConfigManager::with_store(credential_store, config_path);

    let config = ProviderConfig {
        name: "test-provider".to_string(),
        display_name: "Test Provider".to_string(),
        base_url: "https://api.example.com/v1".to_string(),
        api_key: None,
        models_cache: vec!["model-1".to_string(), "model-2".to_string()],
        models_cache_updated: Some(Utc::now().timestamp()),
        enabled: true,
        kind: "openai".to_string(),
        models_endpoint: Some("/models".to_string()),
    };

    // Test upsert
    manager.upsert_config(config.clone()).await.unwrap();

    // Test load
    let loaded = manager.get_config("test-provider").unwrap().unwrap();
    assert_eq!(loaded.name, "test-provider");
    assert_eq!(loaded.base_url, "https://api.example.com/v1");
    assert_eq!(loaded.models_cache.len(), 2);

    // Test API key storage
    manager
        .set_api_key("test-provider", "sk-test123".to_string())
        .await
        .unwrap();
    let key = manager.get_api_key("test-provider").await.unwrap();
    assert_eq!(key, Some("sk-test123".to_string()));

    // Test get with key
    let with_key = manager
        .get_config_with_key("test-provider")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(with_key.api_key, Some("sk-test123".to_string()));

    // Test delete
    let deleted = manager.delete_config("test-provider").await.unwrap();
    assert!(deleted);
    assert!(manager.get_config("test-provider").unwrap().is_none());
}

#[test]
fn test_known_providers() {
    let providers = known_providers();
    assert!(!providers.is_empty());

    // Check Anthropic exists
    let anthropic = providers.iter().find(|p| p.id == "anthropic").unwrap();
    assert_eq!(anthropic.kind, "anthropic");
    assert_eq!(anthropic.base_url, "https://api.anthropic.com");

    // Check OpenAI exists
    let openai = providers.iter().find(|p| p.id == "openai").unwrap();
    assert_eq!(openai.kind, "openai");
    assert_eq!(openai.base_url, "https://api.openai.com/v1");

    // Check custom provider
    let custom = providers.iter().find(|p| p.id == "custom").unwrap();
    assert!(custom.is_custom);
}

#[test]
fn test_create_provider_config() {
    let providers = known_providers();
    let known = providers
        .iter()
        .find(|provider| provider.id == "anthropic")
        .expect("Anthropic is in the shared registry");
    let config = create_provider_config(known, Some("my-anthropic".to_string()));
    assert_eq!(config.name, "my-anthropic");
    assert_eq!(config.display_name, "Anthropic");
    assert_eq!(config.kind, "anthropic");
    assert!(config.enabled);
}

#[test]
fn known_providers_come_from_the_registry_without_drift() {
    let providers = known_providers();
    assert_eq!(
        providers.len(),
        memnoth_provider_registry::KNOWN_PROVIDERS.len() + 1
    );
    for preset in memnoth_provider_registry::KNOWN_PROVIDERS {
        let known = providers
            .iter()
            .find(|provider| provider.id == preset.name)
            .expect("every registry preset is projected");
        assert_eq!(known.base_url, preset.base_url);
        assert_eq!(known.kind, preset.wire_format.name());
        assert_eq!(
            known.models_endpoint.as_deref(),
            Some(preset.models_endpoint)
        );
    }
    let anthropic = providers.iter().find(|p| p.id == "anthropic").unwrap();
    assert_eq!(anthropic.base_url, "https://api.anthropic.com");
    assert_eq!(
        chat_url(&create_provider_config(anthropic, None)),
        "https://api.anthropic.com/v1/messages"
    );
}

#[test]
fn test_urls() {
    let config = ProviderConfig {
        name: "test".to_string(),
        display_name: "Test".to_string(),
        base_url: "https://api.example.com/v1".to_string(),
        api_key: None,
        models_cache: vec![],
        models_cache_updated: None,
        enabled: true,
        kind: "openai".to_string(),
        models_endpoint: Some("/models".to_string()),
    };

    assert_eq!(
        models_url(&config),
        Some("https://api.example.com/v1/models".to_string())
    );
    assert_eq!(
        chat_url(&config),
        "https://api.example.com/v1/chat/completions".to_string()
    );

    // Anthropic's base is the origin, not an already-versioned `/v1`.
    let mut anthro = config.clone();
    anthro.kind = "anthropic".to_string();
    anthro.base_url = "https://api.anthropic.com".to_string();
    assert_eq!(
        chat_url(&anthro),
        "https://api.anthropic.com/v1/messages".to_string()
    );

    // Ollama
    let mut ollama = config.clone();
    ollama.kind = "ollama".to_string();
    ollama.base_url = "http://localhost:11434".to_string();
    assert_eq!(
        chat_url(&ollama),
        "http://localhost:11434/api/chat".to_string()
    );
}
