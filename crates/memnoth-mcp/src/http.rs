//! Experimental StreamableHTTP transport for the memnoth MCP server (P1.4 spike).

use crate::{Profile, handle_message_for_profile};
use anyhow::{Context, Result};
use memnoth_coord::Coord;
use memnoth_engine::MemoryEngine;
use memnoth_mcp_auth::config::AuthConfig;
use memnoth_mcp_auth::metrics::{record_verify, render as render_metrics, set_jwks_cache_entries};
use memnoth_mcp_auth::{SharedAuthenticator, TEAM_VAULT_SCOPE, team_vault_tenant_key_for};
use serde_json::{Value, json};
use sha2::Digest;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
#[cfg(test)]
mod tests;

include!("http/core_1.rs");
include!("http/core_2.rs");
include!("http/model.rs");
include!("http/ops.rs");
include!("http/view.rs");
