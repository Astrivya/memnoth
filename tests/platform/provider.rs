//! The model transport, exercised against a socket that answers on purpose.
//!
//! A unit test can prove that a reply *parses*. It cannot prove that a turn
//! sends the request the provider expects, reads the tool call out of it, runs
//! the tool, and sends the result back in the shape that provider demands ΓÇö and
//! that round trip is the whole feature. So this file runs a real blocking HTTP
//! client against a tiny server on loopback, one canned response per request,
//! and asserts both the bytes that went out and the answer that came back.
//!
//! Nothing here reaches a provider: no key is real, no request leaves the host.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::{Value, json};

use memnoth::provider::{
    Answer, AuthStyle, CancelToken, Exchange, Kind, Settings, Tools, assemble_system_prompt,
    run_turn, run_turn_attached_with_cancel, run_turn_scoped,
};

/// A server that answers `responses` in order, on loopback, then stops.
struct Mock {
    base_url: String,
    seen: Arc<Mutex<Vec<String>>>,
    handle: Option<JoinHandle<()>>,
}

impl Mock {
    fn start(responses: Vec<Value>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);

        let handle = std::thread::spawn(move || {
            for body in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let request = read_request(&mut stream, &recorded);
                drop(request);
                let payload = body.to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{port}"),
            seen,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<String> {
        self.seen.lock().expect("requests lock").clone()
    }

    fn finish(mut self) -> JoinHandle<()> {
        self.handle.take().expect("handle")
    }
}

/// Read one HTTP request: the head, then `Content-Length` bytes of body.
///
/// The body is what the assertions are about, so it is returned with the head
/// rather than discarded.
fn read_request(stream: &mut std::net::TcpStream, recorded: &Arc<Mutex<Vec<String>>>) -> String {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return String::new();
        }
        let done = line == "\r\n" || line == "\n";
        head.push_str(&line);
        if done {
            break;
        }
    }
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                value.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
    let request = format!("{head}{}", String::from_utf8_lossy(&body));
    recorded
        .lock()
        .expect("requests lock")
        .push(request.clone());
    request
}

struct FakeTools {
    answer: String,
    calls: Vec<(String, Value)>,
}

impl Tools for FakeTools {
    fn call(&mut self, name: &str, input: &Value) -> anyhow::Result<String> {
        self.calls.push((name.to_string(), input.clone()));
        Ok(self.answer.clone())
    }
}

fn settings(kind: Kind, base_url: &str) -> Settings {
    Settings {
        kind,
        model: "test-model".into(),
        base_url: base_url.to_string(),
        max_tokens: 128,
        api_key: Some("test-key".into()),
        auth_style: AuthStyle::Bearer,
        keyless: false,
        headers: std::collections::BTreeMap::new(),
        models_endpoint: None,
        allow_local_network: false,
        pricing: None,
        provider_name: None,
        temperature: None,
        top_p: None,
        reasoning_effort: None,
        reasoning_efforts: Vec::new(),
        context_window_override: None,
        key_source: Some("test".into()),
    }
}

#[test]
fn an_openai_turn_calls_a_tool_and_answers_with_what_it_found() {
    let mock = Mock::start(vec![
        json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call-1",
                        "type": "function",
                        "function": {
                            "name": "kg_impact",
                            "arguments": "{\"symbol\":\"MemoryEngine\"}"
                        }
                    }]
                }
            }],
            "usage": { "prompt_tokens": 21, "completion_tokens": 6 }
        }),
        json!({
            "choices": [{
                "finish_reason": "stop",
                "message": { "role": "assistant", "content": "7 definitions, 660 references." }
            }],
            "usage": { "prompt_tokens": 40, "completion_tokens": 9 }
        }),
    ]);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    let mut tools = FakeTools {
        answer: "MemoryEngine: 7 definitions".into(),
        calls: Vec::new(),
    };
    let mut notes = Vec::new();

    let answer: Answer = run_turn(
        &settings,
        Path::new("/ws"),
        &[Exchange {
            role: memnoth_session::Role::User,
            text: "earlier question".into(),
        }],
        "what breaks if I change MemoryEngine?",
        &mut tools,
        &mut |note| notes.push(note.to_string()),
    )
    .expect("the turn must complete");

    assert_eq!(answer.text, "7 definitions, 660 references.");
    assert_eq!(answer.rounds, 1);
    assert_eq!((answer.input_tokens, answer.output_tokens), (61, 15));
    assert_eq!(
        tools.calls.len(),
        1,
        "the model's tool call must actually run"
    );
    assert_eq!(tools.calls[0].0, "kg_impact");
    assert_eq!(tools.calls[0].1["symbol"], "MemoryEngine");
    assert!(
        notes.iter().any(|note| note.contains("kg impact")),
        "the transcript must be told what was looked up: {notes:?}"
    );

    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0].starts_with("POST /chat/completions "),
        "{}",
        requests[0]
    );
    assert!(
        requests[0].contains("authorization: Bearer test-key")
            || requests[0].contains("Authorization: Bearer test-key")
    );
    assert!(requests[0].contains("\"model\":\"test-model\""));
    assert!(requests[0].contains("\"tools\""));
    assert!(requests[0].contains("earlier question"), "history is sent");
    assert!(requests[1].contains("\"role\":\"tool\""));
    assert!(requests[1].contains("MemoryEngine: 7 definitions"));
    assert!(requests[1].contains("call-1"));
    mock.finish().join().expect("mock server");
}

