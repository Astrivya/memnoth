//! The client's contract, exercised against a scripted transport: no child process, no socket.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use serde_json::{Value, json};
use tempfile::tempdir;

use crate::client::{
    Client, MAX_TOOL_ITEMS, MAX_TOOL_LIST_BYTES, MAX_TOOL_LIST_ELAPSED, MAX_TOOL_PAGES,
    ToolListBudgets, follow_tool_pages,
};
use crate::config::{ServerConfig, load_config};
use crate::transport::{
    HttpTransport, Transport, parse_http_body, parse_http_body_with_notifications,
};

type Handler = Box<dyn FnMut(&Value) -> Result<Value> + Send>;

/// A transport that answers from a closure and records what it was asked.
struct Scripted {
    seen: Arc<Mutex<Vec<Value>>>,
    handler: Handler,
    /// Id-less frames handed to the client as pending notifications: pushed
    /// by the test between requests, or by the handler mid-request to stand
    /// in for a frame that rode beside the reply.
    pending: Arc<Mutex<VecDeque<Value>>>,
}

impl Scripted {
    fn new(handler: Handler) -> (Self, Arc<Mutex<Vec<Value>>>) {
        Self::with_pending(handler, Arc::new(Mutex::new(VecDeque::new())))
    }

    fn with_pending(
        handler: Handler,
        pending: Arc<Mutex<VecDeque<Value>>>,
    ) -> (Self, Arc<Mutex<Vec<Value>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                seen: Arc::clone(&seen),
                handler,
                pending,
            },
            seen,
        )
    }
}

impl Transport for Scripted {
    fn round_trip(&mut self, message: &Value, _timeout: Duration) -> Result<Value> {
        match self.seen.lock() {
            Ok(mut seen) => seen.push(message.clone()),
            Err(poisoned) => poisoned.into_inner().push(message.clone()),
        }
        (self.handler)(message)
    }

    fn notify(&mut self, message: &Value, _timeout: Duration) -> Result<()> {
        // No reply to correlate: record the notification, do not invoke the
        // request handler.
        match self.seen.lock() {
            Ok(mut seen) => seen.push(message.clone()),
            Err(poisoned) => poisoned.into_inner().push(message.clone()),
        }
        Ok(())
    }

    fn take_notifications(&mut self) -> Vec<Value> {
        match self.pending.lock() {
            Ok(mut pending) => pending.drain(..).collect(),
            Err(poisoned) => poisoned.into_inner().drain(..).collect(),
        }
    }

    fn describe(&self) -> String {
        "scripted".to_string()
    }
}

/// The discover reply every scripted server must answer.
fn handshake(message: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": message["id"],
        "result": {
            "protocolVersions": ["2026-07-28"],
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "scripted", "version": "1.2.3" }
        }
    })
}

fn page(message: &Value, tools: Value, cursor: Option<&str>) -> Value {
    let mut result = json!({ "tools": tools });
    if let Some(cursor) = cursor {
        result["nextCursor"] = json!(cursor);
    }
    json!({ "jsonrpc": "2.0", "id": message["id"], "result": result })
}

fn tool(name: &str) -> Value {
    json!({
        "name": name,
        "description": format!("does {name}"),
        "inputSchema": { "type": "object", "properties": {} }
    })
}

fn client(handler: Handler) -> (Client, Arc<Mutex<Vec<Value>>>) {
    let (transport, seen) = Scripted::new(handler);
    let client = Client::connect(Box::new(transport), Duration::from_millis(500)).unwrap();
    (client, seen)
}

#[test]
fn discovery_is_server_discover_only_and_it_records_the_server() {
    let (client, seen) = client(Box::new(|message| {
        if message["method"] == "server/discover" {
            Ok(handshake(message))
        } else {
            Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": { "tools": [] } }))
        }
    }));

    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.len(),
        1,
        "discovery is the only connect-time request: {seen:?}"
    );
    assert_eq!(seen[0]["method"], "server/discover");
    assert_eq!(
        seen[0]["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"],
        "2026-07-28"
    );
    assert_eq!(client.server().name, "scripted");
    assert_eq!(client.server().version, "1.2.3");
    assert_eq!(client.server().protocol, "2026-07-28");
}

