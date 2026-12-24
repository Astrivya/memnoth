//! memnoth-transport — transport layer for memnoth IPC and harness API.
//!
//! Minimal viable implementation to unblock memnoth-mcp compilation.
//! Provides `Stream` and `Listener` types used by `AgentBridge` for IPC.

use anyhow::Result;
use std::net::SocketAddr;
use std::path::Path;
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::net::{TcpListener, TcpStream};
#[cfg(test)]
mod tests;

include!("model.rs");
include!("ops.rs");
