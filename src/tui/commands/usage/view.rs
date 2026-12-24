/// The identity shown in text and JSON. Unrecognized adapters are collapsed to
/// `unknown/other`: an arbitrary gateway identifier is not evidence that we
/// support its request, response, context or effort shape.
fn provider_label(provider: Option<&str>) -> Option<String> {
    match provider {
        None => None,
        Some(raw) if is_recognized(raw) => Some(raw.to_string()),
        Some(_) => Some("unknown/other".to_string()),
    }
}
/// Render the same snapshot as readable text or machine-readable JSON.
pub(crate) fn render(
    session: &Session,
    context_window_size: Option<u64>,
    context_model: &str,
    context_provider: &str,
    context_window_source: Option<&str>,
    next_turn_effort: Option<&str>,
    as_json: bool,
) -> String {
    let snapshot = snapshot(
        session,
        context_window_size,
        context_model,
        context_provider,
        context_window_source,
        next_turn_effort,
    );
    if as_json {
        return serde_json::to_string_pretty(&snapshot)
            .unwrap_or_else(|error| format!("{{\"error\":\"cannot encode usage: {error}\"}}"));
    }
    render_text(&snapshot)
}
fn percentile(values: &[u64], fraction: f64) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let index = ((sorted.len() - 1) as f64 * fraction).ceil() as usize;
    sorted.get(index).copied()
}
fn sum(values: impl Iterator<Item = u64>) -> u64 {
    values.fold(0, u64::saturating_add)
}
fn render_text(snapshot: &UsageSnapshot) -> String {
    let mut out = format!(
        "usage · {}\nsession  {} · age {}\nactive  {} · {}\ncompleted turns  {} · messages {} user / {} assistant / {} tool\n",
        snapshot.session_id,
        snapshot.session_model,
        duration(snapshot.session_age_ms),
        snapshot
            .active_provider
            .as_deref()
            .unwrap_or("provider not selected"),
        snapshot.active_model,
        snapshot.completed_turns,
        snapshot.messages.user,
        snapshot.messages.assistant,
        snapshot.messages.tool,
    );
    out.push_str("\nprovider usage\n");
    render_measurement(&mut out, "input", &snapshot.input_tokens, "tokens");
    render_measurement(&mut out, "output", &snapshot.output_tokens, "tokens");
    render_measurement(
        &mut out,
        "reasoning output",
        &snapshot.reasoning_output_tokens,
        "tokens",
    );
    render_measurement(
        &mut out,
        "cache read",
        &snapshot.cache_read_tokens,
        "tokens",
    );
    render_measurement(
        &mut out,
        "cache write",
        &snapshot.cache_write_tokens,
        "tokens",
    );

    out.push_str("\nlatest completed turn\n");
    if let Some(turn) = &snapshot.latest_turn {
        out.push_str(&format!(
            "turn {} · {} · {} · effort {}\n",
            turn.turn_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "index not recorded".to_string()),
            provider_text(turn.provider.as_deref(), turn.provider_status),
            turn.model.as_deref().unwrap_or("model not recorded"),
            turn.effort.as_deref().unwrap_or("not recorded"),
        ));
        render_measurement(&mut out, "turn input", &turn.input_tokens, "tokens");
        render_measurement(&mut out, "turn output", &turn.output_tokens, "tokens");
        render_measurement(&mut out, "turn requests", &turn.provider_requests, "");
        render_measurement(&mut out, "turn tools", &turn.tool_calls, "");
        render_measurement(&mut out, "turn latency", &turn.latency_ms, "ms");
        render_measurement(
            &mut out,
            "turn reasoning",
            &turn.reasoning_output_tokens,
            "tokens",
        );
        render_measurement(
            &mut out,
            "turn cache read",
            &turn.cache_read_tokens,
            "tokens",
        );
        render_measurement(
            &mut out,
            "turn cache write",
            &turn.cache_write_tokens,
            "tokens",
        );
        render_measurement(
            &mut out,
            "turn context",
            &turn.context_occupancy_tokens,
            "tokens",
        );
        if let Some(estimate) = turn.cost_estimate_usd {
            out.push_str(&format!("turn cost  ~${estimate:.6} estimate\n"));
        } else {
            out.push_str("turn cost  not priced\n");
        }
    } else {
        out.push_str("no completed turn receipt\n");
    }

    out.push_str("\nmodel and provider\n");
    for model in &snapshot.models {
        out.push_str(&format!(
            "{} · {} · {} turn(s) · effort {}\n",
            provider_text(model.provider.as_deref(), model.provider_status),
            model.model.as_deref().unwrap_or("model not recorded"),
            model.turns,
            if model.efforts.is_empty() {
                "not recorded".to_string()
            } else {
                model.efforts.join(", ")
            }
        ));
    }
    if snapshot.models.is_empty() {
        out.push_str("not recorded\n");
    }
    out.push_str(&format!(
        "next turn effort  {}\n",
        snapshot.next_turn_effort
    ));

    out.push_str("\nactivity and latency\n");
    render_measurement(
        &mut out,
        "provider requests",
        &snapshot.provider_requests,
        "",
    );
    render_measurement(&mut out, "tool calls", &snapshot.tool_calls, "");
    if let Some(avg) = snapshot.latency.average_ms {
        out.push_str(&format!(
            "turn latency  avg {} · median {} · p95 {} · last {} · {} measured turn(s)\n",
            duration(avg),
            duration(snapshot.latency.median_ms.unwrap_or(avg)),
            duration(snapshot.latency.p95_ms.unwrap_or(avg)),
            duration(snapshot.latency.last_ms.unwrap_or(avg)),
            snapshot.latency.measured_turns,
        ));
    } else {
        out.push_str("turn latency  not recorded\n");
    }
    if let Some(rate) = snapshot.latency.output_tokens_per_second_wall_time {
        out.push_str(&format!(
            "output throughput  {rate:.1} tokens/s (turn wall time)\n"
        ));
    } else {
        out.push_str("output throughput  unavailable\n");
    }

    out.push_str("\ncontext window\n");
    out.push_str(&format!(
        "{} · {}\n",
        provider_text(
            snapshot.context_window.provider.as_deref(),
            snapshot.context_window.provider_status
        ),
        snapshot
            .context_window
            .model
            .as_deref()
            .unwrap_or("model not recorded")
    ));
    match (
        snapshot.context_window.occupancy_tokens,
        snapshot.context_window.limit_tokens,
    ) {
        (Some(used), Some(limit)) if limit > 0 => out.push_str(&format!(
            "last request  {} / {} tokens · {:.1}% · {} remaining{} · {}\n",
            grouped(used),
            grouped(limit),
            used as f64 * 100.0 / limit as f64,
            grouped(snapshot.context_window.remaining_tokens.unwrap_or_default()),
            snapshot
                .context_window
                .over_limit_tokens
                .map_or_else(String::new, |over| format!(" · {} over", grouped(over))),
            snapshot
                .context_window
                .limit_source
                .as_deref()
                .unwrap_or("source unavailable")
        )),
        (Some(used), _) => out.push_str(&format!(
            "last request  {} tokens · model limit unavailable\n",
            grouped(used)
        )),
        _ => out.push_str("last request  occupancy not reported\n"),
    }

    out.push_str("\nMemnoth prompt assembly (token estimates)\n");
    render_measurement(
        &mut out,
        "total",
        &snapshot.assembled_prompt.tokens,
        "tokens",
    );
    render_measurement(
        &mut out,
        "global",
        &snapshot.assembled_prompt.global_tokens,
        "tokens",
    );
    render_measurement(
        &mut out,
        "project",
        &snapshot.assembled_prompt.project_tokens,
        "tokens",
    );
    render_measurement(
        &mut out,
        "session",
        &snapshot.assembled_prompt.session_tokens,
        "tokens",
    );
    render_measurement(
        &mut out,
        "turn",
        &snapshot.assembled_prompt.turn_tokens,
        "tokens",
    );
    render_measurement(
        &mut out,
        "context pieces",
        &snapshot.assembled_prompt.pieces,
        "",
    );

    out.push_str("\ncost\n");
    if let Some(value) = snapshot.cost.estimate_usd {
        out.push_str(&format!(
            "~${value:.6} {} · {}/{} priced turns · {}\n",
            snapshot.cost.status,
            snapshot.cost.priced_turns,
            snapshot.cost.total_turns,
            snapshot.cost.source
        ));
    } else {
        out.push_str(&format!("not available · {}\n", snapshot.cost.source));
    }
    out.push_str(&format!(
        "rate limits  {} · {}\n",
        snapshot.rate_limits.status, snapshot.rate_limits.detail
    ));
    out
}
fn render_measurement(out: &mut String, label: &str, value: &Measurement<u64>, unit: &str) {
    match value.value {
        Some(number) => {
            let suffix = if unit.is_empty() {
                String::new()
            } else {
                format!(" {unit}")
            };
            out.push_str(&format!(
                "{label:<19} {}{suffix} · {}/{} turns · {}\n",
                grouped(number),
                value.reported_turns,
                value.total_turns,
                value.status
            ));
        }
        None => out.push_str(&format!("{label:<19} not reported\n")),
    }
}
