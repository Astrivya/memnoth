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

/// Why a stream write did not complete.
///
/// The two cases are different answers, not two wordings of one: an expired
/// deadline is the server's own decision and may still send one terminal error,
/// while a peer that is gone or has stopped reading can receive nothing.
enum WriteFailure {
    /// The peer is gone or has not drained its socket for a whole write budget.
    Gone(anyhow::Error),
    /// The request's own deadline arrived while the write was in progress.
    OutOfTime,
}

/// The open response stream of one request.
///
/// Generic over the writer so a test can hand it one that stops accepting bytes
/// at a known point: a peer that stopped reading is the case the deadline clamp
/// exists for, and a loopback socket buffer cannot be filled reliably.
struct SseStream<S = TcpStream> {
    stream: S,
    /// How long one frame write may take before the peer counts as gone.
    write_budget: std::time::Duration,
    /// The request's own deadline. A frame write is never allowed to run past
    /// it, so a peer that reads slowly cannot turn the deadline into a longer
    /// wait; only the one terminal frame may use the full write budget.
    deadline: tokio::time::Instant,
    /// The clock `deadline` and every remaining-time calculation use.
    clock: HttpClock,
    /// False once a write did not complete. A write that was cut short may have
    /// left half a frame on the wire, and a half frame must never be followed by
    /// another frame — so the terminal error is written only while this is true.
    intact: bool,
}

