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
    tools_call(&engine, &coord, profile, &params, None, Some(db), None)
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
///
/// The loop has two halves, and the split is why `notifications/cancelled`
/// works on stdio:
///
/// * the **reader** (this task) parses lines, answers the few that need no tool
///   work, registers every request that carries an id, and queues the rest;
/// * one **dispatcher** thread runs the queued requests against the engine and
///   sends its answers back over a channel.
///
/// A single thread cannot do both: while it ran a tool it could not read the
/// cancellation line naming that tool, so the notification only took effect
/// after the work it was meant to stop. The dispatcher is one thread, not a
/// pool, because `MemoryEngine` owns a single SQLite connection (`Send`, not
/// `Sync`): one request at a time is what the store can do. The queue in front
/// of it is bounded, and a full queue is answered with an error instead of
/// blocking the reader — a reader that blocked on the queue could not read a
/// cancellation either.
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
    use tokio::io::{AsyncBufReadExt, BufReader};

    let registry = std::sync::Arc::new(RequestRegistry::new());
    // Answers from the dispatcher. Unbounded on purpose and bounded in
    // practice: at most `MAX_IN_FLIGHT_REQUESTS` answers can be outstanding.
    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    // Server-initiated `elicitation/create` for 2025-11-25 stdio clients. The
    // bridge shares `out_tx`, so its requests travel the same single writer as
    // every other outgoing message, and its responses are routed here by id.
    let legacy_elicit = std::sync::Arc::new(crate::legacy_elicit::LegacyElicitationBridge::new(
        out_tx.clone(),
    ));
    // Progress has its own bounded channel, so an update is written while its
    // tool is still running and a host that stops reading costs a dropped
    // update rather than memory. A tool sends its updates before its answer, so
    // emptying this channel before each answer keeps them in order.
    let (progress_tx, mut progress_rx) =
        tokio::sync::mpsc::channel::<Value>(MAX_PENDING_NOTIFICATIONS);
    let progress = ProgressSink::new(progress_tx);
    let (job_tx, job_rx) = std::sync::mpsc::sync_channel::<Job>(MAX_IN_FLIGHT_REQUESTS);
    // The reader keeps a sender for the agent tasks it spawns; the dispatcher
    // gets its own clone. The channel closes only when both are gone.
    let worker_out = out_tx.clone();

    let worker_vault = vault.map(Path::to_path_buf);
    let dispatcher = {
        let registry = std::sync::Arc::clone(&registry);
        let legacy_elicit = std::sync::Arc::clone(&legacy_elicit);
        std::thread::Builder::new()
            .name("memnoth-mcp-dispatch".to_string())
            .spawn(move || {
                dispatch_loop(
                    job_rx,
                    engine,
                    coord,
                    profile,
                    worker_vault,
                    registry,
                    worker_out,
                    progress,
                    legacy_elicit,
                )
            })
            .map_err(|error| anyhow::anyhow!("starting the request dispatcher: {error}"))?
    };
    // Live `agent_*` calls. The registry admits at most
    // `MAX_IN_FLIGHT_REQUESTS` of them at once, so this list is bounded too.
    let mut agent_jobs: Vec<tokio::task::JoinHandle<()>> = Vec::new();

    let mut lines = BufReader::new(stdin).lines();
    // A stdio process is a single connection. `initialize` selects the
    // legacy response envelope for the rest of this process; modern clients
    // can still start directly with `server/discover` or another RPC.
    let mut legacy = false;

    loop {
        tokio::select! {
            // Biased so a finished answer goes out before the next line is
            // read: a response that waited for more input would look like a
            // hang to the host.
            biased;
            Some(update) = progress_rx.recv() => {
                write_line(&mut stdout, &update).await?;
            }
            answer = out_rx.recv() => {
                match answer {
                    Some(answer) => {
                        write_progress(&mut stdout, &mut progress_rx).await?;
                        let answer = if legacy { legacy_response(answer) } else { answer };
                        write_line(&mut stdout, &answer).await?;
                    }
                    // The dispatcher is gone. Nothing can answer any more, so
                    // the reader stops too.
                    None => break,
                }
            }
            incoming = lines.next_line() => {
                let Some(line) = incoming? else { break };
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
                        write_line(&mut stdout, &resp).await?;
                        continue;
                    }
                };
                // A response to a server-initiated legacy elicitation request is
                // for the waiting dispatcher, not a new client request.
                if legacy_elicit.route_response(&msg) {
                    continue;
                }
                match msg.get("method").and_then(Value::as_str) {
                    Some("initialize") => {
                        if let Some(resp) = legacy_initialize(&msg, profile) {
                            legacy = resp.get("result").is_some();
                            let declared = legacy
                                && msg
                                    .pointer("/params/capabilities/elicitation")
                                    .is_some_and(|value| !value.is_null());
                            legacy_elicit.set_declared(declared);
                            write_line(&mut stdout, &resp).await?;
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
                    // The one notification that must be handled *while* work runs.
                    // This arm is the reason the reader is not the dispatcher.
                    Some("notifications/cancelled") => {
                        if let Some(request_id) = msg.pointer("/params/requestId") {
                            legacy_elicit.cancel(request_id);
                        }
                        cancel_in_flight(&registry, &msg);
                        continue;
                    }
                    _ => {}
                }
                // `agent_*` tools are the one asynchronous request path: the
                // bridge awaits the harness for as long as the model runs. It
                // therefore runs on a spawned task, registered here first, so
                // the reader can still read a cancellation while that wait is
                // pending. The reader never awaits it, and the task writes its
                // answer through the same single writer as everything else.
                if is_agent_request(profile, &msg) {
                    let tracked = match register_request(&registry, &msg) {
                        Ok(tracked) => tracked,
                        Err(error) => {
                            write_line(&mut stdout, &error).await?;
                            continue;
                        }
                    };
                    let handle = tokio::spawn(run_agent_job(
                        msg,
                        tracked,
                        agent.clone(),
                        std::sync::Arc::clone(&registry),
                        out_tx.clone(),
                    ));
                    // Drop finished handles so the list stays bounded by the
                    // registry: at most `MAX_IN_FLIGHT_REQUESTS` live tasks.
                    agent_jobs.retain(|handle| !handle.is_finished());
                    agent_jobs.push(handle);
                    continue;
                }
                // A request is queued only if its id can name it in a cancellation
                // notification. Anything else — a notification, a null id, an id
                // the protocol forbids (boolean, array, object) — still goes to the
                // dispatcher, because the dispatcher owns the engine, but it is
                // untracked: nothing can cancel it and its answer (if any) is
                // written as it is.
                let tracked = match register_request(&registry, &msg) {
                    Ok(tracked) => tracked,
                    Err(error) => {
                        write_line(&mut stdout, &error).await?;
                        continue;
                    }
                };
                // `register` happened before this send, and the reader is the only
                // thread that registers, so a cancellation for this id always finds
                // an entry. That is what removes the need for an early-cancellation
                // map.
                let refused = match job_tx.try_send(Job {
                    msg,
                    tracked: tracked.clone(),
                }) {
                    Ok(()) => None,
                    // `Err` hands the job back, so the ids can be released.
                    Err(std::sync::mpsc::TrySendError::Full(job)) => Some(job),
                    Err(std::sync::mpsc::TrySendError::Disconnected(job)) => Some(job),
                };
                if let Some(job) = refused
                    && let Some((id, _)) = &job.tracked
                {
                    registry.unregister(id);
                    // A request that was never taken must be answered rather than
                    // left hanging.
                    write_line(
                        &mut stdout,
                        &request_error(
                            &job.msg.get("id").cloned().unwrap_or(Value::Null),
                            -32000,
                            "server busy: too many requests in flight, retry after an answer",
                        ),
                    )
                    .await?;
                }
            }
        }
    }

    // No input left means no client can answer a pending legacy elicitation:
    // wake the dispatcher instead of letting it wait out the timeout. Pending
    // agent calls similarly have no connection left to answer, so their tasks
    // are aborted: that drops the future and registry guard instead of leaving
    // the server waiting for a harness reply nobody will receive. The harness
    // operation itself is not cancelled — see `run_agent_job`.
    legacy_elicit.close();
    // Drop our bridge handle before draining `out_rx`: the bridge holds a
    // sender clone for server-initiated requests, and the channel closes only
    // once the dispatcher drops its own handle after finishing the last job.
    drop(legacy_elicit);
    for handle in agent_jobs.drain(..) {
        handle.abort();
        let _ = handle.await;
    }
    // Closing the queue lets the dispatcher finish the requests it holds. Its
    // answer channel closes when it is done, so writing until then keeps those
    // answers, and their progress, from being lost with the process.
    drop(job_tx);
    drop(out_tx);
    loop {
        tokio::select! {
            biased;
            answer = out_rx.recv() => {
                let Some(answer) = answer else { break };
                write_progress(&mut stdout, &mut progress_rx).await?;
                let answer = if legacy { legacy_response(answer) } else { answer };
                write_line(&mut stdout, &answer).await?;
            }
            Some(update) = progress_rx.recv() => {
                write_line(&mut stdout, &update).await?;
            }
        }
    }
    if dispatcher.join().is_err() {
        eprintln!("memnoth-mcp: request dispatcher stopped unexpectedly");
    }
    let cancelled = registry.cancelled_count();
    if cancelled > 0 {
        eprintln!("memnoth-mcp: {cancelled} request(s) cancelled by the client");
    }
    Ok(())
}

