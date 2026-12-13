//! Streamed provider transport: SSE framing plus a reducer per wire shape.
//!
//! The non-streaming path ([`crate::provider`]'s `post_json`) reads one whole
//! JSON. This module reads `text/event-stream`: the model answers as the
//! bytes arrive, deltas go to the screen as they land, and the result is the
//! same `Step`-shaped data the turn loop already consumes — text, tool calls,
//! the assistant message exactly as the provider sent it, and the accounting.
//!
//! Two rules keep it honest:
//!
//! * If the gateway never starts a stream (it answers plain JSON, or the
//!   request is refused), this returns an error before any delta is emitted
//!   and the caller falls back to the non-streaming path. Nothing is
//!   double-counted.
//! * Once a stream has started, it never falls back. A truncated stream is an
//!   error, not a shortened answer: finishing a turn with half a reply would
//!   persist an answer the model never finished.

use std::io::{BufRead, BufReader};

use anyhow::Result;
use serde_json::{Value, json};

use crate::provider::Kind;

/// The host a person can act on, without the raw endpoint path or query.
///
/// A failed turn should say where to look (the configured provider), not
/// print a gateway URL with tokens or routing details into the transcript.
fn endpoint_host(url: &str) -> &str {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url)
}

/// A one-line accounting summary for a finished stream: chunk count and the
/// bytes the caller measured. Pure — it formats only the two numbers it is
/// given, so a caller can show it without touching the wire or the screen.
pub fn stream_summary(chunks: usize, bytes: usize) -> String {
    format!("stream chunks={chunks} bytes={bytes}")
}

/// Average payload size per chunk for a finished stream. Pure integer
/// division: no I/O, clock, or floats. A stream with no chunks carries no
/// bytes per chunk, so it is defined to be zero rather than dividing by zero.
pub fn bytes_per_chunk(chunks: usize, bytes: usize) -> usize {
    if chunks == 0 { 0 } else { bytes / chunks }
}

/// The complete one-line stats for a finished stream: the summary followed by
/// the per-chunk average. Pure composition of [`stream_summary`] and
/// [`bytes_per_chunk`] — no I/O, clock, or state, so the same two numbers
/// always render the same line.
pub fn render_stream_stats(chunks: usize, bytes: usize) -> String {
    stream_summary(chunks, bytes) + " avg=" + &bytes_per_chunk(chunks, bytes).to_string()
}

/// Total real byte count across stream rows, where each row is `(chunks, bytes)`.
/// Pure: it reads only each row's byte half and never touches the wire or the
/// clock. Addition saturates at [`usize::MAX`], so a long stream cannot wrap its
/// accounting back down to zero.
pub fn stream_total_bytes(rows: &[(usize, usize)]) -> usize {
    rows.iter().fold(0usize, |total, &(_chunks, bytes)| {
        total.saturating_add(bytes)
    })
}

/// Number of stream rows, where each row is `(chunks, bytes)`. Pure: it reads
/// only the row count and ignores every chunk and byte value, so the same
/// slice always yields the same count without touching the wire or the clock.
pub fn stream_row_count(rows: &[(usize, usize)]) -> usize {
    rows.len()
}

/// Average chunk count across stream rows, where each row is `(chunks, bytes)`.
/// Pure: it reads only each row's chunk half, sums them with saturating
/// addition so a long stream cannot wrap back down, and uses [`bytes_per_chunk`]
/// with the row count from [`stream_row_count`] as the divisor — the same
/// zero-guarded integer division, no I/O, clock, or floats. An empty slice has
/// no chunks per row, so it is defined to be zero rather than dividing by zero.
pub fn average_chunks(rows: &[(usize, usize)]) -> usize {
    let total = rows.iter().fold(0usize, |total, &(chunks, _bytes)| {
        total.saturating_add(chunks)
    });
    bytes_per_chunk(stream_row_count(rows), total)
}

/// Largest chunk count across stream rows, where each row is `(chunks, bytes)`.
/// Pure: it reads only each row's chunk half and ignores every byte value, so
/// the same slice always yields the same maximum without touching the wire or
/// the clock. An empty slice has no chunks, so it is defined to be zero.
pub fn max_chunks(rows: &[(usize, usize)]) -> usize {
    rows.iter()
        .map(|&(chunks, _bytes)| chunks)
        .max()
        .unwrap_or(0)
}

/// Largest byte count across stream rows, where each row is `(chunks, bytes)`.
/// Pure: it reads only each row's byte half and ignores every chunk value, so
/// the same slice always yields the same maximum without touching the wire or
/// the clock. An empty slice has no bytes, so it is defined to be zero.
pub fn max_bytes(rows: &[(usize, usize)]) -> usize {
    rows.iter()
        .map(|&(_chunks, bytes)| bytes)
        .max()
        .unwrap_or(0)
}

/// Smallest byte count across stream rows, where each row is `(chunks, bytes)`.
/// Pure: it reads only each row's byte half and ignores every chunk value, so
/// the same slice always yields the same minimum without touching the wire or
/// the clock. An empty slice has no bytes, so it is defined to be zero.
pub fn min_bytes(rows: &[(usize, usize)]) -> usize {
    rows.iter()
        .map(|&(_chunks, bytes)| bytes)
        .min()
        .unwrap_or(0)
}

/// Difference between the largest and smallest byte count across stream
/// rows, where each row is `(chunks, bytes)`. Pure: it reads only each row's
/// byte half and ignores every chunk value, so the same slice always yields
/// the same spread without touching the wire or the clock. The subtraction
/// saturates, so an extreme pair cannot wrap back down. An empty slice has no
/// bytes, so it is defined to be zero.
pub fn byte_spread(rows: &[(usize, usize)]) -> usize {
    let min = rows
        .iter()
        .map(|&(_chunks, bytes)| bytes)
        .min()
        .unwrap_or(0);
    max_bytes(rows).saturating_sub(min)
}

/// Integer average byte count per stream row, where each row is `(chunks,
/// bytes)`. Pure composition of [`stream_total_bytes`], [`stream_row_count`]
/// and [`bytes_per_chunk`]: the byte halves are summed with saturating
/// addition so a long stream cannot wrap back down, then divided by the number
/// of rows using the same zero-guarded integer division — no I/O, clock, or
/// floats. An empty slice has no rows, so it is defined to be zero rather than
/// dividing by zero.
pub fn bytes_per_row(rows: &[(usize, usize)]) -> usize {
    bytes_per_chunk(stream_row_count(rows), stream_total_bytes(rows))
}

/// Integer percent of a finished set of streams that was bytes rather than
/// chunks: the byte total divided by bytes plus chunks, times 100, truncated
/// to a whole percent. Pure composition of [`stream_total_bytes`] and a
/// saturating chunk total — no I/O, clock, or floats. There is no shared
/// chunk-total helper, so the chunk halves are summed inline with the same
/// saturating addition that `stream_total_bytes` and [`average_chunks`] use.
/// The multiply and divide run in `u128`, so two `usize::MAX` halves cannot
/// overflow before the result is clamped to 100. An empty slice, or one whose
/// byte and chunk sums are both zero, has no share, so it is defined to be
/// zero rather than dividing by zero.
pub fn byte_ratio(rows: &[(usize, usize)]) -> u32 {
    let bytes = stream_total_bytes(rows) as u128;
    let chunks = rows.iter().fold(0usize, |total, &(chunks, _bytes)| {
        total.saturating_add(chunks)
    }) as u128;
    let total = bytes + chunks;
    if total == 0 {
        0
    } else {
        ((bytes * 100) / total).min(100) as u32
    }
}

/// One-line rendering of a finished set of streams' byte share: the integer
/// percent from [`byte_ratio`] followed by a `%`. Pure composition of
/// [`byte_ratio`] — it formats only the number it is given, so the same rows
/// always render the same line without touching the wire, the screen or the
/// clock. An empty slice, or one whose byte and chunk sums are both zero,
/// renders `byte-ratio=0%`.
pub fn render_byte_ratio(rows: &[(usize, usize)]) -> String {
    format!("byte-ratio={}%", byte_ratio(rows))
}

/// A coarse label for a finished set of streams' byte share, derived from
/// [`byte_ratio`]: `none` at zero (no bytes shared), `full` at 100 (bytes
/// only, clamped), and `partial` for every value in between. Pure composition
/// of [`byte_ratio`] — no I/O, clock, or new math, so the same rows always get
/// the same label.
pub fn byte_ratio_label(rows: &[(usize, usize)]) -> &'static str {
    match byte_ratio(rows) {
        0 => "none",
        100 => "full",
        _ => "partial",
    }
}