#[test]
fn the_tool_list_follows_every_cursor() {
    let (mut client, seen) = client(Box::new(|message| match message["method"].as_str() {
        Some("server/discover") => Ok(handshake(message)),
        Some("tools/list") => {
            if message["params"]["cursor"].is_null() {
                Ok(page(message, json!([tool("first")]), Some("p2")))
            } else {
                Ok(page(message, json!([tool("second")]), None))
            }
        }
        _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
    }));

    let tools = client.tools().unwrap();
    let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(
        names,
        ["first", "second"],
        "the second page is not optional"
    );

    let lists = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|message| message["method"] == "tools/list")
        .count();
    assert_eq!(lists, 2);
}

#[test]
fn tool_hints_are_carried_from_annotations_and_absent_hints_are_none() {
    let (mut client, _seen) = client(Box::new(|message| match message["method"].as_str() {
        Some("server/discover") => Ok(handshake(message)),
        Some("tools/list") => Ok(page(
            message,
            json!([
                {
                    "name": "destructive_tool",
                    "description": "does a destructive thing",
                    "inputSchema": { "type": "object", "properties": {} },
                    "annotations": {
                        "readOnlyHint": false,
                        "destructiveHint": true,
                        "idempotentHint": false,
                        "openWorldHint": true
                    }
                },
                tool("plain")
            ]),
            None,
        )),
        _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
    }));

    let tools = client.tools().unwrap();
    assert_eq!(tools[0].read_only_hint, Some(false));
    assert_eq!(tools[0].destructive_hint, Some(true));
    assert_eq!(tools[0].idempotent_hint, Some(false));
    assert_eq!(tools[0].open_world_hint, Some(true));
    // A server that did not say leaves every hint unset rather than guessed.
    assert_eq!(tools[1].read_only_hint, None);
    assert_eq!(tools[1].destructive_hint, None);
    assert_eq!(tools[1].idempotent_hint, None);
    assert_eq!(tools[1].open_world_hint, None);
}

#[test]
fn the_list_is_cached_and_refresh_forces_a_reread() {
    let (mut client, seen) = client(Box::new(|message| {
        if message["method"] == "server/discover" {
            Ok(handshake(message))
        } else {
            Ok(page(message, json!([tool("only")]), None))
        }
    }));

    client.tools().unwrap();
    client.tools().unwrap();
    let lists = |seen: &Arc<Mutex<Vec<Value>>>| {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|message| message["method"] == "tools/list")
            .count()
    };
    assert_eq!(lists(&seen), 1, "a second read must not hit the server");

    client.refresh_tools().unwrap();
    assert_eq!(lists(&seen), 2, "refresh is the opt-out from the cache");
}

#[test]
fn a_tool_level_failure_is_an_outcome_not_an_error() {
    let (mut client, _seen) = client(Box::new(|message| match message["method"].as_str() {
        Some("server/discover") => Ok(handshake(message)),
        Some("tools/call") => Ok(json!({
            "jsonrpc": "2.0",
            "id": message["id"],
            "result": {
                "content": [{ "type": "text", "text": "no such file: src/x.rs" }],
                "isError": true
            }
        })),
        _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": { "tools": [] } })),
    }));

    let outcome = client.call("read", json!({ "path": "src/x.rs" })).unwrap();
    assert!(outcome.is_error);
    assert!(outcome.text().contains("no such file"));
}

#[test]
fn a_json_rpc_error_is_an_error_and_keeps_the_servers_wording() {
    let (mut client, _seen) = client(Box::new(|message| {
        if message["method"] == "server/discover" {
            return Ok(handshake(message));
        }
        Ok(json!({
            "jsonrpc": "2.0",
            "id": message["id"],
            "error": { "code": -32601, "message": "method not found" }
        }))
    }));

    let error = client.tools().unwrap_err().to_string();
    assert!(error.contains("-32601"), "{error}");
    assert!(error.contains("method not found"), "{error}");
}

