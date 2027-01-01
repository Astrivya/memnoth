// The shared vault's request queue.
//
// `MemoryEngine` owns one `rusqlite::Connection`: it is `Send` but not `Sync`,
// and two tool calls against one connection at the same time would be exactly
// the unsafe sharing the type system forbids. So the shared vault has **one**
// thread that owns it, and connection tasks hand it requests over a bounded
// queue instead of taking a lock.
//
// Two properties follow, and both are load-bearing:
//
// * A connection task never holds the engine while it writes to a socket. It
//   waits on a `oneshot` instead, so a slow reader stalls only itself.
// * Cancellation cannot free the engine early, because there is no lock to
//   drop. A cancelled request is one whose answer is dropped at the commitment
//   point (see `RequestEntry::commit`); the tool itself runs to completion
//   unless it checks its token.

/// One request waiting for the shared engine.
struct EngineJob {
    message: Value,
    /// The registry entry that owns this request's id, when it has a usable one.
    tracked: Option<(HttpKey, Arc<RequestEntry<HttpKey>>)>,
    /// Where this request's progress goes. Installed as the dispatcher thread's
    /// sink for the duration of the call, so nothing it reports can reach
    /// another request's stream.
    progress: Box<ProgressSink>,
    /// Legacy HTTP elicitation bridge, when this request may ask the client.
    legacy: Option<Arc<dyn crate::mrtr::LegacyElicit>>,
    /// The answer, or a dropped sender when the request was cancelled first.
    answer: tokio::sync::oneshot::Sender<Value>,
    registry: Arc<HttpRegistry>,
}

/// The thread that owns the shared vault, plus its bounded queue.
struct EngineQueue {
    jobs: std::sync::mpsc::SyncSender<EngineJob>,
}

impl EngineQueue {
    fn start(
        engine: MemoryEngine,
        coord: Coord,
        profile: Profile,
        vault: Option<PathBuf>,
    ) -> Result<Self> {
        let (jobs, inbox) = std::sync::mpsc::sync_channel::<EngineJob>(MAX_HTTP_QUEUE);
        std::thread::Builder::new()
            .name("memnoth-mcp-http-engine".to_string())
            .spawn(move || {
                for job in inbox {
                    run_engine_job(&engine, &coord, profile, vault.as_deref(), job);
                }
            })
            .context("starting the HTTP engine dispatcher")?;
        Ok(Self { jobs })
    }

    /// Admit one job without blocking. `Err` hands the job back, so the caller
    /// can refuse the request and release the id it claimed.
    ///
    /// A blocking send would be wrong here: the caller is a connection task that
    /// still has to answer, and an unbounded channel would turn a busy server
    /// into unbounded memory.
    fn try_admit(&self, job: EngineJob) -> std::result::Result<(), EngineJob> {
        match self.jobs.try_send(job) {
            Ok(()) => Ok(()),
            Err(std::sync::mpsc::TrySendError::Full(job)) => Err(job),
            Err(std::sync::mpsc::TrySendError::Disconnected(job)) => Err(job),
        }
    }
}