#[test]
fn an_anthropic_turn_uses_the_messages_api_and_echoes_tool_blocks() {
    let mock = Mock::start(vec![
        json!({
            "stop_reason": "tool_use",
            "usage": { "input_tokens": 30, "output_tokens": 8 },
            "content": [
                { "type": "text", "text": "Checking the vault." },
                {
                    "type": "tool_use",
                    "id": "toolu_1",
                    "name": "vault_recall",
                    "input": { "query": "httpOnly cookies" }
                }
            ]
        }),
        json!({
            "stop_reason": "end_turn",
            "usage": { "input_tokens": 55, "output_tokens": 12 },
            "content": [{ "type": "text", "text": "The decision was httpOnly cookies." }]
        }),
    ]);
    let settings = settings(Kind::Anthropic, &mock.base_url);
    let mut tools = FakeTools {
        answer: "auth ┬╖ decision ┬╖ use httpOnly cookies".into(),
        calls: Vec::new(),
    };

    let answer = run_turn(
        &settings,
        Path::new("/ws"),
        &[],
        "why httpOnly?",
        &mut tools,
        &mut |_| {},
    )
    .expect("the turn must complete");

    assert_eq!(answer.text, "The decision was httpOnly cookies.");
    assert_eq!(answer.input_tokens, 85);
    assert_eq!(tools.calls[0].0, "vault_recall");

    let requests = mock.requests();
    assert!(
        requests[0].starts_with("POST /v1/messages "),
        "{}",
        requests[0]
    );
    assert!(
        requests[0].contains("x-api-key: test-key"),
        "the key goes in x-api-key, not Authorization: {}",
        requests[0]
    );
    assert!(requests[0].contains("anthropic-version"));
    // The second request has to carry the assistant's own content block back
    // unchanged, or Anthropic rejects the tool result it belongs to.
    assert!(requests[1].contains("\"type\":\"tool_use\""));
    assert!(requests[1].contains("\"type\":\"tool_result\""));
    assert!(requests[1].contains("toolu_1"));
    mock.finish().join().expect("mock server");
}

#[test]
fn a_provider_error_message_reaches_the_user_instead_of_a_json_wall() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("local address").port();
    let server = std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        // Drain the whole request before answering. A server that closes while
        // the client is still writing the body produces a connection reset, and
        // then the test proves nothing about how an error body is read.
        let scratch = Arc::new(Mutex::new(Vec::new()));
        read_request(&mut stream, &scratch);
        let body = r#"{"error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
        let response = format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
    });

    let settings = settings(Kind::Anthropic, &format!("http://127.0.0.1:{port}"));
    let mut tools = FakeTools {
        answer: String::new(),
        calls: Vec::new(),
    };
    let error = run_turn(
        &settings,
        Path::new("/ws"),
        &[],
        "q",
        &mut tools,
        &mut |_| {},
    )
    .expect_err("a 401 must fail the turn");
    let message = format!("{error:#}");
    assert!(message.contains("401"), "{message}");
    assert!(message.contains("invalid x-api-key"), "{message}");
    server.join().expect("mock server");
}

