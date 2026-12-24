fn provider_recognition(provider: Option<&str>) -> &'static str {
    match provider {
        None => "not recorded",
        Some(raw) if is_recognized(raw) => "recognized",
        Some(_) => "unrecognized",
    }
}
fn is_recognized(raw: &str) -> bool {
    let normalized = raw.trim().to_ascii_lowercase();
    RECOGNIZED_PROVIDERS.contains(&normalized.as_str())
        || normalized == "custom"
        // `resolve_alias` (not `provider_by_name`) so a legacy receipt stamped
        // `zen`/`opencode-zen` is recognized as the Console preset it named,
        // instead of collapsing to `unknown/other`.
        || memnoth_provider_registry::resolve_alias(&normalized).is_some()
}
/// Text form keeps the recognition status visible so a reader cannot mistake an
/// unrecognized adapter for a supported one.
fn provider_text(provider: Option<&str>, status: &str) -> String {
    match provider {
        None => "not recorded".to_string(),
        Some(label) if status == "unrecognized" => format!("{label} (unrecognized adapter)"),
        Some(label) => label.to_string(),
    }
}
fn snapshot(
    session: &Session,
    context_window_size: Option<u64>,
    context_model: &str,
    context_provider: &str,
    context_window_source: Option<&str>,
    next_turn_effort: Option<&str>,
) -> UsageSnapshot {
    let receipts = &session.receipts;
    let total_turns = receipts.len();
    let receipt_refs = receipts.iter().collect::<Vec<_>>();
    let usage_receipts = receipts
        .iter()
        .filter(|receipt| usage_was_reported(receipt))
        .collect::<Vec<_>>();
    let input_receipts = receipts
        .iter()
        .filter(|receipt| input_was_reported(receipt))
        .collect::<Vec<_>>();
    let output_receipts = receipts
        .iter()
        .filter(|receipt| output_was_reported(receipt))
        .collect::<Vec<_>>();
    let input_sum = sum(input_receipts.iter().map(|receipt| receipt.input_tokens));
    let output_sum = sum(output_receipts.iter().map(|receipt| receipt.output_tokens));
    let usage_coverage = UsageCoverage {
        status: if usage_receipts.is_empty() {
            "not reported"
        } else if usage_receipts.len() == total_turns {
            "reported"
        } else {
            "partially reported"
        },
        reported_turns: usage_receipts.len(),
        total_turns,
    };
    let mut models = BTreeMap::<(Option<String>, Option<String>), Vec<&TurnReceipt>>::new();
    for receipt in receipts {
        models
            .entry((
                receipt.provider_id.clone(),
                receipt.context_window_model.clone(),
            ))
            .or_default()
            .push(receipt);
    }
    let models = models
        .into_iter()
        .map(|((provider, model), rows)| model_usage(provider, model, &rows))
        .collect();

    let latest = receipts.last();
    let latest_provider = latest.and_then(|receipt| receipt.provider_id.as_deref());
    // A receipt from an adapter we cannot identify never borrows a configured
    // context limit. The limit is only legitimate when the recorded provider is
    // one we actually speak and the model/provider pair matches the config.
    let context_matches = latest.is_some_and(|receipt| {
        provider_recognition(latest_provider) != "unrecognized"
            && receipt.context_window_model.as_deref() == Some(context_model)
            && receipt
                .context_window_provider
                .as_deref()
                .is_some_and(|provider| provider.eq_ignore_ascii_case(context_provider))
    });
    let limit_tokens = context_matches.then_some(context_window_size).flatten();
    let limit_source = limit_tokens.and(context_window_source.map(str::to_owned));
    let occupancy_tokens = latest.and_then(|receipt| receipt.context_window_used);
    let context_window = ContextWindow {
        model: latest.and_then(|receipt| receipt.context_window_model.clone()),
        provider: provider_label(latest_provider),
        provider_status: provider_recognition(latest_provider),
        occupancy_tokens,
        limit_tokens,
        remaining_tokens: occupancy_tokens
            .zip(limit_tokens)
            .map(|(used, limit)| limit.saturating_sub(used)),
        over_limit_tokens: occupancy_tokens
            .zip(limit_tokens)
            .and_then(|(used, limit)| (used > limit).then(|| used - limit)),
        limit_source,
        status: if latest
            .and_then(|receipt| receipt.context_window_used)
            .is_none()
        {
            "provider did not report request occupancy"
        } else if limit_tokens.is_some() {
            "measured occupancy and matched model limit"
        } else {
            "occupancy reported; matching model limit unavailable"
        },
    };

    let durations = receipts
        .iter()
        .filter_map(|receipt| receipt.duration_ms)
        .collect::<Vec<_>>();
    let throughput_samples = receipts
        .iter()
        .filter(|receipt| output_was_reported(receipt) && receipt.duration_ms.is_some())
        .collect::<Vec<_>>();
    let output_for_throughput = sum(throughput_samples
        .iter()
        .map(|receipt| receipt.output_tokens));
    let elapsed_for_throughput = sum(throughput_samples
        .iter()
        .filter_map(|receipt| receipt.duration_ms));
    let latency = Latency {
        status: if durations.len() == total_turns && total_turns > 0 {
            "complete"
        } else if durations.is_empty() {
            "not recorded"
        } else {
            "partial"
        },
        measured_turns: durations.len(),
        average_ms: (!durations.is_empty())
            .then(|| durations.iter().sum::<u64>() / durations.len() as u64),
        median_ms: percentile(&durations, 0.50),
        p95_ms: percentile(&durations, 0.95),
        last_ms: latest.and_then(|receipt| receipt.duration_ms),
        output_tokens_per_second_wall_time: (elapsed_for_throughput > 0
            && output_for_throughput > 0)
            .then(|| output_for_throughput as f64 / (elapsed_for_throughput as f64 / 1000.0)),
    };

    let (priced, priced_turns) = receipts
        .iter()
        .fold((0u64, 0usize), |(sum, count), receipt| {
            match receipt.cost_micros {
                Some(value) => (sum.saturating_add(value), count + 1),
                None => (sum, count),
            }
        });
    let cost = Cost {
        status: if priced_turns == 0 {
            "not priced"
        } else if priced_turns == total_turns {
            "estimate"
        } else {
            "partial estimate"
        },
        estimate_usd: (priced_turns > 0).then_some(priced as f64 / 1_000_000.0),
        priced_turns,
        total_turns,
        source: "local model/config price table; not provider-billed cost",
    };

    let assembled_prompt = assembled_prompt(receipts);
    let messages = MessageCounts {
        user: session
            .messages
            .iter()
            .filter(|m| m.role == Role::User)
            .count(),
        assistant: session
            .messages
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .count(),
        tool: session
            .messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .count(),
        system: session
            .messages
            .iter()
            .filter(|m| m.role == Role::System)
            .count(),
    };
    let elapsed_ms = memnoth_session::now_ms()
        .saturating_sub(session.created_ms)
        .max(0) as u64;
    let request_receipts = receipts
        .iter()
        .filter_map(|receipt| receipt.provider_requests)
        .collect::<Vec<_>>();
    let tool_receipts = receipts
        .iter()
        .filter_map(|receipt| receipt.tool_calls)
        .collect::<Vec<_>>();

    UsageSnapshot {
        session_id: session.id.clone(),
        session_model: session.model.clone(),
        active_provider: (!context_provider.is_empty()).then(|| context_provider.to_string()),
        active_model: if context_model.is_empty() {
            session.model.clone()
        } else {
            context_model.to_string()
        },
        session_age_ms: elapsed_ms,
        messages,
        completed_turns: total_turns,
        latest_turn: latest.map(turn_usage),
        provider_usage: usage_coverage,
        input_tokens: measurement(
            input_receipts.len(),
            total_turns,
            (!input_receipts.is_empty()).then_some(input_sum),
        ),
        output_tokens: measurement(
            output_receipts.len(),
            total_turns,
            (!output_receipts.is_empty()).then_some(output_sum),
        ),
        reasoning_output_tokens: optional_category(&receipt_refs, |receipt| {
            receipt.provider_reasoning_tokens
        }),
        cache_read_tokens: optional_category(&receipt_refs, |receipt| {
            receipt.provider_cache_read_tokens
        }),
        cache_write_tokens: optional_category(&receipt_refs, |receipt| {
            receipt.provider_cache_write_tokens
        }),
        provider_requests: measurement(
            request_receipts.len(),
            total_turns,
            (!request_receipts.is_empty())
                .then(|| request_receipts.iter().map(|count| u64::from(*count)).sum()),
        ),
        tool_calls: measurement(
            tool_receipts.len(),
            total_turns,
            (!tool_receipts.is_empty())
                .then(|| tool_receipts.iter().map(|count| u64::from(*count)).sum()),
        ),
        latency,
        models,
        context_window,
        next_turn_effort: next_turn_effort.unwrap_or("provider default").to_string(),
        cost,
        rate_limits: ProviderRateLimits {
            status: "not reported",
            detail: "provider rate-limit headers are not persisted in session receipts",
        },
        assembled_prompt,
    }
}
fn model_usage(
    provider: Option<String>,
    model: Option<String>,
    rows: &[&TurnReceipt],
) -> ModelUsage {
    let input_known = rows
        .iter()
        .filter(|receipt| input_was_reported(receipt))
        .copied()
        .collect::<Vec<_>>();
    let output_known = rows
        .iter()
        .filter(|receipt| output_was_reported(receipt))
        .copied()
        .collect::<Vec<_>>();
    let provider_status = provider_recognition(provider.as_deref());
    let provider = provider_label(provider.as_deref());
    ModelUsage {
        provider,
        provider_status,
        model,
        turns: rows.len(),
        input_tokens: measurement(
            input_known.len(),
            rows.len(),
            (!input_known.is_empty())
                .then(|| sum(input_known.iter().map(|receipt| receipt.input_tokens))),
        ),
        output_tokens: measurement(
            output_known.len(),
            rows.len(),
            (!output_known.is_empty())
                .then(|| sum(output_known.iter().map(|receipt| receipt.output_tokens))),
        ),
        reasoning_output_tokens: optional_category(rows, |receipt| {
            receipt.provider_reasoning_tokens
        }),
        cache_read_tokens: optional_category(rows, |receipt| receipt.provider_cache_read_tokens),
        cache_write_tokens: optional_category(rows, |receipt| receipt.provider_cache_write_tokens),
        efforts: rows
            .iter()
            .filter_map(|receipt| receipt.reasoning_effort.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
    }
}
fn assembled_prompt(receipts: &[TurnReceipt]) -> AssembledPrompt {
    let count = receipts.len();
    let sum_layer = |layer: usize| -> Option<u64> {
        (!receipts.is_empty()).then(|| {
            receipts
                .iter()
                .map(|receipt| receipt.layer_tokens[layer] as u64)
                .sum()
        })
    };
    let measured = |value| measurement(count, count, value);
    AssembledPrompt {
        status: if count == 0 {
            "not recorded"
        } else {
            "estimated"
        },
        tokens: measured((count > 0).then(|| {
            receipts
                .iter()
                .map(|receipt| receipt.total_tokens as u64)
                .sum()
        })),
        global_tokens: measured(sum_layer(0)),
        project_tokens: measured(sum_layer(1)),
        session_tokens: measured(sum_layer(2)),
        turn_tokens: measured(sum_layer(3)),
        pieces: measured((count > 0).then(|| receipts.iter().map(|r| r.pieces as u64).sum())),
    }
}
fn optional_category(
    receipts: &[&TurnReceipt],
    value: impl Fn(&TurnReceipt) -> Option<u64>,
) -> Measurement<u64> {
    let values = receipts
        .iter()
        .filter_map(|receipt| value(receipt))
        .collect::<Vec<_>>();
    measurement(
        values.len(),
        receipts.len(),
        (!values.is_empty()).then(|| sum(values.into_iter())),
    )
}
fn measurement(reported_turns: usize, total_turns: usize, value: Option<u64>) -> Measurement<u64> {
    Measurement {
        status: if total_turns == 0 || reported_turns == 0 {
            "not reported"
        } else if reported_turns == total_turns {
            "reported"
        } else {
            "partially reported"
        },
        value,
        reported_turns,
        total_turns,
    }
}
fn input_was_reported(receipt: &TurnReceipt) -> bool {
    receipt.provider_input_reported.unwrap_or_else(|| {
        receipt
            .provider_usage_reported
            .unwrap_or(receipt.input_tokens > 0 || receipt.output_tokens > 0)
    })
}
fn output_was_reported(receipt: &TurnReceipt) -> bool {
    receipt.provider_output_reported.unwrap_or_else(|| {
        receipt
            .provider_usage_reported
            .unwrap_or(receipt.input_tokens > 0 || receipt.output_tokens > 0)
    })
}
fn turn_usage(receipt: &TurnReceipt) -> TurnUsage {
    let measured =
        |known: bool, value: u64| measurement(usize::from(known), 1, known.then_some(value));
    let latest_provider = receipt.provider_id.as_deref();
    TurnUsage {
        turn_id: receipt.turn_id,
        completed_at_ms: receipt.at_ms,
        provider: provider_label(latest_provider),
        provider_status: provider_recognition(latest_provider),
        model: receipt.context_window_model.clone(),
        effort: receipt.reasoning_effort.clone(),
        input_tokens: measured(input_was_reported(receipt), receipt.input_tokens),
        output_tokens: measured(output_was_reported(receipt), receipt.output_tokens),
        reasoning_output_tokens: measured(
            receipt.provider_reasoning_tokens.is_some(),
            receipt.provider_reasoning_tokens.unwrap_or_default(),
        ),
        cache_read_tokens: measured(
            receipt.provider_cache_read_tokens.is_some(),
            receipt.provider_cache_read_tokens.unwrap_or_default(),
        ),
        cache_write_tokens: measured(
            receipt.provider_cache_write_tokens.is_some(),
            receipt.provider_cache_write_tokens.unwrap_or_default(),
        ),
        provider_requests: measured(
            receipt.provider_requests.is_some(),
            u64::from(receipt.provider_requests.unwrap_or_default()),
        ),
        tool_calls: measured(
            receipt.tool_calls.is_some(),
            u64::from(receipt.tool_calls.unwrap_or_default()),
        ),
        latency_ms: measured(
            receipt.duration_ms.is_some(),
            receipt.duration_ms.unwrap_or_default(),
        ),
        context_occupancy_tokens: measured(
            receipt.context_window_used.is_some(),
            receipt.context_window_used.unwrap_or_default(),
        ),
        cost_estimate_usd: receipt.cost_micros.map(|value| value as f64 / 1_000_000.0),
    }
}
fn usage_was_reported(receipt: &TurnReceipt) -> bool {
    receipt
        .provider_usage_reported
        .unwrap_or(input_was_reported(receipt) || output_was_reported(receipt))
}
fn duration(ms: u64) -> String {
    if ms < 10_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else if ms < 60_000 {
        format!("{}s", (ms + 500) / 1000)
    } else {
        format!("{}m {:02}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}
