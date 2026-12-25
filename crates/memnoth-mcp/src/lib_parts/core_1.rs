/// The cache hint for a kind of content. Pure, so the ledger's effect on a
/// host's caching is testable without a filesystem.
fn cache_ttl(kind: CacheKind) -> i64 {
    match kind {
        CacheKind::Definitions => DEFINITION_CACHE_TTL_MS,
        CacheKind::Vault => WORKSPACE_DERIVED_TTL_MS,
        // A ledger that reports work outstanding is a statement that the answer
        // is already out of date. Zero, not "a little" — there is no honest
        // TTL for a result we have just been told is incomplete.
        CacheKind::WorkspaceIndex {
            stale_files,
            watcher_pending,
        } if stale_files > 0 || watcher_pending > 0 => 0,
        CacheKind::WorkspaceIndex { .. } => WORKSPACE_DERIVED_TTL_MS,
    }
}
/// The profiles a tool belongs to, from `TOOL_PROFILES`.
///
/// An unknown name returns an empty slice: a typo hides a tool from every
/// narrow profile rather than inventing exposure for it.
/// `tests::profile_membership_is_a_pure_function_of_metadata` fails when a
/// defined tool is missing a row, so that empty slice is a test failure and
/// never a silent Full-only tool.
fn profiles_of(tool: &str) -> Vec<Profile> {
    match memnoth_capability::TOOL_PROFILES
        .iter()
        .find(|(name, _)| *name == tool)
    {
        Some((_, profiles)) => profiles
            .iter()
            .filter_map(|profile| Profile::from_capability(*profile))
            .collect(),
        // No row: the tool is reachable from `Full` only, which the parity test
        // treats as a failure rather than as a silent policy.
        None => Vec::new(),
    }
}
/// Create the directory a vault path lives in.
///
/// SQLite reports a missing *directory* as "unable to open database file"
/// (error 14), which is indistinguishable from a permissions problem — a first
/// run from a fresh workspace looked like a broken install rather than an
/// uncreated `.memnoth/`. Every entry point creates it here.
fn ensure_vault_parent(db: &Path) -> Result<()> {
    if let Some(parent) = db.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    Ok(())
}
/// Run one tool by name with no transport in front of it.
///
/// This is the **same dispatcher** `tools/call` goes through: the profile gate,
/// the multi-round-trip confirmation, the task-eligible path and every tool body
/// are the ones a stdio host reaches. Only the JSON-RPC envelope is removed.
/// `memnoth mcp call` uses it, which is what lets the CLI reach every tool the
/// server advertises instead of the eleven the runtime router happens to own.
///
/// `db` is the vault the server would have been pointed at. It is created when
/// absent, exactly as `mcp serve` creates it, so a call from a fresh workspace
/// reports an empty vault rather than "no such file".
pub fn call(
    db: &Path,
    profile: memnoth_capability::Profile,
    name: &str,
    args: &Value,
) -> Result<Value> {
    let Some(profile) = Profile::from_capability(profile) else {
        anyhow::bail!("unknown tool profile");
    };
    if profile == Profile::Agent {
        anyhow::bail!("the agent profile needs the HTTP transport; use `memnoth mcp serve --http`");
    }
    #[cfg(not(test))]
    crate::kg_tools::configure_trusted_workspace(Some(db))?;
    ensure_vault_parent(db)?;
    let engine = memnoth_engine::open_vault(db)?;
    let coord = Coord::open(db)?;
    let args = crate::kg_tools::with_default_workspace(name, args, Some(db));
    let params = json!({ "name": name, "arguments": args });
    tools_call(&engine, &coord, profile, &params, None, Some(db))
}
/// Prove the MCP wire: spawn the stdio server under the active profile, probe it with
/// `server/discover` (the stateless 2026-07-28 discovery RPC), run a cursor-paginated
/// `tools/list`, and compare the returned count against the profile promise. This is the
/// function `memnoth mcp doctor` reaches into, so a CLI flag and the crate's own probe
/// can never disagree about what a healthy server looks like.
///
/// `db` is the vault the spawned server serves. A temporary path is fine — the server only
/// needs a writable database, not a populated one.
pub async fn doctor(db: &Path) -> Result<DoctorReport> {
    use std::io::{BufRead, BufReader, Write};

    let profile = Profile::from_env()?;
    // The probe must count what tools/list actually serves: the web tools are
    // definition-visible in code/full but exposure-gated on the env switch.
    let promise = crate::web::advertised_tools(profile).len();

    let mut command = std::process::Command::new("memnoth-mcp");
    command.arg("--db").arg(db);
    command.stdin(std::process::Stdio::piped());
    command.stdout(std::process::Stdio::piped());
    command.stderr(std::process::Stdio::piped());
    let mut child = command
        .spawn()
        .with_context(|| "failed to spawn memnoth-mcp server")?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    let stdout = BufReader::new(child.stdout.take().expect("stdout piped"));
    let mut lines = stdout.lines();

    let mut next_id: u64 = 1;
    let mut cursor: Option<String> = None;
    let mut tools = 0usize;
    let mut handshake = false;
    let mut error: Option<String> = None;

    // server/discover: the stateless probe. The named version is declared in
    // `_meta` on this and every later request; `server/discover` itself is
    // callable either way, so it can report what the server speaks.
    let discover = json!({
        "jsonrpc": "2.0",
        "id": next_id,
        "method": "server/discover",
        "params": {
            "_meta": {
                META_PROTOCOL_VERSION: LATEST_PROTOCOL_VERSION,
                META_CLIENT_CAPABILITIES: {},
            },
            "clientInfo": {"name": "memnoth-mcp doctor", "version": env!("CARGO_PKG_VERSION")}
        }
    });
    next_id += 1;
    let discover_text =
        serde_json::to_string(&discover).expect("serializing a static JSON value cannot fail");
    if writeln!(stdin, "{discover_text}").is_err() || stdin.flush().is_err() {
        error = Some("server closed stdin during server/discover".to_owned());
    } else {
        let reply_text = match lines.next() {
            Some(Ok(line)) => line,
            Some(Err(e)) => bail!("failed to read server/discover reply: {e}"),
            None => bail!("stream closed before reply to server/discover"),
        };
        let reply: Value = serde_json::from_str(&reply_text)
            .with_context(|| format!("server/discover reply was not JSON: {reply_text}"))?;
        let versions: Vec<&str> = reply
            .pointer("/result/protocolVersions")
            .and_then(Value::as_array)
            .map(|versions| versions.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        handshake = reply.get("error").is_none() && versions.contains(&LATEST_PROTOCOL_VERSION);
        if !handshake {
            error = Some(format!(
                "server/discover failed: {}",
                reply
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("server does not advertise 2026-07-28")
            ));
        }
    }

    // cursor-paginated tools/list
    if error.is_none() {
        loop {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let request = json!({
                "jsonrpc": "2.0",
                "id": next_id,
                "method": "tools/list",
                "params": params
            });
            let request_text = serde_json::to_string(&request)
                .expect("serializing a static JSON value cannot fail");
            next_id += 1;
            if writeln!(stdin, "{request_text}").is_err() || stdin.flush().is_err() {
                error = Some("server closed stdin during tools/list".to_owned());
                break;
            }
            match lines.next() {
                Some(Ok(line)) => {
                    let reply: Value = match serde_json::from_str(&line) {
                        Ok(v) => v,
                        Err(_) => {
                            error = Some("tools/list reply was not JSON".to_owned());
                            break;
                        }
                    };
                    if let Some(err) = reply.get("error") {
                        error = Some(format!("tools/list failed: {err}"));
                        break;
                    }
                    let page = reply
                        .pointer("/result/tools")
                        .and_then(Value::as_array)
                        .map(|array| array.len())
                        .unwrap_or(0);
                    tools += page;
                    cursor = reply
                        .pointer("/result/nextCursor")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    if cursor.is_none() {
                        break;
                    }
                }
                Some(Err(_)) => {
                    error = Some("failed to read tools/list reply".to_owned());
                    break;
                }
                None => {
                    error = Some("stream closed before reply to tools/list".to_owned());
                    break;
                }
            }
        }
    }

    let _ = child.kill();
    let _ = child.wait();

    let report = DoctorReport {
        profile: profile.name().to_owned(),
        promise,
        tools,
        handshake,
        error,
        surface: render_surface_status(),
    };
    Ok(report)
}
fn profile_name(profile: Profile) -> &'static str {
    match profile {
        Profile::Micro => "micro",
        Profile::Memory => "memory",
        Profile::Coord => "coord",
        Profile::Code => "code",
        Profile::Full => "full",
        Profile::Agent => "agent",
    }
}
/// NDJSON JSON-RPC loop over any byte transport. Split out of
/// `run_stdio_server` so tests can drive the real loop over in-memory pipes.
pub(crate) async fn serve<R, W>(
    engine: MemoryEngine,
    coord: Coord,
    profile: Profile,
    vault: Option<&Path>,
    stdin: R,
    mut stdout: W,
    agent: Option<std::sync::Arc<AgentBridge>>,
) -> Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let mut lines = BufReader::new(stdin).lines();
    // A stdio process is a single connection. `initialize` selects the
    // legacy response envelope for the rest of this process; modern clients
    // can still start directly with `server/discover` or another RPC.
    let mut legacy = false;
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(error) => {
                // A malformed line is a JSON-RPC parse error, not silence:
                // the host is waiting on an id it will never see otherwise.
                // Reply -32700 with a null id and keep serving.
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("Parse error: {error}"),
                    }
                });
                let resp = if legacy { legacy_response(resp) } else { resp };
                stdout.write_all(resp.to_string().as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
                continue;
            }
        };
        match msg.get("method").and_then(Value::as_str) {
            Some("initialize") => {
                if let Some(resp) = legacy_initialize(&msg) {
                    legacy = resp.get("result").is_some();
                    stdout.write_all(resp.to_string().as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    stdout.flush().await?;
                    // First connect to a fresh repo: build its graph in the
                    // background, after the handshake answer has gone out.
                    if legacy {
                        crate::kg_index::maybe_autoindex(vault);
                    }
                }
                continue;
            }
            // The initialized notification is the second half of the 2025
            // lifecycle. JSON-RPC notifications are acknowledged by silence.
            Some("notifications/initialized") => continue,
            _ => {}
        }
        if let Some(resp) = maybe_agent_response(profile, agent.as_deref(), &msg).await {
            let resp = if legacy { legacy_response(resp) } else { resp };
            stdout.write_all(resp.to_string().as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
            // Drained here too, and this `continue` is exactly why: the agent bridge handles the
            // *longest*-running calls in the server, so it is the path where progress matters most.
            // Returning to the top of the loop without draining would leave those notifications
            // queued until some unrelated later request — which is the same silence the feature
            // exists to remove.
            for notification in drain_notifications() {
                stdout
                    .write_all(notification.to_string().as_bytes())
                    .await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
            }
            continue;
        }
        // stdio has no transport-level principal to bind to: the process *is*
        // the user, so the multi-round-trip state omits the claim rather than
        // inventing an identity (see `mrtr`).
        if let Some(resp) = handle_message_for_profile(&engine, &coord, profile, msg, None, vault) {
            let resp = if legacy { legacy_response(resp) } else { resp };
            stdout.write_all(resp.to_string().as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
        // Anything a tool queued while answering goes out **after** its response. The order is
        // load-bearing: a `progressToken` is the client's handle on a request, so progress that
        // arrived before the client had seen the request would have nothing to attach to.
        for notification in drain_notifications() {
            stdout
                .write_all(notification.to_string().as_bytes())
                .await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}
/// Remove modern-only envelope and cache fields from ordinary results. An
/// interim result has no valid 2025 representation, so return an explicit
/// error instead of a success the legacy host cannot continue.
fn legacy_response(mut response: Value) -> Value {
    if response
        .pointer("/result/resultType")
        .is_some_and(|kind| kind.as_str().is_some_and(|kind| kind != "complete"))
    {
        let id = response.get("id").cloned().unwrap_or(Value::Null);
        return json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32000,
                "message": "This operation requires MCP 2026-07-28; configure the host to use modern protocol mode.",
            }
        });
    }
    if let Some(result) = response.get_mut("result").and_then(Value::as_object_mut) {
        result.remove("resultType");
        result.remove("_meta");
        result.remove("ttlMs");
        result.remove("cacheScope");
    }
    response
}
/// Intercept `agent_*` tools/call requests before the synchronous dispatcher:
/// agent tools need the async bridge and only exist under `Profile::Agent`.
async fn maybe_agent_response(
    profile: Profile,
    agent: Option<&AgentBridge>,
    msg: &Value,
) -> Option<Value> {
    if profile != Profile::Agent {
        return None;
    }
    let is_agent_call = msg.get("method").and_then(Value::as_str) == Some("tools/call")
        && msg
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .map(|n| n.starts_with("agent_"))
            .unwrap_or(false);
    if !is_agent_call {
        return None;
    }
    memnoth_mcp_auth::metrics::record_tool_call();
    let id = msg.get("id")?.clone();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let started = Instant::now();
    let tool_name = params["name"]
        .as_str()
        .unwrap_or("agent_unknown")
        .to_string();
    let result = match agent {
        None => Err(anyhow::anyhow!(
            "agent tools require MEMNOTH_MCP_PROFILE=agent so the harness API bridge is attached"
        )),
        Some(bridge) => {
            let name = params["name"].as_str().unwrap_or_default().to_string();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            bridge.call(&name, &args).await
        }
    };
    let ok = result.is_ok();
    let latency_ms = started.elapsed().as_millis() as u64;
    let journal_error = match &result {
        Ok(_) => None,
        Err(e) => Some(e.to_string()),
    };
    let response = match result {
        Ok(v) => json!({"content": [{"type": "text", "text": v.to_string()}]}),
        Err(e) => json!({
            "content": [{"type": "text", "text": e.to_string()}],
            "isError": true,
        }),
    };
    activity::record(&tool_name, started, ok);
    // No call receipt is minted on this path, so the journal mints its own.
    activity::record_journal(
        &tool_name,
        params.get("arguments"),
        ok,
        latency_ms,
        None,
        journal_error.as_deref(),
    );
    Some(json!({"jsonrpc": "2.0", "id": id, "result": response}))
}
/// The identity carried on a stateless `server/discover` probe, when present.
/// A missing or blank field names itself as `unknown` rather than inventing an
/// identity; the ledger needs a label, not a guess.
fn discover_client_info(params: &Value) -> Option<(String, String)> {
    let info = params.get("clientInfo")?.as_object()?;
    let field = |key: &str| {
        info.get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("unknown")
            .to_string()
    };
    Some((field("name"), field("version")))
}
/// Identity reported in `server/discover` and in the `_meta`
/// of every result — the revision asks servers to identify themselves per
/// result, which is what lets a host (or a proxy in the middle) see which
/// server actually answered.
fn server_info() -> Value {
    // `title` is the human-readable half of `Implementation` (2025-06-18+); `name` stays the
    // stable machine identifier. `websiteUrl` and `icons` are deliberately absent rather than
    // filled with a plausible-looking URL: both must point at assets that actually exist, and a
    // broken icon URL is worse for a host than no icon at all.
    json!({
        "name": "memnoth",
        "title": "Memnoth",
        "version": env!("CARGO_PKG_VERSION"),
    })
}
/// Capabilities as advertised by `server/discover`. `extensions` is the
/// negotiation channel added by 2026-07-28, and it is where the Tasks
/// extension is declared: the extension spec has the *server* advertise here
/// while the *client* declares support per request in `_meta`.
fn server_capabilities() -> Value {
    // Assembled rather than written as one literal so the extension identifier
    // exists in exactly one place: `tasks::TASKS_EXTENSION`, the same string the
    // client-side negotiation check reads. Declaring the extension in one spot
    // and gating on a literal in another is how a server ends up advertising an
    // extension it then refuses to honour.
    let mut capabilities = base_capabilities();
    capabilities["extensions"] = json!({});
    capabilities["extensions"][tasks::TASKS_EXTENSION] = json!({});
    capabilities
}
/// The base capability map `server/discover` advertises. `server_capabilities`
/// adds the 2026-07-28 `extensions` map on top of this.
fn base_capabilities() -> Value {
    // `completions` is the one capability a host must be *told* about before it
    // will ever ask, so declaring it is the whole difference between an
    // autocompleting host and a host that never tries (see
    // `completions_complete`).
    // The `listChanged` flags are stated explicitly rather than left absent. Absent means "not
    // supported" too, so this is not a behaviour change — it is a change from an omission to a
    // claim. A host that has to distinguish "this server does not push tool-list changes" from
    // "this server forgot to say" will assume the worse of the two, and it should: `tools/list`
    // here is already served with a `ttlMs`, which is how this server answers the same problem the
    // notification would solve.
    json!({
        "tools": {"listChanged": false},
        "prompts": {"listChanged": false},
        "resources": {"subscribe": false, "listChanged": false},
        "completions": {},
    })
}
/// Every revision this server speaks. Only the named stateless revision
/// (`2026-07-28`) exists: there is no legacy handshake era to chain.
fn supported_protocol_versions() -> Vec<&'static str> {
    MODERN_PROTOCOL_VERSIONS.to_vec()
}
/// Attach the SEP-2549 caching hints a list/read result is required to carry.
fn cacheable(mut result: Value, ttl_ms: i64) -> Value {
    result["ttlMs"] = json!(ttl_ms);
    result["cacheScope"] = json!("private");
    result
}
fn enqueue_notification(notification: Value) {
    if let Ok(mut queue) = PENDING_NOTIFICATIONS.lock() {
        if queue.len() >= MAX_PENDING_NOTIFICATIONS {
            queue.remove(0);
        }
        queue.push(notification);
    }
}
/// Take everything queued since the last drain.
fn drain_notifications() -> Vec<Value> {
    PENDING_NOTIFICATIONS
        .lock()
        .map(|mut queue| std::mem::take(&mut *queue))
        .unwrap_or_default()
}
/// A `notifications/progress` payload, bound to the client's own token.
///
/// No token, no notification: the spec makes `progressToken` the client's opt-in, and a progress
/// notification that carries no token cannot be associated with the request that caused it.
fn progress_notification(token: &Value, progress: f64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/progress",
        "params": {
            "progressToken": token,
            "progress": progress,
            "message": message,
        },
    })
}
/// The `progressToken` a client opted into for this request, if any.
fn progress_token(params: &Value) -> Option<Value> {
    params
        .get("_meta")
        .and_then(|meta| meta.get("progressToken"))
        .filter(|token| !token.is_null())
        .cloned()
}
/// Arm the sink for a `kg_index` about to run on this thread, returning a guard
/// that disarms it however the call ends.
///
/// Arming is scoped to the one tool that can honestly report: the engine exposes
/// a progress callback for indexing and for nothing else, so announcing a
/// percentage for any other tool would be inventing a number, which is exactly
/// what the start/finish pair exists to avoid.
fn arm_kg_index_progress(name: &str, token: Option<&Value>) -> Option<KgIndexSinkGuard> {
    if name != "kg_index" {
        return None;
    }
    let token = token?.clone();
    KG_INDEX_SINK.with(|slot| *slot.borrow_mut() = Some(KgIndexSink::new(token)));
    Some(KgIndexSinkGuard)
}
/// Whether a client armed a progress sink for this call.
///
/// `kg_index` uses it to decide who indexes: a client that asked for progress
/// wants the per-file snapshots of the bundled indexer, and the CLI cannot
/// narrate its own.
pub(crate) fn kg_index_progress_armed() -> bool {
    KG_INDEX_SINK.with(|slot| {
        slot.try_borrow()
            .map(|slot| slot.is_some())
            .unwrap_or(false)
    })
}
/// Wrap a tool's payload as a `CallToolResult`. Shared by the synchronous path
/// and the task worker, so a completed task's `result` field is byte-for-byte
/// what the same call would have returned inline — which is exactly what the
/// tasks extension promises ("the structure matches the result type of the
/// original request").
/// `structured: true` additionally publishes the payload as
/// `structuredContent` — the typed half a host can read without parsing the text
/// (the revision's `outputSchema`/`structuredContent` pair). Both halves are sent
/// deliberately: the spec says a server returning structured content SHOULD also
/// return the serialized JSON, so a client that predates the field keeps working.
/// Attach a call's receipt to its result's `_meta`.
///
/// `_meta` is the protocol's extension point: a host that does not know `receipt` ignores it, and
/// one that does can render `6 ms · 1.8 KB` from the same response instead of issuing a second
/// call to find out what the first one cost.
fn with_receipt(mut out: Value, receipt: memnoth_capability::Receipt) -> Value {
    if let Some(object) = out.as_object_mut() {
        let meta = object.entry("_meta").or_insert_with(|| json!({}));
        if let Some(meta) = meta.as_object_mut() {
            meta.insert("receipt".to_string(), json!(receipt));
        }
    }
    out
}
fn call_tool_result(result: Value, structured: bool) -> Value {
    let text = result.to_string();
    let mut out = json!({"content": [{"type": "text", "text": text}]});
    if structured && result.is_object() {
        out["structuredContent"] = result;
    }
    out
}
/// Stamp the two fields every 2026-07-28 result carries: the `resultType`
/// discriminator and the server's identity in `_meta` (SEP-2322, SEP-2575).
/// Stamping them unconditionally is safe in both eras — older clients ignore
/// unknown fields, and the revision instructs clients to read a *missing*
/// `resultType` as `"complete"` — so there is one envelope, never two.
fn complete_result(mut result: Value) -> Value {
    if let Some(object) = result.as_object_mut() {
        object
            .entry("resultType")
            .or_insert_with(|| json!("complete"));
        let meta = object.entry("_meta").or_insert_with(|| json!({}));
        if let Some(meta) = meta.as_object_mut() {
            meta.entry(META_SERVER_INFO).or_insert_with(server_info);
        }
    }
    result
}
fn task_id_param(params: &Value) -> std::result::Result<&str, Value> {
    params
        .get("taskId")
        .and_then(Value::as_str)
        .ok_or_else(|| json!({"code": -32602, "message": "missing taskId"}))
}
fn tasks_get(params: &Value) -> std::result::Result<Value, Value> {
    let task_id = task_id_param(params)?;
    tasks::get(task_id).ok_or_else(
        || json!({"code": -32602, "message": format!("unknown or expired task: {task_id}")}),
    )
}
fn tasks_cancel(params: &Value) -> std::result::Result<Value, Value> {
    let task_id = task_id_param(params)?;
    if tasks::cancel(task_id) {
        Ok(json!({}))
    } else {
        Err(json!({"code": -32602, "message": format!("unknown or expired task: {task_id}")}))
    }
}
/// Register the task, start the work on a worker thread, and return the
/// `CreateTaskResult` in place of the tool's result — or `None` for "run this
/// one synchronously".
///
/// Ordering is load-bearing: the task exists in the registry before the handle
/// goes out, so a client that polls the instant it receives the id always finds
/// it (the extension requires the task to be durably created before the
/// response is sent).
///
/// `None` is a fallback, never a failure: either the tool has no async body, or
/// it needs the vault and this server never had a path to open its own
/// connection with. A deploy that cannot be served in the background keeps
/// exactly the behaviour it had before tasks existed, which is what makes this
/// safe to turn on for every transport.
fn spawn_task(
    name: &str,
    args: &Value,
    vault: Option<&Path>,
    progress_token: Option<&Value>,
) -> Option<Value> {
    match name {
        "kg_index" => {
            // The token has to cross the thread boundary with the work: the
            // worker runs after this call has already returned the task handle,
            // so it arms its own sink rather than inheriting one.
            let token = progress_token.cloned();
            Some(spawn_worker(
                name,
                args,
                move |owned: &Value, cancel: &tasks::CancelToken| {
                    let _guard = arm_kg_index_progress("kg_index", token.as_ref());
                    crate::kg_index::run_kg_index(owned, Some(cancel))
                },
            ))
        }
        // The worker opens its own connection to the same vault file. WAL means
        // readers never block and writers serialize per transaction, so the
        // worst case for a concurrent `mem_add_fact` is waiting on a short lock
        // rather than reading a torn vault.
        "mem_ingest" => {
            // The token crosses the thread boundary with the work, same as the
            // indexer's: the worker runs after the handle has been returned.
            let token = progress_token.cloned();
            let vault = vault?.to_path_buf();
            Some(spawn_worker(
                name,
                args,
                move |owned: &Value, cancel: &tasks::CancelToken| {
                    let _guard = arm_mem_ingest_progress("mem_ingest", token.as_ref());
                    let engine = memnoth_engine::open_vault(&vault)?;
                    run_mem_ingest(owned, &engine, Some(cancel))
                },
            ))
        }
        _ => None,
    }
}
/// The common tail of every task-backed tool: register, spawn, hand back the
/// handle. The worker owns its inputs, so nothing borrowed from the request
/// outlives it.
///
/// The worker also takes a clone of the task's [`tasks::CancelToken`], which is
/// what makes `tasks/cancel` reach the work instead of only touching the
/// registry. The work body receives that same token, so a long operation can
/// stop at its own safe boundaries.
fn spawn_worker<F>(name: &str, args: &Value, work: F) -> Value
where
    F: FnOnce(&Value, &tasks::CancelToken) -> Result<Value> + Send + 'static,
{
    let task = tasks::create(name, Some(tasks::DEFAULT_TASK_TTL_MS));
    let worker_id = task.task_id.clone();
    let cancel = task.cancel.clone();
    let owned = args.clone();
    // Resolved before the thread starts: the task result must be enveloped the
    // same way the synchronous path envelopes it, or `tasks/get` would hand back
    // a payload shaped differently from the identical inline call.
    let structured = declares_output_schema(name);
    std::thread::spawn(move || {
        run_task_worker(&worker_id, &cancel, structured, |cancel| {
            work(&owned, cancel)
        })
    });
    task.to_create_result()
}

