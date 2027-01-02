//! Shared `#[cfg(test)]` workspace fixture for `AppContext`.
//!
//! Test modules used to copy near-identical `context(...)` helpers, so adding
//! a field to `AppContext` meant editing many files. Keep the default isolated
//! layout here and override any test-specific path explicitly at the call site.

use std::path::Path;

use crate::context::{AppContext, Config};

/// An isolated `AppContext` rooted at `root` with no real-user paths.
pub(crate) fn test_context(root: &Path) -> AppContext {
    let home = root.join("home");
    AppContext {
        root: root.to_path_buf(),
        previous_root: None,
        added_roots: Vec::new(),
        trust_folder: false,
        vault_path: home.join("vault.db"),
        namespace: "default".to_string(),
        graph_path: root.join(".memnoth").join("graph.db"),
        sessions_dir: home.join("sessions"),
        config_path: home.join("config.toml"),
        exe_path: std::path::PathBuf::from("memnoth"),
        config: Config::default(),
        json: false,
        quiet: true,
        progress_tx: None,
        home,
    }
}
