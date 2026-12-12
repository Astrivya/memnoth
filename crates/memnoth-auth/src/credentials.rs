//! Credential storage abstraction with OS keychain and file fallback.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::Arc;

use crate::{default_credentials_path, ensure_config_dir};

/// A stored credential entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredentialEntry {
    /// The credential value (API key, token, etc.)
    pub value: String,
    /// Optional metadata
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<HashMap<String, String>>,
    /// When this credential was stored (Unix timestamp)
    pub stored_at: i64,
}

impl CredentialEntry {
    pub fn new(value: String) -> Self {
        Self {
            value,
            metadata: None,
            stored_at: chrono::Utc::now().timestamp(),
        }
    }
}

/// The credential key `mn auth login` writes, and the only key an account-scoped
/// read may use.
///
/// Named once because it was not: `auth.rs` stores the key under `api_key`, and
/// four readers asked for a credential called `memnoth` — the *keyring service*
/// name, which is not a key and is never written. A signed-in machine therefore
/// looked signed out to `mn models`, `mn provider`'s managed slot, `mn setup`
/// and `mn feedback`, while `mn sync` in the same shell was authenticated.
pub const ACCOUNT_KEY: &str = "api_key";

fn nonblank_account_key(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// The account key this machine holds, if any. Whitespace-only counts as none.
///
/// Resolved in the order this crate documents — environment, OS keychain, file —
/// rather than file-only. `mn auth login` writes through a store that prefers the
/// keychain, so a machine whose keychain accepted the key had it there and nowhere
/// else: `mn sync` and `mn teams` looked in the file, found nothing, and reported
/// a signed-in machine as signed out while `mn auth status` in the same shell was
/// fine. The keychain read is blocking here because the callers that need this
/// most — the TUI's report thread and the sync queue — are not async.
pub fn account_key_sync() -> Option<String> {
    if let Some(value) = nonblank_account_key(std::env::var("MEMNOTH_API_KEY").ok()) {
        return Some(value);
    }

    if let Some(key) = KeyringCredentialStore::new("memnoth").get_blocking(ACCOUNT_KEY) {
        return Some(key);
    }

    get_credential_sync(ACCOUNT_KEY)
        .ok()
        .flatten()
        .and_then(|key| nonblank_account_key(Some(key)))
}

#[cfg(test)]
mod account_key_tests {
    use super::nonblank_account_key;

    #[test]
    fn account_key_env_values_are_trimmed() {
        assert_eq!(
            nonblank_account_key(Some("  account-key  ".into())),
            Some("account-key".into())
        );
    }

    #[test]
    fn blank_account_key_env_values_fall_through_to_stored_credentials() {
        assert_eq!(nonblank_account_key(Some("  \t".into())), None);
        assert_eq!(nonblank_account_key(None), None);
    }
}

/// Synchronously read a credential from the default credentials file.
/// This is a blocking alternative for contexts that cannot be async.
pub fn get_credential_sync(key: &str) -> anyhow::Result<Option<String>> {
    let path = default_credentials_path();
    if !path.exists() {
        return Ok(None);
    }
    let file = std::fs::File::open(&path)
        .with_context(|| format!("failed to open credentials file: {}", path.display()))?;
    let reader = std::io::BufReader::new(file);
    let entries: std::collections::HashMap<String, CredentialEntry> =
        serde_json::from_reader(reader).context("failed to parse credentials file")?;
    Ok(entries.get(key).map(|e| e.value.clone()))
}

/// Trait for credential storage backends.
///
/// Implementations must be thread-safe and handle concurrent access.
#[async_trait::async_trait]
pub trait CredentialStoreTrait: Send + Sync {
    /// Get a credential by key.
    async fn get(&self, key: &str) -> Result<Option<String>>;

    /// Store a credential.
    async fn set(&self, key: &str, value: String) -> Result<()>;

    /// Delete a credential.
    async fn delete(&self, key: &str) -> Result<()>;

    /// List all credential keys (without values).
    async fn list_keys(&self) -> Result<Vec<String>>;

    /// Check if a credential exists.
    async fn exists(&self, key: &str) -> Result<bool> {
        Ok(self.get(key).await?.is_some())
    }
}

/// Credential storage backend enum.
///
/// Provides a dyn-compatible way to use multiple credential stores.
#[derive(Clone)]
pub enum CredentialStore {
    Keyring(KeyringCredentialStore),
    File(FileCredentialStore),
}

impl CredentialStore {
    /// Get a credential by key.
    pub async fn get(&self, key: &str) -> Result<Option<String>> {
        match self {
            CredentialStore::Keyring(s) => s.get(key).await,
            CredentialStore::File(s) => s.get(key).await,
        }
    }

    /// Store a credential.
    pub async fn set(&self, key: &str, value: String) -> Result<()> {
        match self {
            CredentialStore::Keyring(s) => s.set(key, value).await,
            CredentialStore::File(s) => s.set(key, value).await,
        }
    }

    /// Delete a credential.
    pub async fn delete(&self, key: &str) -> Result<()> {
        match self {
            CredentialStore::Keyring(s) => s.delete(key).await,
            CredentialStore::File(s) => s.delete(key).await,
        }
    }

    /// List all credential keys (without values).
    pub async fn list_keys(&self) -> Result<Vec<String>> {
        match self {
            CredentialStore::Keyring(s) => s.list_keys().await,
            CredentialStore::File(s) => s.list_keys().await,
        }
    }

    /// Check if a credential exists.
    pub async fn exists(&self, key: &str) -> Result<bool> {
        Ok(self.get(key).await?.is_some())
    }
}

/// OS keychain credential store using the `keyring` crate.
///
/// Uses the system credential manager:
/// - macOS: Keychain
/// - Windows: Credential Manager
/// - Linux: Secret Service (libsecret/gnome-keyring/kwallet)
#[derive(Clone)]
pub struct KeyringCredentialStore {
    service: String,
}

impl KeyringCredentialStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    /// Default service name for memnoth CLI credentials.
    pub fn memnoth() -> Self {
        Self::new("memnoth-cli")
    }

    /// Read one credential without an executor.
    ///
    /// The keychain API underneath is blocking anyway; this is the same call the
    /// async `get` makes, without a runtime the report thread does not have.
    pub fn get_blocking(&self, key: &str) -> Option<String> {
        keyring::Entry::new(&self.service, key)
            .ok()?
            .get_password()
            .ok()
            .filter(|value| !value.trim().is_empty())
    }

    /// Write one credential without an executor, so synchronous callers
    /// (`MultiCredentialStore::set_sync`) can keep the keyring-first order
    /// instead of silently writing only the file.
    pub fn set_blocking(&self, key: &str, value: &str) -> Result<()> {
        let entry = keyring::Entry::new(&self.service, key)?;
        entry
            .set_password(value)
            .context("failed to set credential in keyring")
    }

    /// Delete one credential without an executor.
    pub fn delete_blocking(&self, key: &str) -> Result<()> {
        let entry = keyring::Entry::new(&self.service, key)?;
        entry
            .delete_credential()
            .context("failed to delete credential from keyring")
    }
}

