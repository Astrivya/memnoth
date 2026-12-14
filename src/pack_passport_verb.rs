//! `mn pack-passport '<JSON>'` — the pack passport exit drill.
//!
//! The production entry point for [`crate::pack_passport`]. The one JSON
//! argument is handed straight to the core's `run`: either the nested
//! `{"passport":{"pack":"…","grants":[…]},"cancelled":true}` shape or the
//! same fields flat at the top level. The drill receipt is returned
//! unchanged, so `grant_count == surviving_count + revoked_count` and every
//! revoked grant is named in the answer.

use anyhow::{Result, anyhow};
use clap::Args;
use serde_json::Value;

use crate::pack_passport;

/// One `mn pack-passport …` invocation.
#[derive(Debug, Clone, Args)]
pub struct PackPassportArgs {
    /// Passport JSON: `{"pack":"…","grants":[…]}` plus an optional
    /// `"cancelled":true|false` flag, nested under `"passport"` or flat.
    /// Named `input`, not `json`: the global `--json` flag owns that id.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Run the exit drill for the passport named by the JSON argument.
pub fn run(args: &PackPassportArgs) -> Result<Value> {
    let value: Value =
        serde_json::from_str(&args.input).map_err(|error| anyhow!("passport JSON: {error}"))?;
    pack_passport::run(&value)
}