/// Run one request to a terminal outcome on the engine thread.
///
/// Every path releases the id: a normal answer, an error, a cancellation before
/// the work started, a panic inside a tool (the guard drops while unwinding), and
/// an abort of the whole server.
fn run_engine_job(
    engine: &MemoryEngine,
    coord: &Coord,
    profile: Profile,
    vault: Option<&Path>,
    job: EngineJob,
) {
    let _cleanup = job
        .tracked
        .as_ref()
        .map(|(key, _)| EntryGuard::new(Arc::clone(&job.registry), key.clone()));

    // Cancelled while it waited in the queue: the work must never start.
    if job
        .tracked
        .as_ref()
        .is_some_and(|(_, entry)| entry.is_cancelled())
    {
        return;
    }

    let id = job.message.get("id").cloned().unwrap_or(Value::Null);
    let token = job.tracked.as_ref().map(|(_, entry)| entry.token().clone());
    let sink = *job.progress.clone();

    // Test-only barrier: lets a test hold this request inside the engine thread
    // so a stream can close while the work is still running. Compiled out of
    // production builds.
    #[cfg(test)]
    crate::tests::part_07::gate::maybe_block(&job.message);

    let legacy = job.legacy.clone();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_progress_sink(Some(&sink), || {
            with_request_token(token.as_ref(), || match legacy.as_deref() {
                Some(legacy) => handle_message_for_profile_with_legacy(
                    engine,
                    coord,
                    profile,
                    job.message,
                    None,
                    vault,
                    Some(legacy),
                ),
                None => handle_message_for_profile(engine, coord, profile, job.message, None, vault),
            })
        })
    }));

    let answer = match outcome {
        Ok(Some(answer)) => answer,
        // A notification-shaped message produces no answer at all.
        Ok(None) => return,
        Err(_) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32603,
                "message": "internal error: the tool panicked, the request was not completed",
            },
        }),
    };

    // The commitment point. A cancellation that won before this line drops the
    // answer; one that arrives after it is too late, which the protocol allows.
    let committed = job
        .tracked
        .as_ref()
        .is_none_or(|(_, entry)| entry.commit() == Commit::Write);
    // Release the id before waking the response writer: the client may issue
    // its next request reusing the id as soon as it reads this answer, while
    // this function would otherwise still be unwinding with the guard held.
    drop(_cleanup);
    if committed {
        let _ = job.answer.send(answer);
    }
}

/// Run one request's synchronous work on a blocking thread.
///
/// Used for a tenant vault, which is opened per request and therefore needs no
/// serialising thread: two tenants writing to two files cannot contend, and
/// SQLite's own locking covers two requests for the *same* tenant.
#[allow(clippy::too_many_arguments)]
fn spawn_vault_job(
    engine: MemoryEngine,
    coord: Coord,
    profile: Profile,
    vault: PathBuf,
    message: Value,
    tracked: Option<(HttpKey, Arc<RequestEntry<HttpKey>>)>,
    sink: Option<ProgressSink>,
    legacy: Option<Arc<dyn crate::mrtr::LegacyElicit>>,
    registry: Arc<HttpRegistry>,
    answer: tokio::sync::oneshot::Sender<Value>,
) -> tokio::task::JoinHandle<()> {
    tokio::task::spawn_blocking(move || {
        let _cleanup = tracked
            .as_ref()
            .map(|(key, _)| EntryGuard::new(Arc::clone(&registry), key.clone()));
        if tracked
            .as_ref()
            .is_some_and(|(_, entry)| entry.is_cancelled())
        {
            return;
        }
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let token = tracked.as_ref().map(|(_, entry)| entry.token().clone());

        #[cfg(test)]
        crate::tests::part_07::gate::maybe_block(&message);

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_progress_sink(sink.as_ref(), || {
                with_request_token(token.as_ref(), || match legacy.as_deref() {
                    Some(legacy) => handle_message_for_profile_with_legacy(
                        &engine,
                        &coord,
                        profile,
                        message,
                        None,
                        Some(vault.as_path()),
                        Some(legacy),
                    ),
                    None => handle_message_for_profile(
                        &engine,
                        &coord,
                        profile,
                        message,
                        None,
                        Some(vault.as_path()),
                    ),
                })
            })
        }));
        let reply = match outcome {
            Ok(Some(reply)) => reply,
            Ok(None) => return,
            Err(_) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32603,
                    "message": "internal error: the tool panicked, the request was not completed",
                },
            }),
        };
        let committed = tracked
            .as_ref()
            .is_none_or(|(_, entry)| entry.commit() == Commit::Write);
        drop(_cleanup);
        if committed {
            let _ = answer.send(reply);
        }
    })
}

/// Wait until `entry` is cancelled.
///
/// A request with no usable id cannot be cancelled, so its arm parks for ever
/// instead of polling.
async fn wait_cancelled(entry: Option<Arc<RequestEntry<HttpKey>>>) {
    match entry {
        Some(entry) => entry.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}