#[async_trait::async_trait]
impl CredentialStoreTrait for KeyringCredentialStore {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        let entry = keyring::Entry::new(&self.service, key)?;
        match entry.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e).context("failed to get credential from keyring"),
        }
    }

    async fn set(&self, key: &str, value: String) -> Result<()> {
        let entry = keyring::Entry::new(&self.service, key)?;
        entry
            .set_password(&value)
            .context("failed to set credential in keyring")
    }

    async fn delete(&self, key: &str) -> Result<()> {
        let entry = keyring::Entry::new(&self.service, key)?;
        entry
            .delete_credential()
            .context("failed to delete credential from keyring")
    }

    async fn list_keys(&self) -> Result<Vec<String>> {
        // keyring crate doesn't support listing keys directly
        // Return empty list - callers should track keys themselves
        Ok(Vec::new())
    }
}

/// File-based credential store with secure permissions.
///
/// Stores credentials in ~/.memnoth/credentials as JSON. On Unix the file is
/// created `0600` *at creation* (before any secret byte is written) and the
/// store is the fallback behind the keyring. On Windows no ACL tightening or
/// verification is done from here: the file inherits its directory's ACL, so
/// it is only as private as `~/.memnoth` — exactly why the keyring is tried
/// first and this store should usually stay empty there.
/// `credential_file_state` in the CLI reports that honestly instead of
/// claiming verified permissions it never checked.
#[derive(Clone)]
pub struct FileCredentialStore {
    path: std::path::PathBuf,
    // In-memory cache for performance
    cache: Arc<tokio::sync::RwLock<HashMap<String, CredentialEntry>>>,
}