/// Write every progress update that is waiting, without waiting for more.
async fn write_progress<W>(
    stdout: &mut W,
    progress: &mut tokio::sync::mpsc::Receiver<Value>,
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    while let Ok(update) = progress.try_recv() {
        write_line(stdout, &update).await?;
    }
    Ok(())
}

/// Claim a request's id before any work for it starts.
///
/// `Ok(None)` means the message has no id this registry can key on — a
/// notification, a null id, or an id the protocol forbids — so it is answered
/// but not cancellable. `Err` is the JSON-RPC error to answer with: a duplicate
/// in-flight id, or a full registry.
///
/// Called by the reader for every request, in the order the lines arrive, so a
/// cancellation for an id always finds the entry it names.
fn register_request(
    registry: &RequestRegistry,
    msg: &Value,
) -> std::result::Result<Option<(RequestId, std::sync::Arc<RequestEntry>)>, Value> {
    let Some(id) = msg.get("id").and_then(RequestId::parse) else {
        return Ok(None);
    };
    let id_value = msg.get("id").cloned().unwrap_or(Value::Null);
    match registry.register(id.clone()) {
        Registered::Entry(entry) => Ok(Some((id, entry))),
        Registered::Duplicate => Err(request_error(
            &id_value,
            -32600,
            "duplicate request id: a request with this id is still in flight",
        )),
        Registered::Full => Err(request_error(
            &id_value,
            -32000,
            "server busy: too many requests in flight, retry after an answer",
        )),
    }
}

