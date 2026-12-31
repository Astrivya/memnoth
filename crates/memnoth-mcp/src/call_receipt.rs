//! Append-only, hash-chained record of `tools/call` dispatches (`mn-call/1`).
//!
//! One receipt per call, as one JSON object per line. A receipt binds the
//! tool name, a hash of the tool definition that was live for the call, a
//! hash of the canonical arguments, a hash of the result, the principal and
//! session when the transport supplied them, and the previous receipt's
//! hash. Raw arguments and raw results are never stored: only their hashes
//! leave the dispatch path.
//!
//! The chain is tamper-evident, not forgery-proof, in this slice: editing a
//! stored link without recomputing every later hash is caught by
//! [`verify_path`], which names the first bad `origin_seq`. Recomputing the
//! whole tail, or anchoring the head somewhere the editor cannot reach,
//! needs signatures and checkpoints, which are later slices.
//!
//! Rotation is performed on files: when the active log exceeds the
//! configured line cap, [`append_call`] archives the prefix between the
//! genesis anchor and the kept tail to a numbered sibling file and
//! rewrites the active file as anchor plus tail, under the same lock that
//! serialises appends. [`plan_rotation`] decides that split and
//! [`verify_tail_after_rotation`] checks the anchored shape; [`verify_path`]
//! additionally verifies the junction against the archive files. A rotated
//! kept file is not a plain chain [`verify_receipts`] accepts — the gap
//! after the anchor is expected there, and is a break everywhere else.
//! Signatures and checkpoints for the head anchor remain a later slice.
//!
//! Storage follows the existing evidence-receipt layout: a `receipts`
//! directory beside the vault (`<vault parent>/receipts/`), holding
//! `mcp-call-receipts.jsonl`. `MEMNOTH_MCP_CALL_RECEIPT_PATH` names the file
//! explicitly and wins over the vault-relative default. With neither a vault
//! nor the env var there is no server state directory to write to, and
//! emitting is a no-op.
//!
//! Emitting is best-effort by contract (see [`emit_best_effort`]): a receipt
//! that cannot be appended is logged and the tool call still returns its
//! own result unchanged.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The only receipt schema this build reads and writes.
pub const SCHEMA: &str = "mn-call/1";
/// Hash of the empty predecessor: the `prev_hash` of the first receipt.
pub const GENESIS_HASH: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";
/// Environment variable naming the receipt file explicitly.
pub const RECEIPT_PATH_ENV: &str = "MEMNOTH_MCP_CALL_RECEIPT_PATH";
/// Environment variable setting the active log's line cap for rotation.
pub const MAX_LINES_ENV: &str = "MEMNOTH_MCP_CALL_RECEIPT_MAX_LINES";
/// Environment variable overriding the archive file prefix. Defaults to
/// the active file's stem (e.g. `mcp-call-receipts-0001.jsonl`).
pub const ARCHIVE_PREFIX_ENV: &str = "MEMNOTH_MCP_CALL_RECEIPT_ARCHIVE_PREFIX";
/// Default active-log line cap when [`MAX_LINES_ENV`] is unset or invalid.
pub const DEFAULT_MAX_LINES: usize = 10_000;
/// Directory under the vault's parent holding the chain file.
const RECEIPTS_DIR: &str = "receipts";
/// The chain file inside the receipts directory.
const RECEIPT_FILE: &str = "mcp-call-receipts.jsonl";

/// Serialises appends within this process, so the read-tail-then-append
/// sequence cannot interleave two receipts with the same predecessor.
static APPEND_LOCK: Mutex<()> = Mutex::new(());

/// Process-local line count of the chain file last appended to, keyed by
/// path so several files in one process cannot share a stale count. The
/// count is read from disk once per path (on first append), incremented
/// per append, and reset by rotation — so checking the cap on every call
/// never costs a full-file read. Guarded only ever while [`APPEND_LOCK`]
/// is held by the caller.
static LINE_COUNT: Mutex<Option<(PathBuf, usize)>> = Mutex::new(None);

/// Lines currently in the file at `path`, from the process-local cache
/// when it names this path, else counted from disk (0 when absent) and
/// cached. The caller must hold [`APPEND_LOCK`].
fn counted_lines(path: &Path) -> Result<usize> {
    let mut guard = LINE_COUNT.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((cached_path, count)) = &*guard
        && *cached_path == path
    {
        return Ok(*count);
    }
    let count = match std::fs::read_to_string(path) {
        Ok(text) => text.lines().filter(|line| !line.trim().is_empty()).count(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => {
            return Err(error)
                .with_context(|| format!("reading call receipt log {}", path.display()));
        }
    };
    *guard = Some((path.to_path_buf(), count));
    Ok(count)
}

/// Record `count` as the cached line count for `path`. The caller must
/// hold [`APPEND_LOCK`].
fn store_line_count(path: &Path, count: usize) {
    let mut guard = LINE_COUNT.lock().unwrap_or_else(|p| p.into_inner());
    *guard = Some((path.to_path_buf(), count));
}

/// Tool definitions, built once per process: the catalogue, the
/// agent-utility family and the agent-session family in one list, so a
/// definition hash is a lookup rather than a rebuild on every call.
static DEFINITIONS: OnceLock<Vec<Value>> = OnceLock::new();

/// One `tools/call`, hash-chained to its predecessor.
///
/// No field carries argument or result plaintext. `args_hash` and
/// `result_hash` are plain SHA-256 over the canonical JSON (see
/// [`hash_value`]); that binds the call for local verification, and a
/// reader who holds the original arguments can recompute and compare.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct CallReceipt {
    /// Schema identifier; always [`SCHEMA`].
    pub schema: String,
    /// Position in this chain, starting at 1 and increasing by exactly 1.
    pub origin_seq: u64,
    /// [`CallReceipt::receipt_hash`] of the previous receipt, or
    /// [`GENESIS_HASH`] for the first.
    pub prev_hash: String,
    /// SHA-256 over the canonical body of this receipt, with this field
    /// itself excluded (see [`CallReceipt::compute_hash`]).
    pub receipt_hash: String,
    /// When the receipt was recorded, milliseconds since the Unix epoch.
    pub recorded_at_ms: i64,
    /// The MCP tool name, exactly as `tools/call` named it.
    pub tool_name: String,
    /// `sha256:` hash of the canonical tool definition live for the call.
    /// For a name with no definition in this build, the hash of
    /// `{"name": "<tool>"}` instead, so the name is still bound.
    pub definition_hash: String,
    /// `sha256:` hash of the canonical arguments. The arguments themselves
    /// are never stored.
    pub args_hash: String,
    /// `sha256:` hash of the canonical result. The result itself is never
    /// stored; interim results (an approval prompt, a task handle) hash to
    /// the interim value that was returned.
    pub result_hash: String,
    /// Authenticated principal (`sub`) when the transport has one; `None`
    /// on stdio, where the process itself is the user.
    pub principal: Option<String>,
    /// Session id carried by the call arguments (`session_id`, or the
    /// agent family's `session`), when present.
    pub session_id: Option<String>,
    /// Host client name learned at handshake, or
    /// `MEMNOTH_MCP_CLIENT_ID` when set.
    pub client: Option<String>,
    /// True when the result did not carry `isError`.
    pub ok: bool,
    /// Wall-clock duration of the dispatch, as measured at the call site.
    pub duration_ms: u64,
}

/// An unparseable final line left by a crash or power loss, excluded from the
/// verified chain rather than treated as tampering in the valid prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TornTail {
    /// Byte offset in the log where the torn line starts.
    pub offset: u64,
    /// Length in bytes of the torn line.
    pub bytes: usize,
}

/// The outcome of a successful chain verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    /// Number of receipts in the chain.
    pub count: usize,
    /// `origin_seq` of the last receipt, or 0 for an empty chain.
    pub head_seq: u64,
    /// `receipt_hash` of the last receipt, or [`GENESIS_HASH`] when empty.
    pub head_hash: String,
    /// A torn final line excluded from verification, when present.
    pub torn_tail: Option<TornTail>,
}

