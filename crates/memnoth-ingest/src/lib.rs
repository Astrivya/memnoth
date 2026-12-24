//! memnoth-ingest — directory ingestion into the memnoth vault.
//!
//! Minimal viable implementation to unblock memnoth-mcp compilation.
//! Provides `ingest_dir_with_progress` used by `mem_ingest` tool body.

use anyhow::{Context, Result};
use memnoth_engine::{EntityKind, MemoryEngine};
use serde::{Deserialize, Serialize};
use std::path::Path;
use walkdir::WalkDir;
#[cfg(test)]
mod tests;

include!("core.rs");
include!("model.rs");
include!("ops.rs");
