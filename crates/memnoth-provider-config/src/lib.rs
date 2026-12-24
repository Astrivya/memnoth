//! Provider configuration with secure API key storage for memnoth.
//!
//! This crate provides:
//! - `ProviderConfig` struct with name, base_url, api_key (encrypted), models_cache, enabled
//! - Secure storage via `memnoth-auth` CredentialStore
//! - Known providers list with defaults (base_url, model list endpoint)

use anyhow::{Context, Result};
use chrono::Utc;
use memnoth_auth::{MultiCredentialStore, ensure_config_dir};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
#[cfg(test)]
mod tests;

include!("core.rs");
include!("model.rs");
include!("ops.rs");