#[test]
fn a_server_that_never_stops_paginating_is_refused_rather_than_looped() {
    // Distinct cursors and tool names on every page: a repeated cursor trips the
    // cursor-loop guard long before this, so this isolates the page budget alone.
    let mut page_no = 0usize;
    let (mut client, seen) = client(Box::new(move |message| {
        if message["method"] == "server/discover" {
            Ok(handshake(message))
        } else {
            page_no += 1;
            let name = format!("tool_{page_no}");
            let cursor = format!("cursor_{page_no}");
            Ok(page(message, json!([tool(&name)]), Some(&cursor)))
        }
    }));
    let error = client.tools().unwrap_err().to_string();
    assert!(error.contains(&MAX_TOOL_PAGES.to_string()), "{error}");
    let lists = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|message| message["method"] == "tools/list")
        .count();
    assert_eq!(lists, MAX_TOOL_PAGES, "exactly the page budget is spent");
}

#[test]
fn repeated_cursor_is_refused_on_second_occurrence_not_fiftieth() {
    let (mut client, seen) = client(Box::new(|message| {
        if message["method"] == "server/discover" {
            Ok(handshake(message))
        } else {
            Ok(page(message, json!([tool("again")]), Some("forever")))
        }
    }));
    let error = client.tools().unwrap_err().to_string();
    assert!(error.contains("twice"), "{error}");
    assert!(error.contains("forever"), "{error}");
    let lists = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|message| message["method"] == "tools/list")
        .count();
    assert_eq!(
        lists, 2,
        "the repeat is refused, not followed to the page budget"
    );
}

#[test]
fn cycling_cursors_are_refused_when_a_cursor_comes_around_again() {
    let (mut client, seen) = client(Box::new(|message| match message["method"].as_str() {
        Some("server/discover") => Ok(handshake(message)),
        Some("tools/list") => match message["params"]["cursor"].as_str() {
            None => Ok(page(message, json!([tool("one")]), Some("a"))),
            Some("a") => Ok(page(message, json!([tool("two")]), Some("b"))),
            Some("b") => Ok(page(message, json!([tool("three")]), Some("a"))),
            Some(other) => Ok(page(message, json!([tool(other)]), None)),
        },
        _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
    }));
    let error = client.tools().unwrap_err().to_string();
    assert!(error.contains("twice"), "{error}");
    assert!(error.contains("`a`"), "{error}");
    let lists = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|message| message["method"] == "tools/list")
        .count();
    assert_eq!(lists, 3, "a -> b -> a is a loop on the third page");
}

#[test]
fn an_empty_string_cursor_is_followed_not_treated_as_the_end() {
    let (mut client, seen) = client(Box::new(|message| match message["method"].as_str() {
        Some("server/discover") => Ok(handshake(message)),
        Some("tools/list") => {
            if message["params"]["cursor"].is_null() {
                Ok(page(message, json!([tool("first")]), Some("")))
            } else {
                Ok(page(message, json!([tool("second")]), None))
            }
        }
        _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
    }));
    let tools = client.tools().unwrap();
    let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names, ["first", "second"]);
    let lists = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|message| message["method"] == "tools/list")
        .count();
    assert_eq!(lists, 2);
}

#[test]
fn non_string_next_cursor_is_an_error_not_end_of_list() {
    for (bad_cursor, type_name) in [
        (json!(42), "number"),
        (json!(true), "boolean"),
        (json!({ "page": 2 }), "object"),
        (json!(["p2"]), "array"),
    ] {
        let bad = bad_cursor.clone();
        let (mut client, seen) = client(Box::new(move |message| {
            if message["method"] == "server/discover" {
                Ok(handshake(message))
            } else {
                Ok(json!({
                    "jsonrpc": "2.0",
                    "id": message["id"],
                    "result": { "tools": [tool("only")], "nextCursor": bad }
                }))
            }
        }));
        let error = client.tools().unwrap_err().to_string();
        assert!(error.contains("nextCursor"), "{error}");
        assert!(error.contains(type_name), "{error}");
        assert!(error.contains("scripted"), "{error}: the server is named");
        let lists = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|message| message["method"] == "tools/list")
            .count();
        assert_eq!(lists, 1, "the malformed cursor ends the walk with an error");
    }
}

