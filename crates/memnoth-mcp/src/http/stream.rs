// The response half of Streamable HTTP: one request, one answer, and — when
// the request asks for it — one request-scoped SSE stream.
//
// The revision this server speaks (`2026-07-28`) gives every request its own
// POST and its own response. That is what makes cancellation unambiguous:
// closing this request's stream is the cancellation signal, and no
// `notifications/cancelled` is involved. The rules implemented here are the
// ones the transport page states:
//
// * the final JSON-RPC response ends the stream;
// * notifications sent on the stream must belong to this request;
// * no further message is sent for a request whose stream is gone.
//
// **How closure is observed.** A write to a connection the client has closed
// fails. A *half*-close (the client shuts its sending side and keeps reading)
// does not fail, and correctly so: it is not a cancellation. So the detector is
// a failed write, never a read-side EOF, and the keep-alive comment is what
// makes the detector fire while a long tool runs with no progress to report.

/// The open response stream of one request.
struct SseStream {
    stream: TcpStream,
}

impl SseStream {
    /// Write the stream head. `Connection: close` plus no `Content-Length` makes
    /// the body run to end-of-connection, which is how the client learns the
    /// stream is over.
    async fn begin(mut stream: TcpStream) -> Result<Self> {
        const HEAD: &str = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Cache-Control: no-cache\r\n",
            "X-Accel-Buffering: no\r\n",
            "Connection: close\r\n",
            "\r\n",
        );
        // No keep-alive tick matters before the first event, but the write itself
        // is already a liveness check: a client that vanished before the head is
        // a client this request must not work for.
        let stream = {
            tokio::time::timeout(STREAM_WRITE_BUDGET, async {
                stream.write_all(HEAD.as_bytes()).await?;
                stream.flush().await
            })
            .await
            .map_err(|_| anyhow::anyhow!("the SSE head write exceeded its budget"))??;
            stream
        };
        // Windows turns `write_all` on a reset socket into an error only after
        // the peer has acknowledged the reset, so a zero-length flush is not
        // enough on its own; the keep-alive below covers the rest.
        let _ = stream.set_nodelay(true);
        Ok(Self { stream })
    }

    /// One `data:` frame, flushed. A failed write means the peer is gone.
    async fn event(&mut self, value: &Value) -> Result<()> {
        let mut frame = String::with_capacity(96);
        frame.push_str("data: ");
        frame.push_str(&value.to_string());
        frame.push_str("\n\n");
        self.write(frame.as_bytes()).await
    }

    /// An SSE comment. It carries no event data — the format defines a line
    /// starting with `:` as a comment — and its job here is to be a write that
    /// fails once the client is gone.
    async fn keepalive(&mut self) -> Result<()> {
        self.write(b":\n\n").await
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let stream = &mut self.stream;
        tokio::time::timeout(STREAM_WRITE_BUDGET, async {
            stream.write_all(bytes).await?;
            stream.flush().await
        })
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "an SSE write exceeded its {}s budget",
                STREAM_WRITE_BUDGET.as_secs()
            )
        })??;
        Ok(())
    }

    /// End the stream. The final response has already been written; this is the
    /// end-of-body signal.
    async fn finish(mut self) {
        let _ = self.stream.shutdown().await;
    }
}

/// The two shapes a request may be answered with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResponseMode {
    Json,
    Sse,
}

/// What the client's `Accept` header allows.
///
/// A missing header is read as JSON-only: it is what every pre-streaming client
/// sent, and guessing `text/event-stream` for a client that did not ask for it
/// would replace a working response with a stream it cannot parse.
fn accepted_types(accept: Option<&str>) -> (bool, bool) {
    let Some(accept) = accept else {
        return (true, false);
    };
    let mut json = false;
    let mut sse = false;
    for entry in accept.split(',') {
        // Quality values are ignored on purpose: this server has nothing better
        // to offer than its one response, so `q=0` would only be a way to ask
        // for nothing.
        let media = entry
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match media.as_str() {
            "application/json" | "application/*" | "*/*" => json = true,
            "text/event-stream" => sse = true,
            _ => {}
        }
    }
    (json, sse)
}

/// Choose the response shape before any work starts.
///
/// A stream is used only when the client accepts one **and** there is a reason
/// to stream: a progress token to deliver, or a tool whose whole point is a long
/// wait. Turning every small answer into a stream would cost a flush and a
/// chunked body for a reply that fits in one write.
fn response_mode(
    request: &HttpRequest,
    message: &Value,
    legacy_session: bool,
) -> std::result::Result<ResponseMode, &'static str> {
    let (json, sse) = accepted_types(request.accept.as_deref());
    if !json && !sse {
        return Err("Accept must list application/json or text/event-stream");
    }
    let is_request = message.get("id").is_some();
    let wants_progress = message
        .get("params")
        .and_then(|params| params.get("_meta"))
        .and_then(|meta| meta.get("progressToken"))
        .is_some_and(|token| !token.is_null());
    let agent_tool = message.get("method").and_then(Value::as_str) == Some("tools/call")
        && message
            .get("params")
            .and_then(|params| params.get("name"))
            .and_then(Value::as_str)
            .is_some_and(|name| name.starts_with("agent_"));
    let stream_worthy = wants_progress || agent_tool;
    // A legacy session predates per-request streams: its client reads one JSON
    // body and would treat a stream as a broken answer.
    if sse && is_request && stream_worthy && !legacy_session {
        return Ok(ResponseMode::Sse);
    }
    if !json {
        return Err("this request can only be answered as JSON; add application/json to Accept");
    }
    Ok(ResponseMode::Json)
}