impl CallReceipt {
    /// A receipt with its hashes of args and result computed and its own
    /// chain fields left for [`append_call`] to fill (`origin_seq` 0,
    /// `prev_hash` [`GENESIS_HASH`], `receipt_hash` empty until sealed).
    #[allow(clippy::too_many_arguments)]
    pub fn draft(
        tool_name: &str,
        definition_hash: String,
        args: &Value,
        result: &Value,
        principal: Option<&str>,
        session_id: Option<&str>,
        client: Option<&str>,
        ok: bool,
        duration_ms: u64,
        recorded_at_ms: i64,
    ) -> Self {
        Self {
            schema: SCHEMA.to_string(),
            origin_seq: 0,
            prev_hash: GENESIS_HASH.to_string(),
            receipt_hash: String::new(),
            recorded_at_ms,
            tool_name: tool_name.to_string(),
            definition_hash,
            args_hash: hash_value(args),
            result_hash: hash_value(result),
            principal: principal.map(str::to_string),
            session_id: session_id.map(str::to_string),
            client: client.map(str::to_string),
            ok,
            duration_ms,
        }
    }

    /// Recompute this receipt's hash from its stored fields: SHA-256 over
    /// the canonical JSON of the receipt with `receipt_hash` removed, so
    /// the hash covers every other field including `prev_hash`.
    pub fn compute_hash(&self) -> String {
        let mut body = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(object) = body.as_object_mut() {
            object.remove("receipt_hash");
        }
        hash_value(&body)
    }

    /// Stamp `receipt_hash` from the current fields. Idempotent: the hash
    /// excludes the field it fills.
    pub(crate) fn seal(&mut self) {
        self.receipt_hash = self.compute_hash();
    }
}

/// `sha256:<hex>` over the canonical JSON text of `value` (keys sorted
/// recursively, via `mrtr::canonical`, so key order never changes the hash).
pub fn hash_value(value: &Value) -> String {
    let canonical = crate::mrtr::canonical(value);
    let text = serde_json::to_string(&canonical).unwrap_or_default();
    sha256_prefixed(text.as_bytes())
}

/// SHA-256 of `bytes`, rendered as `sha256:<hex>`.
fn sha256_prefixed(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(7 + digest.len() * 2);
    out.push_str("sha256:");
    for byte in digest.iter() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The definition hash for one tool: SHA-256 over its canonical definition
/// from this build's catalogue, or over `{"name": "<tool>"}` when the name
/// has no definition here.
pub fn definition_hash_for_tool(tool_name: &str) -> String {
    match definition_for(tool_name) {
        Some(definition) => hash_value(&definition),
        None => hash_value(&json!({"name": tool_name})),
    }
}

fn definition_for(tool_name: &str) -> Option<Value> {
    definitions()
        .iter()
        .find(|definition| definition["name"].as_str() == Some(tool_name))
        .cloned()
}

fn definitions() -> &'static Vec<Value> {
    DEFINITIONS.get_or_init(|| {
        let mut all = crate::tool_definitions();
        all.extend(crate::tools_agent::tool_definitions());
        all.extend(crate::agent_tool_definitions());
        all
    })
}

/// The chain file for this server: `MEMNOTH_MCP_CALL_RECEIPT_PATH` when set
/// and non-blank, else `<vault parent>/receipts/mcp-call-receipts.jsonl`,
/// else `None` (no vault, no state directory to write to).
pub fn path_for_vault(vault: Option<&Path>) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var(RECEIPT_PATH_ENV) {
        let explicit = explicit.trim();
        if !explicit.is_empty() {
            return Some(PathBuf::from(explicit));
        }
    }
    let parent = vault?.parent()?;
    Some(parent.join(RECEIPTS_DIR).join(RECEIPT_FILE))
}

/// Append one call to the chain at `path` and return the stored receipt.
///
/// The tail is read under a process-wide lock, so `origin_seq` is the
/// stored head's `origin_seq` + 1 and `prev_hash` is the stored head's
/// `receipt_hash` (or [`GENESIS_HASH`] for the first receipt). A tail that
/// exists but does not parse is an error rather than a fresh genesis: a
/// silent restart would fork the chain and call it continuity.
///
/// Appending does not verify the whole chain; [`verify_path`] is the
/// explicit check. Hashing the head alone keeps the per-call cost at the
/// tail read.
#[allow(clippy::too_many_arguments)]
pub fn append_call(
    path: &Path,
    tool_name: &str,
    definition_hash: &str,
    args: &Value,
    result: &Value,
    principal: Option<&str>,
    session_id: Option<&str>,
    client: Option<&str>,
    ok: bool,
    duration_ms: u64,
    recorded_at_ms: i64,
) -> Result<CallReceipt> {
    append_call_with_policy(
        path,
        tool_name,
        definition_hash,
        args,
        result,
        principal,
        session_id,
        client,
        ok,
        duration_ms,
        recorded_at_ms,
        &RotationPolicy::from_env(),
    )
}

/// [`append_call`] under an explicit rotation [`RotationPolicy`]. The
/// append itself is unchanged; afterwards, when the active log exceeds
/// `policy.max_lines`, the log is rotated on disk (see [`rotate_at_cap`])
/// while the append lock is still held. A rotation failure is logged and
/// swallowed: the receipt is already durably appended, and observability
/// must never turn a recorded call into a failed one.
#[allow(clippy::too_many_arguments)]
fn append_call_with_policy(
    path: &Path,
    tool_name: &str,
    definition_hash: &str,
    args: &Value,
    result: &Value,
    principal: Option<&str>,
    session_id: Option<&str>,
    client: Option<&str>,
    ok: bool,
    duration_ms: u64,
    recorded_at_ms: i64,
    policy: &RotationPolicy,
) -> Result<CallReceipt> {
    let _guard = APPEND_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let lines_before = counted_lines(path)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    // One OS-level lock beside the log serialises appends (and rotation)
    // across processes; the Mutex above only serialises this process.
    let lock_path = receipt_lock_path(path);
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("opening call receipt lock {}", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("locking call receipt log {}", path.display()))?;
    let (head, needs_newline) = last_receipt_for_append(path)?;
    let (seq, prev_hash) = match head {
        Some(head) => (head.origin_seq + 1, head.receipt_hash),
        None => (1, GENESIS_HASH.to_string()),
    };
    let mut receipt = CallReceipt::draft(
        tool_name,
        definition_hash.to_string(),
        args,
        result,
        principal,
        session_id,
        client,
        ok,
        duration_ms,
        recorded_at_ms,
    );
    receipt.origin_seq = seq;
    receipt.prev_hash = prev_hash;
    receipt.seal();

    let line = serde_json::to_string(&receipt).context("serialising a call receipt")?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("opening call receipt log {}", path.display()))?;
    if needs_newline {
        writeln!(file)
            .with_context(|| format!("appending to call receipt log {}", path.display()))?;
    }
    writeln!(file, "{line}")
        .with_context(|| format!("appending to call receipt log {}", path.display()))?;
    file.flush()
        .with_context(|| format!("flushing call receipt log {}", path.display()))?;
    let lines_now = lines_before + 1;
    store_line_count(path, lines_now);
    if lines_now > policy.max_lines
        && let Err(error) = rotate_at_cap_locked(path, policy)
    {
        eprintln!(
            "memnoth-mcp: call receipt rotation failed for {}: {error:#}",
            path.display()
        );
    }
    file.sync_all()
        .with_context(|| format!("syncing call receipt log {}", path.display()))?;
    let _ = lock_file.unlock();
    Ok(receipt)
}

fn receipt_lock_path(path: &Path) -> PathBuf {
    let mut lock = path.as_os_str().to_os_string();
    lock.push(".lock");
    PathBuf::from(lock)
}