#[test]
fn a_turn_that_runs_out_of_rounds_keeps_what_the_model_said() {
    // Every round both speaks and asks for a tool. The cap still holds, but the
    // text the model already wrote is the turn's answer: ending in an error
    // threw away work the person had paid for and read like a crash.
    let reply = json!({
        "choices": [{
            "finish_reason": "tool_calls",
            "message": {
                "content": "half an answer",
                "tool_calls": [{
                    "id": "same",
                    "function": { "name": "kg_status", "arguments": "{}" }
                }]
            }
        }]
    });
    let mock = Mock::start(vec![reply; memnoth::provider::MAX_ROUNDS]);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    let mut tools = FakeTools {
        answer: "indexed".into(),
        calls: Vec::new(),
    };

    let answer = run_turn(
        &settings,
        Path::new("/ws"),
        &[],
        "loop forever",
        &mut tools,
        &mut |_| {},
    )
    .expect("a model that spoke still produced an answer");
    assert!(answer.text.contains("half an answer"), "{}", answer.text);
    assert!(answer.text.contains("tool rounds"), "{}", answer.text);
    assert_eq!(
        tools.calls.len(),
        1,
        "identical read-only calls are memoised within a turn"
    );
    mock.finish().join().expect("mock server");
}

#[test]
fn a_turn_out_of_rounds_asks_once_more_without_tools_and_answers() {
    // The model spent every round calling a tool and never wrote a word. Rather
    // than throwing away the results it paid for, the turn asks one final time
    // with the tools removed; the answer is what the person gets.
    let tool_reply = json!({
        "choices": [{
            "finish_reason": "tool_calls",
            "message": {
                "content": null,
                "tool_calls": [{
                    "id": "same",
                    "function": { "name": "kg_status", "arguments": "{}" }
                }]
            }
        }]
    });
    let mut replies = vec![tool_reply; memnoth::provider::MAX_ROUNDS];
    replies.push(json!({
        "choices": [{
            "finish_reason": "stop",
            "message": {
                "role": "assistant",
                "content": "answered from the results already read"
            }
        }],
        "usage": { "prompt_tokens": 3, "completion_tokens": 4 }
    }));
    let mock = Mock::start(replies);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    let mut tools = FakeTools {
        answer: "indexed".into(),
        calls: Vec::new(),
    };

    let answer = run_turn(
        &settings,
        Path::new("/ws"),
        &[],
        "loop forever",
        &mut tools,
        &mut |_| {},
    )
    .expect("the final no-tools request answered");
    assert!(
        answer
            .text
            .contains("answered from the results already read"),
        "{}",
        answer.text
    );
    assert!(answer.text.contains("tool rounds"), "{}", answer.text);
    assert_eq!(
        tools.calls.len(),
        1,
        "identical read-only calls are memoised within a turn"
    );

    let requests = mock.requests();
    let last = requests.last().expect("the final request");
    assert!(
        !last.contains("\"tools\""),
        "the final request must offer no tools: {last}"
    );
    assert!(
        last.contains("no tool calls left"),
        "the model must be told why it has to answer: {last}"
    );
    mock.finish().join().expect("mock server");
}

#[test]
fn a_turn_that_never_stops_calling_tools_is_stopped_and_says_so() {
    // Every request gets the same tool call, so the loop can only end at the
    // round cap. The test asserts the cap exists rather than a timeout.
    let reply = json!({
        "choices": [{
            "finish_reason": "tool_calls",
            "message": {
                "content": null,
                "tool_calls": [{
                    "id": "same",
                    "function": { "name": "kg_status", "arguments": "{}" }
                }]
            }
        }]
    });
    let mock = Mock::start(vec![reply; memnoth::provider::MAX_ROUNDS]);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    let mut tools = FakeTools {
        answer: "indexed".into(),
        calls: Vec::new(),
    };

    let answer = run_turn(
        &settings,
        Path::new("/ws"),
        &[],
        "loop forever",
        &mut tools,
        &mut |_| {},
    )
    .expect("a bounded turn returns evidence instead of failing");
    assert!(
        answer.text.contains("Stopped after 24 tool rounds"),
        "{}",
        answer.text
    );
    assert!(
        answer.text.contains("kg_status"),
        "the evidence summary names real calls: {}",
        answer.text
    );
    assert_eq!(
        tools.calls.len(),
        1,
        "identical read-only calls are memoised within a turn"
    );
    assert!(
        answer.text.contains("final synthesis request failed"),
        "a failed final request is named, not swallowed: {}",
        answer.text
    );
    mock.finish().join().expect("mock server");
}