impl<S: AsyncWrite + Unpin> SseStream<S> {
    /// Write the stream head. `Connection: close` plus no `Content-Length` makes
    /// the body run to end-of-connection, which is how the client learns the
    /// stream is over.
    async fn begin(
        mut stream: S,
        write_budget: std::time::Duration,
        clock: HttpClock,
        deadline: tokio::time::Instant,
    ) -> Result<Self> {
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
            tokio::time::timeout(write_budget, async {
                stream.write_all(HEAD.as_bytes()).await?;
                stream.flush().await
            })
            .await
            .map_err(|_| anyhow::anyhow!("the SSE head write exceeded its budget"))??;
            stream
        };
        Ok(Self {
            stream,
            write_budget,
            deadline,
            clock,
            intact: true,
        })
    }

    /// One `data:` frame, flushed. A failed write means the frame did not land.
    async fn event(&mut self, value: &Value) -> std::result::Result<(), WriteFailure> {
        let mut frame = String::with_capacity(96);
        frame.push_str("data: ");
        frame.push_str(&value.to_string());
        frame.push_str("\n\n");
        self.write(frame.as_bytes()).await
    }

    /// An SSE comment. It carries no event data — the format defines a line
    /// starting with `:` as a comment — and its job here is to be a write that
    /// fails once the client is gone.
    async fn keepalive(&mut self) -> std::result::Result<(), WriteFailure> {
        self.write(b":\n\n").await
    }

    /// Write one frame, bounded by the write budget **and** by what is left of
    /// the request's deadline, whichever is shorter.
    async fn write(&mut self, bytes: &[u8]) -> std::result::Result<(), WriteFailure> {
        let remaining = self.deadline.saturating_duration_since(self.clock.now());
        let budget = self.write_budget.min(remaining);
        if budget.is_zero() {
            // No time is left to start a frame: the deadline path decides what,
            // if anything, is still worth saying.
            return Err(WriteFailure::OutOfTime);
        }
        self.write_bounded(bytes, budget).await
    }

    /// Write the one terminal error frame a deadline may send.
    ///
    /// Not clamped by the deadline, because the deadline has already passed and
    /// this is the last thing the server may say. Still bounded by the write
    /// budget, so a peer that stopped reading costs one budget, not a new
    /// request's worth of time. `false` means nothing reached the peer.
    async fn terminal(&mut self, value: &Value) -> bool {
        if !self.intact {
            return false;
        }
        let mut frame = String::with_capacity(128);
        frame.push_str("data: ");
        frame.push_str(&value.to_string());
        frame.push_str("\n\n");
        let budget = self.write_budget;
        self.write_bounded(frame.as_bytes(), budget).await.is_ok()
    }

    async fn write_bounded(
        &mut self,
        bytes: &[u8],
        budget: std::time::Duration,
    ) -> std::result::Result<(), WriteFailure> {
        let stream = &mut self.stream;
        let written = tokio::time::timeout(budget, async {
            stream.write_all(bytes).await?;
            stream.flush().await
        })
        .await;
        match written {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => {
                self.intact = false;
                Err(WriteFailure::Gone(error.into()))
            }
            Err(_elapsed) => {
                self.intact = false;
                if self.clock.now() >= self.deadline {
                    Err(WriteFailure::OutOfTime)
                } else {
                    Err(WriteFailure::Gone(anyhow::anyhow!(
                        "an SSE write exceeded its {} ms budget",
                        self.write_budget.as_millis()
                    )))
                }
            }
        }
    }

    /// End the stream. The final response has already been written; this is the
    /// end-of-body signal.
    async fn finish(&mut self) {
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
/// then the stream ends. Three things end it early, and they are not one event:
///
/// * **the peer is gone** — a write failed, so the request is cancelled and
///   nothing further is sent, because nothing can be;
/// * **the deadline expired** — the server's own budget ran out, so the request
///   is cancelled and, while the stream is still writable, one terminal error
///   frame reports it before the stream ends;
/// * **the request was cancelled first** — no answer will ever be committed, so
///   the loop ends without writing anything.
async fn answer_sse<S: AsyncWrite + Unpin>(
    sse: SseStream<S>,
    work: AnswerFuture,
    progress: tokio::sync::mpsc::Receiver<Value>,
    entry: Option<Arc<RequestEntry<HttpKey>>>,
    period: std::time::Duration,
    deadline_error: Value,
) -> Result<()> {
    let mut stream = Streamer {
        sse,
        entry,
        deadline_error,
    };
    let deadline = stream.sse.deadline;
    let clock = stream.sse.clock.clone();
    let mut work = work;
    let mut progress = progress;
    let mut keepalive = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // `recv()` on a closed channel resolves immediately for ever, which would
    // spin this `select!`; the arm is switched off once the sender is gone.
    let mut progress_open = true;

    loop {
        tokio::select! {
            // The deadline is the first arm, not the last: with `biased` polling
            // it is checked on every pass, so a stream that keeps producing
            // progress cannot push its own deadline back for ever. An answer
            // still wins over a keep-alive tick, because it is polled next.
            biased;
            _ = clock.sleep_until(deadline) => {
                stream.expire().await;
                return Ok(());
            }
            answer = &mut work => {
                if let Some(value) = answer {
                    // Progress this request caused goes out before the response
                    // it belongs to, never after it.
                    while let Ok(update) = progress.try_recv() {
                        if stream.event(&update).await.is_err() {
                            return Ok(());
                        }
                    }
                    if stream.event(&value).await.is_ok() {
                        stream.sse.finish().await;
                    }
                } else {
                    // No answer will come: the request was cancelled first. That
                    // is an explicit cancellation, not a server failure, and the
                    // caller that caused it is not waiting for a frame.
                    stream.cancelled();
                }
                return Ok(());
            }
            update = progress.recv(), if progress_open => {
                match update {
                    Some(update) => {
                        if stream.event(&update).await.is_err() {
                            return Ok(());
                        }
                    }
                    None => progress_open = false,
                }
            }
            _ = keepalive.tick() => {
                if stream.keepalive().await.is_err() {
                    return Ok(());
                }
            }
        }
    }
}

/// The stream, the request it belongs to, and the frame that reports an expired
/// deadline. Every failed write has to do one of two things — cancel the
/// request, or turn the failure into the deadline path — so both live here once
/// instead of at each write site.
struct Streamer<S> {
    sse: SseStream<S>,
    entry: Option<Arc<RequestEntry<HttpKey>>>,
    deadline_error: Value,
}

impl<S: AsyncWrite + Unpin> Streamer<S> {
    /// One `data:` frame. `Err(())` means the loop must stop, and everything
    /// that stopping requires has already been done.
    async fn event(&mut self, value: &Value) -> std::result::Result<(), ()> {
        let outcome = self.sse.event(value).await;
        self.settle(outcome).await
    }

    async fn keepalive(&mut self) -> std::result::Result<(), ()> {
        let outcome = self.sse.keepalive().await;
        self.settle(outcome).await
    }

    async fn settle(
        &mut self,
        result: std::result::Result<(), WriteFailure>,
    ) -> std::result::Result<(), ()> {
        match result {
            Ok(()) => Ok(()),
            Err(WriteFailure::OutOfTime) => {
                self.expire().await;
                Err(())
            }
            Err(WriteFailure::Gone(error)) => {
                self.gone(&error);
                Err(())
            }
        }
    }

    /// The peer closed the stream or stopped reading it. That is a cancellation
    /// and not the server's deadline: no frame is sent, because none can be, and
    /// none is promised.
    fn gone(&mut self, error: &anyhow::Error) {
        cancel_request(&self.entry, CancelReason::ClientClosed);
        eprintln!("memnoth-mcp: the response stream is no longer writable: {error}");
    }

    /// The request's own budget ran out. The work is cancelled first, so the
    /// engine stops, and then one terminal error frame reports the deadline
    /// while the stream can still carry it.
    async fn expire(&mut self) {
        cancel_request(&self.entry, CancelReason::DeadlineExpired);
        if !self.sse.terminal(&self.deadline_error).await {
            eprintln!(
                "memnoth-mcp: the request deadline expired and the stream could not carry the error response"
            );
        }
        self.sse.finish().await;
    }

    /// The answer will never be committed, because the request was cancelled.
    fn cancelled(&mut self) {
        cancel_request(&self.entry, CancelReason::Cancelled);
    }
}

/// Why one request was cancelled.
///
/// The reason reaches the log line and nothing else: a client sees either a
/// terminal error frame (deadline) or the end of the stream (close), which is
/// exactly how the two are told apart on the wire.
#[derive(Clone, Copy)]
enum CancelReason {
    /// A write failed or timed out: the client closed the stream or stopped
    /// reading it. This is the transport's only cancellation signal.
    ClientClosed,
    /// The server's own request budget expired while the work was still running.
    DeadlineExpired,
    /// The request was cancelled before it could commit an answer.
    Cancelled,
}

impl CancelReason {
    fn describe(self) -> &'static str {
        match self {
            Self::ClientClosed => "the client closed the response stream",
            Self::DeadlineExpired => "the server request deadline expired",
            Self::Cancelled => "an explicit cancellation arrived before the answer",
        }
    }
}