/// One queued request, and the registry entry that owns its id when it has one.
struct Job {
    msg: Value,
    tracked: Option<(RequestId, std::sync::Arc<RequestEntry>)>,
}

/// The dispatcher thread: take one job at a time until the reader closes the
/// queue.
#[allow(clippy::too_many_arguments)]
fn dispatch_loop(
    jobs: std::sync::mpsc::Receiver<Job>,
    engine: MemoryEngine,
    coord: Coord,
    profile: Profile,
    vault: Option<PathBuf>,
    registry: std::sync::Arc<RequestRegistry>,
    out: tokio::sync::mpsc::UnboundedSender<Value>,
    progress: ProgressSink,
    legacy_elicit: std::sync::Arc<crate::legacy_elicit::LegacyElicitationBridge>,
) {
    for job in jobs {
        run_job(
            &engine,
            &coord,
            profile,
            vault.as_deref(),
            &registry,
            &out,
            &progress,
            job,
            &legacy_elicit,
        );
    }
}

/// Run one request to a terminal outcome.
///
/// Every path leaves the registry clean, including a panic inside a tool: the
/// guard removes the entry while unwinding.
#[allow(clippy::too_many_arguments)]
fn run_job(
    engine: &MemoryEngine,
    coord: &Coord,
    profile: Profile,
    vault: Option<&Path>,
    registry: &std::sync::Arc<RequestRegistry>,
    out: &tokio::sync::mpsc::UnboundedSender<Value>,
    progress: &ProgressSink,
    job: Job,
    legacy_elicit: &crate::legacy_elicit::LegacyElicitationBridge,
) {
    // Cleanup on success, error, cancellation and panic alike.
    let _cleanup = job
        .tracked
        .as_ref()
        .map(|(id, _)| EntryGuard::new(std::sync::Arc::clone(registry), id.clone()));

    // A cancellation that arrived while this request waited in the queue wins
    // here: the work never starts and no response is sent.
    if job
        .tracked
        .as_ref()
        .is_some_and(|(_, entry)| entry.is_cancelled())
    {
        return;
    }

    let id_value = job.msg.get("id").cloned().unwrap_or(Value::Null);
    let token = job.tracked.as_ref().map(|(_, entry)| entry.token().clone());
    let progress = progress.for_request(token.as_ref());
    // The token becomes this thread's request context, which is how a tool body
    // that already takes a `CancelToken` reaches it (see `request_cancel`). A
    // panic is caught so one bad tool cannot take the server down or leave its
    // id claimed.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Test-only barrier: lets a test hold this request inside the dispatcher
        // so a cancellation can arrive while the work is still running. Compiled
        // out of production builds.
        #[cfg(test)]
        crate::tests::part_07::gate::maybe_block(&job.msg);
        #[cfg(test)]
        let held_after = job.msg.pointer("/params/_meta/testGateAfter").cloned();
        let legacy: Option<&dyn mrtr::LegacyElicit> = if legacy_elicit.declared() {
            Some(legacy_elicit)
        } else {
            None
        };
        let answer = with_progress_sink(Some(&progress), || {
            with_request_token(token.as_ref(), || {
                handle_message_for_profile_with_legacy(
                    engine, coord, profile, job.msg, None, vault, legacy,
                )
            })
        });
        // The same barrier after the work and before the answer.
        #[cfg(test)]
        crate::tests::part_07::gate::maybe_block(
            &json!({"params": {"_meta": {"testGate": held_after}}}),
        );
        answer
    }));

    let answer = match outcome {
        Ok(Some(answer)) => answer,
        // A notification-shaped message produces no answer.
        Ok(None) => return,
        Err(_) => request_error(
            &id_value,
            -32603,
            "internal error: the tool panicked, the request was not completed",
        ),
    };

    // The commitment point. A cancellation that won before this line suppresses
    // the response; one that arrives after it is too late, which the protocol
    // allows — the client can ignore an answer it no longer wants.
    let committed = job
        .tracked
        .as_ref()
        .is_none_or(|(_, entry)| entry.commit() == Commit::Write);
    if committed {
        let _ = out.send(answer);
    }
}