#[test]
fn a_null_next_cursor_is_the_end_of_the_list() {
    let (mut client, _seen) = client(Box::new(|message| {
        if message["method"] == "server/discover" {
            Ok(handshake(message))
        } else {
            Ok(json!({
                "jsonrpc": "2.0",
                "id": message["id"],
                "result": { "tools": [tool("only")], "nextCursor": null }
            }))
        }
    }));
    let tools = client.tools().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "only");
}

#[test]
fn duplicate_tool_names_across_pages_keep_the_first_definition() {
    let (mut client, _seen) = client(Box::new(|message| match message["method"].as_str() {
        Some("server/discover") => Ok(handshake(message)),
        Some("tools/list") => {
            if message["params"]["cursor"].is_null() {
                Ok(page(
                    message,
                    json!([
                        {
                            "name": "dup",
                            "description": "first definition",
                            "inputSchema": { "type": "object", "properties": {} }
                        },
                        tool("kept")
                    ]),
                    Some("p2"),
                ))
            } else {
                Ok(page(
                    message,
                    json!([
                        {
                            "name": "dup",
                            "description": "second definition",
                            "inputSchema": { "type": "object", "properties": {} }
                        },
                        tool("extra")
                    ]),
                    None,
                ))
            }
        }
        _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
    }));
    let tools = client.tools().unwrap();
    let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(
        names,
        ["dup", "kept", "extra"],
        "the repeat is dropped, order kept"
    );
    assert_eq!(tools[0].description, "first definition");
}

/// One `tools/list` result page for the follower tests, which speak in results
/// rather than whole replies.
fn result_page(tools: Value, next_cursor: Option<&str>) -> Value {
    let mut result = json!({ "tools": tools });
    if let Some(cursor) = next_cursor {
        result["nextCursor"] = json!(cursor);
    }
    result
}

#[test]
fn the_default_budgets_bound_pages_items_bytes_and_elapsed() {
    let budgets = ToolListBudgets::default();
    assert_eq!(budgets.max_pages, MAX_TOOL_PAGES);
    assert_eq!(budgets.max_pages, 50);
    assert_eq!(budgets.max_items, MAX_TOOL_ITEMS);
    assert_eq!(budgets.max_items, 10_000);
    assert_eq!(budgets.max_bytes, MAX_TOOL_LIST_BYTES);
    assert_eq!(budgets.max_bytes, 16 * 1024 * 1024);
    assert_eq!(budgets.max_elapsed, MAX_TOOL_LIST_ELAPSED);
    assert_eq!(budgets.max_elapsed, Duration::from_secs(60));
}