/// Mark one request cancelled, with the reason it was cancelled for.
///
/// Logged once, without the principal: the id is what a client can correlate,
/// and the scope key is not something to copy into a log line.
fn cancel_request(entry: &Option<Arc<RequestEntry<HttpKey>>>, reason: CancelReason) {
    let Some(entry) = entry else {
        return;
    };
    if entry.cancel(None) {
        #[cfg(test)]
        if matches!(reason, CancelReason::ClientClosed) {
            CANCELLED_STREAMS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        eprintln!(
            "memnoth-mcp: HTTP request {:?} cancelled: {}",
            entry.id().id,
            reason.describe()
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
    legacy_elicitation: bool,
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
    let clock = context.timing.clock.clone();
    let deadline = clock.now() + context.timing.request_budget;
    let asks_legacy = legacy_session
        && legacy_elicitation
        && crate::mrtr::enabled()
        && message.get("method").and_then(Value::as_str) == Some("tools/call")
        && message
            .pointer("/params/name")
            .and_then(Value::as_str)
            .is_some_and(crate::mrtr::is_confirmed_write);
    let legacy_bridge: Option<Arc<dyn crate::mrtr::LegacyElicit>> = asks_legacy.then(|| {
        Arc::new(HttpLegacyElicit {
            sink: sink.clone(),
            pending: Arc::clone(&context.http_elicitations),
        }) as Arc<dyn crate::mrtr::LegacyElicit>
    });

    let mut work: AnswerFuture = if crate::is_agent_request(context.profile, &message) {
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
                if let Some(canned) =
                    crate::tests::part_07::gate::maybe_block_async(&call_message).await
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
            // Release the id before the response writer wakes, so a client
            // reusing it for its next request is not refused as a duplicate.
            drop(_cleanup);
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
            legacy_bridge.clone(),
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
            legacy: legacy_bridge,
            answer: answer_tx,
            registry: std::sync::Arc::clone(&context.registry),
        };
        if let Some(job) = context.engines.try_admit(job) {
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

    // The one terminal answer a deadline may send: an error frame on a stream,
    // or a gateway-timeout body on a plain JSON request. It is built once, from
    // the id and the budget this request was admitted with.
    let deadline_ms = context.timing.request_budget.as_millis() as u64;
    let deadline_error = json!({
        "jsonrpc": "2.0",
        "id": id_value,
        "error": {
            "code": ERR_REQUEST_DEADLINE,
            "message": format!(
                "request deadline exceeded: the server stopped work after {deadline_ms} ms"
            ),
            "data": { "deadlineMs": deadline_ms },
        },
    });

    // Legacy clients have no MRTR shape; strip the modern envelope fields
    // from the final response before it travels, JSON or SSE alike.
    if legacy_session {
        work = Box::pin(async move { work.await.map(crate::legacy_response) });
    }

    match mode {
        ResponseMode::Json => {
            // No stream was promised, so the deadline is the only way this
            // request can end without an answer. The client learns about it
            // from the HTTP status, not from an SSE frame it never asked for.
            let reply = match clock.timeout_at(deadline, work).await {
                Ok(Some(reply)) => reply,
                // Cancelled before it could commit an answer: nothing to say.
                Ok(None) => return Ok(()),
                Err(()) => {
                    cancel_request(&entry, CancelReason::DeadlineExpired);
                    return respond(
                        writer,
                        504,
                        "Gateway Timeout",
                        &[],
                        deadline_error.to_string().as_bytes(),
                    )
                    .await;
                }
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
            let socket = writer.into_inner();
            // Windows turns `write_all` on a reset socket into an error only
            // after the peer has acknowledged the reset, so the keep-alive is
            // what notices a close while a tool reports nothing.
            let _ = socket.set_nodelay(true);
            let sse = match SseStream::begin(socket, context.timing.write_budget, clock, deadline)
                .await
            {
                Ok(sse) => sse,
                // The client vanished before the head: the request is cancelled
                // rather than run for an answer nobody will read.
                Err(_) => {
                    cancel_request(&entry, CancelReason::ClientClosed);
                    return Ok(());
                }
            };
            answer_sse(
                sse,
                work,
                progress_rx,
                entry,
                context.timing.keepalive,
                deadline_error,
            )
            .await
        }
    }
}