/// The last receipt before appending, recovering a torn final line by
/// truncating it to the start of its last valid predecessor. Returns whether
/// the log needs a newline inserted before the next receipt.
fn last_receipt_for_append(path: &Path) -> Result<(Option<CallReceipt>, bool)> {
    let mut recovered = false;
    loop {
        let Some(line) = last_line_raw(path)? else {
            return Ok((None, false));
        };
        match serde_json::from_slice::<CallReceipt>(&line.bytes) {
            Ok(receipt) => return Ok((Some(receipt), !line.terminated)),
            Err(error) if !recovered => {
                eprintln!(
                    "memnoth-mcp: call receipt log {} has a torn final line at byte offset {} ({} bytes); truncating it before appending ({error})",
                    path.display(),
                    line.start,
                    line.bytes.len()
                );
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .open(path)
                    .with_context(|| format!("opening call receipt log {}", path.display()))?;
                file.set_len(line.start)
                    .with_context(|| format!("truncating torn tail of {}", path.display()))?;
                file.sync_all()
                    .with_context(|| format!("syncing call receipt log {}", path.display()))?;
                recovered = true;
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "the last call receipt in {} is not a valid receipt",
                        path.display()
                    )
                });
            }
        }
    }
}

struct RawLine {
    bytes: Vec<u8>,
    start: u64,
    terminated: bool,
}

/// The last non-empty line of `path` as raw bytes plus its byte offset,
/// found by reading backwards in chunks so appending never costs a full-file
/// read. `None` when the file is absent or holds no non-empty line.
fn last_line_raw(path: &Path) -> Result<Option<RawLine>> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("opening call receipt log {}", path.display()));
        }
    };
    let len = file.metadata()?.len();
    if len == 0 {
        return Ok(None);
    }
    let mut buf: Vec<u8> = Vec::new();
    let mut pos = len;
    loop {
        let chunk_len = 8192u64.min(pos);
        pos -= chunk_len;
        file.seek(SeekFrom::Start(pos))?;
        let mut chunk = vec![0u8; chunk_len as usize];
        file.read_exact(&mut chunk)?;
        chunk.extend_from_slice(&buf);
        buf = chunk;
        let Some(last_non_ws) = buf.iter().rposition(|b| !b.is_ascii_whitespace()) else {
            if pos == 0 {
                return Ok(None);
            }
            continue;
        };
        let end = last_non_ws + 1;
        if let Some(nl) = buf[..end].iter().rposition(|b| *b == b'\n') {
            let line_start = nl + 1;
            return Ok(Some(RawLine {
                bytes: buf[line_start..end].to_vec(),
                start: pos + line_start as u64,
                terminated: buf.last() == Some(&b'\n'),
            }));
        }
        if pos == 0 {
            return Ok(Some(RawLine {
                bytes: buf[..end].to_vec(),
                start: 0,
                terminated: buf.last() == Some(&b'\n'),
            }));
        }
    }
}

/// Every receipt in the chain at `path`, in file order. A missing file is
/// an error: absence must never read as a verified empty chain.
pub fn read_receipts(path: &Path) -> Result<Vec<CallReceipt>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("call receipt log {} cannot be read", path.display()))?;
    let mut receipts = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let receipt: CallReceipt = serde_json::from_str(line).with_context(|| {
            format!(
                "line {} of {} is not a call receipt",
                index + 1,
                path.display()
            )
        })?;
        receipts.push(receipt);
    }
    Ok(receipts)
}

/// Read every whole receipt, separating an unparseable final line into a
/// [`TornTail`] instead of failing. Corruption anywhere before the final line
/// is still an error.
fn read_receipts_with_torn(path: &Path) -> Result<(Vec<CallReceipt>, Option<TornTail>)> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("call receipt log {} cannot be read", path.display()))?;
    let mut lines: Vec<(usize, u64, &[u8])> = Vec::new();
    let mut offset = 0u64;
    for (index, raw) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
        let start = offset;
        offset += raw.len() as u64;
        let trimmed_end = raw
            .iter()
            .rposition(|b| !b.is_ascii_whitespace())
            .map(|i| i + 1)
            .unwrap_or(0);
        if trimmed_end == 0 {
            continue;
        }
        lines.push((index + 1, start, &raw[..trimmed_end]));
    }
    let mut receipts = Vec::new();
    let mut torn = None;
    for (position, (line_no, start, line)) in lines.iter().enumerate() {
        match serde_json::from_slice::<CallReceipt>(line) {
            Ok(receipt) => receipts.push(receipt),
            Err(_) if position + 1 == lines.len() => {
                torn = Some(TornTail {
                    offset: *start,
                    bytes: line.len(),
                });
                break;
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("line {line_no} of {} is not a call receipt", path.display())
                });
            }
        }
    }
    Ok((receipts, torn))
}

/// Verify the chain file at `path`: schema, sequence, predecessor links and
/// every receipt hash, naming the first bad `origin_seq` on failure.
/// A missing file fails with the reason stated, never as an empty success.
///
/// A rotated active file (genesis anchor, then a tail after an archived
/// gap) verifies through [`verify_tail_after_rotation`], and the junction
/// the tail verifier cannot check is proven here against the archive
/// files beside `path`: anchor + every archive in numbered order + tail
/// must verify as one plain chain, so a missing or tampered archive fails
/// verification instead of silently passing on the tail's word.
/// An unparseable final line is reported as [`VerifyReport::torn_tail`]
/// instead of being confused with tampering in the valid prefix.
pub fn verify_path(path: &Path) -> Result<VerifyReport> {
    if !path.is_file() {
        bail!(
            "call receipt log does not exist at {}: a missing log is not a verified chain",
            path.display()
        );
    }
    let (receipts, torn_tail) = read_receipts_with_torn(path)?;
    let mut report = verify_tail_after_rotation(&receipts)?;
    if receipts.len() > 1 && receipts[1].origin_seq > 2 {
        let archived = archived_receipts_for(path)?;
        if archived.is_empty() {
            bail!(
                "chain break at origin_seq {}: rotated tail in {} is missing its archive file beside it",
                receipts[1].origin_seq,
                path.display()
            );
        }
        let mut full = Vec::with_capacity(archived.len() + receipts.len());
        full.push(receipts[0].clone());
        full.extend(archived);
        full.extend(receipts[1..].iter().cloned());
        verify_receipts(&full).with_context(|| {
            format!(
                "rotated call receipt chain at {} does not verify against its archive",
                path.display()
            )
        })?;
    }
    report.torn_tail = torn_tail;
    Ok(report)
}

/// Every archived receipt beside the active file at `path`, in archive
/// order: sibling files named `<prefix>-<NNNN>.jsonl` (the prefix
/// [`RotationPolicy::from_env`] resolves for this path, defaulting to the
/// active file's stem), parsed in numbered order. Archive numbers are
/// unique and increasing, so concatenation restores the archived prefix
/// in chain order.
fn archived_receipts_for(path: &Path) -> Result<Vec<CallReceipt>> {
    let mut archived = Vec::new();
    for archive_path in archive_paths_for(path, None)? {
        archived.extend(read_receipts(&archive_path)?);
    }
    Ok(archived)
}

/// The archive files belonging to the active file at `path`, sorted by
/// their numeric suffix. `prefix` overrides the derived archive prefix
/// when given. See [`archived_receipts_for`].
fn archive_paths_for(path: &Path, prefix: Option<&str>) -> Result<Vec<PathBuf>> {
    let prefix = match prefix {
        Some(prefix) if !prefix.trim().is_empty() => prefix.to_string(),
        _ => archive_prefix_for(path),
    };
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(Vec::new());
    };
    let mut numbered: Vec<(u32, PathBuf)> = Vec::new();
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("listing {}", parent.display()));
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(rest) = name
            .strip_prefix(&format!("{prefix}-"))
            .and_then(|rest| rest.strip_suffix(".jsonl"))
            && let Ok(number) = rest.parse::<u32>()
        {
            numbered.push((number, entry.path()));
        }
    }
    numbered.sort_by_key(|(number, _)| *number);
    Ok(numbered.into_iter().map(|(_, path)| path).collect())
}

/// The archive prefix for the active file at `path`: the configured
/// override when present, else the file's own stem.
fn archive_prefix_for(path: &Path) -> String {
    if let Some(prefix) = RotationPolicy::from_env().archive_prefix {
        return prefix;
    }
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("mcp-call-receipts")
        .to_string()
}

