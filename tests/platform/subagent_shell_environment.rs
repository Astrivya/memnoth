//! Regression coverage for issue #32: child agents must run shell commands in
//! the parent's workspace with the parent's tool grants, and more than one
//! delegated child must keep working in the same turn.
//!
//! The provider is a loopback mock: no request leaves the host.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::{Value, json};

use memnoth::context::{AppContext, Config};
use memnoth::mode::{Autonomy, Mode};
use memnoth::provider::{
    ApprovalRequest, Approver, AuthStyle, Kind, Settings, Toolbox, Tools, run_turn,
};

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
                read_request(&mut stream, &recorded);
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

fn read_request(stream: &mut std::net::TcpStream, recorded: &Arc<Mutex<Vec<String>>>) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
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
    recorded
        .lock()
        .expect("requests lock")
        .push(format!("{head}{}", String::from_utf8_lossy(&body)));
}

fn tool_call(command: &str, id: &str) -> Value {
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
                        "arguments": json!({ "command": command }).to_string()
                    }
                }]
            }
        }],
        "usage": { "prompt_tokens": 20, "completion_tokens": 5 }
    })
}

fn text_reply(text: &str) -> Value {
    json!({
        "choices": [{
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": text }
        }],
        "usage": { "prompt_tokens": 25, "completion_tokens": 4 }
    })
}

struct Approve;

impl Approver for Approve {
    fn approve(&mut self, _request: &ApprovalRequest) -> bool {
        true
    }
}