/// Answer one request as a request-scoped SSE stream.
///
/// The loop is the contract: progress for this request, then its final response,
/// then the stream ends. A failed write or an elapsed budget cancels the request
/// — which sets its G3/G2 token, so queued work never starts and cooperative work
/// stops — and the loop then sends nothing further.
async fn answer_sse(
    sse: SseStream,
    work: AnswerFuture,
    progress: tokio::sync::mpsc::Receiver<Value>,
    entry: Option<Arc<RequestEntry<HttpKey>>>,
    deadline: tokio::time::Instant,
    period: std::time::Duration,
) -> Result<()> {
    let mut sse = sse;
    let mut work = work;
    let mut progress = progress;
    let mut keepalive = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // `recv()` on a closed channel resolves immediately for ever, which would
    // spin this `select!`; the arm is switched off once the sender is gone.
    let mut progress_open = true;

    loop {
        tokio::select! {
            // The answer wins over a keep-alive tick, so a finished request is
            // never delayed by the keep-alive timer.
            biased;
            answer = &mut work => {
                if let Some(value) = answer {
                    // Progress this request caused goes out before the response
                    // it belongs to, never after it.
                    while let Ok(update) = progress.try_recv() {
                        if sse.event(&update).await.is_err() {
                            cancel_stream(&entry);
                            return Ok(());
                        }
                    }
                    if sse.event(&value).await.is_err() {
                        cancel_stream(&entry);
                        return Ok(());
                    }
                    sse.finish().await;
                } else {
                    // No answer will come: the request was cancelled first.
                    cancel_stream(&entry);
                }
                return Ok(());
            }
            update = progress.recv(), if progress_open => {
                match update {
                    Some(update) => {
                        if sse.event(&update).await.is_err() {
                            cancel_stream(&entry);
                            return Ok(());
                        }
                    }
                    None => progress_open = false,
                }
            }
            _ = keepalive.tick() => {
                if sse.keepalive().await.is_err() {
                    cancel_stream(&entry);
                    return Ok(());
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                // The request's own budget ran out. Same path as a close: mark
                // it cancelled so the engine stops waiting on it, then stop.
                cancel_stream(&entry);
                return Ok(());
            }
        }
    }
}

/// Mark a request cancelled because its stream can no longer be written to.
///
/// Logged once, without the principal: the id is what a client can correlate,
/// and the scope key is not something to copy into a log line.
fn cancel_stream(entry: &Option<Arc<RequestEntry<HttpKey>>>) {
    let Some(entry) = entry else {
        return;
    };
    if entry.cancel(None) {
        #[cfg(test)]
        CANCELLED_STREAMS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        eprintln!(
            "memnoth-mcp: HTTP request {:?} cancelled: the client closed the response stream",
            entry.id().id
        );
    }
}

/// The scope an id is unique within.
///
/// JSON-RPC ids are per client, so two clients that both call their request `1`
/// are two requests. The principal (or the legacy session that stands in for
/// one) is what keeps them apart.
fn request_scope(principal: Option<&str>, session: Option<&str>, legacy: bool) -> String {
    match (legacy, session, principal) {
        (true, Some(session), _) => format!("session:{session}"),
        (_, _, Some(principal)) => format!("principal:{principal}"),
        _ => "anonymous".to_string(),
    }
}

/// Admit one request, run it, and answer it in the shape chosen for it.
///
/// Admission order is the safety property: the id is claimed, the work is
/// accepted by its runner, and only then is a stream head written. A request
/// that cannot be admitted is refused with a plain JSON answer, so a client is
/// never left parsing a stream that will carry only an error.
#[allow(clippy::too_many_arguments)]
async fn run_request(
    context: &ServerContext,
    writer: BufReader<TcpStream>,
    message: Value,
    mode: ResponseMode,
    scope: String,
    tenant: Option<(MemoryEngine, Coord, PathBuf)>,
    legacy_session: bool,
) -> Result<()> {
    let id_value = message.get("id").cloned().unwrap_or(Value::Null);
    let key = RequestId::parse(&id_value).map(|id| HttpKey { scope, id });
    let entry = match key.clone() {
        Some(key) => match context.registry.register(key) {
            Registered::Entry(entry) => Some(entry),
            Registered::Duplicate => {
                let body = json!({
                    "jsonrpc": "2.0",
                    "id": id_value,
                    "error": {
                        "code": -32600,
                        "message": "duplicate request id: a request with this id is still in flight",
                    },
                });
                return respond(writer, 409, "Conflict", &[], body.to_string().as_bytes()).await;
            }
            Registered::Full => {
                let body = json!({
                    "jsonrpc": "2.0",
                    "id": id_value,
                    "error": {
                        "code": -32000,
                        "message": "server busy: too many requests in flight, retry after an answer",
                    },
                });
                return respond(
                    writer,
                    503,
                    "Service Unavailable",
                    &[("Retry-After", "1".to_string())],
                    body.to_string().as_bytes(),
                )
                .await;
            }
        },
        // An id the protocol does not allow is answered but cannot be cancelled
        // or de-duplicated, exactly as on stdio.
        None => None,
    };

    let (progress_tx, progress_rx) = tokio::sync::mpsc::channel::<Value>(STREAM_PROGRESS_BUFFER);
    let sink = ProgressSink::new(progress_tx);
    let deadline = tokio::time::Instant::now() + CONNECTION_BUDGET;

    let work: AnswerFuture = if crate::is_agent_request(context.profile, &message) {
        // An agent call waits on the harness, so it must never sit in the engine
        // queue: one `agent_wait` would otherwise hold the shared vault for its
        // whole timeout. The cancellation arm drops the local wait; the harness
        // operation keeps running, because its API has no cancel request.
        let entry_for_work = entry.clone();
        let key_for_work = key.clone();
        let registry = std::sync::Arc::clone(&context.registry);
        let agent = context.agent.clone();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let tool = params["name"]
            .as_str()
            .unwrap_or("agent_unknown")
            .to_string();
        let args = params.get("arguments").cloned();
        let id = id_value.clone();
        let call_message = message.clone();
        Box::pin(async move {
            let _cleanup = match (key_for_work, entry_for_work.clone()) {
                (Some(key), Some(_)) => Some(EntryGuard::new(registry, key)),
                _ => None,
            };
            let call = async {
                #[cfg(test)]
                if let Some(canned) = crate::tests::part_07::gate::maybe_block_async(&call_message)
                    .await
                {
                    return canned;
                }
                let _ = &call_message;
                crate::agent_execute(&tool, args.as_ref(), agent.as_deref()).await
            };
            tokio::pin!(call);
            // Biased: when a cancellation and a result are both ready, the
            // cancellation wins, so a result landing at that moment cannot
            // become a response for a request the client already dropped.
            let result = tokio::select! {
                biased;
                _ = wait_cancelled(entry_for_work.clone()) => return None,
                result = &mut call => result,
            };
            let answer = crate::agent_answer(&id, result);
            let committed = entry_for_work
                .as_ref()
                .is_none_or(|entry| entry.commit() == Commit::Write);
            if committed { Some(answer) } else { None }
        })
    } else if let Some((engine, coord, vault)) = tenant {
        // A tenant vault is opened per request, so it needs no serialising
        // thread of its own; what it does need is not to run on an async worker,
        // which a SQLite call would block.
        let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
        spawn_vault_job(
            engine,
            coord,
            context.profile,
            vault,
            message,
            key.zip(entry.clone()),
            Some(sink.clone()),
            std::sync::Arc::clone(&context.registry),
            answer_tx,
        );
        Box::pin(async move { answer_rx.await.ok() })
    } else {
        let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
        let job = EngineJob {
            message,
            tracked: key.clone().zip(entry.clone()),
            progress: Box::new(sink.clone()),
            answer: answer_tx,
            registry: std::sync::Arc::clone(&context.registry),
        };
        if let Err(job) = context.engines.try_admit(job) {
            drop(job);
            if let Some(key) = key.as_ref() {
                context.registry.unregister(key);
            }
            let body = json!({
                "jsonrpc": "2.0",
                "id": id_value,
                "error": {
                    "code": -32000,
                    "message": "server busy: the engine request queue is full, retry after an answer",
                },
            });
            return respond(
                writer,
                503,
                "Service Unavailable",
                &[("Retry-After", "1".to_string())],
                body.to_string().as_bytes(),
            )
            .await;
        }
        Box::pin(async move { answer_rx.await.ok() })
    };

    match mode {
        ResponseMode::Json => {
            // No stream was promised, so there is nothing to cancel with: the
            // request runs to its answer or to its budget.
            let Some(reply) = work.await else {
                return Ok(());
            };
            let reply = if legacy_session {
                crate::legacy_response(reply)
            } else {
                reply
            };
            // Safety net for the unknown-method pre-check: if the dispatcher
            // ever reports `-32601` for a method this transport let through, it
            // still travels as a 404, never as a 200 that looks like success.
            let unknown_method = reply
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_i64)
                == Some(-32601);
            if unknown_method {
                return respond(writer, 404, "Not Found", &[], reply.to_string().as_bytes()).await;
            }
            respond(writer, 200, "OK", &[], reply.to_string().as_bytes()).await
        }
        ResponseMode::Sse => {
            let sse = match SseStream::begin(writer.into_inner()).await {
                Ok(sse) => sse,
                // The client vanished before the head: the request is cancelled
                // rather than run for an answer nobody will read.
                Err(_) => {
                    cancel_stream(&entry);
                    return Ok(());
                }
            };
            answer_sse(
                sse,
                work,
                progress_rx,
                entry,
                deadline,
                context.timing.keepalive,
            )
            .await
        }
    }
}