/// Verify a chain already in memory, in stored order. The first receipt
/// must be `origin_seq` 1 chained from [`GENESIS_HASH`]; each `origin_seq`
/// increments by exactly 1; each `prev_hash` equals its predecessor's
/// `receipt_hash`; each `receipt_hash` recomputes from the stored fields.
/// An empty chain verifies as empty (count 0, genesis head).
pub fn verify_receipts(receipts: &[CallReceipt]) -> Result<VerifyReport> {
    verify_chain_from(receipts, 1, GENESIS_HASH.to_string())
}

/// The contiguous-chain checks of [`verify_receipts`], seeded at an
/// arbitrary expected sequence and predecessor. This is the shared core:
/// a rotated tail is a contiguous chain, it just does not start at the
/// genesis receipt the public verifier is defined from.
fn verify_chain_from(
    receipts: &[CallReceipt],
    mut expected_seq: u64,
    mut expected_prev: String,
) -> Result<VerifyReport> {
    for receipt in receipts {
        if receipt.schema != SCHEMA {
            bail!(
                "unsupported call receipt schema {:?} at origin_seq {}: this build reads {SCHEMA}",
                receipt.schema,
                receipt.origin_seq
            );
        }
        if receipt.origin_seq != expected_seq {
            bail!(
                "chain break at origin_seq {}: expected origin_seq {expected_seq}",
                receipt.origin_seq
            );
        }
        if receipt.prev_hash != expected_prev {
            bail!(
                "chain break at origin_seq {}: prev_hash is {} but the predecessor's receipt_hash is {expected_prev}",
                receipt.origin_seq,
                receipt.prev_hash
            );
        }
        let computed = receipt.compute_hash();
        if computed != receipt.receipt_hash {
            bail!(
                "receipt_hash mismatch at origin_seq {} ({}): recomputed {computed} from the stored fields, found {}",
                receipt.origin_seq,
                receipt.tool_name,
                receipt.receipt_hash
            );
        }
        expected_prev.clone_from(&receipt.receipt_hash);
        expected_seq += 1;
    }
    let (head_seq, head_hash) = match receipts.last() {
        Some(head) => (head.origin_seq, head.receipt_hash.clone()),
        None => (0, GENESIS_HASH.to_string()),
    };
    Ok(VerifyReport {
        count: receipts.len(),
        head_seq,
        head_hash,
        torn_tail: None,
    })
}

/// How a chain over `max_lines` lines would be split for rotation.
///
/// Pure planning only: nothing here moves lines between files. The split
/// this plan describes is three parts:
///
/// - the genesis anchor, `origin_seq` 1, which stays in the active file;
/// - the archived prefix, `origin_seq` 2 through the last receipt before
///   the kept tail;
/// - the kept tail, the most recent [`RotationPlan::keep_tail`] receipts.
///
/// The anchor is kept because the hashes leave no other honest shape: a
/// plain tail starts at `origin_seq` > 1 with `prev_hash` naming an
/// archived receipt, so [`verify_receipts`] — which is defined from
/// genesis — rejects it, and a `[genesis, tail...]` file breaks its
/// expected sequence and predecessor at the first tail receipt. Keeping
/// line 1 in the active file at least lets the anchor verify on its own
/// (see [`verify_tail_after_rotation`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotationPlan {
    /// Number of most-recent receipts kept after the genesis anchor.
    ///
    /// For a non-empty chain the retained lines are `1 + keep_tail`
    /// (anchor plus tail): `receipts_count - 1` when no rotation is
    /// needed, `max_lines - 1` when one is. `max_lines` of 0 or 1 both
    /// leave only the anchor (`keep_tail` 0); a 0 limit cannot be met
    /// while the anchor is retained, and such a kept file ends at the
    /// anchor, so appending to it would restart at `origin_seq` 2 — a
    /// live rotation needs a limit of at least 2 to keep a tail receipt
    /// whose successor [`append_call`] can chain from.
    pub keep_tail: usize,
    /// Name of the archive file that receives the prefix between the
    /// anchor and the kept tail, or `None` when no rotation is needed
    /// (`receipts_count <= max_lines`).
    pub archive: Option<String>,
}

/// How on-disk rotation is configured: the active file's line cap and
/// the archive file prefix. Resolved from the environment by
/// [`RotationPolicy::from_env`]; an unset or invalid cap falls back to
/// [`DEFAULT_MAX_LINES`], and a cap below 2 is treated as unset because a
/// live rotation must keep at least one tail receipt to chain from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotationPolicy {
    /// Maximum lines kept in the active file (anchor plus tail).
    pub max_lines: usize,
    /// Archive file prefix, or `None` to derive it from the active
    /// file's stem at rotation time.
    pub archive_prefix: Option<String>,
}

impl RotationPolicy {
    /// The policy from the environment: [`MAX_LINES_ENV`] and
    /// [`ARCHIVE_PREFIX_ENV`] when set and valid, defaults otherwise.
    /// Never fails: a malformed value is a configuration wart to log
    /// around, not a reason a tool call cannot record its receipt.
    pub fn from_env() -> Self {
        let max_lines = std::env::var(MAX_LINES_ENV)
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|count| *count >= 2)
            .unwrap_or(DEFAULT_MAX_LINES);
        let archive_prefix = std::env::var(ARCHIVE_PREFIX_ENV)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty() && !value.contains('/') && !value.contains('\\'));
        Self {
            max_lines,
            archive_prefix,
        }
    }
}

/// Rotate the chain file at `path` on disk when [`RotationPolicy`]
/// says it is over its cap, returning the [`RotationPlan`] applied, or
/// `None` when the log is at or under the cap (or absent/empty).
///
/// The split follows [`plan_rotation`]: the prefix between the genesis
/// anchor and the kept tail is written to a numbered archive file
/// beside `path` via a temp file renamed into place (so a crash can
/// never leave a partial archive visible), then the active file is
/// rewritten as anchor plus kept tail via a same-directory temp file
/// renamed over it. The archive lands first, so a crash between the
/// two leaves the unrotated chain intact; on retry, an archive whose
/// lines already match the prefix exactly is reused instead of
/// creating a duplicate under the next number. The chain is verified
/// in its current shape (plain or
/// already anchored) before anything moves, and appending afterwards
/// chains from the kept tail's head as usual. Serialised against
/// appends by the same process-wide lock.
pub fn rotate_at_cap(path: &Path, policy: &RotationPolicy) -> Result<Option<RotationPlan>> {
    let _guard = APPEND_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    rotate_at_cap_locked(path, policy)
}