/// One task's worker body: observe cancellation, run the work, record exactly one
/// terminal outcome.
///
/// Cancellation is cooperative and is checked at three kinds of boundary:
///
/// 1. Before the work starts — a client can cancel the moment it receives the
///    handle, and the index must not then run anyway.
/// 2. Inside the work, at the checkpoints the operation itself declares (see
///    [`tasks::CancelToken::checkpoint`]) — the work body gets the same token
///    and stops at a stage boundary it knows is safe.
/// 3. When the outcome is recorded — [`tasks::complete`] and [`tasks::fail`]
///    refuse a task that has already gone terminal, so a cancellation that won
///    the transition is never undone by a late result or a late error.
///
/// The checkpoints are not uniform, and the difference is deliberate:
///
/// * `mem_ingest` walks files one at a time and each file is its own set of
///   writes, so the walk stops between files and the later text stage never
///   starts. Files already ingested stay ingested; nothing is rolled back.
/// * `kg_index` checks before it writes anything. Once `memnoth-codegraph`
///   starts a run it clears the index, writes file by file and rebuilds
///   relations at the end, so a stop in the middle would leave a graph with
///   stale relations. It therefore runs to completion, and only its result is
///   discarded.
///
/// A late outcome is reported on stderr rather than dropped silently, and the
/// task keeps the `cancelled` state the client was promised.
fn run_task_worker<F>(worker_id: &str, cancel: &tasks::CancelToken, structured: bool, work: F)
where
    F: FnOnce(&tasks::CancelToken) -> Result<Value>,
{
    if cancel.is_cancelled() {
        return;
    }
    match work(cancel) {
        Ok(result) => {
            if !tasks::complete(worker_id, call_tool_result(result, structured)) {
                eprintln!(
                    "memnoth-mcp: task {worker_id} finished after cancellation; result discarded"
                );
            }
        }
        // A checkpoint stopped the work. The task is already `cancelled`; there
        // is no failure to record and no result to publish.
        Err(e) if e.is::<tasks::Cancelled>() => {
            eprintln!(
                "memnoth-mcp: task {worker_id} stopped at a cancellation checkpoint; outcome discarded"
            );
        }
        Err(e) => {
            let error = json!({"code": -32603, "message": e.to_string()});
            if !tasks::fail(worker_id, error) {
                eprintln!(
                    "memnoth-mcp: task {worker_id} failed after cancellation: {e}; error discarded"
                );
            }
        }
    }
}
/// Record that a search returned these entities, saying so when the write fails.
///
/// The search has already succeeded by the time this runs, and usage accounting
/// must not turn a good answer into an error — so the failure goes to stderr
/// instead of back up the call chain. What it replaces is silence: on a vault
/// that refuses the write, every ranking still looked correct and the access
/// counts simply stopped moving.
fn note_access(engine: &MemoryEngine, entity_id: i64, at: i64) {
    // Access accounting is still a write. A read-only server must leave the
    // vault byte-for-byte unchanged, including its ranking counters.
    if read_only() {
        return;
    }
    if let Err(error) = engine.record_access(entity_id, at) {
        eprintln!("memnoth-mcp: access not recorded for entity {entity_id}: {error}");
    }
}
/// Shared schema stub for MCP tools shimmed into the capability registry.
///
/// [`Registry::execute`] never calls [`ToolDef::schema`] — it uses `name` and
/// `cache` for the profile gate and receipt. The wire `tools/list` payload
/// keeps coming from this crate's [`tool_definitions`], so an empty schema is
/// correct here and keeps one schema source of truth.
fn tool_schema_stub() -> Value {
    json!({})
}
/// The scope an authenticated transport must present to call `tool`.
///
/// Read-only tools need none beyond the read grant the transport checks
/// separately; a mutating tool needs `mcp:write`, a destructive one
/// `mcp:admin`. `None` also means "not a registry tool" — the transport
/// lets the dispatcher answer that with its own unknown-tool error.
pub fn required_scope(tool: &str) -> Option<&'static str> {
    MCP_REGISTRY.required_scope(tool)
}
/// Whether `tool` is in the registry at all, read-only tools included.
///
/// `required_scope` cannot answer this: it returns `None` for a read-only
/// tool and for a tool that does not exist alike, and the transport must
/// tell them apart (a known read still needs its read grant; an unknown
/// name is the dispatcher's error to report).
pub fn is_registered_tool(tool: &str) -> bool {
    MCP_REGISTRY.names().contains(&tool)
}