#[test]
fn the_items_budget_is_a_named_error_not_a_truncation() {
    let budgets = ToolListBudgets {
        max_items: 3,
        ..ToolListBudgets::default()
    };
    let mut calls = 0usize;
    let error = follow_tool_pages(budgets, "scripted", |cursor| {
        calls += 1;
        Ok(match cursor {
            None => result_page(json!([tool("a"), tool("b")]), Some("p2")),
            Some(_) => result_page(json!([tool("c"), tool("d")]), None),
        })
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("items budget"), "{error}");
    assert!(error.contains('3'), "{error}");
    assert_eq!(calls, 2, "the budget counts across pages, not per page");
}

#[test]
fn the_bytes_budget_is_a_named_error_not_a_truncation() {
    // Exactly one page fits; the second page tips the total over.
    let first = result_page(json!([tool("aa")]), Some("p2"));
    let budgets = ToolListBudgets {
        max_bytes: serde_json::to_vec(&first).unwrap().len(),
        ..ToolListBudgets::default()
    };
    let mut calls = 0usize;
    let error = follow_tool_pages(budgets, "scripted", |cursor| {
        calls += 1;
        Ok(match cursor {
            None => result_page(json!([tool("aa")]), Some("p2")),
            Some(_) => result_page(json!([tool("bb")]), None),
        })
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("bytes budget"), "{error}");
    assert_eq!(calls, 2, "the budget counts bytes across pages");
}

#[test]
fn the_elapsed_budget_is_a_named_error_not_a_truncation() {
    let budgets = ToolListBudgets {
        max_elapsed: Duration::from_millis(5),
        ..ToolListBudgets::default()
    };
    let mut calls = 0usize;
    let error = follow_tool_pages(budgets, "scripted", |_cursor| {
        calls += 1;
        std::thread::sleep(Duration::from_millis(25));
        Ok(result_page(json!([tool("slow")]), Some("p2")))
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("elapsed budget"), "{error}");
    assert_eq!(
        calls, 1,
        "a page that arrives after the deadline is refused"
    );
}

#[test]
fn the_pages_budget_is_a_named_error_in_the_follower() {
    let budgets = ToolListBudgets {
        max_pages: 2,
        ..ToolListBudgets::default()
    };
    let mut calls = 0usize;
    let error = follow_tool_pages(budgets, "scripted", |_cursor| {
        calls += 1;
        let name = format!("tool_{calls}");
        let cursor = format!("cursor_{calls}");
        Ok(result_page(json!([tool(&name)]), Some(&cursor)))
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("after 2 pages"), "{error}");
    assert_eq!(calls, 2);
}

#[test]
fn a_reply_arrives_as_json_or_as_an_event_stream() {
    let json_reply = r#"{"jsonrpc":"2.0","id":7,"result":{"tools":[]}}"#;
    let from_json = parse_http_body(json_reply, "application/json", 7).unwrap();
    assert_eq!(from_json["id"], 7);

    let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":6,\"result\":{\"tools\":[]}}\n\n\
               event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"tools\":[1]}}\n\n";
    let from_sse = parse_http_body(sse, "text/event-stream", 7).unwrap();
    assert_eq!(
        from_sse["result"]["tools"][0], 1,
        "the frame for this id wins"
    );

    let missing = parse_http_body(sse, "text/event-stream", 9).unwrap_err();
    assert!(missing.to_string().contains("no reply"), "{missing}");
}

#[test]
fn a_config_entry_has_exactly_one_transport() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("servers.json");
    std::fs::write(
        &path,
        r#"{
            "servers": [
                { "name": "local", "command": "memnoth", "args": ["mcp", "serve"] },
                { "name": "remote", "url": "https://example.com/mcp" }
            ]
        }"#,
    )
    .unwrap();
    let servers = load_config(&path).unwrap();
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0].args, ["mcp", "serve"]);
    assert_eq!(servers[1].url.as_deref(), Some("https://example.com/mcp"));

    let both = ServerConfig {
        name: "both".into(),
        enabled: true,
        command: Some("x".into()),
        args: Vec::new(),
        env: Default::default(),
        url: Some("https://example.com/mcp".into()),
        headers: Default::default(),
        token_env: None,
    };
    let refused = match both.transport() {
        Ok(_) => panic!("a server with both a command and a url must be refused"),
        Err(error) => error.to_string(),
    };
    assert!(refused.contains("pick one"), "{refused}");
    let neither = ServerConfig {
        name: "neither".into(),
        enabled: true,
        command: None,
        args: Vec::new(),
        env: Default::default(),
        url: None,
        headers: Default::default(),
        token_env: None,
    };
    assert!(neither.transport().is_err());
}

#[test]
fn an_entry_without_enabled_is_on_and_a_toggle_survives_a_round_trip() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("servers.json");
    std::fs::write(&path, r#"{"servers":[{"name":"local","command":"a"}]}"#).unwrap();
    assert!(load_config(&path).unwrap()[0].enabled);

    crate::config::set_enabled(&path, "local", false).unwrap();
    let saved = load_config(&path).unwrap();
    assert!(!saved[0].enabled);
    assert_eq!(saved[0].command.as_deref(), Some("a"));

    crate::config::set_enabled(&path, "local", true).unwrap();
    assert!(load_config(&path).unwrap()[0].enabled);
    assert!(crate::config::set_enabled(&path, "missing", true).is_err());
}