/// [`rotate_at_cap`] for a caller already holding [`APPEND_LOCK`].
fn rotate_at_cap_locked(path: &Path, policy: &RotationPolicy) -> Result<Option<RotationPlan>> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading call receipt log {}", path.display()))?;
    let lines: Vec<String> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect();
    let receipts = read_receipts(path)?;
    if receipts.len() != lines.len() {
        bail!(
            "call receipt log {} line count does not match its parsed receipts",
            path.display()
        );
    }
    if receipts.is_empty() {
        return Ok(None);
    }
    verify_tail_after_rotation(&receipts)
        .with_context(|| format!("refusing to rotate an invalid chain in {}", path.display()))?;
    let candidate_name = next_archive_name(path, policy.archive_prefix.as_deref())?;
    let mut plan = plan_rotation(receipts.len(), policy.max_lines, &candidate_name);
    if plan.archive.is_none() {
        return Ok(None);
    }
    let keep_tail = plan.keep_tail.min(receipts.len().saturating_sub(1));
    let tail_start = receipts.len() - keep_tail;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));

    // A previous attempt that died after writing its archive but before
    // renaming the active file left that archive orphaned beside the
    // still-unrotated chain. Reuse it when its lines already match the
    // prefix this rotation would archive — writing the same prefix
    // under the next number instead would duplicate those sequences
    // and verify_path would fail concatenating both archives.
    let archived_lines = &lines[1..tail_start];
    let archive_name =
        find_reusable_archive(path, policy.archive_prefix.as_deref(), archived_lines)?
            .unwrap_or(candidate_name);
    plan.archive = Some(archive_name.clone());

    // Archive first, via a temp file renamed into place: an existing
    // numbered archive is never overwritten, a crash during the write
    // leaves only ignored temp debris (never a partial archive the
    // verifier would concatenate), and until the rewrite below lands
    // the active file is still the complete chain.
    let archive_path = parent.join(&archive_name);
    if !archive_path.is_file() {
        let archive_temp = parent.join(format!(".{archive_name}.tmp"));
        {
            let mut archive = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&archive_temp)
                .with_context(|| {
                    format!("creating call receipt archive {}", archive_temp.display())
                })?;
            for line in archived_lines {
                writeln!(archive, "{line}").with_context(|| {
                    format!("writing call receipt archive {}", archive_temp.display())
                })?;
            }
            archive.flush().with_context(|| {
                format!("flushing call receipt archive {}", archive_temp.display())
            })?;
            let _ = archive.sync_all();
        }
        if archive_path.exists() {
            let _ = std::fs::remove_file(&archive_temp);
            bail!(
                "call receipt archive {} appeared during rotation; refusing to overwrite it",
                archive_path.display()
            );
        }
        if let Err(error) = std::fs::rename(&archive_temp, &archive_path) {
            let _ = std::fs::remove_file(&archive_temp);
            return Err(error).with_context(|| {
                format!("installing call receipt archive {}", archive_path.display())
            });
        }
    }

    // Then rewrite the active file as anchor plus kept tail, via a temp
    // file in the same directory renamed over it, so the active log is
    // never observed truncated or half-written.
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("mcp-call-receipts.jsonl");
    let temp_path = parent.join(format!(".{file_name}.rotate-tmp"));
    {
        let mut temp = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp_path)
            .with_context(|| {
                format!("creating rotated call receipt log {}", temp_path.display())
            })?;
        writeln!(temp, "{}", lines[0])
            .with_context(|| format!("writing rotated call receipt log {}", temp_path.display()))?;
        for line in &lines[tail_start..] {
            writeln!(temp, "{line}").with_context(|| {
                format!("writing rotated call receipt log {}", temp_path.display())
            })?;
        }
        temp.flush().with_context(|| {
            format!("flushing rotated call receipt log {}", temp_path.display())
        })?;
        let _ = temp.sync_all();
    }
    if let Err(error) = std::fs::rename(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error).with_context(|| {
            format!(
                "replacing call receipt log {} after rotation",
                path.display()
            )
        });
    }
    store_line_count(path, 1 + keep_tail);
    Ok(Some(plan))
}

/// The name of an existing archive beside `path` whose lines already
/// match `archived_lines` exactly — the orphan of a rotation attempt
/// that died after writing its archive but before renaming the active
/// file — or `None` when no archive matches. Reusing it keeps exactly
/// one copy of the prefix in the archive sequence.
fn find_reusable_archive(
    path: &Path,
    prefix: Option<&str>,
    archived_lines: &[String],
) -> Result<Option<String>> {
    for archive_path in archive_paths_for(path, prefix)? {
        let Ok(text) = std::fs::read_to_string(&archive_path) else {
            continue;
        };
        let existing: Vec<String> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_string)
            .collect();
        if existing.as_slice() == archived_lines {
            return Ok(archive_path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string));
        }
    }
    Ok(None)
}

/// The next unused archive file name for `path`: `<prefix>-<NNNN>.jsonl`
/// with the smallest number above every existing numbered sibling.
fn next_archive_name(path: &Path, prefix: Option<&str>) -> Result<String> {
    let stem = match prefix {
        Some(prefix) if !prefix.trim().is_empty() => prefix.to_string(),
        _ => path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("mcp-call-receipts")
            .to_string(),
    };
    let mut next = 1u32;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        let entries =
            std::fs::read_dir(parent).with_context(|| format!("listing {}", parent.display()))?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(rest) = name
                .strip_prefix(&format!("{stem}-"))
                .and_then(|rest| rest.strip_suffix(".jsonl"))
                && let Ok(number) = rest.parse::<u32>()
            {
                next = next.max(number + 1);
            }
        }
    }
    Ok(format!("{stem}-{next:04}.jsonl"))
}

/// Plan a rotation for a chain of `receipts_count` receipts capped at
/// `max_lines` lines in the active file. See [`RotationPlan`] for the
/// three-part split and the meaning of `keep_tail`.
pub fn plan_rotation(receipts_count: usize, max_lines: usize, archive_name: &str) -> RotationPlan {
    if receipts_count == 0 {
        return RotationPlan {
            keep_tail: 0,
            archive: None,
        };
    }
    if receipts_count <= max_lines {
        RotationPlan {
            keep_tail: receipts_count - 1,
            archive: None,
        }
    } else {
        RotationPlan {
            keep_tail: max_lines.saturating_sub(1),
            archive: Some(archive_name.to_string()),
        }
    }
}

/// Render a [`RotationPlan`] as a single stable, greppable line:
/// `keep_tail=<n> archive=<name|none>`. `archive` is `none` when the plan
/// needs no rotation. Pure: it reads only the plan's fields.
pub fn render_rotation_plan(plan: &RotationPlan) -> String {
    format!(
        "keep_tail={} archive={}",
        plan.keep_tail,
        plan.archive.as_deref().unwrap_or("none")
    )
}

/// Verify a chain in the shape [`plan_rotation`] leaves behind: the
/// genesis anchor, then either nothing more, a contiguous continuation,
/// or the kept tail after a gap where the archived prefix was.
///
/// A plain tail and an anchored tail both fail [`verify_receipts`] by
/// construction — it expects `origin_seq` 1 chained from [`GENESIS_HASH`],
/// then each step linked to its predecessor — so this verifier splits
/// the input instead. A contiguous input delegates to
/// [`verify_receipts`] unchanged. An anchored input with a gap verifies
/// the anchor alone through `verify_receipts(&receipts[..1])`, then the
/// tail as a contiguous chain seeded by its first receipt's
/// `origin_seq` and `prev_hash`: within the tail, sequence steps,
/// predecessor links and every recomputed receipt hash are still
/// checked, at the first bad `origin_seq`.
///
/// The one link this cannot check is the junction: the first tail
/// receipt's `prev_hash` names the last archived receipt, whose fields
/// are not in this slice, so it is taken as given. Proving that junction
/// needs the archive — its last `receipt_hash` must equal that
/// `prev_hash`, with the archive itself chained from the anchor. The
/// report's `count` includes the anchor; `head_seq` and `head_hash`
/// describe the last receipt overall.
pub fn verify_tail_after_rotation(receipts: &[CallReceipt]) -> Result<VerifyReport> {
    if receipts.len() <= 1 || receipts[1].origin_seq == 2 {
        return verify_receipts(receipts);
    }
    let tail = &receipts[1..];
    if tail[0].origin_seq <= 2 {
        // `origin_seq` 2 was handled above as a (possibly broken)
        // contiguous chain; a rotated tail starts strictly after the
        // archived prefix, so 0 or 1 here is a duplicated genesis, not
        // a gap.
        bail!(
            "chain break at origin_seq {}: expected origin_seq 2 after the genesis anchor, or a rotated tail starting past the archived prefix",
            tail[0].origin_seq
        );
    }
    verify_receipts(&receipts[..1])?;
    let report = verify_chain_from(tail, tail[0].origin_seq, tail[0].prev_hash.clone())?;
    Ok(VerifyReport {
        count: receipts.len(),
        head_seq: report.head_seq,
        head_hash: report.head_hash,
        torn_tail: None,
    })
}

