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
//! Rotation is planned, not yet performed on files: [`plan_rotation`]
//! decides how much of the tail stays beside the genesis anchor, and
//! [`verify_tail_after_rotation`] checks that anchored shape. A rotated
//! kept file is not a plain chain [`verify_receipts`] accepts — the gap
//! after the anchor is expected there, and is a break everywhere else.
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
/// Directory under the vault's parent holding the chain file.
const RECEIPTS_DIR: &str = "receipts";
/// The chain file inside the receipts directory.
const RECEIPT_FILE: &str = "mcp-call-receipts.jsonl";

/// Serialises appends within this process, so the read-tail-then-append
/// sequence cannot interleave two receipts with the same predecessor.
static APPEND_LOCK: Mutex<()> = Mutex::new(());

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

/// The outcome of a successful chain verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    /// Number of receipts in the chain.
    pub count: usize,
    /// `origin_seq` of the last receipt, or 0 for an empty chain.
    pub head_seq: u64,
    /// `receipt_hash` of the last receipt, or [`GENESIS_HASH`] when empty.
    pub head_hash: String,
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
    let _guard = APPEND_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (seq, prev_hash) = match last_receipt(path)? {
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

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let line = serde_json::to_string(&receipt).context("serialising a call receipt")?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("opening call receipt log {}", path.display()))?;
    writeln!(file, "{line}")
        .with_context(|| format!("appending to call receipt log {}", path.display()))?;
    file.flush()
        .with_context(|| format!("flushing call receipt log {}", path.display()))?;
    Ok(receipt)
}

/// The last receipt in the chain at `path`, reading only the tail of the
/// file. `None` when the file is absent or empty.
fn last_receipt(path: &Path) -> Result<Option<CallReceipt>> {
    let Some(line) = last_line(path)? else {
        return Ok(None);
    };
    let receipt: CallReceipt = serde_json::from_str(&line).with_context(|| {
        format!(
            "the last call receipt in {} is not a valid receipt",
            path.display()
        )
    })?;
    Ok(Some(receipt))
}

/// The last non-empty line of `path`, found by reading backwards in chunks
/// so appending never costs a full-file read. `None` when the file is
/// absent or holds no non-empty line.
fn last_line(path: &Path) -> Result<Option<String>> {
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
    // Grow the buffered suffix until a newline sits before the last line
    // (so that line is whole) or the buffer reaches the start of the file.
    // A trailing newline alone does not count: a last line longer than one
    // chunk ends in one too, and stopping there would return its tail as
    // if it were a whole receipt.
    let mut buf: Vec<u8> = Vec::new();
    let mut pos = len;
    while pos > 0 {
        let chunk_len = 8192u64.min(pos);
        pos -= chunk_len;
        file.seek(SeekFrom::Start(pos))?;
        let mut chunk = vec![0u8; chunk_len as usize];
        file.read_exact(&mut chunk)?;
        chunk.extend_from_slice(&buf);
        buf = chunk;
        let whole = buf
            .iter()
            .rposition(|byte| *byte != b'\n' && *byte != b'\r')
            .map(|end| buf[..end].contains(&b'\n'))
            .unwrap_or(false);
        if whole {
            break;
        }
    }
    let text = String::from_utf8(buf)
        .with_context(|| format!("call receipt log {} is not UTF-8", path.display()))?;
    let mut lines = text.lines();
    if pos > 0 {
        // The first segment is a partial line (the buffer started
        // mid-line); drop it. The newline that stopped the loop
        // guarantees at least one whole line follows.
        let _ = lines.next();
    }
    Ok(lines
        .rfind(|line| !line.trim().is_empty())
        .map(str::to_string))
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

/// Verify the chain file at `path`: schema, sequence, predecessor links and
/// every receipt hash, naming the first bad `origin_seq` on failure.
/// A missing file fails with the reason stated, never as an empty success.
pub fn verify_path(path: &Path) -> Result<VerifyReport> {
    if !path.is_file() {
        bail!(
            "call receipt log does not exist at {}: a missing log is not a verified chain",
            path.display()
        );
    }
    verify_receipts(&read_receipts(path)?)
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
}