/// A state name for a finished set of streams' byte share: exactly the label
/// from [`byte_ratio_label`] — `none` at zero, `partial` for every value in
/// between, and `full` at 100 (clamped). Pure composition of
/// [`byte_ratio_label`] — no I/O, clock, new labels or new math, so the same
/// rows always yield the same state.
pub fn byte_ratio_state(rows: &[(usize, usize)]) -> &'static str {
    byte_ratio_label(rows)
}

/// One-line rendering of a finished set of streams' byte share: `byte-ratio: `
/// followed by the coarse label from [`byte_ratio_label`]. Pure composition of
/// [`byte_ratio_label`] — it formats only the label it is given, so the same
/// rows always render the same line without touching the wire, the screen or
/// the clock. An empty slice, or one whose byte and chunk sums are both zero,
/// renders `byte-ratio: none`.
pub fn render_byte_ratio_label(rows: &[(usize, usize)]) -> String {
    format!("byte-ratio: {}", byte_ratio_label(rows))
}

/// One tool call the stream asked for, rebuilt from its deltas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamCall {
    pub id: String,
    pub name: String,
    pub input: Value,
    /// The argument bytes did not parse as JSON (typically a reply cut off
    /// mid-call). Such a call must never be dispatched: `input` is `{}` and
    /// the turn loop answers it with an error result instead of a tool run.
    pub malformed: bool,
}

/// What a finished stream produced: the same shape as one absorbed reply.
#[derive(Debug, Clone)]
pub(crate) struct StreamOutcome {
    pub text: String,
    pub calls: Vec<StreamCall>,
    /// The assistant message exactly as the provider sent it, so the next
    /// tool round can echo it back unchanged.
    pub raw_content: Value,
    /// Reasoning captured for the thinking block, when the model sent any.
    pub reasoning: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub input_reported: bool,
    pub output_reported: bool,
    pub reasoning_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    /// The provider stopped because the reply budget ran out. The text is
    /// whatever arrived; the screen reports this quietly instead of the wire
    /// error being pasted into the answer.
    pub truncated: bool,
}

/// One piece of a stream, as it lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Delta {
    Text(String),
    Reasoning(String),
}

/// An accumulator for one tool call whose arguments arrive in pieces.
#[derive(Debug, Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

impl PartialCall {
    fn finish(self) -> StreamCall {
        // Unparseable arguments are flagged, never wrapped as `_raw` and
        // handed to a tool: a half-arrived call (the usual cause) must not
        // execute with guessed arguments. Valid JSON that is not an object
        // is coerced to `{"value": …}` so dispatch fails on the tool's own
        // argument validation rather than on a shape it cannot index.
        let (input, malformed) = if self.arguments.trim().is_empty() {
            (json!({}), false)
        } else {
            match serde_json::from_str::<Value>(&self.arguments) {
                Ok(object @ Value::Object(_)) => (object, false),
                Ok(Value::Null) => (json!({}), false),
                Ok(other) => (json!({ "value": other }), false),
                Err(_) => (json!({}), true),
            }
        };
        StreamCall {
            id: self.id,
            name: self.name,
            input,
            malformed,
        }
    }
}

/// One line of the SSE wire, already split.
fn sse_data(line: &str) -> Option<&str> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.is_empty() || line.starts_with(':') {
        return None;
    }
    line.strip_prefix("data:").map(|rest| rest.trim_start())
}

/// Why a stream did not produce an answer.
///
/// `Fallback` means the stream never started, so the whole-reply path is
/// the right next move. `Fatal` means the provider answered and said no —
/// retrying it as a whole reply cannot change the answer, and the refusal
/// is the sentence the person needs, so it is the one they get.
#[derive(Debug)]
pub(crate) enum StreamError {
    Fallback(anyhow::Error),
    Fatal(anyhow::Error),
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StreamError::Fallback(error) | StreamError::Fatal(error) => write!(f, "{error:#}"),
        }
    }
}

impl std::error::Error for StreamError {}

/// Send one streaming request and reduce the reply as it arrives.
///
/// `on_delta` fires for every text or reasoning piece, in order. The caller
/// decides what a piece is worth: the screen coalesces them into one live
/// entry, a headless caller may ignore them.
/// The provider's own mid-stream error sentence, when a payload carries one.
///
/// Gateways interleave `{"error": {"message": …}}` chunks (OpenAI shape) or
/// `{"type": "error", "error": …}` events (Anthropic shape) into an otherwise
/// healthy stream. Surfacing that sentence is the difference between "the
/// stream broke" and the reason the provider stopped.
fn stream_error_message(payload: &Value) -> Option<String> {
    let from_error = |error: &Value| match error {
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
        other => other["message"]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string),
    };
    if payload["type"].as_str() == Some("error") {
        return from_error(&payload["error"]);
    }
    from_error(&payload["error"])
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn post_stream(
    client: &reqwest::blocking::Client,
    url: &str,
    headers: Vec<(String, String)>,
    body: &Value,
    kind: Kind,
    provider_name: Option<&str>,
    cancel: Option<&crate::provider::CancelToken>,
    on_delta: &mut dyn FnMut(Delta),
) -> Result<StreamOutcome, StreamError> {
    // Scrub candidate: the credential rides in a header value, so recover
    // the bare secret (never log it) to keep it out of a provider error body.
    let secret = headers.iter().find_map(|(name, value)| {
        let value = value.trim();
        if name.eq_ignore_ascii_case("authorization") {
            Some(
                value
                    .strip_prefix("Bearer ")
                    .or_else(|| value.strip_prefix("bearer "))
                    .unwrap_or(value)
                    .to_string(),
            )
        } else if name.eq_ignore_ascii_case("x-api-key") {
            Some(value.to_string())
        } else {
            None
        }
    });
    if cancel.is_some_and(|token| token.is_cancelled()) {
        return Err(StreamError::Fatal(anyhow::anyhow!(
            "cancelled before the request to {} was sent; nothing was changed",
            endpoint_host(url)
        )));
    }
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut request = client.post(url).json(body);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let response = request.send().map_err(|error| {
        StreamError::Fallback(
            anyhow::Error::new(error).context(format!("cannot reach {}", endpoint_host(url))),
        )
    })?;
    let status = response.status();
    if !status.is_success() {
        let text = response.text().unwrap_or_default();
        return Err(StreamError::Fatal(
            crate::provider::provider_status_error_for_model(
                status.as_u16(),
                &text,
                kind,
                provider_name,
                secret.as_deref(),
                url,
                model.as_deref(),
            ),
        ));
    }

    let reader = BufReader::new(response);
    // The reducers are incremental: every parsed chunk is applied — and its
    // deltas emitted — as it arrives, so the screen really streams. The
    // fallback rule only holds before the first chunk: once one has been
    // applied and shown, a broken connection is an error, never a retry
    // that would answer the same prompt twice.
    let mut openai = OpenAiStream::default();
    let mut anthropic = AnthropicStream::default();
    let mut saw_chunk = false;
    let mut saw_done = false;
    for line in reader.lines() {
        if cancel.is_some_and(|token| token.is_cancelled()) {
            return Err(StreamError::Fatal(anyhow::anyhow!(
                "cancelled while streaming from {}; the partial reply was discarded and nothing was changed",
                endpoint_host(url)
            )));
        }
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                let error = anyhow::Error::new(error)
                    .context(format!("the stream from {} broke", endpoint_host(url)));
                return Err(if saw_chunk {
                    StreamError::Fatal(error)
                } else {
                    StreamError::Fallback(error)
                });
            }
        };
        let trimmed = line.trim();
        let data = match sse_data(&line) {
            Some(data) => data,
            // A gateway that ignored `stream` and answered the whole reply in
            // one JSON document is still an answer: the reducers read it as a
            // single chunk. The whole-reply path is only for when nothing
            // usable arrived at all.
            None if trimmed.starts_with('{') => trimmed,
            None => continue,
        };
        if data == "[DONE]" {
            saw_done = true;
            break;
        }
        match serde_json::from_str::<Value>(data) {
            Ok(payload) => {
                saw_chunk = true;
                if let Some(message) = stream_error_message(&payload) {
                    return Err(StreamError::Fatal(anyhow::anyhow!(
                        "{}: {}",
                        endpoint_host(url),
                        crate::provider::scrub_secrets(&message, secret.as_deref())
                    )));
                }
                match kind {
                    Kind::Anthropic => anthropic.apply(&payload, on_delta),
                    Kind::OpenAi | Kind::Memnoth | Kind::Kilo => openai.apply(&payload, on_delta),
                }
            }
            Err(_) if !saw_chunk => {
                // The gateway answered something that is not SSE at all
                // (an HTML error page): let the caller fall back to the
                // whole-reply path rather than inventing a stream.
                return Err(StreamError::Fallback(anyhow::anyhow!(
                    "{} did not answer with a stream",
                    endpoint_host(url)
                )));
            }
            Err(_) => continue,
        }
    }
    if !saw_chunk {
        return Err(StreamError::Fallback(anyhow::anyhow!(
            "{} answered without a stream",
            endpoint_host(url)
        )));
    }
    // Termination is part of the answer. EOF after text but before a finish
    // reason / `[DONE]` (OpenAI shape) or `message_stop` (Anthropic shape)
    // means the reply was cut off mid-sentence; persisting it as final would
    // present a fragment the model never finished. A whole-message reply
    // from a gateway that ignored `stream` terminates on its stop reason.
    if cancel.is_some_and(|token| token.is_cancelled()) {
        return Err(StreamError::Fatal(anyhow::anyhow!(
            "cancelled while streaming from {}; the partial reply was discarded and nothing was changed",
            endpoint_host(url)
        )));
    }
    let terminated = match kind {
        Kind::Anthropic => anthropic.terminated(),
        Kind::OpenAi | Kind::Memnoth | Kind::Kilo => saw_done || openai.finish_reason.is_some(),
    };
    if !terminated {
        return Err(StreamError::Fatal(anyhow::anyhow!(
            "the stream from {} ended before it finished (no finish reason); the partial reply was discarded and nothing was changed. Retry the turn, or check the provider in /connect.",
            endpoint_host(url)
        )));
    }

    let outcome: StreamOutcome = match kind {
        Kind::Anthropic => anthropic.finish(),
        Kind::OpenAi | Kind::Memnoth | Kind::Kilo => openai.finish(),
    };
    if outcome.text.trim().is_empty() && outcome.calls.is_empty() {
        return Err(StreamError::Fatal(anyhow::anyhow!(
            "the model connection from {} ended before an answer - nothing was changed. Retry the turn, or check the provider in /connect.",
            endpoint_host(url)
        )));
    }
    Ok(outcome)
}