/// Write `entries` to `path` via a per-process temp file and rename.
///
/// On Unix the temp file is created with mode `0600` at creation and
/// tightened again before the first write, so no window exists in which
/// credential bytes sit in a world-readable file (the old flow created with
/// the umask default — typically `0644` — wrote the secrets, and only then
/// chmodded). The temp name carries the pid so concurrent processes do not
/// share one predictable staging path.
fn write_credentials_file(path: &Path, entries: &HashMap<String, CredentialEntry>) -> Result<()> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_path = path.with_extension(format!("tmp-{}-{nanos}", std::process::id()));
    {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&temp_path).with_context(|| {
            format!(
                "failed to create temp credentials file: {}",
                temp_path.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .context("failed to restrict temp credentials file")?;
        }
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, entries)
            .context("failed to serialize credentials")?;
        writer.flush().context("failed to flush credentials file")?;
    }
    fs::rename(&temp_path, path).context("failed to rename credentials file")?;
    Ok(())
}

impl FileCredentialStore {
    /// Create a new file credential store at the default location.
    pub async fn new() -> Result<Self> {
        let path = default_credentials_path();
        Self::at_path(path).await
    }

    /// Create a new file credential store at a custom path.
    pub async fn at_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        if path == default_credentials_path() {
            ensure_config_dir()?;
        }

        let store = Self {
            path,
            cache: Arc::new(tokio::sync::RwLock::new(HashMap::new())),
        };

        store.load().await?;
        Ok(store)
    }

    /// Read-only variant: open the store at the default location WITHOUT
    /// creating its directory. For diagnostics (`mn doctor`) that must not have
    /// side effects. `load()` already treats a missing file as empty, so no
    /// directory needs to exist to read it.
    pub async fn at_default_readonly() -> Result<Self> {
        let store = Self {
            path: default_credentials_path(),
            cache: Arc::new(tokio::sync::RwLock::new(HashMap::new())),
        };
        store.load().await?;
        Ok(store)
    }

    /// Load credentials from disk into memory.
    async fn load(&self) -> Result<()> {
        if !self.path.exists() {
            return Ok(());
        }

        let file = File::open(&self.path).context("failed to open credentials file")?;
        let reader = BufReader::new(file);
        let entries: HashMap<String, CredentialEntry> =
            serde_json::from_reader(reader).context("failed to parse credentials file")?;

        let mut cache = self.cache.write().await;
        *cache = entries;
        Ok(())
    }

    /// Persist credentials to disk with secure permissions.
    async fn persist(&self) -> Result<()> {
        let cache = self.cache.read().await;
        write_credentials_file(&self.path, &cache)
    }

    /// Get the credentials file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Synchronously get a credential from the file store.
    pub fn get_sync(&self, key: &str) -> Result<Option<String>> {
        if !self.path.exists() {
            return Ok(None);
        }
        let file = std::fs::File::open(&self.path).context("failed to open credentials file")?;
        let reader = std::io::BufReader::new(file);
        let entries: HashMap<String, CredentialEntry> =
            serde_json::from_reader(reader).context("failed to parse credentials file")?;
        Ok(entries.get(key).map(|e| e.value.clone()))
    }

    /// Synchronously set a credential in the file store.
    pub fn set_sync(&self, key: &str, value: String) -> Result<()> {
        let mut entries = if self.path.exists() {
            let file =
                std::fs::File::open(&self.path).context("failed to open credentials file")?;
            let reader = std::io::BufReader::new(file);
            serde_json::from_reader(reader).context("failed to parse credentials file")?
        } else {
            HashMap::new()
        };

        entries.insert(key.to_string(), CredentialEntry::new(value));
        write_credentials_file(&self.path, &entries)
    }

    /// Synchronously delete a credential from the file store.
    pub fn delete_sync(&self, key: &str) -> Result<()> {
        if !self.path.exists() {
            return Ok(());
        }
        let mut entries: HashMap<String, CredentialEntry> = {
            let file =
                std::fs::File::open(&self.path).context("failed to open credentials file")?;
            let reader = std::io::BufReader::new(file);
            serde_json::from_reader(reader).context("failed to parse credentials file")?
        };

        entries.remove(key);
        write_credentials_file(&self.path, &entries)
    }
}

