//! The Streamable HTTP transport of the memnoth MCP server.
//!
//! One JSON-RPC message is one HTTP POST. A request is answered with a single
//! JSON object or, when the client accepts `text/event-stream` and the request
//! has something to stream (a progress token, or an agent call that waits), with
//! one SSE stream scoped to that request: its progress notifications, its final
//! response, then the end of the stream. Closing that stream is the cancellation
//! signal — the revision defines no client-to-server notifications over this
//! transport — and it reaches the same request entry the stdio
//! `notifications/cancelled` path uses, so queued work never starts and
//! cooperative work stops at its checkpoints.
//!
//! Resource use is bounded on purpose, and each bound is separate: accepted
//! connections, aggregate request-body bytes, the time allowed to send a request,
//! the queue in front of the shared vault, the progress buffer per stream, the
//! time one stream write may take, and the whole-connection budget. The shared
//! vault is owned by one thread (`EngineQueue`), so no connection task holds it
//! while writing; a tenant vault is opened per request and run on a blocking
//! thread. `stream.rs` holds the response lifecycle, `job.rs` the queue.

use crate::{
    Commit, EntryGuard, Profile, ProgressSink, Registered, RequestEntry, RequestId,
    RequestRegistry, handle_message_for_profile, handle_message_for_profile_with_legacy,
    with_progress_sink, with_request_token,
};
use anyhow::{Context, Result};
use memnoth_coord::Coord;
use memnoth_engine::MemoryEngine;
use memnoth_mcp_auth::config::AuthConfig;
use memnoth_mcp_auth::metrics::{record_verify, render as render_metrics, set_jwks_cache_entries};
use memnoth_mcp_auth::{SharedAuthenticator, TEAM_VAULT_SCOPE, team_vault_tenant_key_for};
use serde_json::{Value, json};
use sha2::Digest;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
#[cfg(test)]
mod tests;

include!("http/core_1.rs");
include!("http/job.rs");
include!("http/core_2.rs");
include!("http/model.rs");
include!("http/ops.rs");
include!("http/stream.rs");
include!("http/view.rs");