/// Record one dispatched `tools/call`, best-effort.
///
/// Resolves the chain file from `vault` (or the env override), extracts the
/// session id the arguments carry, and appends. Every failure — no state
/// directory, an unparseable tail, an unwritable path — is logged to stderr
/// and swallowed: observability must never be the reason a tool call fails,
/// the same rule the activity ledger follows.
///
/// Returns the appended receipt's `receipt_hash` when one was recorded, so
/// the activity journal can carry the same id; `None` when none was.
pub fn emit_best_effort(
    vault: Option<&Path>,
    principal: Option<&str>,
    tool_name: &str,
    args: Option<&Value>,
    result: &Value,
    ok: bool,
    started: Instant,
) -> Option<String> {
    let path = path_for_vault(vault)?;
    let null = Value::Null;
    let args = args.unwrap_or(&null);
    let session_id = args
        .get("session_id")
        .and_then(Value::as_str)
        .or_else(|| args.get("session").and_then(Value::as_str));
    let client = std::env::var("MEMNOTH_MCP_CLIENT_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| crate::activity::client().map(|(name, _version)| name));
    let definition_hash = definition_hash_for_tool(tool_name);
    let duration_ms = started.elapsed().as_millis() as u64;
    match append_call(
        &path,
        tool_name,
        &definition_hash,
        args,
        result,
        principal,
        session_id,
        client.as_deref(),
        ok,
        duration_ms,
        now_ms(),
    ) {
        Ok(receipt) => Some(receipt.receipt_hash),
        Err(error) => {
            eprintln!("memnoth-mcp: call receipt not recorded for {tool_name}: {error:#}");
            None
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_chain(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "memnoth-call-receipt-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(RECEIPTS_DIR).join(RECEIPT_FILE);
        (dir, path)
    }

    fn append_sample(
        path: &Path,
        tool: &str,
        args: &Value,
        result: &Value,
        at_ms: i64,
    ) -> CallReceipt {
        append_call(
            path,
            tool,
            &definition_hash_for_tool(tool),
            args,
            result,
            Some("alice"),
            Some("session-1"),
            Some("test-host"),
            true,
            3,
            at_ms,
        )
        .expect("appending a call receipt")
    }

    #[allow(clippy::too_many_arguments)]
    fn append_sample_with_policy(
        path: &Path,
        policy: &RotationPolicy,
        tool: &str,
        args: &Value,
        result: &Value,
        at_ms: i64,
    ) -> CallReceipt {
        append_call_with_policy(
            path,
            tool,
            &definition_hash_for_tool(tool),
            args,
            result,
            Some("alice"),
            Some("session-1"),
            Some("test-host"),
            true,
            3,
            at_ms,
            policy,
        )
        .expect("appending a call receipt")
    }

    fn seqs(receipts: &[CallReceipt]) -> Vec<u64> {
        receipts.iter().map(|receipt| receipt.origin_seq).collect()
    }

    #[test]
    fn chain_append_and_verify() {
        let (dir, path) = tmp_chain("append");
        let first = append_sample(
            &path,
            "mem_search",
            &json!({"query": "alpha"}),
            &json!({"hits": 1}),
            1_000,
        );
        let second = append_sample(
            &path,
            "mem_search",
            &json!({"query": "beta"}),
            &json!({"hits": 2}),
            2_000,
        );
        let third = append_sample(&path, "now", &json!({}), &json!({"now_ms": 3}), 3_000);

        assert_eq!(first.origin_seq, 1);
        assert_eq!(first.prev_hash, GENESIS_HASH);
        assert!(first.receipt_hash.starts_with("sha256:"));
        assert_eq!(second.origin_seq, 2);
        assert_eq!(second.prev_hash, first.receipt_hash);
        assert_eq!(third.origin_seq, 3);
        assert_eq!(third.prev_hash, second.receipt_hash);
        assert_eq!(first.principal.as_deref(), Some("alice"));
        assert_eq!(first.session_id.as_deref(), Some("session-1"));

        let report = verify_path(&path).expect("an appended chain verifies");
        assert_eq!(report.count, 3);
        assert_eq!(report.head_seq, 3);
        assert_eq!(report.head_hash, third.receipt_hash);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tail_read_spans_chunks_behind_a_long_line() {
        // A receipt longer than one 8 KiB read chunk must still be found
        // whole as the tail when the next receipt appends behind it.
        let (dir, path) = tmp_chain("longtail");
        let long_principal = "p".repeat(9_000);
        let first = append_call(
            &path,
            "now",
            &definition_hash_for_tool("now"),
            &json!({}),
            &json!({"now_ms": 1}),
            Some(&long_principal),
            None,
            None,
            true,
            1,
            1_000,
        )
        .unwrap();
        let second = append_sample(&path, "now", &json!({}), &json!({"now_ms": 2}), 2_000);
        assert_eq!(second.origin_seq, 2);
        assert_eq!(second.prev_hash, first.receipt_hash);
        assert_eq!(verify_path(&path).unwrap().head_hash, second.receipt_hash);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tamper_detection_names_the_first_bad_link() {
        let (dir, path) = tmp_chain("tamper");
        append_sample(
            &path,
            "mem_search",
            &json!({"query": "alpha"}),
            &json!({"hits": 1}),
            1_000,
        );
        append_sample(&path, "now", &json!({}), &json!({"now_ms": 2}), 2_000);

        // Editing a stored field breaks that receipt's own hash.
        let mut receipts = read_receipts(&path).unwrap();
        receipts[0].tool_name = "mem_search_tampered".to_string();
        let error = verify_receipts(&receipts).expect_err("an edited receipt must not verify");
        let message = format!("{error:#}");
        assert!(message.contains("origin_seq 1"), "{message}");
        assert!(message.contains("receipt_hash mismatch"), "{message}");

        // Rewriting a predecessor link and re-sealing that receipt makes
        // its own hash recompute cleanly, so the break must surface as a
        // prev_hash mismatch against the stored predecessor instead.
        let mut receipts = read_receipts(&path).unwrap();
        receipts[1].prev_hash = GENESIS_HASH.to_string();
        receipts[1].seal();
        let error = verify_receipts(&receipts).expect_err("a rewritten link must not verify");
        let message = format!("{error:#}");
        assert!(message.contains("origin_seq 2"), "{message}");
        assert!(message.contains("prev_hash"), "{message}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn args_and_results_are_never_stored() {
        let (dir, path) = tmp_chain("privacy");
        let args_canary = "CANARY-ARGS-9f27d1-secret";
        let result_canary = "CANARY-RESULT-41aa02-secret";
        let receipt = append_sample(
            &path,
            "mem_add_fact",
            &json!({"entity_name": "e", "content": args_canary}),
            &json!({"stored": result_canary}),
            1_000,
        );
        assert!(receipt.args_hash.starts_with("sha256:"));
        assert_ne!(receipt.args_hash, args_canary);
        assert_ne!(receipt.result_hash, result_canary);

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains(args_canary),
            "raw arguments reached the log: {text}"
        );
        assert!(
            !text.contains(result_canary),
            "raw results reached the log: {text}"
        );
        let stored: Value = serde_json::from_str(text.trim()).unwrap();
        assert!(stored.get("arguments").is_none(), "{stored}");
        assert!(stored.get("args").is_none(), "{stored}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hash_value_ignores_key_order_but_not_content() {
        let a = hash_value(&json!({"b": 1, "a": {"d": 2, "c": [3]}}));
        let b = hash_value(&json!({"a": {"c": [3], "d": 2}, "b": 1}));
        assert_eq!(
            a, b,
            "a caller that reorders its arguments must hash the same"
        );
        assert_ne!(a, hash_value(&json!({"a": {"c": [4], "d": 2}, "b": 1})));
    }

    #[test]
    fn missing_log_is_not_a_verified_chain() {
        let (dir, path) = tmp_chain("missing");
        let error = verify_path(&path).expect_err("a missing log must not verify");
        assert!(format!("{error:#}").contains("does not exist"), "{error:#}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn definition_hash_is_stable_and_tool_sensitive() {
        let search = definition_hash_for_tool("mem_search");
        assert_eq!(search.len(), 71, "sha256: plus 64 hex chars: {search}");
        assert!(search.starts_with("sha256:"));
        assert_eq!(search, definition_hash_for_tool("mem_search"));
        assert_ne!(search, definition_hash_for_tool("mem_find_facts"));
        // An unknown name still binds the name itself.
        assert_eq!(
            definition_hash_for_tool("no_such_tool"),
            hash_value(&json!({"name": "no_such_tool"}))
        );
    }

    #[test]
    fn rotation_plan_keeps_everything_at_or_under_the_limit() {
        // Under the limit, and exactly at it, nothing archives: the tail
        // after the genesis anchor is every receipt but the first.
        assert_eq!(
            plan_rotation(0, 4, "archive.jsonl"),
            RotationPlan {
                keep_tail: 0,
                archive: None,
            }
        );
        assert_eq!(
            plan_rotation(3, 4, "archive.jsonl"),
            RotationPlan {
                keep_tail: 2,
                archive: None,
            }
        );
        assert_eq!(
            plan_rotation(4, 4, "archive.jsonl"),
            RotationPlan {
                keep_tail: 3,
                archive: None,
            }
        );
    }

    #[test]
    fn rotation_plan_archives_the_prefix_beyond_the_limit() {
        // Over the limit the active file would hold the anchor plus
        // `max_lines - 1` tail receipts; everything between them is the
        // prefix the archive file receives.
        let plan = plan_rotation(10, 4, "mcp-call-receipts-0001.jsonl");
        assert_eq!(plan.keep_tail, 3);
        assert_eq!(
            plan.archive.as_deref(),
            Some("mcp-call-receipts-0001.jsonl")
        );
        let archived = 10 - (1 + plan.keep_tail);
        assert_eq!(archived, 6, "origin_seq 2 through 7 would archive");

        // A limit of 1 leaves room for the anchor alone.
        let anchor_only = plan_rotation(10, 1, "mcp-call-receipts-0001.jsonl");
        assert_eq!(anchor_only.keep_tail, 0);
        assert!(anchor_only.archive.is_some());
    }

    #[test]
    fn render_rotation_plan_without_rotation_is_exact() {
        let plan = plan_rotation(3, 4, "archive.jsonl");
        assert_eq!(render_rotation_plan(&plan), "keep_tail=2 archive=none");

        let empty = plan_rotation(0, 4, "archive.jsonl");
        assert_eq!(render_rotation_plan(&empty), "keep_tail=0 archive=none");
    }

    #[test]
    fn render_rotation_plan_with_rotation_is_exact() {
        let plan = plan_rotation(10, 4, "mcp-call-receipts-0001.jsonl");
        assert_eq!(
            render_rotation_plan(&plan),
            "keep_tail=3 archive=mcp-call-receipts-0001.jsonl"
        );

        let anchor_only = plan_rotation(10, 1, "mcp-call-receipts-0001.jsonl");
        assert_eq!(
            render_rotation_plan(&anchor_only),
            "keep_tail=0 archive=mcp-call-receipts-0001.jsonl"
        );
    }

    #[test]
    fn anchored_tail_verifies_after_rotation() {
        let (dir, path) = tmp_chain("rotation");
        for index in 1..=6 {
            append_sample(
                &path,
                "mem_search",
                &json!({"query": index}),
                &json!({"hits": index}),
                index * 1_000,
            );
        }
        let receipts = read_receipts(&path).unwrap();
        verify_receipts(&receipts).expect("the unrotated chain verifies");

        let plan = plan_rotation(receipts.len(), 3, "mcp-call-receipts-0001.jsonl");
        assert_eq!(plan.keep_tail, 2);
        assert!(plan.archive.is_some());
        let archived: Vec<u64> = receipts[1..receipts.len() - plan.keep_tail]
            .iter()
            .map(|receipt| receipt.origin_seq)
            .collect();
        assert_eq!(
            archived,
            vec![2, 3, 4],
            "the prefix between anchor and tail"
        );

        // The shape rotation leaves behind: genesis anchor, then the
        // kept tail. Neither this nor the plain tail passes the plain
        // genesis verifier, which is why rotation needs its own check.
        let mut anchored = vec![receipts[0].clone()];
        anchored.extend(receipts[receipts.len() - plan.keep_tail..].iter().cloned());
        let plain_error =
            verify_receipts(&anchored).expect_err("an anchored tail is not a plain chain");
        assert!(
            format!("{plain_error:#}").contains("expected origin_seq 2"),
            "{plain_error:#}"
        );
        let tail_error = verify_receipts(&receipts[receipts.len() - plan.keep_tail..])
            .expect_err("a plain tail is not a chain from genesis");
        assert!(
            format!("{tail_error:#}").contains("expected origin_seq 1"),
            "{tail_error:#}"
        );

        let report = verify_tail_after_rotation(&anchored).expect("the anchored tail verifies");
        assert_eq!(report.count, 3, "anchor plus the two kept tail receipts");
        assert_eq!(report.head_seq, 6);
        assert_eq!(report.head_hash, receipts[5].receipt_hash);

        // An unrotated chain is still accepted by the same entry point.
        assert_eq!(verify_tail_after_rotation(&receipts).unwrap().count, 6);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn torn_final_line_is_reported_and_repaired_before_append() {
        let (dir, path) = tmp_chain("torn");
        let first = append_sample(
            &path,
            "mem_search",
            &json!({"query": "alpha"}),
            &json!({"hits": 1}),
            1_000,
        );
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            file.write_all(b"{\"schema\":\"mn-call/1\",\"origin_seq\":2")
                .unwrap();
        }
        let bytes = std::fs::read(&path).unwrap();
        let torn_offset = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|index| index as u64 + 1)
            .unwrap();
        let torn_bytes = bytes.len() - torn_offset as usize;

        let report = verify_path(&path).expect("the valid prefix still verifies");
        assert_eq!(report.count, 1);
        assert_eq!(report.head_seq, 1);
        assert_eq!(
            report.torn_tail,
            Some(TornTail {
                offset: torn_offset,
                bytes: torn_bytes,
            })
        );

        let second = append_sample(&path, "now", &json!({}), &json!({"now_ms": 2}), 2_000);
        assert_eq!(second.origin_seq, 2);
        assert_eq!(second.prev_hash, first.receipt_hash);
        let clean = verify_path(&path).expect("the repaired chain verifies");
        assert_eq!(clean.count, 2);
        assert_eq!(clean.torn_tail, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tampering_in_the_valid_prefix_is_still_rejected_with_a_torn_tail() {
        let (dir, path) = tmp_chain("torn-tamper");
        append_sample(
            &path,
            "mem_search",
            &json!({"query": "alpha"}),
            &json!({"hits": 1}),
            1_000,
        );
        let text = std::fs::read_to_string(&path).unwrap();
        let tampered = text.replace("mem_search", "mem_search_tampered");
        std::fs::write(&path, format!("{tampered}{{\"partial\":")).unwrap();
        let error = verify_path(&path).expect_err("tampering in the prefix must fail");
        let message = format!("{error:#}");
        assert!(message.contains("origin_seq 1"), "{message}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn append_waits_for_the_cross_process_lock_file() {
        let (dir, path) = tmp_chain("lock");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lock_path = receipt_lock_path(&path);
        let lock_file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap();
        lock_file.lock().unwrap();
        let thread_path = path.clone();
        let handle = std::thread::spawn(move || {
            append_sample(
                &thread_path,
                "now",
                &json!({}),
                &json!({"now_ms": 1}),
                1_000,
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(
            !handle.is_finished(),
            "append must wait for the OS lock held by another handle"
        );
        lock_file.unlock().unwrap();
        let receipt = handle.join().unwrap();
        assert_eq!(receipt.origin_seq, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn anchored_tail_verification_rejects_tampering() {
        let (dir, path) = tmp_chain("rotation-tamper");
        for index in 1..=5 {
            append_sample(
                &path,
                "now",
                &json!({}),
                &json!({"now_ms": index}),
                index * 1_000,
            );
        }
        let receipts = read_receipts(&path).unwrap();
        let anchored = |receipts: &[CallReceipt]| {
            let mut kept = vec![receipts[0].clone()];
            kept.extend(receipts[receipts.len() - 2..].iter().cloned());
            kept
        };

        // Editing a kept tail receipt breaks its own recomputed hash.
        let mut kept = anchored(&receipts);
        kept[2].tool_name = "now_tampered".to_string();
        let error = verify_tail_after_rotation(&kept).expect_err("a tampered tail must not verify");
        let message = format!("{error:#}");
        assert!(message.contains("origin_seq 5"), "{message}");
        assert!(message.contains("receipt_hash mismatch"), "{message}");

        // Editing the anchor itself is caught by verifying it alone.
        let mut kept = anchored(&receipts);
        kept[0].tool_name = "now_tampered".to_string();
        let error =
            verify_tail_after_rotation(&kept).expect_err("a tampered anchor must not verify");
        let message = format!("{error:#}");
        assert!(message.contains("origin_seq 1"), "{message}");
        assert!(message.contains("receipt_hash mismatch"), "{message}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rotation_on_disk_crossing_the_cap_archives_each_prefix() {
        let (dir, path) = tmp_chain("rotate-disk");
        let policy = RotationPolicy {
            max_lines: 3,
            archive_prefix: None,
        };
        for index in 1..=6 {
            append_sample_with_policy(
                &path,
                &policy,
                "now",
                &json!({}),
                &json!({"now_ms": index}),
                index * 1_000,
            );
        }

        // Each append past the cap of 3 archived one prefix receipt, so
        // the active file is the anchor plus the last two receipts.
        let active = read_receipts(&path).unwrap();
        assert_eq!(seqs(&active), vec![1, 5, 6]);
        assert_eq!(active.len(), 3);

        let parent = path.parent().unwrap();
        let mut archived_seqs = Vec::new();
        for number in 1..=3 {
            let archive = parent.join(format!("mcp-call-receipts-{number:04}.jsonl"));
            let archived = read_receipts(&archive).unwrap();
            assert_eq!(archived.len(), 1, "archive {number}");
            archived_seqs.extend(seqs(&archived));
        }
        assert_eq!(archived_seqs, vec![2, 3, 4]);

        // verify_path proves the junction: archive head chains from the
        // anchor and the kept tail chains from the last archived receipt.
        let report = verify_path(&path).expect("a rotated chain verifies against its archives");
        assert_eq!(report.count, 3);
        assert_eq!(report.head_seq, 6);
        assert_eq!(report.head_hash, active[2].receipt_hash);

        // Appending after rotation chains from the kept tail's head and
        // rotates again, archiving seq 5.
        let seventh = append_sample_with_policy(
            &path,
            &policy,
            "now",
            &json!({}),
            &json!({"now_ms": 7}),
            7_000,
        );
        assert_eq!(seventh.origin_seq, 7);
        assert_eq!(seventh.prev_hash, active[2].receipt_hash);
        let active = read_receipts(&path).unwrap();
        assert_eq!(seqs(&active), vec![1, 6, 7]);
        let report = verify_path(&path).expect("the twice-rotated chain verifies");
        assert_eq!(report.head_seq, 7);
        assert_eq!(report.head_hash, seventh.receipt_hash);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rotation_under_the_cap_creates_no_archive() {
        let (dir, path) = tmp_chain("rotate-under-cap");
        let policy = RotationPolicy {
            max_lines: 10,
            archive_prefix: None,
        };
        for index in 1..=3 {
            append_sample_with_policy(
                &path,
                &policy,
                "now",
                &json!({}),
                &json!({"now_ms": index}),
                index * 1_000,
            );
        }
        let mut names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        // The cross-process lock file is expected beside the log; what
        // under-cap appends must not create is any archive file.
        assert_eq!(
            names,
            vec![RECEIPT_FILE.to_string(), format!("{RECEIPT_FILE}.lock")]
        );
        assert!(rotate_at_cap(&path, &policy).unwrap().is_none());
        assert_eq!(verify_path(&path).unwrap().count, 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rotate_at_cap_performs_the_planned_split_on_disk() {
        let (dir, path) = tmp_chain("rotate-at-cap");
        let roomy = RotationPolicy {
            max_lines: 100,
            archive_prefix: None,
        };
        for index in 1..=6 {
            append_sample_with_policy(
                &path,
                &roomy,
                "now",
                &json!({}),
                &json!({"now_ms": index}),
                index * 1_000,
            );
        }
        let tight = RotationPolicy {
            max_lines: 3,
            archive_prefix: None,
        };
        let plan = rotate_at_cap(&path, &tight)
            .unwrap()
            .expect("six receipts over a cap of three rotate");
        assert_eq!(plan.keep_tail, 2);
        assert_eq!(
            plan.archive.as_deref(),
            Some("mcp-call-receipts-0001.jsonl")
        );
        let active = read_receipts(&path).unwrap();
        assert_eq!(seqs(&active), vec![1, 5, 6]);
        let archive = path.parent().unwrap().join("mcp-call-receipts-0001.jsonl");
        assert_eq!(seqs(&read_receipts(&archive).unwrap()), vec![2, 3, 4]);
        assert_eq!(verify_path(&path).unwrap().head_seq, 6);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rotation_retry_reuses_orphan_archive_left_by_crash_before_rename() {
        let (dir, path) = tmp_chain("rotate-orphan");
        let roomy = RotationPolicy {
            max_lines: 100,
            archive_prefix: None,
        };
        for index in 1..=6 {
            append_sample_with_policy(
                &path,
                &roomy,
                "now",
                &json!({}),
                &json!({"now_ms": index}),
                index * 1_000,
            );
        }

        // Simulate a crash after writing archive 0001 but before the
        // active file was rewritten: the complete prefix (seq 2..=4 at
        // a cap of 3) sits beside the still-unrotated chain.
        let raw_lines: Vec<String> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        let parent = path.parent().unwrap();
        let orphan = parent.join("mcp-call-receipts-0001.jsonl");
        std::fs::write(&orphan, format!("{}\n", raw_lines[1..4].join("\n"))).unwrap();

        // The retry reuses the orphan instead of duplicating its
        // contents under 0002, then completes the rotation.
        let tight = RotationPolicy {
            max_lines: 3,
            archive_prefix: None,
        };
        let plan = rotate_at_cap(&path, &tight)
            .unwrap()
            .expect("the retry completes the interrupted rotation");
        assert_eq!(
            plan.archive.as_deref(),
            Some("mcp-call-receipts-0001.jsonl"),
            "the orphan archive is reused, not duplicated"
        );
        assert!(
            !parent.join("mcp-call-receipts-0002.jsonl").exists(),
            "no duplicate archive is created"
        );
        assert_eq!(seqs(&read_receipts(&path).unwrap()), vec![1, 5, 6]);
        assert_eq!(verify_path(&path).unwrap().head_seq, 6);

        // And rotation keeps working afterwards: the next crossing
        // archives seq 5 under the next number, chain still verifying.
        let seventh = append_sample_with_policy(
            &path,
            &tight,
            "now",
            &json!({}),
            &json!({"now_ms": 7}),
            7_000,
        );
        assert_eq!(seventh.origin_seq, 7);
        assert_eq!(seqs(&read_receipts(&path).unwrap()), vec![1, 6, 7]);
        assert_eq!(verify_path(&path).unwrap().head_seq, 7);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn verify_path_rejects_a_rotation_whose_archive_is_missing_or_tampered() {
        let (dir, path) = tmp_chain("rotate-junction");
        let roomy = RotationPolicy {
            max_lines: 100,
            archive_prefix: None,
        };
        for index in 1..=6 {
            append_sample_with_policy(
                &path,
                &roomy,
                "now",
                &json!({}),
                &json!({"now_ms": index}),
                index * 1_000,
            );
        }
        let tight = RotationPolicy {
            max_lines: 3,
            archive_prefix: None,
        };
        rotate_at_cap(&path, &tight)
            .unwrap()
            .expect("rotation applies");
        let archive = path.parent().unwrap().join("mcp-call-receipts-0001.jsonl");
        assert!(verify_path(&path).is_ok());

        // Without its archive the tail's junction has no proof.
        let saved = std::fs::read_to_string(&archive).unwrap();
        std::fs::remove_file(&archive).unwrap();
        let error = verify_path(&path).expect_err("a missing archive must not verify");
        assert!(
            format!("{error:#}").contains("missing its archive"),
            "{error:#}"
        );

        // A tampered archive breaks the reconstructed chain at its seq.
        std::fs::write(
            &archive,
            saved.replace("\"tool_name\":\"now\"", "\"tool_name\":\"now_tampered\""),
        )
        .unwrap();
        let error = verify_path(&path).expect_err("a tampered archive must not verify");
        let message = format!("{error:#}");
        assert!(message.contains("receipt_hash mismatch"), "{message}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
