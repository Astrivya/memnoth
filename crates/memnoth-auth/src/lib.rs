//! Authentication and credential management for memnoth CLI.
//!
//! Provides:
//! - `CredentialStore` trait with OS keychain (keyring) + file fallback
//! - `TokenCache` with refresh logic, expiry tracking, org context
//! - `WhoamiCache` with TTL for user identity
//! - Redaction helpers for logging (strip tokens from output)
//!
//! Priority order (CLI wins, never written):
//! 1. `--token` flag
//! 2. `MEMNOTH_API_KEY` environment variable
//! 3. OS keychain (keyring)
//! 4. File fallback (~/.memnoth/credentials, 0600, Windows ACL check)
//!
//! No token in config.toml (context.rs already asserts this).

pub mod cache;
pub mod credentials;
pub mod priority;
pub mod redaction;

pub use cache::{TokenCache, TokenInfo, WhoamiCache, WhoamiInfo};
pub use credentials::{
    ACCOUNT_KEY, CredentialStore, FileCredentialStore, KeyringCredentialStore,
    MultiCredentialStore, account_key_sync, get_credential_sync,
};
pub use priority::{TokenSource, resolve_token};
pub use redaction::{redact_header_value, redact_token};

use std::path::PathBuf;

/// Default path for the credentials file: `$MEMNOTH_HOME/credentials` when
/// the state directory is redirected, else `~/.memnoth/credentials`.
///
/// The redirect matters: every other piece of state (config, vault, trust)
/// follows `MEMNOTH_HOME`, and a credentials file that stayed in the real
/// home meant an isolated home still read — and `doctor --fix` still
/// "repaired" — the developer's actual keychain fallback file.
pub fn default_credentials_path() -> PathBuf {
    if let Some(home) = std::env::var_os("MEMNOTH_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join("credentials");
    }
    dirs::home_dir()
        .expect("home directory must be resolvable")
        .join(".memnoth")
        .join("credentials")
}

/// Ensure the ~/.memnoth directory exists with correct permissions
pub fn ensure_config_dir() -> anyhow::Result<PathBuf> {
    let path = dirs::home_dir()
        .expect("home directory must be resolvable")
        .join(".memnoth");

    ensure_directory(&path)?;

    #[cfg(windows)]
    {
        // On Windows, verify the directory ACL restricts access to the current user
        use std::os::windows::fs::MetadataExt;
        let metadata = std::fs::metadata(&path)?;
        let file_attributes = metadata.file_attributes();
        // FILE_ATTRIBUTE_DIRECTORY = 0x10, we just check it's a directory
        if file_attributes & 0x10 == 0 {
            anyhow::bail!("expected directory, got file");
        }
    }

    #[cfg(unix)]
    {
        // `mode` and `from_mode` are both on this trait; importing only
        // `MetadataExt` reads the mode and then cannot set it, which compiles
        // on Windows — where the block is not built — and fails on every host
        // the fix was for.
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let metadata = std::fs::metadata(&path)?;
        let mode = metadata.mode() & 0o777;
        if mode != 0o700 {
            // Fix permissions if they're too open
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        }
    }

    Ok(path)
}

fn ensure_directory(path: &std::path::Path) -> std::io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    match std::fs::create_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => {
            // A concurrent caller may have created the directory after the
            // first check. Accept an existing directory/reparse point, but
            // keep returning errors for files and broken links.
            Ok(())
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod config_dir_tests {
    use super::ensure_directory;

    #[test]
    fn ensure_directory_accepts_existing_directory_and_rejects_file() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let existing = temp.path().join("existing");
        std::fs::create_dir(&existing).expect("create directory");
        ensure_directory(&existing).expect("existing directory is valid");

        let file = temp.path().join("file");
        std::fs::write(&file, b"file").expect("create file");
        assert!(ensure_directory(&file).is_err());
    }
}
