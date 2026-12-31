//! JSON-RPC 2.0 messages, in the shapes MCP names them.
//!
//! The builders are pure and free of I/O so the handshake can be asserted on the wire bytes a
//! server would see, not only on the client's own state.

use serde_json::{Value, json};

/// The revision this client asks for. A server that answers with a different one is still usable —
/// the reply is recorded rather than rejected — but asking is not optional.
pub const PROTOCOL_VERSION: &str = "2026-07-28";

/// The lifecycle-era revision used as the opening bid for hosts that do not
/// speak `server/discover`. The server names what it will actually speak in its
/// `initialize` reply, and that value is used from then on.
pub const NEGOTIATION_VERSION: &str = "2024-11-05";

/// The client's name in `clientInfo`. Servers render it in their logs, so it names the product.
pub const CLIENT_NAME: &str = "memnoth";

pub fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

/// The `_meta` every request carries in the stateless 2026-07-28 revision: the
/// named protocol version plus the client's capabilities, per request instead
/// of in a handshake.
///
/// Capabilities are advertised honestly: this client reads tools and nothing else
/// today, so it claims tools and no sampling/roots/elicitation. A server that
/// sees `sampling: {}` may call back into the client, and a client that cannot
/// answer that is worse than one that never offered.
fn meta(version: &str) -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": version,
        "io.modelcontextprotocol/clientCapabilities": { "tools": {} },
    })
}

/// The `server/discover` probe: the one RPC that teaches a client which named
/// revision the server speaks. There is no `initialize` handshake.
pub fn discover(id: u64) -> Value {
    request(
        id,
        "server/discover",
        json!({
            "_meta": meta(PROTOCOL_VERSION),
            "clientInfo": { "name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION") },
        }),
    )
}

/// The legacy lifecycle's opening handshake. A host that does not implement
/// `server/discover` still answers `initialize`, naming the revision it speaks.
pub fn initialize(id: u64) -> Value {
    request(
        id,
        "initialize",
        json!({
            "protocolVersion": NEGOTIATION_VERSION,
            "capabilities": { "tools": {} },
            "clientInfo": { "name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION") },
        }),
    )
}

/// The second half of the legacy handshake. JSON-RPC notifications carry no id
/// and are acknowledged by silence, so this must be sent through
/// [`crate::Transport::notify`], not `round_trip`.
pub fn initialized() -> Value {
    notification("notifications/initialized", json!({}))
}

/// Tell the server nobody is waiting for request `id` any more, so it can stop
/// working on it. Never sent for `initialize`, which the spec forbids
/// cancelling.
pub fn cancelled(id: u64) -> Value {
    notification(
        "notifications/cancelled",
        json!({ "requestId": id, "reason": "the client stopped waiting" }),
    )
}

/// A `ping`: does the server still answer? Any reply counts, including a
/// method-not-found error, because either one proves somebody is reading.
pub fn ping_version(id: u64, version: &str) -> Value {
    request(id, "ping", json!({ "_meta": meta(version) }))
}

/// `tools/list` declaring a specific protocol version. `version` is the value
/// the server returned from `initialize` on a legacy connection.
pub fn tools_list_version(id: u64, cursor: Option<&str>, version: &str) -> Value {
    match cursor {
        Some(cursor) => request(
            id,
            "tools/list",
            json!({ "cursor": cursor, "_meta": meta(version) }),
        ),
        None => request(id, "tools/list", json!({ "_meta": meta(version) })),
    }
}

pub fn tools_list(id: u64, cursor: Option<&str>) -> Value {
    tools_list_version(id, cursor, PROTOCOL_VERSION)
}

/// `tools/call` declaring a specific protocol version.
pub fn tools_call_version(id: u64, name: &str, arguments: Value, version: &str) -> Value {
    request(
        id,
        "tools/call",
        json!({ "name": name, "arguments": arguments, "_meta": meta(version) }),
    )
}

pub fn tools_call(id: u64, name: &str, arguments: Value) -> Value {
    tools_call_version(id, name, arguments, PROTOCOL_VERSION)
}

/// The `result` of a JSON-RPC reply, or the server's own error text.
///
/// A JSON-RPC error is an answer, not a transport failure: it carries a code and a message a user
/// can act on, so it is surfaced verbatim instead of being flattened into "request failed".
pub fn result_of(reply: &Value) -> anyhow::Result<Value> {
    if let Some(error) = reply.get("error") {
        let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("no message");
        anyhow::bail!("server error {code}: {message}");
    }
    match reply.get("result") {
        Some(result) => Ok(result.clone()),
        // A reply with neither is malformed; saying so beats pretending the tool returned null.
        None => anyhow::bail!("reply has neither `result` nor `error`: {reply}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_names_the_protocol_and_the_client() {
        let message = discover(1);
        assert_eq!(message["jsonrpc"], "2.0");
        assert_eq!(message["method"], "server/discover");
        assert_eq!(
            message["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"],
            PROTOCOL_VERSION
        );
        assert_eq!(message["params"]["clientInfo"]["name"], "memnoth");
        // Claiming a capability the client cannot honour invites a callback it cannot answer.
        let capabilities = message["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"]
            .as_object()
            .unwrap();
        assert_eq!(capabilities.len(), 1);
        assert!(capabilities.contains_key("tools"));
    }

    #[test]
    fn every_request_declares_the_named_version_in_meta() {
        for message in [tools_list(2, None), tools_call(3, "mem_search", json!({}))] {
            assert_eq!(
                message["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"],
                PROTOCOL_VERSION,
                "{message}"
            );
        }
    }

    #[test]
    fn pagination_only_sends_a_cursor_when_there_is_one() {
        assert!(tools_list(2, None).get("params").unwrap()["cursor"].is_null());
        assert_eq!(tools_list(3, Some("c1"))["params"]["cursor"], "c1");
    }

    #[test]
    fn legacy_handshake_messages_have_the_right_shape() {
        let init = initialize(1);
        assert_eq!(init["method"], "initialize");
        assert_eq!(init["params"]["protocolVersion"], NEGOTIATION_VERSION);
        assert!(init["params"]["capabilities"].is_object());
        assert_eq!(init["params"]["clientInfo"]["name"], CLIENT_NAME);
        let ready = initialized();
        assert_eq!(ready["method"], "notifications/initialized");
        assert!(ready.get("id").is_none(), "a notification has no id");
    }

    #[test]
    fn a_negotiated_version_is_declared_on_later_requests() {
        let list = tools_list_version(2, None, "2024-11-05");
        let call = tools_call_version(3, "mem_search", json!({}), "2024-11-05");
        for message in [list, call] {
            assert_eq!(
                message["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"],
                "2024-11-05"
            );
        }
    }

    #[test]
    fn a_server_error_is_the_servers_words_not_a_generic_failure() {
        let reply = json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32602, "message": "bad arguments" } });
        let error = result_of(&reply).unwrap_err().to_string();
        assert!(error.contains("-32602"), "{error}");
        assert!(error.contains("bad arguments"), "{error}");
    }
}