#[async_trait::async_trait]
impl CredentialStoreTrait for FileCredentialStore {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        let cache = self.cache.read().await;
        Ok(cache.get(key).map(|e| e.value.clone()))
    }

    async fn set(&self, key: &str, value: String) -> Result<()> {
        let entry = CredentialEntry::new(value);
        {
            let mut cache = self.cache.write().await;
            cache.insert(key.to_string(), entry);
        }
        self.persist().await
    }

    async fn delete(&self, key: &str) -> Result<()> {
        {
            let mut cache = self.cache.write().await;
            cache.remove(key);
        }
        self.persist().await
    }

    async fn list_keys(&self) -> Result<Vec<String>> {
        let cache = self.cache.read().await;
        Ok(cache.keys().cloned().collect())
    }
}

/// Multi-store credential store that tries multiple backends in order.
///
/// Tries keyring first, then file. This is the recommended store for CLI use.
pub struct MultiCredentialStore {
    stores: Vec<CredentialStore>,
}

impl MultiCredentialStore {
    /// Create with default stores: keyring -> file.
    pub async fn default() -> Result<Self> {
        let keyring = CredentialStore::Keyring(KeyringCredentialStore::memnoth());
        let file = CredentialStore::File(FileCredentialStore::new().await?);

        Ok(Self {
            stores: vec![keyring, file],
        })
    }

    /// Create with custom stores in priority order (first = highest priority).
    pub fn new(stores: Vec<CredentialStore>) -> Self {
        Self { stores }
    }

    /// Get the underlying stores for inspection.
    pub fn stores(&self) -> &[CredentialStore] {
        &self.stores
    }
}