/// Run one `agent_*` `tools/call` on its own task.
///
/// This is the asynchronous twin of `run_job`, and it makes the same three
/// guarantees: the id is registered before the call starts (the reader does
/// that), the answer passes the same commitment point as any other request, and
/// the registry entry is released on every path.
///
/// What a cancellation here can and cannot do:
///
/// * **It stops the local wait.** The bridge future is one arm of a `select!`,
///   so a cancellation drops it instead of waiting for a harness reply.
/// * **It suppresses the answer.** A cancellation that wins before `commit`
///   means no response is written.
/// * **It does not cancel the harness operation.** The harness API
///   (`memnoth-harness-api`) has no cancel request. `agent_prompt` has already
///   sent `SendMessage`, and the agent keeps working; only this server's interest
///   in the result ends. `agent_wait` is a local poll over the event log, so for
///   that tool the local wait *is* the whole operation.
async fn run_agent_job(
    msg: Value,
    tracked: Option<(RequestId, std::sync::Arc<RequestEntry>)>,
    agent: Option<std::sync::Arc<AgentBridge>>,
    registry: std::sync::Arc<RequestRegistry>,
    out: tokio::sync::mpsc::UnboundedSender<Value>,
) {
    // Cleanup on success, error, cancellation and panic alike.
    let _cleanup = tracked
        .as_ref()
        .map(|(id, _)| EntryGuard::new(std::sync::Arc::clone(&registry), id.clone()));

    // A cancellation that arrived before this task was scheduled wins here.
    if tracked
        .as_ref()
        .is_some_and(|(_, entry)| entry.is_cancelled())
    {
        return;
    }

    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let tool = params["name"]
        .as_str()
        .unwrap_or("agent_unknown")
        .to_string();
    let args = params.get("arguments").cloned();

    let call = async {
        // Test-only: a gate can hold this call or return a canned result, so a
        // cancellation is testable without a live harness. Compiled out.
        #[cfg(test)]
        if let Some(canned) = crate::tests::part_07::gate::maybe_block_async(&msg).await {
            return canned;
        }
        agent_execute(&tool, args.as_ref(), agent.as_deref()).await
    };
    tokio::pin!(call);

    // Biased: when the cancellation and the result are both ready, the
    // cancellation wins, so a result that lands at the same moment cannot become
    // a response for a request the client already dropped.
    let result = tokio::select! {
        biased;
        _ = wait_for_cancellation(tracked.as_ref().map(|(_, entry)| entry.as_ref())) => return,
        result = &mut call => result,
    };

    let answer = agent_answer(&id, result);
    let committed = tracked
        .as_ref()
        .is_none_or(|(_, entry)| entry.commit() == Commit::Write);
    if committed {
        let _ = out.send(answer);
    }
    // Whatever is on the process-wide queue. No `agent_*` tool reports progress
    // of its own, so nothing here belongs to the answer above.
    for notification in drain_notifications() {
        let _ = out.send(notification);
    }
}