/// The JSON body of one recorded request (head + body were stored together).
fn request_body(raw: &str) -> Value {
    let start = raw.find('{').expect("request body");
    serde_json::from_str(&raw[start..]).expect("request body parses")
}

#[test]
fn a_keyless_provider_turn_runs_without_a_key() {
    let mock = Mock::start(vec![json!({
        "choices": [{
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": "answered locally" }
        }]
    })]);
    let mut settings = settings(Kind::OpenAi, &mock.base_url);
    settings.keyless = true;
    settings.api_key = None;
    settings.auth_style = AuthStyle::None;
    assert!(settings.ready());
    let mut tools = FakeTools {
        answer: String::new(),
        calls: Vec::new(),
    };
    let answer = run_turn(
        &settings,
        Path::new("/ws"),
        &[],
        "hello?",
        &mut tools,
        &mut |_| {},
    )
    .expect("a keyless turn must run");
    assert_eq!(answer.text, "answered locally");
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        !requests[0].to_ascii_lowercase().contains("authorization:"),
        "a keyless turn sends no credential header: {}",
        requests[0]
    );
    mock.finish().join().expect("mock server");
}

#[test]
fn a_precancelled_turn_is_refused_before_any_request() {
    let mock = Mock::start(vec![json!({
        "choices": [{
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": "never" }
        }]
    })]);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    let token = CancelToken::new();
    token.cancel();
    let mut tools = FakeTools {
        answer: String::new(),
        calls: Vec::new(),
    };
    let error = run_turn_attached_with_cancel(
        &settings,
        Path::new("/ws"),
        &[],
        "hello?",
        &[],
        None,
        &mut tools,
        &mut |_| {},
        "test-session",
        &mut |_| {},
        token,
    )
    .expect_err("a cancelled turn must stop");
    assert!(format!("{error:#}").contains("cancelled"), "{error:#}");
    assert!(tools.calls.is_empty());
    assert!(mock.requests().is_empty(), "no request was sent");
    // The mock thread is still parked in accept(); dropping the handle
    // without joining is fine here because the listener drops with it.
    drop(mock);
}

#[test]
fn duplicate_and_empty_call_ids_are_normalized_across_echo_results_and_events() {
    let mock = Mock::start(vec![
        json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [
                        {
                            "id": "dup",
                            "type": "function",
                            "function": { "name": "kg_status", "arguments": "{}" }
                        },
                        {
                            "id": "dup",
                            "type": "function",
                            "function": { "name": "kg_status", "arguments": "{}" }
                        },
                        {
                            "id": "",
                            "type": "function",
                            "function": { "name": "kg_status", "arguments": "{}" }
                        }
                    ]
                }
            }]
        }),
        json!({
            "choices": [{
                "finish_reason": "stop",
                "message": { "role": "assistant", "content": "done looking" }
            }]
        }),
    ]);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    let mut tools = FakeTools {
        answer: "indexed".into(),
        calls: Vec::new(),
    };
    let mut events = Vec::new();
    let answer = run_turn_attached_with_cancel(
        &settings,
        Path::new("/ws"),
        &[],
        "status?",
        &[],
        None,
        &mut tools,
        &mut |_| {},
        "test-session",
        &mut |event| events.push(event),
        CancelToken::new(),
    )
    .expect("the turn completes");
    assert_eq!(answer.text, "done looking");
    assert_eq!(
        tools.calls.len(),
        1,
        "duplicate identical calls in one round execute once"
    );

    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    let second = request_body(&requests[1]);
    let messages = second["messages"].as_array().expect("messages");
    let assistant = messages
        .iter()
        .find(|message| message["role"] == "assistant" && message["tool_calls"].is_array())
        .expect("assistant echo");
    let echo_ids: Vec<&str> = assistant["tool_calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|call| call["id"].as_str().expect("echo id"))
        .collect();
    let mut unique: Vec<&str> = echo_ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 3, "echo ids are unique: {echo_ids:?}");
    assert!(echo_ids.iter().all(|id| !id.is_empty()), "{echo_ids:?}");

    let result_ids: Vec<&str> = messages
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["tool_call_id"].as_str().expect("result id"))
        .collect();
    assert_eq!(result_ids.len(), 3);
    let mut sorted_results = result_ids.clone();
    sorted_results.sort();
    assert_eq!(
        sorted_results, unique,
        "results answer exactly the ids the echo carries"
    );

    // Lifecycle events carry the same normalized ids.
    let event_ids: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            memnoth_harness_api::ApiEvent::ToolStart { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(event_ids.len(), 3);
    assert!(event_ids.iter().all(|id| echo_ids.contains(&id.as_str())));
    mock.finish().join().expect("mock server");
}

