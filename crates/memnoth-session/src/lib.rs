//! Turn log and persistence — the session file format, with no runtime in it.
//!
//! A session is an append-only list of messages written as one JSON object per line under
//! `.memnoth/sessions/<id>.jsonl`. JSONL rather than a database on purpose: a crashed
//! session loses at most the last line, `tail -1` is a debugging tool, and `/resume` needs
//! no migration story.
//!
//! `save` rewrites the whole file. At session sizes (thousands of lines, not millions) that
//! is simpler and safer than seeking, and it makes a torn write detectable on load.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(test)]
mod tests;

include!("core.rs");
include!("model_1.rs");
include!("model_2.rs");
include!("ops.rs");
include!("view.rs");
