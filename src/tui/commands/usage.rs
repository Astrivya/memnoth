//! `/usage` — measured session and provider usage, with explicit unknowns.

use memnoth_session::{Role, Session, TurnReceipt};
use serde::Serialize;
use std::collections::BTreeMap;
/// Wire kinds the client actually speaks. A preset name is also a valid receipt
/// identity now — otherwise two OpenAI-compatible gateways would collapse into
/// one telemetry row — so the catalogue is consulted as well. A receipt
/// carrying neither is served by something we cannot identify and is reported
/// as unknown rather than presented as a supported provider.
const RECOGNIZED_PROVIDERS: &[&str] = &["anthropic", "openai", "memnoth", "kilo"];
#[derive(Debug, Serialize)]
struct Measurement<T> {
    status: &'static str,
    value: Option<T>,
    reported_turns: usize,
    total_turns: usize,
}
#[derive(Debug, Serialize)]
struct ModelUsage {
    provider: Option<String>,
    provider_status: &'static str,
    model: Option<String>,
    turns: usize,
    input_tokens: Measurement<u64>,
    output_tokens: Measurement<u64>,
    reasoning_output_tokens: Measurement<u64>,
    cache_read_tokens: Measurement<u64>,
    cache_write_tokens: Measurement<u64>,
    efforts: Vec<String>,
}
#[derive(Debug, Serialize)]
struct UsageSnapshot {
    session_id: String,
    session_model: String,
    active_provider: Option<String>,
    active_model: String,
    session_age_ms: u64,
    messages: MessageCounts,
    completed_turns: usize,
    latest_turn: Option<TurnUsage>,
    provider_usage: UsageCoverage,
    input_tokens: Measurement<u64>,
    output_tokens: Measurement<u64>,
    reasoning_output_tokens: Measurement<u64>,
    cache_read_tokens: Measurement<u64>,
    cache_write_tokens: Measurement<u64>,
    provider_requests: Measurement<u64>,
    tool_calls: Measurement<u64>,
    latency: Latency,
    models: Vec<ModelUsage>,
    context_window: ContextWindow,
    next_turn_effort: String,
    cost: Cost,
    rate_limits: ProviderRateLimits,
    assembled_prompt: AssembledPrompt,
}
#[derive(Debug, Serialize)]
struct ProviderRateLimits {
    status: &'static str,
    detail: &'static str,
}
#[derive(Debug, Serialize)]
struct UsageCoverage {
    status: &'static str,
    reported_turns: usize,
    total_turns: usize,
}
#[derive(Debug, Serialize)]
struct TurnUsage {
    turn_id: Option<usize>,
    completed_at_ms: i64,
    provider: Option<String>,
    provider_status: &'static str,
    model: Option<String>,
    effort: Option<String>,
    input_tokens: Measurement<u64>,
    output_tokens: Measurement<u64>,
    reasoning_output_tokens: Measurement<u64>,
    cache_read_tokens: Measurement<u64>,
    cache_write_tokens: Measurement<u64>,
    provider_requests: Measurement<u64>,
    tool_calls: Measurement<u64>,
    latency_ms: Measurement<u64>,
    context_occupancy_tokens: Measurement<u64>,
    cost_estimate_usd: Option<f64>,
}
#[derive(Debug, Serialize)]
struct MessageCounts {
    user: usize,
    assistant: usize,
    tool: usize,
    system: usize,
}
#[derive(Debug, Serialize)]
struct Latency {
    status: &'static str,
    measured_turns: usize,
    average_ms: Option<u64>,
    median_ms: Option<u64>,
    p95_ms: Option<u64>,
    last_ms: Option<u64>,
    output_tokens_per_second_wall_time: Option<f64>,
}
#[derive(Debug, Serialize)]
struct ContextWindow {
    model: Option<String>,
    provider: Option<String>,
    provider_status: &'static str,
    occupancy_tokens: Option<u64>,
    limit_tokens: Option<u64>,
    remaining_tokens: Option<u64>,
    over_limit_tokens: Option<u64>,
    limit_source: Option<String>,
    status: &'static str,
}
#[derive(Debug, Serialize)]
struct Cost {
    status: &'static str,
    estimate_usd: Option<f64>,
    priced_turns: usize,
    total_turns: usize,
    source: &'static str,
}
#[derive(Debug, Serialize)]
struct AssembledPrompt {
    status: &'static str,
    tokens: Measurement<u64>,
    global_tokens: Measurement<u64>,
    project_tokens: Measurement<u64>,
    session_tokens: Measurement<u64>,
    turn_tokens: Measurement<u64>,
    pieces: Measurement<u64>,
}
#[cfg(test)]
mod tests;

include!("usage/core.rs");
include!("usage/view.rs");
