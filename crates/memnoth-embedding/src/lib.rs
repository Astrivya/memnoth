//! memnoth-embedding — embedding primitives and cross-encoder reranker.
//!
//! Minimal viable implementation to unblock memnoth-mcp compilation.
//! The dense retrieval arm uses `Embedder` and `EmbeddingVec`;
//! `CrossEncoder` is available behind the `semantic` feature.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::ops::{Deref, DerefMut};
#[cfg(test)]
mod tests;

include!("core.rs");
include!("model.rs");
