//! A read-only docs server: markdown files from one directory, answered over
//! stdio MCP (newline-delimited JSON-RPC 2.0).
//!
//! The surface is deliberately small and read-only by construction — there is
//! no write tool to disable, because there is no write path at all:
//!
//! * `docs_list` — the relative paths of every markdown file under the root.
//! * `docs_search` — case-insensitive substring search, ranked by occurrence
//!   count, returning file, line number and snippet per hit.
//! * `docs_read` — the content of one file, confined to the docs root:
//!   `../` escapes, absolute paths and symlink escapes are rejected.
//!
//! The protocol handling mirrors the workspace MCP server's shape:
//! `initialize` negotiates a protocol version, notifications get no reply,
//! `tools/list` advertises the three tools above, and `tools/call` answers
//! with a text content block. [`handle_message`] is pure (message in, reply
//! out) so the whole surface is testable without spawning a process;
//! [`serve`] is the thin stdio loop over it. [`serve_http`] runs the same
//! handler over a socket instead: one stateless HTTP request per
//! connection, `POST /mcp` for JSON-RPC and `GET /healthz` for a liveness
//! probe, with no authentication (see [`serve_http`] for the framing).
//! [`run_selftest`] backs the binary's `--selftest` flag: the same handler
//! exercised in-process over a hermetic temp fixture, with no transport.

use serde::Serialize;
use serde_json::{Value, json};
use std::fmt;
use std::fs;
use std::io::{BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(test)]
mod tests;

include!("core.rs");
include!("model.rs");
include!("ops.rs");
include!("view.rs");
