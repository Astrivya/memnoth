/// A provider configuration entry with secure API key storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// Unique identifier for this provider configuration
    pub name: String,
    /// Display name for the provider
    pub display_name: String,
    /// Base URL for the provider's API
    pub base_url: String,
    /// API key reference (stored securely via CredentialStore, not in this struct)
    #[serde(skip)]
    pub api_key: Option<String>,
    /// Cached list of available models
    #[serde(default)]
    pub models_cache: Vec<String>,
    /// When the models cache was last updated (Unix timestamp)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models_cache_updated: Option<i64>,
    /// Whether this provider is enabled
    pub enabled: bool,
    /// Provider kind (e.g., "anthropic", "openai", "custom")
    pub kind: String,
    /// Model list endpoint (relative to base_url)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models_endpoint: Option<String>,
}
/// The on-disk shape of `providers.toml`: one `[[providers]]` table per entry.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ProviderConfigFile {
    #[serde(default)]
    providers: Vec<ProviderConfig>,
}
/// Known provider presets with default configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnownProvider {
    /// Internal identifier
    pub id: String,
    /// Display name
    pub name: String,
    /// Provider kind
    pub kind: String,
    /// Default base URL
    pub base_url: String,
    /// Model list endpoint (relative to base_url)
    pub models_endpoint: Option<String>,
    /// Whether this is a custom/user-added provider
    #[serde(default)]
    pub is_custom: bool,
}
/// Manager for provider configurations with secure credential storage
pub struct ProviderConfigManager {
    credential_store: MultiCredentialStore,
    config_path: PathBuf,
}
impl ProviderConfigManager {
    /// Create a new provider config manager
    pub async fn new() -> Result<Self> {
        let config_dir = ensure_config_dir()?;
        let config_path = config_dir.join("providers.toml");
        let credential_store = MultiCredentialStore::default().await?;

        Ok(Self {
            credential_store,
            config_path,
        })
    }

    /// Create a new provider config manager with a custom credential store
    pub fn with_store(credential_store: MultiCredentialStore, config_path: PathBuf) -> Self {
        Self {
            credential_store,
            config_path,
        }
    }

    /// Get the credential store
    pub fn credential_store(&self) -> &MultiCredentialStore {
        &self.credential_store
    }

    /// Load all provider configurations from disk
    pub fn load_configs(&self) -> Result<Vec<ProviderConfig>> {
        if !self.config_path.exists() {
            return Ok(Vec::new());
        }

        let content = std::fs::read_to_string(&self.config_path)
            .with_context(|| format!("failed to read {}", self.config_path.display()))?;

        // TOML has no top-level array: the file is `[[providers]]` tables. An
        // empty file is an empty list, not a parse error.
        if content.trim().is_empty() {
            return Ok(Vec::new());
        }
        let file: ProviderConfigFile = toml::from_str(&content)
            .with_context(|| format!("failed to parse {}", self.config_path.display()))?;

        Ok(file.providers)
    }

    /// Save all provider configurations to disk
    pub fn save_configs(&self, configs: &[ProviderConfig]) -> Result<()> {
        if let Some(parent) = self.config_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }

        let file = ProviderConfigFile {
            providers: configs.to_vec(),
        };
        let content = toml::to_string_pretty(&file).context("cannot serialize provider configs")?;
        std::fs::write(&self.config_path, content)
            .with_context(|| format!("cannot write {}", self.config_path.display()))
    }

    /// Get a provider configuration by name
    pub fn get_config(&self, name: &str) -> Result<Option<ProviderConfig>> {
        let configs = self.load_configs()?;
        Ok(configs.into_iter().find(|c| c.name == name))
    }

    /// Get a provider configuration by name with API key loaded from secure storage
    pub async fn get_config_with_key(&self, name: &str) -> Result<Option<ProviderConfig>> {
        let mut config = self.get_config(name)?;
        if let Some(ref mut c) = config {
            let key_name = format!("provider.{}.api_key", c.name);
            if let Ok(Some(key)) = self.credential_store.get(&key_name).await {
                c.api_key = Some(key);
            }
        }
        Ok(config)
    }

    /// Add or update a provider configuration
    pub async fn upsert_config(&self, mut config: ProviderConfig) -> Result<()> {
        let mut configs = self.load_configs()?;

        // Store API key securely if provided
        if let Some(api_key) = config.api_key.take() {
            let key_name = format!("provider.{}.api_key", config.name);
            self.credential_store
                .set(&key_name, api_key)
                .await
                .with_context(|| format!("failed to store API key for {}", config.name))?;
        }

        // Update or add
        if let Some(existing) = configs.iter_mut().find(|c| c.name == config.name) {
            *existing = config;
        } else {
            configs.push(config);
        }

        self.save_configs(&configs)
    }

    /// Delete a provider configuration and its API key
    pub async fn delete_config(&self, name: &str) -> Result<bool> {
        let mut configs = self.load_configs()?;
        let initial_len = configs.len();
        configs.retain(|c| c.name != name);

        if configs.len() < initial_len {
            let key_name = format!("provider.{}.api_key", name);
            let _ = self.credential_store.delete(&key_name).await;
            self.save_configs(&configs)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// List all provider configurations (without API keys)
    pub fn list_configs(&self) -> Result<Vec<ProviderConfig>> {
        self.load_configs()
    }

    /// Set the API key for a provider
    pub async fn set_api_key(&self, name: &str, api_key: String) -> Result<()> {
        let key_name = format!("provider.{}.api_key", name);
        self.credential_store
            .set(&key_name, api_key)
            .await
            .with_context(|| format!("failed to store API key for {}", name))
    }

    /// Get the API key for a provider
    pub async fn get_api_key(&self, name: &str) -> Result<Option<String>> {
        let key_name = format!("provider.{}.api_key", name);
        self.credential_store
            .get(&key_name)
            .await
            .with_context(|| format!("failed to get API key for {}", name))
    }

    /// Delete the API key for a provider
    pub async fn delete_api_key(&self, name: &str) -> Result<()> {
        let key_name = format!("provider.{}.api_key", name);
        self.credential_store
            .delete(&key_name)
            .await
            .with_context(|| format!("failed to delete API key for {}", name))
    }

    /// Update the models cache for a provider
    pub async fn update_models_cache(&self, name: &str, _models: Vec<String>) -> Result<()> {
        let mut configs = self.load_configs()?;
        if let Some(config) = configs.iter_mut().find(|c| c.name == name) {
            config.models_cache = _models;
            config.models_cache_updated = Some(Utc::now().timestamp());
            self.save_configs(&configs)?;
        }
        Ok(())
    }

    /// Enable or disable a provider
    pub async fn set_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        let mut configs = self.load_configs()?;
        if let Some(config) = configs.iter_mut().find(|c| c.name == name) {
            config.enabled = enabled;
            self.save_configs(&configs)?;
        }
        Ok(())
    }
}
