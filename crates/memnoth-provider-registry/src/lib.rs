//! Known model provider registry for memnoth CLI.
//!
//! This crate provides a static registry of all major model providers with their
//! configuration details. Used by the `connect` and `models` commands for provider
//! selection, authentication, and model discovery.

use serde::{Deserialize, Serialize};
#[cfg(test)]
mod tests;

include!("core.rs");
include!("model_1.rs");
include!("model_2.rs");
include!("ops.rs");
include!("view.rs");
