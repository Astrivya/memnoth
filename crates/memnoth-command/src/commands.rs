//! The command specifications — the single source of truth.
//!
//! Each [`CommandSpec`] defines one command row. Handlers are not implemented
//! here; this crate is the spec layer only. Implementation happens in the
//! crates that consume this registry.
//!
//! Categories:
//! - Session: session lifecycle (start, resume, list, status, stop)
//! - Vault: temporal vault (init, status, sync, remember, recall, asof, history, contradictions)
//! - Kg: code graph (index, status, impact, search)
//! - Mcp: MCP server and clients (serve, doctor, add, call, selftest)
//! - Diagnostics: doctor
//! - Cloud: cloud spine (login, logout, status, sync, profile, billing)
//! - Config: configuration (get, set, list)
//! - Completion: shell completions (install, show)

use crate::registry::RegistryBuilder;
use crate::spec::{
    AuthLevel, CommandSpec, DangerLevel, OverlayType, ParamSpec, ParamType, SlashSpec,
};

include!("commands/core.rs");
include!("commands/model.rs");
include!("commands/ops.rs");