#[test]
fn unparseable_tool_arguments_are_answered_never_dispatched() {
    let mock = Mock::start(vec![
        json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call-broken",
                        "type": "function",
                        "function": {
                            "name": "run_command",
                            "arguments": "{\"command\": \"git diff"
                        }
                    }]
                }
            }]
        }),
        json!({
            "choices": [{
                "finish_reason": "stop",
                "message": { "role": "assistant", "content": "the call was cut off" }
            }]
        }),
    ]);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    let mut tools = FakeTools {
        answer: "ran".into(),
        calls: Vec::new(),
    };
    let answer = run_turn(
        &settings,
        Path::new("/ws"),
        &[],
        "show the diff",
        &mut tools,
        &mut |_| {},
    )
    .expect("the model can recover from the error result");
    assert_eq!(answer.text, "the call was cut off");
    assert!(
        tools.calls.is_empty(),
        "a truncated call must never reach the tool: {:?}",
        tools.calls
    );
    let requests = mock.requests();
    assert!(
        requests[1].contains("was not run"),
        "the model is told why: {}",
        requests[1]
    );
    mock.finish().join().expect("mock server");
}

#[test]
fn a_truncated_reply_keeps_its_text_and_runs_no_tool() {
    let mock = Mock::start(vec![json!({
        "choices": [{
            "finish_reason": "length",
            "message": {
                "role": "assistant",
                "content": "half an answer",
                "tool_calls": [{
                    "id": "call-1",
                    "type": "function",
                    "function": {
                        "name": "run_command",
                        "arguments": "{\"command\":\"git"
                    }
                }]
            }
        }]
    })]);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    let mut tools = FakeTools {
        answer: "ran".into(),
        calls: Vec::new(),
    };
    let answer = run_turn(
        &settings,
        Path::new("/ws"),
        &[],
        "show the diff",
        &mut tools,
        &mut |_| {},
    )
    .expect("partial text returns as a truncated answer");
    assert_eq!(answer.text, "half an answer");
    assert!(answer.truncated);
    assert!(tools.calls.is_empty(), "no truncated call dispatched");
    assert_eq!(mock.requests().len(), 1);
    mock.finish().join().expect("mock server");
}

#[test]
fn a_turn_with_no_tools_offered_omits_tools_from_the_wire() {
    let mock = Mock::start(vec![json!({
        "choices": [{
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": "no tools needed" }
        }]
    })]);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    let mut tools = FakeTools {
        answer: String::new(),
        calls: Vec::new(),
    };
    let answer = run_turn_scoped(
        &settings,
        Path::new("/ws"),
        &[],
        "hello?",
        &mut tools,
        &mut |_| {},
        "test-session",
        &mut |_| {},
        &[],
    )
    .expect("the scoped turn completes");
    assert_eq!(answer.text, "no tools needed");
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let body = request_body(&requests[0]);
    assert!(
        body.get("tools").is_none(),
        "empty tools are omitted: {body}"
    );
    assert!(
        body.get("tool_choice").is_none(),
        "tool_choice follows tools off the wire: {body}"
    );
    mock.finish().join().expect("mock server");
}

/// Regression coverage for issue #34: the prompt names the shell that
/// `run_command` actually uses, so the model does not send Unix commands to
/// `cmd.exe` on Windows.
#[test]
fn the_system_prompt_names_the_platform_shell_for_run_command() {
    let assembly = assemble_system_prompt(Path::new("/ws"));
    let prompt = format!("{}{}", assembly.prefix, assembly.tail);
    let shell = if cfg!(windows) { "cmd.exe" } else { "sh -c" };
    assert!(
        prompt.contains(shell),
        "the prompt must name the real platform shell: {prompt}"
    );
    assert!(prompt.contains("retry once"), "{prompt}");
    assert!(
        assembly
            .receipt
            .pieces
            .iter()
            .any(|piece| piece.slot == "identity"),
        "the identity slot must survive its budget so the shell line ships"
    );
}

