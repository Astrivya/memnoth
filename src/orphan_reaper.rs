//! Wave-6 MC-56 orphan reaper core: ownership files plus the tree-kill decision,
//! so no server is left orphaned after its host exits.
//!
//! The caller supplies the processes recorded in ownership files and the
//! hosts it knows are still live. [`reap`] is pure: it kills nothing, reads
//! no files and touches no process table. It only names the pids the caller
//! should tree-kill — a process is an orphan exactly when it is alive and
//! its `owner_host` is not among the live hosts. A live-host process is
//! never named, and a dead process is never named either.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-orphan-reaper/1";

/// One process recorded in an ownership file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    /// Process id the caller would tree-kill if this process is orphaned.
    pub pid: u32,
    /// Host that owned the process when it was spawned.
    pub owner_host: String,
    /// Whether the process is still running.
    pub alive: bool,
}

impl Proc {
    /// A process owned by `owner_host`, with the given liveness.
    pub fn new(pid: u32, owner_host: impl Into<String>, alive: bool) -> Self {
        Self {
            pid,
            owner_host: owner_host.into(),
            alive,
        }
    }
}

/// Pids to kill: alive processes whose owner host is not live, in input
/// order. A process owned by a live host is never returned, however it is
/// flagged, and a dead process is never returned either.
pub fn reap(procs: &[Proc], live_hosts: &[String]) -> Vec<u32> {
    procs
        .iter()
        .filter(|proc_| proc_.alive && !live_hosts.iter().any(|host| host == &proc_.owner_host))
        .map(|proc_| proc_.pid)
        .collect()
}

/// CLI-shaped entry point: read `procs` and `live_hosts` from a JSON object
/// and return the reap decision as a receipt.
///
/// `procs` is an array of `{pid, owner_host, alive}` and `live_hosts` an
/// array of host names; either may be absent or null, meaning empty. The
/// receipt names every pid to kill in `kill_pids` and records a per-process
/// `decisions` entry (`kill` or `keep`) so a caller can see why each
/// process was kept. Malformed input is an error, never an empty decision.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("an orphan-reaper call needs a JSON object");
    }
    let procs = parse_procs(input)?;
    let live_hosts = parse_live_hosts(input)?;
    let kill_pids = reap(&procs, &live_hosts);
    let decisions: Vec<Value> = procs
        .iter()
        .map(|proc_| {
            let orphaned = proc_.alive && !live_hosts.iter().any(|host| host == &proc_.owner_host);
            json!({
                "pid": proc_.pid,
                "owner_host": proc_.owner_host,
                "alive": proc_.alive,
                "action": if orphaned { "kill" } else { "keep" },
            })
        })
        .collect();
    Ok(json!({
        "schema": SCHEMA,
        "kill_pids": kill_pids,
        "count": kill_pids.len(),
        "considered": procs.len(),
        "decisions": decisions,
    }))
}

/// Read the caller's processes. An absent or null array means none.
fn parse_procs(input: &Value) -> Result<Vec<Proc>> {
    let entries = match input.get("procs") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => bail!("`procs` must be an array"),
    };
    entries.iter().map(parse_proc).collect()
}

/// Read one `{pid, owner_host, alive}` entry; every field is required.
fn parse_proc(entry: &Value) -> Result<Proc> {
    if !entry.is_object() {
        bail!("`procs` entries must be objects");
    }
    let pid = entry
        .get("pid")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("`pid` must be an unsigned integer"))?;
    let pid = u32::try_from(pid).map_err(|_| anyhow!("`pid` must fit in a u32"))?;
    let owner_host = match entry.get("owner_host") {
        Some(Value::String(owner_host)) => owner_host.clone(),
        _ => bail!("`owner_host` must be a string"),
    };
    let alive = match entry.get("alive") {
        Some(Value::Bool(alive)) => *alive,
        _ => bail!("`alive` must be a boolean"),
    };
    Ok(Proc {
        pid,
        owner_host,
        alive,
    })
}

/// Read the live-host names. An absent or null array means no host is live.
fn parse_live_hosts(input: &Value) -> Result<Vec<String>> {
    let entries = match input.get("live_hosts") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => bail!("`live_hosts` must be an array of strings"),
    };
    entries
        .iter()
        .map(|entry| match entry {
            Value::String(host) => Ok(host.clone()),
            _ => bail!("`live_hosts` must be an array of strings"),
        })
        .collect()
}