/// Incremental OpenAI reducer. Each chunk is applied the moment it lands,
/// so its deltas reach the screen before the next chunk is read.
#[derive(Default)]
struct OpenAiStream {
    text: String,
    reasoning: String,
    calls: Vec<PartialCall>,
    input_tokens: u64,
    output_tokens: u64,
    input_reported: bool,
    output_reported: bool,
    reasoning_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    finish_reason: Option<String>,
}

impl OpenAiStream {
    fn apply(&mut self, payload: &Value, on_delta: &mut dyn FnMut(Delta)) {
        let OpenAiStream {
            text,
            reasoning,
            calls,
            input_tokens,
            output_tokens,
            input_reported,
            output_reported,
            reasoning_tokens,
            cache_read_tokens,
            finish_reason,
            ..
        } = self;
        if let Some(usage) = payload.get("usage").filter(|usage| !usage.is_null()) {
            if let Some(input) = usage["prompt_tokens"].as_u64() {
                *input_tokens = input;
                *input_reported = true;
            }
            if let Some(output) = usage["completion_tokens"].as_u64() {
                *output_tokens = output;
                *output_reported = true;
            }
            if let Some(value) = usage["completion_tokens_details"]["reasoning_tokens"].as_u64() {
                *reasoning_tokens = Some(value);
            }
            if let Some(value) = usage["prompt_tokens_details"]["cached_tokens"].as_u64() {
                *cache_read_tokens = Some(value);
            }
        }
        for choice in payload["choices"].as_array().into_iter().flatten() {
            // A gateway that ignored `stream` sent the whole message instead
            // of deltas: read it as the chunk it is.
            let message = &choice["message"];
            if !message.is_null() {
                if let Some(piece) = message["content"].as_str() {
                    text.push_str(piece);
                    on_delta(Delta::Text(piece.to_string()));
                }
                for key in ["reasoning", "reasoning_content"] {
                    if let Some(piece) = message[key].as_str() {
                        reasoning.push_str(piece);
                        on_delta(Delta::Reasoning(piece.to_string()));
                    }
                }
                for chunk in message["tool_calls"].as_array().into_iter().flatten() {
                    let mut call = PartialCall {
                        id: chunk["id"].as_str().unwrap_or_default().to_string(),
                        name: chunk["function"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        arguments: match &chunk["function"]["arguments"] {
                            Value::String(raw) => raw.clone(),
                            Value::Null => String::new(),
                            other => other.to_string(),
                        },
                    };
                    if call.name.is_empty() {
                        continue;
                    }
                    calls.push(std::mem::take(&mut call));
                }
                if let Some(reason) = choice["finish_reason"].as_str() {
                    *finish_reason = Some(reason.to_string());
                }
                continue;
            }
            let delta = &choice["delta"];
            if let Some(piece) = delta["content"].as_str() {
                text.push_str(piece);
                on_delta(Delta::Text(piece.to_string()));
            }
            for key in ["reasoning", "reasoning_content"] {
                if let Some(piece) = delta[key].as_str() {
                    reasoning.push_str(piece);
                    on_delta(Delta::Reasoning(piece.to_string()));
                }
            }
            for chunk in delta["tool_calls"].as_array().into_iter().flatten() {
                let index = chunk["index"].as_u64().unwrap_or(0) as usize;
                while calls.len() <= index {
                    calls.push(PartialCall::default());
                }
                let call = &mut calls[index];
                if let Some(id) = chunk["id"].as_str() {
                    call.id = id.to_string();
                }
                if let Some(name) = chunk["function"]["name"].as_str() {
                    call.name = name.to_string();
                }
                if let Some(arguments) = chunk["function"]["arguments"].as_str() {
                    call.arguments.push_str(arguments);
                }
            }
            if let Some(reason) = choice["finish_reason"].as_str() {
                *finish_reason = Some(reason.to_string());
            }
        }
    }

    fn finish(self) -> StreamOutcome {
        let OpenAiStream {
            text,
            reasoning,
            calls,
            input_tokens,
            output_tokens,
            input_reported,
            output_reported,
            reasoning_tokens,
            cache_read_tokens,
            cache_write_tokens,
            finish_reason,
        } = self;
        // A finish reason is metadata, never answer text. Pasting
        // "(stream ended with length)" into the transcript put provider
        // telemetry in the middle of the model's sentence; the outcome already
        // carries `truncated`, and the stats line says so once.
        let truncated = finish_reason.as_deref() == Some("length");

        // A reply cut off at the token budget cannot be trusted to have
        // finished its tool calls: the arguments are a prefix, not a call.
        // They are dropped here (and again at Step ingestion) so a truncated
        // call is never dispatched; the partial text still returns, marked
        // truncated.
        let finished: Vec<StreamCall> = if truncated {
            Vec::new()
        } else {
            calls
                .into_iter()
                .filter(|call| !call.name.trim().is_empty())
                .map(PartialCall::finish)
                .collect()
        };
        let tool_calls: Vec<Value> = finished
            .iter()
            .map(|call| {
                json!({
                    "id": call.id,
                    "type": "function",
                    "function": { "name": call.name, "arguments": call.input.to_string() },
                })
            })
            .collect();
        let mut message = json!({
            "content": if text.is_empty() { Value::Null } else { Value::String(text.clone()) },
            "tool_calls": tool_calls,
        });
        if !reasoning.is_empty() {
            message["reasoning"] = Value::String(reasoning.clone());
        }
        StreamOutcome {
            text: text.trim().to_string(),
            calls: finished,
            raw_content: message,
            reasoning,
            input_tokens,
            output_tokens,
            input_reported,
            output_reported,
            reasoning_tokens,
            cache_read_tokens,
            cache_write_tokens,
            truncated,
        }
    }
}

/// Feed a whole reply through the incremental reducer: the tests read the
/// same code path the wire uses, one chunk at a time.
#[cfg(test)]
fn reduce_openai(payloads: &[Value], on_delta: &mut dyn FnMut(Delta)) -> StreamOutcome {
    let mut state = OpenAiStream::default();
    for payload in payloads {
        state.apply(payload, on_delta);
    }
    state.finish()
}

/// The Anthropic shape: `message_start` carries input usage, `content_block`
/// events carry the pieces, `message_delta` carries output usage and the stop
/// reason. Thinking blocks keep their signatures, because the provider
/// rejects a tool round whose thinking block was rebuilt.
/// Incremental Anthropic reducer: see `OpenAiStream` for why chunk-at-a-time.
#[derive(Default)]
struct AnthropicStream {
    blocks: Vec<Block>,
    input_tokens: u64,
    output_tokens: u64,
    input_reported: bool,
    output_reported: bool,
    reasoning_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    stop_reason: Option<String>,
    saw_message_stop: bool,
    whole_message_terminated: bool,
}

#[derive(Debug)]
struct Block {
    kind: String,
    text: String,
    reasoning: String,
    signature: String,
    call: Option<PartialCall>,
}

impl AnthropicStream {
    fn apply(&mut self, payload: &Value, on_delta: &mut dyn FnMut(Delta)) {
        let AnthropicStream {
            blocks,
            input_tokens,
            output_tokens,
            input_reported,
            output_reported,
            cache_read_tokens,
            cache_write_tokens,
            stop_reason,
            saw_message_stop,
            whole_message_terminated,
            ..
        } = self;
        // A gateway that ignored `stream` sent the whole message: read its
        // blocks as the chunk they are, so one code path serves both.
        if payload["content"].is_array() {
            let usage = &payload["usage"];
            if let Some(input) = usage["input_tokens"].as_u64() {
                *input_tokens = input;
                *input_reported = true;
            }
            if let Some(output) = usage["output_tokens"].as_u64() {
                *output_tokens = output;
                *output_reported = true;
            }
            if let Some(value) = usage["cache_read_input_tokens"].as_u64() {
                *cache_read_tokens = Some(value);
            }
            if let Some(value) = usage["cache_creation_input_tokens"].as_u64() {
                *cache_write_tokens = Some(value);
            }
            if let Some(reason) = payload["stop_reason"].as_str() {
                *stop_reason = Some(reason.to_string());
                *whole_message_terminated = true;
            }
            for content in payload["content"].as_array().into_iter().flatten() {
                let kind = content["type"].as_str().unwrap_or_default().to_string();
                let mut call = None;
                if kind == "tool_use" {
                    let arguments = content["input"].to_string();
                    call = Some(PartialCall {
                        id: content["id"].as_str().unwrap_or_default().to_string(),
                        name: content["name"].as_str().unwrap_or_default().to_string(),
                        arguments,
                    });
                }
                blocks.push(Block {
                    kind,
                    text: content["text"].as_str().unwrap_or_default().to_string(),
                    reasoning: content["thinking"].as_str().unwrap_or_default().to_string(),
                    signature: content["signature"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    call,
                });
            }
            return;
        }
        match payload["type"].as_str().unwrap_or_default() {
            "message_start" => {
                let usage = &payload["message"]["usage"];
                if let Some(input) = usage["input_tokens"].as_u64() {
                    *input_tokens = input;
                    *input_reported = true;
                }
                if let Some(value) = usage["cache_read_input_tokens"].as_u64() {
                    *cache_read_tokens = Some(value);
                }
                if let Some(value) = usage["cache_creation_input_tokens"].as_u64() {
                    *cache_write_tokens = Some(value);
                }
            }
            "content_block_start" => {
                let content = &payload["content_block"];
                let kind = content["type"].as_str().unwrap_or_default().to_string();
                let mut call = None;
                if kind == "tool_use" {
                    call = Some(PartialCall {
                        id: content["id"].as_str().unwrap_or_default().to_string(),
                        name: content["name"].as_str().unwrap_or_default().to_string(),
                        arguments: String::new(),
                    });
                }
                blocks.push(Block {
                    kind,
                    text: content["text"].as_str().unwrap_or_default().to_string(),
                    reasoning: content["thinking"].as_str().unwrap_or_default().to_string(),
                    signature: content["signature"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    call,
                });
            }
            "content_block_delta" => {
                let index = payload["index"].as_u64().unwrap_or(0) as usize;
                let delta = &payload["delta"];
                let Some(block) = blocks.get_mut(index) else {
                    return;
                };
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let piece = delta["text"].as_str().unwrap_or_default();
                        block.text.push_str(piece);
                        on_delta(Delta::Text(piece.to_string()));
                    }
                    "thinking_delta" => {
                        let piece = delta["thinking"].as_str().unwrap_or_default();
                        block.reasoning.push_str(piece);
                        on_delta(Delta::Reasoning(piece.to_string()));
                    }
                    "signature_delta" => {
                        block
                            .signature
                            .push_str(delta["signature"].as_str().unwrap_or_default());
                    }
                    "input_json_delta" => {
                        if let Some(call) = block.call.as_mut() {
                            call.arguments
                                .push_str(delta["partial_json"].as_str().unwrap_or_default());
                        }
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(reason) = payload["delta"]["stop_reason"].as_str() {
                    *stop_reason = Some(reason.to_string());
                }
                let usage = &payload["usage"];
                if let Some(output) = usage["output_tokens"].as_u64() {
                    *output_tokens = output;
                    *output_reported = true;
                }
            }
            "message_stop" => {
                *saw_message_stop = true;
            }
            // A typed error event is handled before the reducer (its message
            // is surfaced by `post_stream`), but never let one count as a
            // finished message.
            _ => {}
        }
    }

    /// Whether the wire showed the message actually ending: a
    /// `message_stop` event, or one whole-message payload carrying its stop
    /// reason. EOF without either is a cut-off reply, not a finished one.
    fn terminated(&self) -> bool {
        self.saw_message_stop || self.whole_message_terminated
    }

    fn finish(self) -> StreamOutcome {
        let AnthropicStream {
            blocks,
            input_tokens,
            output_tokens,
            input_reported,
            output_reported,
            reasoning_tokens,
            cache_read_tokens,
            cache_write_tokens,
            stop_reason,
            ..
        } = self;
        let truncated = stop_reason.as_deref() == Some("max_tokens");
        // Whether any tool call will survive decides what may be echoed:
        // a truncated reply's calls never dispatch, and a thinking block
        // with no signature cannot be echoed beside a tool call (the
        // provider rejects it), so it is dropped from the echo.
        let has_surviving_calls = !truncated
            && blocks.iter().any(|block| {
                block.kind == "tool_use"
                    && block
                        .call
                        .as_ref()
                        .is_some_and(|call| !call.name.trim().is_empty())
            });
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut finished = Vec::new();
        let mut content: Vec<Value> = Vec::new();
        for block in blocks {
            match block.kind.as_str() {
                "text" => {
                    if !block.text.is_empty() {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(&block.text);
                        content.push(json!({ "type": "text", "text": block.text }));
                    }
                }
                "thinking" => {
                    reasoning.push_str(&block.reasoning);
                    if !(has_surviving_calls && block.signature.trim().is_empty()) {
                        content.push(json!({
                            "type": "thinking",
                            "thinking": block.reasoning,
                            "signature": block.signature,
                        }));
                    }
                }
                "tool_use" => {
                    if truncated {
                        continue;
                    }
                    if let Some(call) = block.call
                        && !call.name.trim().is_empty()
                    {
                        let call = call.finish();
                        content.push(json!({
                            "type": "tool_use",
                            "id": call.id,
                            "name": call.name,
                            "input": call.input,
                        }));
                        finished.push(call);
                    }
                }
                _ => {}
            }
        }

        StreamOutcome {
            text: text.trim().to_string(),
            calls: finished,
            raw_content: Value::Array(content),
            reasoning,
            input_tokens,
            output_tokens,
            input_reported,
            output_reported,
            reasoning_tokens,
            cache_read_tokens,
            cache_write_tokens,
            truncated,
        }
    }
}

/// Feed a whole reply through the incremental reducer: the tests read the
/// same code path the wire uses, one chunk at a time.
#[cfg(test)]
fn reduce_anthropic(payloads: &[Value], on_delta: &mut dyn FnMut(Delta)) -> StreamOutcome {
    let mut state = AnthropicStream::default();
    for payload in payloads {
        state.apply(payload, on_delta);
    }
    state.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_summary_is_exact_for_zero() {
        assert_eq!(stream_summary(0, 0), "stream chunks=0 bytes=0");
    }

    #[test]
    fn stream_summary_is_exact_for_mixed_counts() {
        let summary = stream_summary(3, 4096);
        assert_eq!(summary, "stream chunks=3 bytes=4096");
        assert!(!summary.contains('\n'), "summary must be a single line");
    }

    #[test]
    fn bytes_per_chunk_is_exact_across_cases() {
        // (chunks, bytes, expected)
        let cases = [
            (0, 0, 0),                   // zero chunks: defined as zero, no divide by zero
            (0, 4096, 0),                // zero chunks ignores the byte count
            (1, 17, 17),                 // division by one
            (4, 4096, 1024),             // exact division
            (4, 4095, 1023),             // truncation: 4095 / 4 = 1023.75
            (3, 10, 3),                  // truncation: 10 / 3 = 3.33
            (2, 1, 0),                   // truncation all the way to zero
            (usize::MAX, usize::MAX, 1), // large values
            (1_000_000, 999_999, 0),     // large values, truncating to zero
        ];
        for (chunks, bytes, expected) in cases {
            assert_eq!(
                bytes_per_chunk(chunks, bytes),
                expected,
                "chunks={chunks} bytes={bytes}"
            );
        }
    }

    #[test]
    fn render_stream_stats_is_exact_for_zero_chunks() {
        let max = usize::MAX.to_string();
        // (chunks, bytes, expected line)
        let cases = [
            (0, 0, "stream chunks=0 bytes=0 avg=0".to_string()),
            (0, 4096, "stream chunks=0 bytes=4096 avg=0".to_string()),
            (0, usize::MAX, format!("stream chunks=0 bytes={max} avg=0")),
        ];
        for (chunks, bytes, expected) in cases {
            let line = render_stream_stats(chunks, bytes);
            assert_eq!(line, expected, "chunks={chunks} bytes={bytes}");
            assert!(!line.contains('\n'), "stats must stay on one line");
        }
    }

    #[test]
    fn render_stream_stats_is_exact_for_mixed_counts() {
        // (chunks, bytes, expected line) — averages that truncate.
        let cases = [
            (3, 10, "stream chunks=3 bytes=10 avg=3"),
            (2, 1, "stream chunks=2 bytes=1 avg=0"),
            (4, 4095, "stream chunks=4 bytes=4095 avg=1023"),
        ];
        for (chunks, bytes, expected) in cases {
            let line = render_stream_stats(chunks, bytes);
            assert_eq!(line, expected, "chunks={chunks} bytes={bytes}");
            assert!(!line.contains('\n'), "stats must stay on one line");
        }
    }

    #[test]
    fn render_stream_stats_is_exact_for_divisible_counts() {
        // (chunks, bytes, expected line) — averages that divide exactly.
        let cases = [
            (1, 17, "stream chunks=1 bytes=17 avg=17"),
            (4, 4096, "stream chunks=4 bytes=4096 avg=1024"),
            (10, 100, "stream chunks=10 bytes=100 avg=10"),
        ];
        for (chunks, bytes, expected) in cases {
            assert_eq!(render_stream_stats(chunks, bytes), expected);
        }
    }

    #[test]
    fn render_stream_stats_is_exact_at_integer_limits() {
        let max = usize::MAX.to_string();
        let before_max = (usize::MAX - 1).to_string();
        // (chunks, bytes, expected line) — largest representable inputs.
        let cases = [
            (
                usize::MAX,
                usize::MAX,
                format!("stream chunks={max} bytes={max} avg=1"),
            ),
            (usize::MAX, 1, format!("stream chunks={max} bytes=1 avg=0")),
            (
                usize::MAX - 1,
                usize::MAX,
                format!("stream chunks={before_max} bytes={max} avg=1"),
            ),
        ];
        for (chunks, bytes, expected) in cases {
            assert_eq!(render_stream_stats(chunks, bytes), expected);
        }
    }

    #[test]
    fn stream_total_bytes_is_exact_and_saturating() {
        // (rows of (chunks, bytes), expected total of the real byte counts)
        let cases: &[(&[(usize, usize)], usize)] = &[
            (&[], 0),                                          // empty: no rows, no bytes
            (&[(3, 10), (2, 20), (0, 5)], 35),                 // mixed: chunk counts are ignored
            (&[(0, 0), (4, 7), (1, 0)], 7),                    // zero-byte and zero-chunk rows
            (&[(0, usize::MAX)], usize::MAX),                  // single largest byte count
            (&[(0, usize::MAX), (0, 1)], usize::MAX),          // saturates instead of wrapping to 0
            (&[(9, usize::MAX), (8, usize::MAX)], usize::MAX), // repeated max still saturates
        ];
        for (rows, expected) in cases {
            assert_eq!(stream_total_bytes(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn stream_row_count_is_exact() {
        // (rows of (chunks, bytes), expected count) — only the row count
        // matters; every chunk and byte value is ignored.
        let cases: &[(&[(usize, usize)], usize)] = &[
            (&[], 0),                         // empty: no rows
            (&[(3, 10)], 1),                  // single row
            (&[(3, 10), (2, 20), (0, 5)], 3), // mixed: every row counts, values ignored
            (&[(0, 0), (0, 0)], 2),           // zero-valued rows still count
        ];
        for (rows, expected) in cases {
            assert_eq!(stream_row_count(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn average_chunks_is_exact_for_empty_mixed_and_overflow() {
        // (rows of (chunks, bytes), expected average chunk count) — only the
        // chunk half of each row contributes; the byte half is ignored. The
        // chunk sum saturates, then integer-divides by the number of rows.
        let cases: &[(&[(usize, usize)], usize)] = &[
            (&[], 0),                         // empty: no rows, defined as zero (no divide by zero)
            (&[(3, 10)], 3),                  // single row: 3 / 1 = 3
            (&[(3, 10), (2, 20), (0, 5)], 1), // mixed: (3+2+0)/3 = 5/3 = 1 (truncation)
            (&[(4, 7), (4, 9)], 4),           // exact division: (4+4)/2 = 4
            (&[(1, 0), (2, 0), (3, 0)], 2),   // byte counts ignored: (1+2+3)/3 = 2
            (&[(0, 0), (0, 0)], 0),           // zero-chunk rows still count: 0/2 = 0
            (&[(usize::MAX, 0)], usize::MAX), // single largest chunk count
            (&[(usize::MAX, 0), (usize::MAX, 0)], usize::MAX / 2), // saturating add: MAX/2
            (&[(usize::MAX, 0), (1, 0)], usize::MAX / 2), // saturation discards the overflow
        ];
        for (rows, expected) in cases {
            assert_eq!(average_chunks(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn max_chunks_is_exact_for_empty_mixed_duplicates_and_limits() {
        // (rows of (chunks, bytes), expected largest chunk count) — only the
        // chunk half of each row contributes; the byte half is ignored. An
        // empty slice has no chunks, so it is defined to be zero.
        let cases: &[(&[(usize, usize)], usize)] = &[
            (&[], 0),                                          // empty: defined as zero
            (&[(3, 10)], 3),                                   // single row
            (&[(3, 10), (2, 20), (0, 5)], 3), // mixed: largest chunk wins, not the last row
            (&[(1, 100), (4, 7), (2, 0)], 4), // bytes ignored; max is in the middle
            (&[(5, 0), (5, 9), (5, 1)], 5),   // duplicates: repeated max
            (&[(0, 0), (0, 0)], 0),           // all zero chunks
            (&[(usize::MAX, 0)], usize::MAX), // single largest chunk count
            (&[(usize::MAX, 1), (usize::MAX, 2)], usize::MAX), // repeated max, differing bytes
            (&[(usize::MAX, 0), (1, 0)], usize::MAX), // largest alongside a small row
        ];
        for (rows, expected) in cases {
            assert_eq!(max_chunks(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn max_bytes_is_exact_for_empty_mixed_duplicates_and_limits() {
        // (rows of (chunks, bytes), expected largest byte count) — only the
        // byte half of each row contributes; the chunk half is ignored. An
        // empty slice has no bytes, so it is defined to be zero.
        let cases: &[(&[(usize, usize)], usize)] = &[
            (&[], 0),                                          // empty: defined as zero
            (&[(3, 10)], 10),                                  // single row
            (&[(3, 10), (2, 20), (0, 5)], 20), // mixed: largest byte wins, not the last row
            (&[(100, 1), (4, 7), (2, 0)], 7),  // bytes vs chunks: biggest chunk has one byte
            (&[(0, 5), (9, 5), (1, 5)], 5),    // duplicates: repeated max, differing chunks
            (&[(0, 0), (0, 0)], 0),            // all zero bytes
            (&[(0, usize::MAX)], usize::MAX),  // single largest byte count
            (&[(1, usize::MAX), (2, usize::MAX)], usize::MAX), // repeated max, differing chunks
            (&[(0, usize::MAX), (1, 0)], usize::MAX), // largest alongside a small row
        ];
        for (rows, expected) in cases {
            assert_eq!(max_bytes(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn min_bytes_is_exact_for_empty_mixed_duplicates_and_limits() {
        // (rows of (chunks, bytes), expected smallest byte count) — only the
        // byte half of each row contributes; the chunk half is ignored. An
        // empty slice has no bytes, so it is defined to be zero.
        let cases: &[(&[(usize, usize)], usize)] = &[
            (&[], 0),                                          // empty: defined as zero
            (&[(3, 10)], 10),                                  // single row
            (&[(3, 10), (2, 5), (0, 20)], 5), // mixed: smallest byte wins, not the last row
            (&[(100, 1), (4, 7), (2, 0)], 0), // biggest chunk has one byte, smallest byte is zero
            (&[(0, 5), (9, 5), (1, 5)], 5),   // duplicates: repeated min, differing chunks
            (&[(0, 0), (0, 0)], 0),           // all zero bytes
            (&[(0, usize::MAX)], usize::MAX), // single largest byte count
            (&[(1, usize::MAX), (2, usize::MAX)], usize::MAX), // repeated max, differing chunks
            (&[(0, usize::MAX), (1, 0)], 0),  // largest alongside a small row
        ];
        for (rows, expected) in cases {
            assert_eq!(min_bytes(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn byte_spread_is_exact_for_empty_mixed_duplicates_and_limits() {
        // (rows of (chunks, bytes), expected largest-byte minus smallest-byte)
        // — only the byte half of each row contributes; the chunk half is
        // ignored. The subtraction saturates. An empty slice has no bytes, so
        // it is defined to be zero.
        let cases: &[(&[(usize, usize)], usize)] = &[
            (&[], 0),                                     // empty: defined as zero
            (&[(3, 10)], 0),                              // single row: 10 - 10 = 0
            (&[(3, 10), (2, 20), (0, 5)], 15),            // mixed: 20 - 5 = 15, chunks ignored
            (&[(100, 1), (4, 7), (2, 0)], 7),             // biggest chunk has one byte: 7 - 0
            (&[(0, 5), (9, 5), (1, 5)], 0), // duplicates: identical bytes, spread zero
            (&[(0, 0), (0, 0)], 0),         // all zero bytes
            (&[(0, usize::MAX), (1, 0)], usize::MAX), // largest minus smallest
            (&[(0, usize::MAX), (0, usize::MAX)], 0), // repeated max, spread zero
            (&[(0, usize::MAX), (0, usize::MAX - 5)], 5), // near-limit small spread
        ];
        for (rows, expected) in cases {
            assert_eq!(byte_spread(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn bytes_per_row_is_exact_for_empty_single_mixed_truncation_and_overflow() {
        // (rows of (chunks, bytes), expected integer bytes-per-row) — the byte
        // halves are summed with saturating addition, the chunk halves are
        // ignored, then the total is divided by the row count with the zero
        // guard from bytes_per_chunk.
        let max = usize::MAX;
        let cases: &[(&[(usize, usize)], usize)] = &[
            (&[], 0),                           // empty: defined as zero, no divide by zero
            (&[(3, 10)], 10),                   // single row: 10 / 1 = 10
            (&[(7, 0)], 0),                     // single zero-byte row: 0 / 1 = 0
            (&[(1000, 10)], 10),                // chunk halves ignored by the total
            (&[(1, 10), (2, 20)], 15),          // mixed exact division: 30 / 2 = 15
            (&[(3, 10), (2, 20), (0, 5)], 11),  // mixed truncation: 35 / 3 = 11
            (&[(1, 1), (1, 0)], 0),             // truncation all the way to zero: 1 / 2 = 0
            (&[(0, max), (0, 1)], max / 2),     // overflow saturates to MAX, then MAX / 2
            (&[(0, max), (0, max)], max / 2),   // repeated max still saturates: MAX / 2
            (&[(usize::MAX, usize::MAX)], max), // single largest row: MAX / 1 = MAX
        ];
        for (rows, expected) in cases {
            assert_eq!(bytes_per_row(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn byte_ratio_is_exact_for_empty_mixed_zero_and_overflow() {
        // (rows of (chunks, bytes), expected integer percent bytes/(bytes+chunks))
        // — byte halves come from `stream_total_bytes`, chunk halves are summed
        // with saturating addition, then the ratio is taken in u128 and clamped
        // to 100. An empty slice or one with both sums zero has no share, so it
        // is defined to be zero rather than dividing by zero.
        let cases: &[(&[(usize, usize)], u32)] = &[
            (&[], 0),                                  // empty: no sums, defined as zero
            (&[(0, 0), (0, 0)], 0),                    // zero: both sums zero, defined as zero
            (&[(5, 0), (3, 0)], 0),                    // zero bytes with chunks: 0 / 8 = 0
            (&[(0, 10)], 100),                         // bytes only: 10 / 10 = 100 (clamp)
            (&[(0, 10), (0, 5)], 100),                 // bytes only, multiple rows: 15 / 15 = 100
            (&[(usize::MAX, 0)], 0),                   // chunks only: 0 / MAX = 0
            (&[(3, 1)], 25),                           // mixed: 1 / 4 = 25
            (&[(1, 3)], 75),                           // mixed: 3 / 4 = 75
            (&[(3, 10), (2, 20), (0, 5)], 87),         // mixed: 35 / 40 = 87.5 -> 87 (truncation)
            (&[(1, 1000)], 99), // mixed truncating just under 100: 1000 / 1001 = 99
            (&[(usize::MAX, usize::MAX)], 50), // overflow: MAX / (MAX + MAX) = 50 in u128
            (&[(1, usize::MAX)], 99), // overflow, bytes dominant: MAX / (MAX + 1) = 99
            (&[(usize::MAX, 0), (0, usize::MAX)], 50), // overflow split across rows: 50
            (&[(usize::MAX, usize::MAX), (0, 1)], 50), // saturation of both totals: 50
        ];
        for (rows, expected) in cases {
            assert_eq!(byte_ratio(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn byte_ratio_label_is_exact_for_empty_mixed_zero_clamp_and_overflow() {
        // (rows of (chunks, bytes), expected label) — derived from `byte_ratio`:
        // "none" at 0, "partial" for 1..=99, "full" at 100 (clamped). No new
        // math: the boundaries are just the ratio's own values.
        let cases: &[(&[(usize, usize)], &str)] = &[
            (&[], "none"),                                    // empty: no sums, ratio 0
            (&[(0, 0), (0, 0)], "none"),                      // zero: both sums zero
            (&[(5, 0), (3, 0)], "none"),                      // chunks only: 0 / 8 = 0
            (&[(99, 1)], "partial"),                          // boundary: 1 / 100 = 1
            (&[(3, 10), (2, 20), (0, 5)], "partial"),         // mixed: 35 / 40 = 87
            (&[(1, 99)], "partial"),                          // boundary: 99 / 100 = 99
            (&[(1, 1000)], "partial"),                        // just under full: 1000 / 1001
            (&[(0, 10)], "full"),                             // bytes only: clamps to 100
            (&[(0, 10), (0, 5)], "full"),                     // bytes only, multiple rows
            (&[(usize::MAX, usize::MAX)], "partial"),         // overflow: 50 in u128
            (&[(1, usize::MAX)], "partial"),                  // overflow, bytes dominant: 99
            (&[(usize::MAX, 0), (0, usize::MAX)], "partial"), // overflow split across rows: 50
        ];
        for (rows, expected) in cases {
            assert_eq!(byte_ratio_label(rows), *expected, "rows={rows:?}");
        }
    }

    #[test]
    fn byte_ratio_state_is_exact_for_empty_mixed_zero_clamp_and_overflow() {
        // (rows of (chunks, bytes), expected state) — a pure composition of
        // `byte_ratio_label`, so the boundaries are the label's own: "none" at
        // ratio 0, "partial" for 1..=99, "full" at 100 (clamped). No new math.
        let cases: &[(&[(usize, usize)], &str)] = &[
            (&[], "none"),                                    // empty: no sums, ratio 0
            (&[(0, 0), (0, 0)], "none"),                      // zero: both sums zero
            (&[(5, 0), (3, 0)], "none"),                      // zero bytes with chunks: 0 / 8 = 0
            (&[(99, 1)], "partial"),                          // boundary: 1 / 100 = 1
            (&[(3, 10), (2, 20), (0, 5)], "partial"),         // mixed: 35 / 40 = 87
            (&[(1, 99)], "partial"),                          // boundary: 99 / 100 = 99
            (&[(1, 1000)], "partial"),                        // just under full: 1000 / 1001
            (&[(0, 10)], "full"),                             // bytes only: clamps to 100
            (&[(0, 10), (0, 5)], "full"),                     // bytes only, multiple rows
            (&[(usize::MAX, usize::MAX)], "partial"),         // overflow: 50 in u128
            (&[(1, usize::MAX)], "partial"),                  // overflow, bytes dominant: 99
            (&[(usize::MAX, 0), (0, usize::MAX)], "partial"), // overflow split across rows: 50
        ];
        for (rows, expected) in cases {
            assert_eq!(byte_ratio_state(rows), *expected, "rows={rows:?}");
            // composition guarantee: the state is exactly the label, nothing else
            assert_eq!(
                byte_ratio_state(rows),
                byte_ratio_label(rows),
                "rows={rows:?}"
            );
        }
    }

    #[test]
    fn render_byte_ratio_is_exact_for_empty_mixed_zero_clamp_and_overflow() {
        // (rows of (chunks, bytes), expected one-line rendering) — the integer
        // percent from `byte_ratio` followed by `%`. Empty and zero-share
        // slices render `0%`; bytes-only slices clamp to `100%`; mixed values
        // truncate; u128 arithmetic keeps two usize::MAX halves from wrapping.
        let cases: &[(&[(usize, usize)], &str)] = &[
            (&[], "byte-ratio=0%"),                          // empty: defined as zero
            (&[(0, 0), (0, 0)], "byte-ratio=0%"),            // zero: both sums zero
            (&[(5, 0), (3, 0)], "byte-ratio=0%"),            // chunks only: 0 / 8 = 0
            (&[(0, 10)], "byte-ratio=100%"),                 // bytes only: clamp to 100
            (&[(0, 10), (0, 5)], "byte-ratio=100%"),         // bytes only, multiple rows
            (&[(3, 1)], "byte-ratio=25%"),                   // mixed: 1 / 4 = 25
            (&[(1, 3)], "byte-ratio=75%"),                   // mixed: 3 / 4 = 75
            (&[(3, 10), (2, 20), (0, 5)], "byte-ratio=87%"), // 35 / 40 = 87.5 -> 87
            (&[(1, 1000)], "byte-ratio=99%"),                // just under 100: 1000 / 1001
            (&[(usize::MAX, usize::MAX)], "byte-ratio=50%"), // overflow: MAX / (MAX + MAX)
            (&[(1, usize::MAX)], "byte-ratio=99%"),          // overflow, bytes dominant
            (&[(usize::MAX, 0), (0, usize::MAX)], "byte-ratio=50%"), // overflow across rows
            (&[(usize::MAX, usize::MAX), (0, 1)], "byte-ratio=50%"), // saturation of both totals
        ];
        for (rows, expected) in cases {
            let line = render_byte_ratio(rows);
            assert_eq!(line, *expected, "rows={rows:?}");
            assert!(!line.contains('\n'), "ratio must stay on one line");
        }
    }

    #[test]
    fn render_byte_ratio_label_is_exact_for_empty_mixed_zero_clamp_and_overflow() {
        // (rows of (chunks, bytes), expected one-line label rendering) — the
        // coarse label from `byte_ratio_label` prefixed with `byte-ratio: `.
        // Empty and zero-share slices render `none`; bytes-only slices clamp
        // to `full`; every value in between is `partial`. No new math: the
        // boundaries are the ratio's own values.
        let cases: &[(&[(usize, usize)], &str)] = &[
            (&[], "byte-ratio: none"),               // empty: no sums, ratio 0
            (&[(0, 0), (0, 0)], "byte-ratio: none"), // zero: both sums zero
            (&[(5, 0), (3, 0)], "byte-ratio: none"), // chunks only: 0 / 8 = 0
            (&[(99, 1)], "byte-ratio: partial"),     // boundary: 1 / 100 = 1
            (&[(3, 10), (2, 20), (0, 5)], "byte-ratio: partial"), // mixed: 35 / 40 = 87
            (&[(1, 99)], "byte-ratio: partial"),     // boundary: 99 / 100 = 99
            (&[(1, 1000)], "byte-ratio: partial"),   // just under full: 1000 / 1001
            (&[(0, 10)], "byte-ratio: full"),        // bytes only: clamps to 100
            (&[(0, 10), (0, 5)], "byte-ratio: full"), // bytes only, multiple rows
            (&[(usize::MAX, usize::MAX)], "byte-ratio: partial"), // overflow: 50 in u128
            (&[(1, usize::MAX)], "byte-ratio: partial"), // overflow, bytes dominant: 99
            (&[(usize::MAX, 0), (0, usize::MAX)], "byte-ratio: partial"), // overflow across rows
        ];
        for (rows, expected) in cases {
            let line = render_byte_ratio_label(rows);
            assert_eq!(line, *expected, "rows={rows:?}");
            assert!(!line.contains('\n'), "label must stay on one line");
        }
    }

    #[test]
    fn a_status_error_names_the_host_and_never_echoes_a_secret() {
        let error = crate::provider::provider_status_error(
            401,
            r#"{"error":{"message":"bad key sk-secret-9 for /chat/completions"}}"#,
            Kind::OpenAi,
            Some("command-code"),
            Some("sk-secret-9"),
            "https://api.commandcode.ai/provider/v1/chat/completions",
        );
        let text = format!("{error:#}");
        assert!(text.contains("api.commandcode.ai"), "{text}");
        assert!(text.contains("401"), "{text}");
        assert!(!text.contains("sk-secret-9"), "secret leaked: {text}");
        assert!(!text.contains("/provider/v1/chat/completions"), "{text}");
    }

    #[test]
    fn an_endpoint_error_names_the_host_not_the_gateway_path() {
        let url = "https://ai-gateway.kilo.ai/api/v1/chat/completions";
        assert_eq!(endpoint_host(url), "ai-gateway.kilo.ai");
        let message = format!(
            "the model connection from {} ended before an answer - nothing was changed. Retry the turn, or check the provider in /connect.",
            endpoint_host(url)
        );
        assert!(message.contains("ai-gateway.kilo.ai"));
        assert!(
            !message.contains("/api/v1"),
            "raw endpoint paths leak: {message}"
        );
        assert!(message.contains("Retry the turn"), "{message}");
    }

    fn openai_fixture() -> Vec<Value> {
        vec![
            json!({"choices": [{"delta": {"content": "Hello ", "reasoning": "plan: "}}]}),
            json!({"choices": [{
                "delta": {
                    "content": "world",
                    "reasoning_content": "two",
                    "tool_calls": [{
                        "index": 0,
                        "id": "call_1",
                        "function": {"name": "kg_search", "arguments": "{\"q"}
                    }]
                },
                "finish_reason": "tool_calls"
            }]}),
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0,
                "function": {"arguments": "uery\": \"x\"}"}
            }]}}]}),
            json!({"choices": [], "usage": {"prompt_tokens": 11, "completion_tokens": 7}}),
        ]
    }

    #[test]
    fn openai_chunks_reassemble_text_reasoning_and_calls() {
        let mut deltas = Vec::new();
        let outcome = reduce_openai(&openai_fixture(), &mut |delta| deltas.push(delta));
        assert_eq!(outcome.text, "Hello world");
        assert_eq!(outcome.reasoning, "plan: two");
        assert_eq!(outcome.input_tokens, 11);
        assert_eq!(outcome.output_tokens, 7);
        assert_eq!(outcome.calls.len(), 1);
        assert_eq!(outcome.calls[0].name, "kg_search");
        assert_eq!(outcome.calls[0].input["query"], "x");
        assert_eq!(
            deltas,
            vec![
                Delta::Text("Hello ".to_string()),
                Delta::Reasoning("plan: ".to_string()),
                Delta::Text("world".to_string()),
                Delta::Reasoning("two".to_string()),
            ]
        );
    }

    #[test]
    fn usage_categories_are_present_only_when_the_provider_reports_them() {
        let mut delta = |_| {};
        let known = reduce_openai(
            &[json!({
                "usage": {
                    "prompt_tokens": 10,
                    "completion_tokens": 4,
                    "prompt_tokens_details": {"cached_tokens": 3},
                    "completion_tokens_details": {"reasoning_tokens": 2}
                },
                "choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]
            })],
            &mut delta,
        );
        assert!(known.input_reported);
        assert!(known.output_reported);
        assert_eq!(known.cache_read_tokens, Some(3));
        assert_eq!(known.reasoning_tokens, Some(2));

        let unknown = reduce_openai(
            &[json!({"choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]})],
            &mut delta,
        );
        assert!(!unknown.input_reported);
        assert!(!unknown.output_reported);
        assert_eq!(unknown.cache_read_tokens, None);
        assert_eq!(unknown.reasoning_tokens, None);
    }

    #[test]
    fn a_length_finish_is_reported_without_pasting_a_notice_into_the_answer() {
        let mut delta = |_| {};
        let openai = reduce_openai(
            &[json!({
                "choices": [{"delta": {"content": "half an answer"}, "finish_reason": "length"}]
            })],
            &mut delta,
        );
        assert_eq!(openai.text, "half an answer");
        assert!(openai.truncated);

        let anthropic = reduce_anthropic(
            &[json!({
                "type": "message_delta",
                "delta": {"stop_reason": "max_tokens"},
                "usage": {"output_tokens": 4}
            })],
            &mut delta,
        );
        assert!(anthropic.truncated);
    }

    #[test]
    fn an_empty_length_finish_leaves_the_answer_empty() {
        let mut delta = |_| {};
        let openai = reduce_openai(
            &[json!({
                "choices": [{"delta": {}, "finish_reason": "length"}]
            })],
            &mut delta,
        );
        assert!(
            openai.text.is_empty(),
            "provider metadata must never become answer text: {:?}",
            openai.text
        );
        assert!(openai.truncated);
    }

    #[test]
    fn sse_data_skips_comments_and_blank_lines() {
        assert_eq!(sse_data("data: {\"a\":1}"), Some("{\"a\":1}"));
        assert_eq!(sse_data("data:{\"a\":1}"), Some("{\"a\":1}"));
        assert_eq!(sse_data(": ping"), None);
        assert_eq!(sse_data(""), None);
        assert_eq!(sse_data("event: message"), None);
    }

    fn anthropic_fixture() -> Vec<Value> {
        serde_json::from_str(
            r#"[
            {"type":"message_start","message":{"usage":{"input_tokens":9}}},
            {"type":"content_block_start","index":0,"content_block":{"type":"thinking"}},
            {"type":"content_block_start","index":1,"content_block":{"type":"text"}},
            {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"let me "}},
            {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig1"}},
            {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Done."}},
            {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":4}},
            {"type":"message_stop"}
        ]"#,
        )
        .expect("fixture parses")
    }

    #[test]
    fn a_truncated_openai_call_is_dropped_and_unparseable_args_are_flagged() {
        let mut delta = |_| {};
        let truncated = reduce_openai(
            &[json!({
                "choices": [{
                    "delta": {
                        "content": "half",
                        "tool_calls": [{
                            "index": 0, "id": "c1",
                            "function": {"name": "run_command", "arguments": "{\"command\": \"git"}
                        }]
                    },
                    "finish_reason": "length"
                }]
            })],
            &mut delta,
        );
        assert!(truncated.truncated);
        assert_eq!(truncated.text, "half");
        assert!(
            truncated.calls.is_empty(),
            "a truncated call must never dispatch: {:?}",
            truncated.calls
        );

        let malformed = reduce_openai(
            &[json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0, "id": "c1",
                            "function": {"name": "run_command", "arguments": "{not json"}
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            })],
            &mut delta,
        );
        assert_eq!(malformed.calls.len(), 1);
        assert!(malformed.calls[0].malformed);
        assert_eq!(malformed.calls[0].input, json!({}));
    }

    #[test]
    fn anthropic_unsigned_thinking_beside_a_tool_call_is_dropped_from_the_echo() {
        let mut delta = |_| {};
        let outcome = reduce_anthropic(
            &[
                json!({"type": "message_start", "message": {"usage": {"input_tokens": 3}}}),
                json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking"}}),
                json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "plan"}}),
                json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "t1", "name": "read_file"}}),
                json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"path\": \"a.rs\"}"}}),
                json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 2}}),
                json!({"type": "message_stop"}),
            ],
            &mut delta,
        );
        assert_eq!(outcome.calls.len(), 1);
        assert_eq!(outcome.reasoning, "plan", "the reasoning still displays");
        let types: Vec<&str> = outcome
            .raw_content
            .as_array()
            .unwrap()
            .iter()
            .map(|block| block["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            types,
            vec!["tool_use"],
            "unsigned thinking is not echoed: {types:?}"
        );
    }

    #[test]
    fn mid_stream_error_payloads_surface_their_message() {
        assert_eq!(
            stream_error_message(&json!({"error": {"message": "boom from gateway"}})).as_deref(),
            Some("boom from gateway")
        );
        assert_eq!(
            stream_error_message(&json!({
                "type": "error",
                "error": {"type": "overloaded_error", "message": "overloaded"}
            }))
            .as_deref(),
            Some("overloaded")
        );
        assert_eq!(stream_error_message(&json!({"choices": []})), None);
    }

    /// One loopback answer with a raw (already-framed) body, for streams:
    /// the canned-JSON mock in tests/provider.rs cannot express EOF before
    /// a finish reason, which is exactly what termination validation reads.
    fn serve_once(raw_body: String) -> String {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                raw_body.len(),
                raw_body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });
        format!("http://127.0.0.1:{port}")
    }

    fn stream_client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .no_proxy()
            .build()
            .unwrap()
    }

    #[test]
    fn eof_before_an_openai_finish_reason_is_an_error_not_an_answer() {
        let url =
            serve_once("data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_string());
        let error = post_stream(
            &stream_client(),
            &url,
            vec![],
            &json!({"model": "m", "stream": true}),
            Kind::OpenAi,
            None,
            None,
            &mut |_| {},
        )
        .expect_err("EOF after text but before finish/[DONE] must fail");
        let text = format!("{error}");
        assert!(text.contains("ended before it finished"), "{text}");
    }

    #[test]
    fn a_finish_reason_terminates_an_openai_stream_even_without_done() {
        let url = serve_once(
            "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n"
                .to_string(),
        );
        let outcome = post_stream(
            &stream_client(),
            &url,
            vec![],
            &json!({"model": "m", "stream": true}),
            Kind::OpenAi,
            None,
            None,
            &mut |_| {},
        )
        .expect("a finish reason terminates the stream");
        assert_eq!(outcome.text, "hi");
    }

    #[test]
    fn a_mid_stream_error_payload_is_fatal_with_its_message() {
        let url = serve_once(
            concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
                "data: {\"error\":{\"message\":\"boom from gateway\"}}\n\n",
            )
            .to_string(),
        );
        let error = post_stream(
            &stream_client(),
            &url,
            vec![],
            &json!({"model": "m", "stream": true}),
            Kind::OpenAi,
            None,
            None,
            &mut |_| {},
        )
        .expect_err("a mid-stream error must surface");
        assert!(format!("{error}").contains("boom from gateway"), "{error}");
    }

    #[test]
    fn anthropic_eof_before_message_stop_is_an_error() {
        let url = serve_once(concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        )
        .to_string());
        let error = post_stream(
            &stream_client(),
            &url,
            vec![],
            &json!({"model": "m", "stream": true}),
            Kind::Anthropic,
            None,
            None,
            &mut |_| {},
        )
        .expect_err("no message_stop means no finished message");
        assert!(
            format!("{error}").contains("ended before it finished"),
            "{error}"
        );
    }

    #[test]
    fn anthropic_message_stop_terminates_the_stream() {
        let url = serve_once(concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        )
        .to_string());
        let outcome = post_stream(
            &stream_client(),
            &url,
            vec![],
            &json!({"model": "m", "stream": true}),
            Kind::Anthropic,
            None,
            None,
            &mut |_| {},
        )
        .expect("message_stop terminates the stream");
        assert_eq!(outcome.text, "hi");
    }

    #[test]
    fn a_precancelled_stream_is_refused_before_any_request() {
        let token = crate::provider::CancelToken::new();
        token.cancel();
        let error = post_stream(
            &stream_client(),
            "http://127.0.0.1:1/v1/chat/completions",
            vec![],
            &json!({"model": "m", "stream": true}),
            Kind::OpenAi,
            None,
            Some(&token),
            &mut |_| {},
        )
        .expect_err("a cancelled token refuses the request");
        assert!(format!("{error}").contains("cancelled"), "{error}");
    }

    #[test]
    fn anthropic_stream_keeps_thinking_and_its_signature() {
        let mut deltas = Vec::new();
        let outcome = reduce_anthropic(&anthropic_fixture(), &mut |delta| deltas.push(delta));
        assert_eq!(outcome.text, "Done.");
        assert_eq!(outcome.reasoning, "let me ");
        assert_eq!(outcome.input_tokens, 9);
        assert_eq!(outcome.output_tokens, 4);
        assert_eq!(outcome.raw_content[0]["type"], "thinking");
        assert_eq!(outcome.raw_content[0]["signature"], "sig1");
        assert_eq!(
            deltas,
            vec![
                Delta::Reasoning("let me ".to_string()),
                Delta::Text("Done.".to_string()),
            ]
        );
    }
}