#[test]
fn a_duplicate_server_name_is_refused() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("servers.json");
    std::fs::write(
        &path,
        r#"{"servers":[
            {"name":"dup","command":"a"},
            {"name":"dup","command":"b"}
        ]}"#,
    )
    .unwrap();
    let error = load_config(&path).unwrap_err().to_string();
    assert!(error.contains("twice"), "{error}");
}

/// A standard MCP server has no `server/discover`: the client must negotiate
/// with `initialize`, acknowledge with a notification, and verify with
/// `tools/list` before handing back a usable client.
#[test]
fn a_standard_server_negotiates_with_initialize_and_the_notification_is_sent() {
    let (mut client, seen) = client(Box::new(|message| match message["method"].as_str() {
        Some("server/discover") => Ok(json!({
            "jsonrpc": "2.0",
            "id": message["id"],
            "error": { "code": -32601, "message": "Method not found" }
        })),
        Some("initialize") => Ok(json!({
            "jsonrpc": "2.0",
            "id": message["id"],
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "standard", "version": "9.9.9" }
            }
        })),
        Some("tools/list") => Ok(page(message, json!([tool("standard_tool")]), None)),
        _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
    }));

    assert_eq!(client.server().protocol, "2024-11-05");
    assert_eq!(client.server().name, "standard");
    let tools = client.tools().unwrap();
    assert_eq!(tools[0].name, "standard_tool");

    let messages = seen.lock().unwrap();
    let methods: Vec<&str> = messages
        .iter()
        .map(|message| message["method"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        methods,
        [
            "server/discover",
            "initialize",
            "notifications/initialized",
            "tools/list"
        ],
        "the notification must be on the wire, in order: {methods:?}"
    );
    // The negotiated version is declared on every later request, not just the
    // handshake that produced it.
    for message in messages.iter().filter(|message| {
        matches!(
            message["method"].as_str(),
            Some("tools/list") | Some("tools/call")
        )
    }) {
        assert_eq!(
            message["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"],
            "2024-11-05"
        );
    }
}

#[test]
fn a_discover_reply_with_a_different_version_also_falls_back() {
    let (_client, seen) = client(Box::new(|message| match message["method"].as_str() {
        Some("server/discover") => Ok(json!({
            "jsonrpc": "2.0",
            "id": message["id"],
            "result": { "protocolVersions": ["2025-11-25"] }
        })),
        Some("initialize") => Ok(json!({
            "jsonrpc": "2.0",
            "id": message["id"],
            "result": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "serverInfo": { "name": "older", "version": "1" }
            }
        })),
        Some("tools/list") => Ok(page(message, json!([]), None)),
        _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
    }));
    assert_eq!(seen.lock().unwrap()[1]["method"], "initialize");
}

#[test]
fn http_headers_carry_the_bearer_and_csrf_proof_but_never_the_token_in_a_label() {
    let env_name = "MEMNOTH_TEST_MCP_TOKEN_9F3B1";
    unsafe { std::env::set_var(env_name, "a-test-bearer-value") };
    let transport = HttpTransport::new(
        "https://example.test/mcp",
        Default::default(),
        Some(env_name.into()),
    )
    .unwrap();
    let headers = transport.request_headers().unwrap();
    assert_eq!(
        headers.get("authorization").unwrap().to_str().unwrap(),
        "Bearer a-test-bearer-value"
    );
    assert_eq!(headers.get("x-memnoth-csrf").unwrap(), "1");
    assert_eq!(
        headers.get("mcp-protocol-version").unwrap(),
        crate::protocol::PROTOCOL_VERSION
    );
    assert!(!transport.describe().contains("a-test-bearer-value"));
    unsafe { std::env::remove_var(env_name) };

    let missing = HttpTransport::new(
        "https://example.test/mcp",
        Default::default(),
        Some(env_name.into()),
    )
    .unwrap();
    let error = missing.request_headers().unwrap_err().to_string();
    assert!(error.contains(env_name), "{error}");
    assert!(
        !error.contains("Bearer"),
        "{error}: the token must not be echoed"
    );
}

