//! Wave-6 HA-20 — fleet worktree spawn honesty.
//!
//! A worker may be claimed only when its worktree was really created. The
//! caller reports that fact as [`SpawnReq::create_ok`]: `true` means the
//! worktree exists at [`SpawnReq::path`], `false` means creation failed.
//! [`spawn`] turns that fact into a receipt and never upgrades a failure
//! into a claim — a refused spawn carries `claimed: false`, a null
//! `claim_id`, and a `reason` that names the creation failure.
//!
//! Claim ids are atomic and deterministic: they are a fixed hash of the
//! worker and path, so the same input always yields the same id and a
//! duplicate spawn is recognised as the same claim rather than a second
//! one. Nothing here reads a clock, a filesystem, or a random source.
//!
//! This module is self-contained (only `anyhow` and `serde_json`) so it
//! can be compiled on its own or pulled into a test directly with
//! `#[path]`, matching the other receipt modules in this crate.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Receipt schema tag written into every value this module emits.
pub const SCHEMA: &str = "mn-worktree-spawn/1";

/// One fleet-worktree spawn request.
///
/// `create_ok` is the caller's honest report that the worktree was really
/// created at `path`. It is the only path to a claim: `false` refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnReq {
    pub worker: String,
    pub path: String,
    pub create_ok: bool,
}

/// Deterministic claim id for one worker at one path.
///
/// FNV-1a over `worker`, a NUL separator, and `path`. The separator keeps
/// (`ab`, `c`) and (`a`, `bc`) from colliding. The hash is computed, never
/// generated, so the same input yields the same id in every process.
fn claim_id(worker: &str, path: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in worker
        .as_bytes()
        .iter()
        .chain([0].iter())
        .chain(path.as_bytes())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{SCHEMA}:{hash:016x}")
}

/// Spawn receipt for one request.
///
/// Claimed only when `create_ok` is `true` (and worker and path are
/// non-blank): the receipt then carries the deterministic [`claim_id`]
/// for the worker and path. When creation failed — or the request names
/// no worker or no path — the receipt is an honest refusal: `claimed`
/// is `false`, `claim_id` is null, `status` is `"refused"`, and
/// `reason` names the failure. A refusal never claims success.
pub fn spawn(r: &SpawnReq) -> Value {
    let worker = r.worker.trim();
    let path = r.path.trim();
    if worker.is_empty() || path.is_empty() {
        let missing = if worker.is_empty() {
            "worker must not be blank"
        } else {
            "path must not be blank"
        };
        return json!({
            "schema": SCHEMA,
            "kind": "worktree_spawn",
            "worker": worker,
            "path": path,
            "create_ok": r.create_ok,
            "claimed": false,
            "claim_id": null,
            "status": "refused",
            "reason": format!("refused: {missing}; no claim granted"),
            "error": missing,
        });
    }
    if !r.create_ok {
        let reason = format!(
            "refused: worktree creation failed at {path} for worker {worker}; no claim granted"
        );
        return json!({
            "schema": SCHEMA,
            "kind": "worktree_spawn",
            "worker": worker,
            "path": path,
            "create_ok": false,
            "claimed": false,
            "claim_id": null,
            "status": "refused",
            "reason": reason,
            "error": "worktree creation failed",
        });
    }
    json!({
        "schema": SCHEMA,
        "kind": "worktree_spawn",
        "worker": worker,
        "path": path,
        "create_ok": true,
        "claimed": true,
        "claim_id": claim_id(worker, path),
        "status": "claimed",
        "reason": format!("worktree created at {path}; worker {worker} claimed"),
        "error": null,
    })
}

/// Build a spawn receipt from JSON args.
///
/// Args must be an object with string `worker` and `path` and a boolean
/// `create_ok`. `create_ok` is read as `false` when absent or not a
/// boolean (fail closed): a missing or malformed flag can never count
/// as a created worktree, so it produces a refusal rather than a claim.
/// A missing `worker` or `path` is an error rather than a receipt.
pub fn run(args: &Value) -> Result<Value> {
    let worker = args
        .get("worker")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'worker' string"))?
        .to_owned();
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'path' string"))?
        .to_owned();
    let create_ok = args
        .get("create_ok")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(spawn(&SpawnReq {
        worker,
        path,
        create_ok,
    }))
}
