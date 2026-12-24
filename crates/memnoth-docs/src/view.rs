/// Answer one JSON-RPC message. Returns `None` for notifications, which are
/// acknowledged by silence. Tool failures come back as an `isError` tool
/// result, not a JSON-RPC error: the call itself succeeded, the tool is
/// reporting that it could not do what was asked.
pub fn handle_message(server: &DocsServer, message: &Value) -> Option<Value> {
    let method = message.get("method").and_then(Value::as_str)?;
    if method.starts_with("notifications/") {
        return None;
    }
    let id = message.get("id")?.clone();
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    let reply = |result: Value| json!({ "jsonrpc": "2.0", "id": id.clone(), "result": result });
    let failure = |code: i64, text: String| json!({ "jsonrpc": "2.0", "id": id.clone(), "error": { "code": code, "message": text } });
    match method {
        "initialize" => Some(reply(json!({
            "protocolVersion": negotiated_version(&params),
            "capabilities": { "tools": {} },
            "serverInfo": server_info(),
            "instructions": "Read-only access to a markdown documentation tree. Use docs_list to see what exists, docs_search to find passages, and docs_read to read a file.",
        }))),
        // The stateless discovery probe some hosts send instead of the legacy
        // handshake; answering it costs one arm and keeps both client eras working.
        "server/discover" => Some(reply(json!({
            "protocolVersions": SUPPORTED_PROTOCOL_VERSIONS,
            "capabilities": { "tools": {} },
            "serverInfo": server_info(),
        }))),
        "ping" => Some(reply(json!({}))),
        "tools/list" => Some(reply(tool_definitions())),
        "tools/call" => Some(reply(call_tool(server, &params))),
        other => Some(failure(-32601, format!("method not found: {other}"))),
    }
}
fn text_result(value: &Value) -> Value {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false,
    })
}
/// One `tools/call` round trip, returning the tool's text content parsed
/// as JSON: a tool-level error, a missing text block, and unparsable text
/// are all check failures, not panics.
fn selftest_tool_text(
    server: &DocsServer,
    id: u64,
    name: &str,
    arguments: Value,
) -> std::result::Result<Value, String> {
    let reply = expect_reply(
        handle_message(
            server,
            &selftest_rpc(
                id,
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            ),
        ),
        id,
    )?;
    let result = reply
        .get("result")
        .cloned()
        .ok_or_else(|| format!("tools/call {name} reply has no result"))?;
    let text = result
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or("");
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(format!("tools/call {name} reported an error: {text}"));
    }
    if text.is_empty() {
        return Err(format!("tools/call {name} reply has no text content"));
    }
    serde_json::from_str(text)
        .map_err(|error| format!("tools/call {name} text is not JSON: {error}"))
}