// ---------------------------------------------------------- notifications

fn client_with_pending(
    handler: Handler,
    pending: Arc<Mutex<VecDeque<Value>>>,
) -> (Client, Arc<Mutex<Vec<Value>>>) {
    let (transport, seen) = Scripted::with_pending(handler, pending);
    let client = Client::connect(Box::new(transport), Duration::from_millis(500)).unwrap();
    (client, seen)
}

/// A scripted server whose tool list renames its one tool on the second
/// fetch: the fetch count is how a test proves a re-read happened.
fn renaming_handler() -> Handler {
    let mut fetches = 0usize;
    Box::new(move |message| match message["method"].as_str() {
        Some("server/discover") => Ok(handshake(message)),
        Some("tools/list") => {
            fetches += 1;
            let name = if fetches == 1 { "old" } else { "new" };
            Ok(page(message, json!([tool(name)]), None))
        }
        _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
    })
}

fn tool_names(client: &mut Client) -> Vec<String> {
    client
        .tools()
        .unwrap()
        .iter()
        .map(|tool| tool.name.clone())
        .collect()
}

fn list_requests(seen: &Arc<Mutex<Vec<Value>>>) -> usize {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|message| message["method"] == "tools/list")
        .count()
}

fn push_pending(pending: &Arc<Mutex<VecDeque<Value>>>, frame: Value) {
    pending.lock().unwrap().push_back(frame);
}

#[test]
fn list_changed_seen_on_the_list_path_forces_a_refetch() {
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (mut client, seen) = client_with_pending(renaming_handler(), Arc::clone(&pending));

    assert_eq!(tool_names(&mut client), ["old"]);
    assert_eq!(list_requests(&seen), 1);
    assert!(!client.tools_stale());

    // The announcement arrives while the connection sits idle, exactly as
    // the stdio reader thread delivers one: no request is in flight.
    push_pending(
        &pending,
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/tools/list_changed",
            "params": {}
        }),
    );

    assert_eq!(
        tool_names(&mut client),
        ["new"],
        "the stale cache is re-read, not served"
    );
    assert_eq!(list_requests(&seen), 2);
    assert!(
        !client.tools_stale(),
        "the refetch answers the announcement"
    );

    assert_eq!(tool_names(&mut client), ["new"]);
    assert_eq!(
        list_requests(&seen),
        2,
        "and then the cache is served again"
    );
}

#[test]
fn take_notifications_classifies_frames_before_the_list_is_read() {
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (mut client, seen) = client_with_pending(renaming_handler(), Arc::clone(&pending));

    assert_eq!(tool_names(&mut client), ["old"]);

    push_pending(
        &pending,
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/list_changed",
            "params": {}
        }),
    );
    let drained = client.take_notifications();
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0]["method"], "notifications/list_changed");
    assert!(
        client.tools_stale(),
        "the announcement marked the cache stale"
    );
    assert_eq!(list_requests(&seen), 1, "nothing was fetched by draining");

    assert_eq!(tool_names(&mut client), ["new"]);
    assert_eq!(list_requests(&seen), 2);
    assert!(!client.tools_stale());
}