fn test_context(root: &std::path::Path) -> AppContext {
    AppContext {
        root: root.to_path_buf(),
        previous_root: None,
        added_roots: Vec::new(),
        trust_folder: true,
        home: root.join(".memnoth"),
        vault_path: root.join(".memnoth").join("vault.db"),
        namespace: "default".to_string(),
        graph_path: root.join(".memnoth").join("graph.db"),
        sessions_dir: root.join(".memnoth").join("sessions"),
        config_path: root.join(".memnoth").join("config.toml"),
        exe_path: PathBuf::from("memnoth"),
        config: Config::default(),
        json: false,
        quiet: true,
        progress_tx: None,
    }
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl EnvGuard {
    fn set(pairs: &[(&'static str, String)]) -> Self {
        let saved = pairs
            .iter()
            .map(|(key, _)| (*key, std::env::var_os(key)))
            .collect();
        // SAFETY: this test binary runs the subagent env tests under one
        // process and restores every variable before it exits.
        for (key, value) in pairs {
            unsafe {
                std::env::set_var(key, value);
            }
        }
        Self { saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: restoring the exact values saved in `set`.
        for (key, value) in &self.saved {
            unsafe {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

#[test]
fn two_delegated_children_run_shell_commands_in_the_workspace() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let workspace = std::env::temp_dir().join(format!(
        "memnoth-subagent-env-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(workspace.join(".memnoth")).unwrap();
    std::fs::write(workspace.join("sample.txt"), "first\nsecond\n").unwrap();

    let one = "pwd && ls && head -n 1 sample.txt && echo child-one > one.txt";
    let two = "pwd && ls && head -n 1 sample.txt && echo child-two > two.txt";
    let mock = Mock::start(vec![
        tool_call(one, "child-one-call"),
        text_reply("child one finished"),
        tool_call(two, "child-two-call"),
        text_reply("child two finished"),
    ]);
    let _env = EnvGuard::set(&[
        ("MEMNOTH_PROVIDER", "openai".to_string()),
        ("MEMNOTH_PROVIDER_BASE_URL", mock.base_url.clone()),
        ("MEMNOTH_MODEL", "test-model".to_string()),
        ("MEMNOTH_API_KEY", "test-key".to_string()),
    ]);
    let ctx = test_context(&workspace);
    let mut tools = Toolbox::new(&ctx)
        .with_approver(Box::new(Approve))
        .with_mode(Mode::Build, Autonomy::Auto);

    let first = tools
        .call(
            "delegate",
            &json!({ "name": "general-purpose", "task": "run the first check" }),
        )
        .expect("the first child must return");
    let second = tools
        .call(
            "delegate",
            &json!({ "name": "general-purpose", "task": "run the second check" }),
        )
        .expect("the second child must return");

    assert!(first.contains("child one finished"), "{first}");
    assert!(second.contains("child two finished"), "{second}");
    assert_eq!(
        std::fs::read_to_string(workspace.join("one.txt"))
            .unwrap()
            .trim(),
        "child-one"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("two.txt"))
            .unwrap()
            .trim(),
        "child-two"
    );
    let requests = mock.requests();
    assert_eq!(requests.len(), 4, "both children must reach the provider");
    for request in &requests {
        assert!(
            request.contains("run_command"),
            "the child's wire tools must include run_command: {request}"
        );
    }
    let _ = std::fs::remove_dir_all(&workspace);
    mock.finish().join().expect("mock server");
}

fn settings(base_url: &str) -> Settings {
    Settings {
        kind: Kind::OpenAi,
        model: "parent-model".into(),
        base_url: base_url.to_string(),
        max_tokens: 128,
        api_key: Some("parent-key".into()),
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

fn parent_delegate_call(id: &str, task: &str) -> Value {
    json!({
        "id": id,
        "type": "function",
        "function": {
            "name": "delegate",
            "arguments": json!({ "name": "general-purpose", "task": task }).to_string()
        }
    })
}

#[test]
fn a_parent_turn_runs_both_delegated_children() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let workspace = std::env::temp_dir().join(format!(
        "memnoth-parent-delegate-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(workspace.join(".memnoth")).unwrap();
    std::fs::write(workspace.join("sample.txt"), "first\nsecond\n").unwrap();

    let one = "pwd && ls && head -n 1 sample.txt && echo child-one > one.txt";
    let two = "pwd && ls && head -n 1 sample.txt && echo child-two > two.txt";
    let mock = Mock::start(vec![
        json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [
                        parent_delegate_call("delegate-one", "first frontend task"),
                        parent_delegate_call("delegate-two", "second frontend task")
                    ]
                }
            }],
            "usage": { "prompt_tokens": 30, "completion_tokens": 8 }
        }),
        tool_call(one, "child-one-call"),
        text_reply("child one finished"),
        tool_call(two, "child-two-call"),
        text_reply("child two finished"),
        text_reply("both children finished"),
    ]);
    // The parent turn's live settings point at the mock. The startup/stale
    // environment names a dead endpoint, as it does after a `/models` switch
    // that updated the session config but not the process environment. The
    // child must inherit the parent's settings, not reload the stale copy.
    let _env = EnvGuard::set(&[
        ("MEMNOTH_PROVIDER", "openai".to_string()),
        (
            "MEMNOTH_PROVIDER_BASE_URL",
            "http://127.0.0.1:1".to_string(),
        ),
        ("MEMNOTH_MODEL", "stale-model".to_string()),
        ("MEMNOTH_API_KEY", "stale-key".to_string()),
    ]);
    let ctx = test_context(&workspace);
    let settings = settings(&mock.base_url);
    let mut tools = Toolbox::new(&ctx)
        .with_approver(Box::new(Approve))
        .with_mode(Mode::Build, Autonomy::Auto);

    let answer = run_turn(
        &settings,
        &workspace,
        &[],
        "delegate two frontend tasks",
        &mut tools,
        &mut |_| {},
    )
    .expect("the parent turn must complete");

    assert!(
        answer.text.contains("both children finished"),
        "{}",
        answer.text
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("one.txt"))
            .unwrap()
            .trim(),
        "child-one"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("two.txt"))
            .unwrap()
            .trim(),
        "child-two"
    );
    let requests = mock.requests();
    assert_eq!(
        requests.len(),
        6,
        "parent + two children reached the provider"
    );
    assert!(
        requests
            .iter()
            .all(|request| request.contains("\"model\":\"parent-model\"")),
        "every child request must inherit the parent turn's settings"
    );
    let _ = std::fs::remove_dir_all(&workspace);
    mock.finish().join().expect("mock server");
}