impl MultiCredentialStore {
    /// Get a credential by key - tries each store in priority order.
    pub async fn get(&self, key: &str) -> Result<Option<String>> {
        for store in &self.stores {
            if let Some(value) = store.get(key).await? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    /// Store a credential — keyring-first: the first store that accepts it
    /// is the only one written.
    ///
    /// This used to write to *every* store, so a key the OS keychain accepted
    /// was also copied into the plaintext file fallback — defeating the
    /// keyring for no reason — and an earlier version swallowed every error
    /// and reported "key stored" with a locked keychain and an unwritable
    /// file. The file copy now happens only when the keyring (or an earlier
    /// store) refused. Writing to none is a failure.
    pub async fn set(&self, key: &str, value: String) -> Result<()> {
        let mut first_error = None;
        for store in &self.stores {
            match store.set(key, value.clone()).await {
                Ok(()) => return Ok(()),
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        Err(first_error.unwrap_or_else(|| anyhow::anyhow!("no credential store is available")))
    }

    /// Delete a credential from all stores, failing only when none accepted
    /// the delete.
    pub async fn delete(&self, key: &str) -> Result<()> {
        let mut deleted = false;
        let mut first_error = None;
        for store in &self.stores {
            match store.delete(key).await {
                Ok(()) => deleted = true,
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        if deleted {
            Ok(())
        } else {
            Err(first_error.unwrap_or_else(|| anyhow::anyhow!("no credential store is available")))
        }
    }

    /// List all credential keys from all stores.
    pub async fn list_keys(&self) -> Result<Vec<String>> {
        let mut keys = Vec::new();
        for store in &self.stores {
            keys.extend(store.list_keys().await?);
        }
        keys.sort();
        keys.dedup();
        Ok(keys)
    }

    /// Check if a credential exists in any store.
    pub async fn exists(&self, key: &str) -> Result<bool> {
        for store in &self.stores {
            if store.exists(key).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Try to get from a specific store index (0 = keyring, 1 = file).
    pub async fn get_from(&self, index: usize, key: &str) -> Result<Option<String>> {
        self.stores
            .get(index)
            .ok_or_else(|| anyhow::anyhow!("no store at index {index}"))?
            .get(key)
            .await
    }

    /// Synchronously get a credential by key, in store priority order:
    /// keyring first (blocking read), then the file store.
    pub fn get_sync(&self, key: &str) -> Result<Option<String>> {
        for store in &self.stores {
            match store {
                CredentialStore::Keyring(keyring) => {
                    if let Some(value) = keyring.get_blocking(key) {
                        return Ok(Some(value));
                    }
                }
                CredentialStore::File(file_store) => {
                    if let Some(value) = file_store.get_sync(key)? {
                        return Ok(Some(value));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Synchronously store a credential, keyring-first: the first store that
    /// accepts it wins, and the plaintext file is written only on refusal.
    /// Fails when no store accepted it.
    pub fn set_sync(&self, key: &str, value: String) -> Result<()> {
        let mut first_error = None;
        for store in &self.stores {
            let result = match store {
                CredentialStore::Keyring(keyring) => keyring.set_blocking(key, &value),
                CredentialStore::File(file_store) => file_store.set_sync(key, value.clone()),
            };
            match result {
                Ok(()) => return Ok(()),
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        Err(first_error.unwrap_or_else(|| anyhow::anyhow!("no credential store is available")))
    }

    /// Synchronously delete a credential from *all* stores, so a stale copy
    /// in a lower-priority store cannot resurrect a logged-out key. Every
    /// store is attempted; failure is reported only when none accepted.
    pub fn delete_sync(&self, key: &str) -> Result<()> {
        let mut deleted = false;
        let mut first_error = None;
        for store in &self.stores {
            let result = match store {
                CredentialStore::Keyring(keyring) => keyring.delete_blocking(key),
                CredentialStore::File(file_store) => file_store.delete_sync(key),
            };
            match result {
                Ok(()) => deleted = true,
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        if deleted {
            Ok(())
        } else {
            Err(first_error.unwrap_or_else(|| anyhow::anyhow!("no credential store is available")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn file_store_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("credentials");
        let store = FileCredentialStore::at_path(&path).await.unwrap();

        store
            .set("test_key", "test_value".to_string())
            .await
            .unwrap();
        let value = store.get("test_key").await.unwrap();
        assert_eq!(value, Some("test_value".to_string()));

        store.delete("test_key").await.unwrap();
        let value = store.get("test_key").await.unwrap();
        assert_eq!(value, None);
    }

    #[tokio::test]
    async fn file_store_permissions_unix() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let dir = tempdir().unwrap();
            let path = dir.path().join("credentials");
            let store = FileCredentialStore::at_path(&path).await.unwrap();

            store.set("key", "value".to_string()).await.unwrap();

            let metadata = fs::metadata(&path).unwrap();
            let mode = metadata.mode() & 0o777;
            assert_eq!(mode, 0o600, "credentials file should be 0600");
        }
    }

    #[tokio::test]
    async fn multi_store_set_writes_only_the_first_accepting_store() {
        // Keyring-first means exactly this shape with the keyring in front:
        // once a store accepts the secret, later (plaintext) stores must not
        // receive a copy.
        let dir = tempdir().unwrap();
        let first_path = dir.path().join("first-credentials");
        let second_path = dir.path().join("second-credentials");
        let first = CredentialStore::File(FileCredentialStore::at_path(&first_path).await.unwrap());
        let second =
            CredentialStore::File(FileCredentialStore::at_path(&second_path).await.unwrap());
        let store = MultiCredentialStore::new(vec![first, second]);

        store.set("api_key", "only-here".to_string()).await.unwrap();

        assert_eq!(
            store.get("api_key").await.unwrap(),
            Some("only-here".to_string())
        );
        assert!(
            !second_path.exists(),
            "the second store must not receive a plaintext copy"
        );
    }

    #[tokio::test]
    async fn multi_store_priority() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("credentials");
        let file = CredentialStore::File(FileCredentialStore::at_path(&path).await.unwrap());
        let store = MultiCredentialStore::new(vec![file]);

        store
            .set("api_key", "test_token".to_string())
            .await
            .unwrap();
        let value = store.get("api_key").await.unwrap();
        assert_eq!(value, Some("test_token".to_string()));
    }
}
