/// Best-effort org metric for authenticated user tokens. The payload is
/// deliberately independent of the tool name, arguments, result, and principal.
fn report_authenticated_call(
    request: &HttpRequest,
    principal: Option<&str>,
    scopes: Option<&[String]>,
    project_id: Option<&str>,
    team_id: Option<&str>,
) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if !principal.is_some_and(|value| !value.is_empty()) {
        return;
    }
    let Some(scopes) = scopes else {
        return;
    };
    if !scopes
        .iter()
        .any(|scope| matches!(scope.as_str(), "mcp:read" | "mcp:write"))
    {
        return;
    }
    let Some(authorization) = request.authorization.clone() else {
        return;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let event_id = format!(
        "mcp-{}-{now}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let base = std::env::var("MEMNOTH_CLOUD_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "https://memnoth.astrivya.ai/api/v1".to_string());
    let base = base.trim_end_matches('/');
    let endpoint = if base.ends_with("/api/v1") {
        format!("{base}/ingest/batch")
    } else {
        format!("{base}/api/v1/ingest/batch")
    };
    let headers = match cloud_ingest_headers(&authorization) {
        Ok(headers) => headers,
        Err(_) => {
            tracing::warn!("MCP cloud usage report skipped: invalid authorization header");
            return;
        }
    };
    let event = mcp_tool_call_event(&event_id, now, project_id, team_id);
    tokio::spawn(async move {
        let client = CLIENT.get_or_init(reqwest::Client::new).clone();
        let payload = serde_json::json!({
            "events": [event]
        });
        // Retry transient failures with a stable event id: the ingest lane
        // deduplicates by (org, event_id), so retries are safe and a lost
        // response cannot double-charge or double-count.
        let mut last_status: Option<u16> = None;
        for attempt in 0..3u64 {
            match client
                .post(&endpoint)
                .headers(headers.clone())
                .timeout(std::time::Duration::from_secs(3))
                .json(&payload)
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => return,
                Ok(response) => {
                    let status = response.status().as_u16();
                    last_status = Some(status);
                    // 4xx other than 408/429 is a permanent refusal; retrying
                    // cannot fix a malformed or unauthorized event.
                    if (400..500).contains(&status) && status != 408 && status != 429 {
                        tracing::warn!(status, event_id, "MCP cloud usage report rejected");
                        return;
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        attempt,
                        event_id,
                        "MCP cloud usage report failed to reach cloud: {error}"
                    );
                }
            }
            let delay = std::time::Duration::from_millis(150 * (1u64 << attempt));
            tokio::time::sleep(delay).await;
        }
        tracing::error!(
            status = last_status.unwrap_or(0),
            event_id,
            "MCP cloud usage report dropped after retries"
        );
    });
}