#[test]
fn list_changed_during_a_call_marks_tools_stale_for_the_next_read() {
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let announced = Arc::clone(&pending);
    let mut fetches = 0usize;
    let (mut client, seen) = client_with_pending(
        Box::new(move |message| match message["method"].as_str() {
            Some("server/discover") => Ok(handshake(message)),
            Some("tools/list") => {
                fetches += 1;
                let name = if fetches == 1 { "old" } else { "new" };
                Ok(page(message, json!([tool(name)]), None))
            }
            Some("tools/call") => {
                // The announcement rides beside the call's reply.
                announced.lock().unwrap().push_back(json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/tools/list_changed",
                    "params": {}
                }));
                Ok(json!({
                    "jsonrpc": "2.0",
                    "id": message["id"],
                    "result": {
                        "content": [{ "type": "text", "text": "done" }],
                        "isError": false
                    }
                }))
            }
            _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
        }),
        Arc::clone(&pending),
    );

    assert_eq!(tool_names(&mut client), ["old"]);
    let outcome = client.call("old", json!({})).unwrap();
    assert!(!outcome.is_error);
    assert!(
        outcome.text().contains("done"),
        "the call itself is unaffected"
    );
    assert!(
        client.tools_stale(),
        "the announcement beside the reply was classified"
    );

    assert_eq!(tool_names(&mut client), ["new"]);
    assert_eq!(list_requests(&seen), 2);
    assert!(!client.tools_stale());
}

#[test]
fn progress_notifications_do_not_break_a_call_and_are_counted() {
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let ticking = Arc::clone(&pending);
    let (mut client, _seen) = client_with_pending(
        Box::new(move |message| match message["method"].as_str() {
            Some("server/discover") => Ok(handshake(message)),
            Some("tools/call") => {
                ticking.lock().unwrap().push_back(json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/progress",
                    "params": { "progressToken": "tok-1", "progress": 0.5, "total": 1 }
                }));
                Ok(json!({
                    "jsonrpc": "2.0",
                    "id": message["id"],
                    "result": {
                        "content": [{ "type": "text", "text": "done" }],
                        "isError": false
                    }
                }))
            }
            _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
        }),
        Arc::clone(&pending),
    );

    let outcome = client.call("slow_tool", json!({})).unwrap();
    assert!(!outcome.is_error, "progress must not break the call");
    assert_eq!(outcome.text(), "done");
    assert_eq!(
        client.progress_notifications_seen(),
        1,
        "progress is counted explicitly, not dropped with the frame"
    );
    assert!(!client.tools_stale(), "progress is not a tools change");
    assert_eq!(
        client.discover_ttl_ms(),
        None,
        "the scripted handshake sent no ttlMs"
    );

    client.call("slow_tool", json!({})).unwrap();
    assert_eq!(client.progress_notifications_seen(), 2);
}

#[test]
fn discover_ttl_ms_is_stored_on_the_client() {
    let (client, _seen) = client(Box::new(|message| {
        if message["method"] == "server/discover" {
            Ok(json!({
                "jsonrpc": "2.0",
                "id": message["id"],
                "result": {
                    "protocolVersions": ["2026-07-28"],
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "scripted", "version": "1.2.3" },
                    "ttlMs": 300_000
                }
            }))
        } else {
            Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": { "tools": [] } }))
        }
    }));
    assert_eq!(client.discover_ttl_ms(), Some(300_000));
}

#[test]
fn http_sse_frames_beside_the_reply_are_notifications_not_noise() {
    let sse = concat!(
        "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",",
        "\"params\":{\"progressToken\":\"t\",\"progress\":0.5}}\n\n",
        "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/tools/list_changed\",",
        "\"params\":{}}\n\n",
        "data: {\"jsonrpc\":\"2.0\",\"id\":6,\"result\":{}}\n\n",
        "data: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"tools\":[1]}}\n\n",
    );

    let (reply, notifications) =
        parse_http_body_with_notifications(sse, "text/event-stream", 7).unwrap();
    assert_eq!(reply["id"], 7);
    assert_eq!(reply["result"]["tools"][0], 1, "the frame for this id wins");
    let methods: Vec<&str> = notifications
        .iter()
        .map(|frame| frame["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        methods,
        ["notifications/progress", "notifications/tools/list_changed"],
        "id-less frames are returned for classification, in arrival order; \
         the other-id reply frame is skipped as before"
    );

    assert_eq!(
        parse_http_body(sse, "text/event-stream", 7).unwrap()["id"],
        7,
        "the reply-only reader keeps its behaviour"
    );
    let missing = parse_http_body_with_notifications(sse, "text/event-stream", 9).unwrap_err();
    assert!(missing.to_string().contains("no reply"), "{missing}");
}