/// Wait until `entry` is cancelled. A request with no usable id cannot be named
/// by a cancellation notification, so it waits for ever: that parks this arm of
/// the `select!` without polling.
async fn wait_for_cancellation(entry: Option<&RequestEntry>) {
    match entry {
        Some(entry) => entry.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}

/// Apply a `notifications/cancelled` line. Always silent: the notification is
/// not a request, so it gets no answer, and an unknown or already finished id is
/// a normal event rather than an error.
fn cancel_in_flight(registry: &RequestRegistry, msg: &Value) {
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let Some(entry) = registry.cancel_request(&params) else {
        return;
    };
    match entry.reason() {
        // The reason is the client's own text and is logged as such. The id is
        // logged with `Debug`; no request payload is ever logged here.
        Some(reason) => eprintln!(
            "memnoth-mcp: request {:?} cancelled by the client: {reason}",
            entry.id()
        ),
        None => eprintln!(
            "memnoth-mcp: request {:?} cancelled by the client",
            entry.id()
        ),
    }
}

/// A JSON-RPC error answer for a request this server refused or could not run.
fn request_error(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message},
    })
}

/// Write one NDJSON message and flush it, so the host sees it immediately.
async fn write_line<W>(out: &mut W, value: &Value) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::AsyncWriteExt;
    out.write_all(value.to_string().as_bytes()).await?;
    out.write_all(b"\n").await?;
    out.flush().await?;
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
/// True when this message is an `agent_*` `tools/call` under the agent profile.
/// The transport decides *where* to run it; this only answers what it is.
fn is_agent_request(profile: Profile, msg: &Value) -> bool {
    profile == Profile::Agent
        && msg.get("method").and_then(Value::as_str) == Some("tools/call")
        && msg
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .map(|n| n.starts_with("agent_"))
            .unwrap_or(false)
}

/// Run one agent tool and record what it cost.
///
/// Shared by the HTTP transport, which runs it on the request's own task (never
/// inside the engine queue), and by the stdio agent task, so both count and
/// journal a call the same way.
async fn agent_execute(
    tool: &str,
    args: Option<&Value>,
    agent: Option<&AgentBridge>,
) -> Result<Value> {
    memnoth_mcp_auth::metrics::record_tool_call();
    let started = Instant::now();
    let empty = json!({});
    let result = match agent {
        None => Err(anyhow::anyhow!(
            "agent tools require MEMNOTH_MCP_PROFILE=agent so the harness API bridge is attached"
        )),
        Some(bridge) => bridge.call(tool, args.unwrap_or(&empty)).await,
    };
    let ok = result.is_ok();
    let latency_ms = started.elapsed().as_millis() as u64;
    let journal_error = match &result {
        Ok(_) => None,
        Err(e) => Some(e.to_string()),
    };
    activity::record(tool, started, ok);
    // No call receipt is minted on this path, so the journal mints its own.
    activity::record_journal(tool, args, ok, latency_ms, None, journal_error.as_deref());
    result
}