/// Regression coverage for issue #36: the prompt must separate an attempt from
/// a confirmed result, require a fresh check before claiming workspace state,
/// and mark truncated or evicted output as unverified.
#[test]
fn the_prompt_separates_attempts_from_confirmed_state() {
    let assembly = assemble_system_prompt(Path::new("/ws"));
    let prompt = format!("{}{}", assembly.prefix, assembly.tail);
    for phrase in [
        "A tool call is an attempt, not proof of success",
        "exit 0 for `run_command`",
        "non-zero exit means it failed",
        "re-check the current workspace",
        "Treat evicted, truncated, or unavailable",
        "which one you confirmed",
    ] {
        assert!(prompt.contains(phrase), "missing {phrase:?}: {prompt}");
    }
    assert!(
        assembly
            .receipt
            .pieces
            .iter()
            .any(|piece| piece.slot == "identity"),
        "the identity slot must survive its budget so the state rules ship"
    );
    let descriptions = memnoth::provider::tool_descriptions();
    let run_command = descriptions
        .iter()
        .find(|(name, _)| *name == "run_command")
        .map(|(_, description)| *description)
        .expect("run_command description");
    assert!(
        run_command.contains("Exit 0 confirms success")
            && run_command.contains("attempted and failed"),
        "{run_command}"
    );
}

/// Regression coverage for issue #35: a shell command with a non-zero exit is
/// a failed call for the repeated-failure guard even though `run_command`
/// returns `Ok`. Different commands still count, so the model cannot burn all
/// 24 rounds on directory and file inspection variants.
#[test]
fn repeated_failing_shell_commands_are_guarded_even_with_new_arguments() {
    fn tool_call(id: &str, command: &str) -> Value {
        json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": "run_command",
                            "arguments": json!({"command": command}).to_string()
                        }
                    }]
                }
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        })
    }
    let closing = json!({
        "choices": [{
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": "I could not inspect the folder." }
        }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
    });
    let mock = Mock::start(vec![
        tool_call("c1", "ls"),
        tool_call("c2", "dir"),
        tool_call("c3", "type README.md"),
        closing,
    ]);
    let settings = settings(Kind::OpenAi, &mock.base_url);
    struct FailingShell {
        calls: Vec<String>,
    }
    impl Tools for FailingShell {
        fn call(&mut self, name: &str, input: &Value) -> anyhow::Result<String> {
            let command = input["command"].as_str().unwrap_or(name).to_string();
            self.calls.push(command.clone());
            Ok(format!("$ {command}\nexit 1\n--stderr--\nnot recognized\n"))
        }
    }
    let mut tools = FailingShell { calls: Vec::new() };
    let answer = run_turn(
        &settings,
        Path::new("/ws"),
        &[],
        "inspect the workspace",
        &mut tools,
        &mut |_| {},
    )
    .expect("the guarded turn still answers");
    assert_eq!(tools.calls, vec!["ls", "dir", "type README.md"]);
    assert!(answer.text.contains("could not inspect"), "{}", answer.text);
    let bodies: Vec<Value> = mock
        .requests()
        .iter()
        .map(|raw| request_body(raw))
        .collect();
    assert!(
        bodies
            .iter()
            .any(|body| body.to_string().contains("failed twice in a row")),
        "the varied-failure note reached the model"
    );
    let offered: Vec<&str> = bodies[3]["tools"]
        .as_array()
        .expect("the fourth request offers tools")
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap_or(""))
        .collect();
    assert!(!offered.contains(&"run_command"), "{offered:?}");
    mock.finish().join().expect("mock server");
}

/// The prompt and tool description must tell the model to stop after a
/// limited retry, so it reports what it could not verify.
#[test]
fn the_prompt_and_run_command_description_limit_retries() {
    let assembly = assemble_system_prompt(Path::new("/ws"));
    let prompt = format!("{}{}", assembly.prefix, assembly.tail);
    assert!(
        prompt.contains("at most one compatible alternative"),
        "{prompt}"
    );
    assert!(
        assembly
            .receipt
            .pieces
            .iter()
            .any(|piece| piece.slot == "identity"),
        "the identity slot must survive its budget so the retry rule ships"
    );
    let descriptions = memnoth::provider::tool_descriptions();
    let run_command = descriptions
        .iter()
        .find(|(name, _)| *name == "run_command")
        .map(|(_, description)| *description)
        .expect("run_command description");
    assert!(
        run_command.contains("exits non-zero") && run_command.contains("at most one compatible"),
        "{run_command}"
    );
}