/// The `tools/call` result for an agent tool, in the shape every host expects.
fn agent_answer(id: &Value, result: Result<Value>) -> Value {
    let response = match result {
        Ok(v) => json!({"content": [{"type": "text", "text": v.to_string()}]}),
        Err(e) => json!({
            "content": [{"type": "text", "text": e.to_string()}],
            "isError": true,
        }),
    };
    json!({"jsonrpc": "2.0", "id": id, "result": response})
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
/// A request-scoped destination for progress updates.
///
/// One HTTP request owns one of these, and a stdio session shares one, because
/// it has a single output. The channel is bounded and delivery never blocks: a
/// slow client costs a dropped intermediate update, not a stalled tool.
#[derive(Clone)]
pub(crate) struct ProgressSink {
    channel: tokio::sync::mpsc::Sender<Value>,
    /// Set for a request the client can cancel. Its updates stop with it.
    cancel: Option<tasks::CancelToken>,
}

impl ProgressSink {
    pub(crate) fn new(channel: tokio::sync::mpsc::Sender<Value>) -> Self {
        Self {
            channel,
            cancel: None,
        }
    }

    /// The same destination for one request, silent once `cancel` is set.
    fn for_request(&self, cancel: Option<&tasks::CancelToken>) -> Self {
        Self {
            channel: self.channel.clone(),
            cancel: cancel.cloned(),
        }
    }

    /// Queue one notification. `Full` means the client is not keeping up, so
    /// the newest intermediate update is dropped; the final answer never
    /// travels through this channel.
    pub(crate) fn send(&self, notification: Value) {
        if self
            .cancel
            .as_ref()
            .is_some_and(tasks::CancelToken::is_cancelled)
        {
            return;
        }
        let _ = self.channel.try_send(notification);
    }
}

thread_local! {
    /// The progress sink of the request running on **this** thread.
    ///
    /// Thread-scoped for the same reason [`current_request_token`] is: the tool
    /// body and the engine callbacks it installs run on one thread, and each
    /// request installs its own sink there.
    static CURRENT_PROGRESS_SINK: std::cell::RefCell<Option<ProgressSink>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `work` with `sink` installed as this thread's progress sink, restoring
/// the previous value afterwards (including on panic, via `Drop`).
pub(crate) fn with_progress_sink<T>(sink: Option<&ProgressSink>, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<ProgressSink>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            CURRENT_PROGRESS_SINK.with(|slot| *slot.borrow_mut() = previous);
        }
    }

    let previous = CURRENT_PROGRESS_SINK
        .with(|slot| std::mem::replace(&mut *slot.borrow_mut(), sink.cloned()));
    let _restore = Restore(previous);
    work()
}

/// This thread's progress sink, if it is running a request that has one.
pub(crate) fn current_progress_sink() -> Option<ProgressSink> {
    CURRENT_PROGRESS_SINK.with(|slot| slot.borrow().clone())
}

/// Send one notification to `sink` when there is one, else to the process-wide
/// queue.
///
/// The explicit `sink` is what a callback that **may run on another thread**
/// keeps (the `kg_index` and `mem_ingest` reporters do); the thread-local is the
/// fallback for code that runs where the request runs.
pub(crate) fn send_progress(sink: Option<&ProgressSink>, notification: Value) {
    match sink {
        Some(sink) => sink.send(notification),
        None => enqueue_notification(notification),
    }
}

fn enqueue_notification(notification: Value) {
    // A request that owns a sink must never reach the shared queue: that queue
    // is drained by a stdio session, so a concurrent HTTP request's progress
    // would surface on the wrong transport (or leak into another test).
    if let Some(sink) = current_progress_sink() {
        sink.send(notification);
        return;
    }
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
    // The sink is per thread, so the worker has to be handed the request's own.
    let sink = current_progress_sink();
    std::thread::spawn(move || {
        with_progress_sink(sink.as_ref(), || {
            run_task_worker(&worker_id, &cancel, structured, |cancel| {
                work(&owned, cancel)
            })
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
