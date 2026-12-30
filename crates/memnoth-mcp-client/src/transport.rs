//! How a message reaches a server: stdio, or Streamable HTTP.
//!
//! The trait exists so the client's logic (discovery, pagination, cache, error shapes) is testable
//! without a child process or a socket. The two real transports are deliberately thin: framing,
//! deadlines, and the `MCP-Protocol-Version` header — nothing that belongs to the client.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// The notification a server sends (on a stream it holds open) when its tool
/// list changed. The bare spelling without the primitive segment is accepted
/// by the client too; see `tools_list_changed` in `client.rs`.
pub const TOOLS_LIST_CHANGED: &str = "notifications/tools/list_changed";

/// The notification a server sends while a token-bearing request runs.
pub const PROGRESS_NOTIFICATION: &str = "notifications/progress";

/// The request a client sends to hold a server-push stream open. A server
/// answers it with an acknowledgement and then sends change notifications
/// on the stream it holds; a server that does not implement it answers
/// with a method-not-found error, which the client treats as "no push:
/// stale-flag and TTL polling only".
pub const SUBSCRIPTIONS_LISTEN: &str = "subscriptions/listen";

/// Whether a transport can carry a held `subscriptions/listen` stream.
///
/// Assessed per transport, because "can send one more request" and "can
/// hold a stream open and keep reading it while idle" are different
/// abilities, and only the second one is a listen stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenCapability {
    /// The transport can open a listen stream and keep delivering its
    /// frames into [`Transport::take_notifications`] while idle. The
    /// client calls [`Transport::open_listen_stream`] once at connect.
    HeldStream,
    /// The transport cannot hold a stream open, but it can carry one
    /// bounded `subscriptions/listen` request. The client sends that
    /// request once at connect as a capability probe: an accepted probe
    /// is reported as such, a refused one marks listen unsupported, and
    /// either way freshness continues through the stale flag and TTL.
    ProbeOnly,
    /// The transport makes no listen attempt at all. Stdio is this in
    /// the current slice: its reader thread already queues every
    /// unsolicited frame for classification, and opening a subscription
    /// over stdio is deferred rather than half-done.
    Unavailable,
}

/// One request/response exchange.
///
/// The stateless (2026-07-28) revision has no handshake, so most callers only
/// need `round_trip`. A host that speaks the older lifecycle needs to send
/// `notifications/initialized`, which has no id and therefore no reply; that is
/// what `notify` is for.
pub trait Transport: Send {
    /// Send one message and wait at most `timeout` for its reply.
    fn round_trip(&mut self, message: &Value, timeout: Duration) -> Result<Value>;

    /// Send one message and stop waiting when `cancel` reports cancellation.
    /// The default keeps the plain deadline; transports that can interrupt a
    /// wait override this and tell the server with `notifications/cancelled`.
    fn round_trip_cancellable(
        &mut self,
        message: &Value,
        timeout: Duration,
        cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<Value> {
        if cancel.is_some_and(|is_cancelled| is_cancelled()) {
            bail!("request cancelled");
        }
        self.round_trip(message, timeout)
    }

    /// Send a JSON-RPC notification (no id, no reply) and return once it is on
    /// the wire. The default is a no-op for stateless transports that never
    /// need one; stdio and HTTP override it.
    fn notify(&mut self, _message: &Value, _timeout: Duration) -> Result<()> {
        Ok(())
    }

    /// Drain the id-less frames (notifications) this transport has received
    /// but not yet handed to anyone, in arrival order.
    ///
    /// Frames arrive while a `round_trip` is waiting — and, on stdio, while
    /// the connection sits idle. Shelving them here is what stops the client
    /// from dropping `list_changed` and `progress` on the floor: the client
    /// classifies what it drains. The default is an empty queue for
    /// transports that never receive any.
    fn take_notifications(&mut self) -> Vec<Value> {
        Vec::new()
    }

    /// Whether this transport can carry a held listen stream, probe one,
    /// or neither. See [`ListenCapability`]: the default is probe-only,
    /// which is the honest answer for a transport with no incremental
    /// stream reader.
    fn listen_capability(&self) -> ListenCapability {
        ListenCapability::ProbeOnly
    }

    /// Open a held `subscriptions/listen` stream with `message` and return
    /// the acknowledgement reply. Only a [`ListenCapability::HeldStream`]
    /// transport overrides this; the default refuses, so a client that
    /// asked the wrong transport degrades to "unsupported" instead of
    /// blocking on a stream nobody is reading.
    fn open_listen_stream(&mut self, _message: &Value, _timeout: Duration) -> Result<Value> {
        bail!("this transport cannot hold a subscriptions/listen stream open")
    }

    /// Use a protocol version negotiated by `initialize` on later requests.
    /// Stdio carries the version in `_meta` per request; HTTP also needs it on
    /// the `MCP-Protocol-Version` header. Default: keep the stateless revision.
    fn set_protocol_version(&mut self, _version: &str) {}

    /// Where this transport goes, for a diagnostic line.
    fn describe(&self) -> String;

    /// The last lines the server wrote to stderr. Empty when the transport has no stderr.
    fn stderr_tail(&self) -> Vec<String> {
        Vec::new()
    }

    /// Why the server says it could not start: its last stderr lines, short
    /// and with known secrets masked. `None` when it said nothing.
    fn startup_stderr(&mut self) -> Option<String> {
        None
    }
}

/// The process to start for `command`.
///
/// On Windows a package runner is a `.cmd` shim, not an executable, and
/// `CreateProcess` refuses it directly. Resolve it through `PATHEXT` and run it
/// under `cmd /D /C`, which is what a shell would do. Every other platform (and
/// a real `.exe`) keeps the plain spawn.
fn command_for(command: &str) -> Command {
    #[cfg(windows)]
    if let Some(script) = windows_batch(command) {
        let mut process = Command::new("cmd");
        process.arg("/D").arg("/C").arg(script);
        return process;
    }
    Command::new(command)
}

#[cfg(windows)]
fn windows_batch(command: &str) -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};

    let path = Path::new(command);
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "cmd" | "bat") {
        return path.is_file().then_some(path.to_path_buf());
    }
    // A path with an extension or a separator is already an answer: it is
    // either a real executable or something we must not guess about.
    if !ext.is_empty() || command.contains('\\') || command.contains('/') {
        return None;
    }
    let path_env = std::env::var_os("PATH")?;
    let candidates = [
        format!("{command}.cmd"),
        format!("{command}.CMD"),
        format!("{command}.bat"),
        format!("{command}.BAT"),
    ];
    for dir in std::env::split_paths(&path_env) {
        for candidate in &candidates {
            let path: PathBuf = dir.join(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn reply_id(message: &Value) -> Result<u64> {
    match message.get("id").and_then(Value::as_u64) {
        Some(id) => Ok(id),
        None => bail!("a request needs a numeric id: {message}"),
    }
}

/// What to send back when `message` is a request *from* the server, and `None`
/// when it is a reply or a notification.
///
/// A request has both a method and an id. The two sides number their requests
/// separately, so its id may equal one of ours: only the method tells it from
/// a reply. This client offers no roots, sampling or elicitation, so `ping` is
/// the one request it can satisfy. The others are refused, because a server
/// left without an answer may wait for one until the call times out.
fn answer_to_server(message: &Value) -> Option<Value> {
    let method = message.get("method")?.as_str()?;
    let id = message.get("id").filter(|id| !id.is_null())?;
    Some(match method {
        "ping" => serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        _ => serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("this client does not support {method}") },
        }),
    })
}

/// Write one newline-delimited message to a server's stdin.
fn write_message(stdin: &Mutex<ChildStdin>, message: &Value) -> std::io::Result<()> {
    let mut stdin = match stdin.lock() {
        Ok(stdin) => stdin,
        Err(poisoned) => poisoned.into_inner(),
    };
    stdin.write_all(format!("{message}\n").as_bytes())?;
    stdin.flush()
}

/// A server that can answer anything gets one deadline per request, not one per session.
fn expired(id: u64, timeout: Duration) -> anyhow::Error {
    anyhow::anyhow!("timed out after {timeout:?} waiting for the reply to request {id}")
}

// ---------------------------------------------------------------- stdio

/// A child process speaking newline-delimited JSON-RPC on its stdin/stdout.
pub struct StdioTransport {
    child: Child,
    /// Shared with the thread reading stdout, which answers the server's own
    /// requests even while no call is running.
    stdin: Arc<Mutex<ChildStdin>>,
    replies: Receiver<Result<Value, String>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    /// Finishes when the server's stderr closes, so a startup failure can wait
    /// for the last line instead of racing it.
    stderr_reader: Option<std::thread::JoinHandle<()>>,
    /// Credentials this server was given; never repeated in an error.
    secrets: Vec<String>,
    stashed: HashMap<u64, Value>,
    /// Id-less frames seen while waiting for a reply, awaiting classification
    /// by the client. Drained after every round trip and on the list path, so
    /// this stays short-lived in practice.
    pending: VecDeque<Value>,
    /// A non-JSON line drained while polling for notifications. Held so the
    /// next round trip can refuse it exactly as it would have inline, rather
    /// than the poll swallowing the framing error.
    pending_error: Option<String>,
    label: String,
}

/// How many stderr lines are kept for a diagnostic. A server that logs a thousand lines per call
/// is exactly the one whose last twenty matter.
const STDERR_TAIL: usize = 64;

/// How many of those lines, and how much of each, a startup error repeats.
const STARTUP_STDERR_LINES: usize = 5;
const STARTUP_STDERR_CHARS: usize = 300;

/// How long a startup failure waits for the server's stderr to close.
const STARTUP_STDERR_WAIT: Duration = Duration::from_millis(500);

/// Whether an environment variable or flag name says its value is a credential.
fn names_a_secret(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "AUTH",
        "CREDENTIAL",
        "DSN",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// The credentials a server can see: secret-named variables and flag values.
fn known_secrets(args: &[String], env: impl Iterator<Item = (String, String)>) -> Vec<String> {
    let mut secrets: Vec<String> = env
        .filter(|(name, _)| names_a_secret(name))
        .map(|(_, value)| value)
        .collect();
    for (index, arg) in args.iter().enumerate() {
        if !arg.starts_with('-') {
            continue;
        }
        match arg.split_once('=') {
            Some((flag, value)) if names_a_secret(flag) => secrets.push(value.to_string()),
            None if names_a_secret(arg) => secrets.extend(args.get(index + 1).cloned()),
            _ => {}
        }
    }
    // Masking a one- or two-letter value would only garble the message.
    secrets.retain(|secret| secret.trim().len() >= 4);
    // Longest first, so a secret that contains another is masked whole.
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    secrets.dedup();
    secrets
}

/// One stderr line, safe to show: no known secret, no URL login, no control
/// characters, and cut to a readable length.
fn presentable(line: &str, secrets: &[String]) -> String {
    let mut line = line.to_string();
    for secret in secrets {
        line = line.replace(secret.trim(), "***");
    }
    let words: Vec<String> = line
        .split_whitespace()
        .map(|word| {
            let Some(start) = word.find("://").map(|at| at + 3) else {
                return word.to_string();
            };
            match word[start..].rfind('@') {
                Some(at) => format!("{}***{}", &word[..start], &word[start + at..]),
                None => word.to_string(),
            }
        })
        .collect();
    let line = words.join(" ");
    let mut shown: String = line
        .chars()
        .filter(|ch| !ch.is_control())
        .take(STARTUP_STDERR_CHARS)
        .collect();
    if line.chars().count() > STARTUP_STDERR_CHARS {
        shown.push('…');
    }
    shown
}

impl StdioTransport {
    /// Start `command` and wire its streams.
    ///
    /// `env` is additive: the child inherits the parent's environment, and a configured key wins.
    /// That is what lets a user keep `PATH` and still point one server at a different store.
    pub fn spawn(command: &str, args: &[String], env: &BTreeMap<String, String>) -> Result<Self> {
        Self::spawn_in(command, args, env, None)
    }

    /// Start `command` in `cwd` and wire its streams.
    ///
    /// Passing the directory a host entry names is how a verification launches
    /// the same configuration a host would instead of substituting the CLI's
    /// current directory. `None` inherits the parent's working directory.
    pub fn spawn_in(
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
        cwd: Option<&Path>,
    ) -> Result<Self> {
        Self::spawn_in_with(command, args, env, cwd, false)
    }

    /// Start an agent-owned server with a scrubbed environment: no provider
    /// keys, hosted tokens or other `MEMNOTH_*` variables leak into third-party
    /// MCP children. The caller's configured `env` still applies on top.
    pub fn spawn_scrubbed(
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
        cwd: Option<&Path>,
    ) -> Result<Self> {
        Self::spawn_in_with(command, args, env, cwd, true)
    }

    fn spawn_in_with(
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
        cwd: Option<&Path>,
        scrub: bool,
    ) -> Result<Self> {
        // A scrubbed server only gets the configured `env`; any other also
        // inherits this process's variables.
        let inherited = std::env::vars_os()
            .filter(|_| !scrub)
            .filter_map(|(name, value)| {
                Some((name.into_string().ok()?, value.into_string().ok()?))
            });
        let configured = env
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()));
        let secrets = known_secrets(args, inherited.chain(configured));
        let mut process = command_for(command);
        process
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if scrub {
            process.env_clear();
            const SAFE_ENV: &[&str] = &[
                "PATH",
                "HOME",
                "USERPROFILE",
                "USER",
                "USERNAME",
                "LOGNAME",
                "SystemRoot",
                "SYSTEMROOT",
                "WINDIR",
                "ComSpec",
                "COMSPEC",
                "PATHEXT",
                "APPDATA",
                "LOCALAPPDATA",
                "TEMP",
                "TMP",
                "TMPDIR",
                "TERM",
                "LANG",
                "LANGUAGE",
                "LC_ALL",
                "LC_CTYPE",
                "TZ",
                "SHELL",
            ];
            for (key, value) in std::env::vars_os() {
                if key
                    .to_str()
                    .is_some_and(|name| SAFE_ENV.iter().any(|safe| safe.eq_ignore_ascii_case(name)))
                {
                    process.env(key, value);
                }
            }
        }
        process.envs(env);
        if let Some(cwd) = cwd {
            process.current_dir(cwd);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            process.process_group(0);
        }
        let mut child = process
            .spawn()
            .with_context(|| format!("cannot start `{command}`"))?;

        let stdin = match child.stdin.take() {
            Some(stdin) => Arc::new(Mutex::new(stdin)),
            None => bail!("`{command}` has no stdin to write to"),
        };
        let stdout = match child.stdout.take() {
            Some(stdout) => BufReader::new(stdout),
            None => bail!("`{command}` has no stdout to read"),
        };

        let (tx, replies) = std::sync::mpsc::channel();
        let answers = Arc::clone(&stdin);
        std::thread::spawn(move || {
            for line in stdout.lines() {
                let line = match line {
                    Ok(line) => line,
                    Err(error) => {
                        // The client hung up or the pipe broke; either way this thread is done.
                        drop(tx.send(Err(format!("cannot read stdout: {error}"))));
                        return;
                    }
                };
                if line.trim().is_empty() {
                    continue;
                }
                let message = match serde_json::from_str::<Value>(&line) {
                    Ok(message) => message,
                    Err(_) => {
                        // A server that prints logs on stdout breaks the framing; the line is
                        // reported as-is so the diagnosis is the server's own text.
                        drop(tx.send(Err(line)));
                        continue;
                    }
                };
                if let Some(answer) = answer_to_server(&message) {
                    // A server that no longer reads is reported by the next
                    // request, which has somewhere to report it.
                    drop(write_message(&answers, &answer));
                    continue;
                }
                if tx.send(Ok(message)).is_err() {
                    return;
                }
            }
        });

        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        let stderr_reader = child.stderr.take().map(|stream| {
            let tail = Arc::clone(&stderr);
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    let mut tail = match tail.lock() {
                        Ok(tail) => tail,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    if tail.len() == STDERR_TAIL {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
            })
        });

        Ok(Self {
            child,
            stdin,
            replies,
            stderr,
            stderr_reader,
            secrets,
            stashed: HashMap::new(),
            pending: VecDeque::new(),
            pending_error: None,
            label: command.to_string(),
        })
    }

    fn write_line(&mut self, message: &Value) -> Result<()> {
        write_message(&self.stdin, message)
            .with_context(|| format!("cannot write to `{}`", self.label))
    }
}

fn cancelled_notification(id: u64, reason: &str) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": {
            "requestId": id,
            "reason": reason,
        }
    })
}

impl Transport for StdioTransport {
    fn round_trip_cancellable(
        &mut self,
        message: &Value,
        timeout: Duration,
        cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<Value> {
        let Some(cancel) = cancel else {
            return self.round_trip(message, timeout);
        };
        if cancel() {
            bail!("request cancelled before it was sent");
        }
        let id = reply_id(message)?;
        if let Some(reply) = self.stashed.remove(&id) {
            return Ok(reply);
        }
        if let Some(line) = self.pending_error.take() {
            bail!("`{}` wrote a line that is not JSON-RPC: {line}", self.label);
        }
        self.write_line(message)?;
        let deadline = Instant::now() + timeout;
        loop {
            if cancel() {
                let _ = self.write_line(&cancelled_notification(id, "cancelled by client"));
                bail!("request {id} cancelled");
            }
            let remaining = match deadline.checked_duration_since(Instant::now()) {
                Some(remaining) if !remaining.is_zero() => remaining,
                _ => return Err(expired(id, timeout)),
            };
            let wait = remaining.min(Duration::from_millis(25));
            match self.replies.recv_timeout(wait) {
                Ok(Ok(value)) => match value.get("id").and_then(Value::as_u64) {
                    Some(other) if other == id => return Ok(value),
                    Some(other) => {
                        self.stashed.insert(other, value);
                    }
                    None => {
                        self.pending.push_back(value);
                    }
                },
                Ok(Err(line)) => {
                    bail!("`{}` wrote a line that is not JSON-RPC: {line}", self.label)
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("`{}` closed its stdout", self.label)
                }
            }
        }
    }

    fn round_trip(&mut self, message: &Value, timeout: Duration) -> Result<Value> {
        let id = reply_id(message)?;
        // A reply that arrived while another request was waiting is an answer, not noise.
        if let Some(reply) = self.stashed.remove(&id) {
            return Ok(reply);
        }
        if let Some(line) = self.pending_error.take() {
            bail!("`{}` wrote a line that is not JSON-RPC: {line}", self.label);
        }
        self.write_line(message)?;
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = match deadline.checked_duration_since(Instant::now()) {
                Some(remaining) => remaining,
                None => return Err(expired(id, timeout)),
            };
            match self.replies.recv_timeout(remaining) {
                Ok(Ok(value)) => match value.get("id").and_then(Value::as_u64) {
                    Some(other) if other == id => return Ok(value),
                    // A reply to something else: keep it, so a reordered answer is not lost.
                    Some(other) => {
                        self.stashed.insert(other, value);
                    }
                    // A notification, which has no id and no reply: shelve it
                    // for the client to classify (`list_changed` marks the
                    // cached tools stale; `progress` is counted there)
                    // instead of dropping it on the floor, and keep waiting
                    // for the reply this request is owed.
                    None => {
                        self.pending.push_back(value);
                        continue;
                    }
                },
                Ok(Err(line)) => {
                    bail!("`{}` wrote a line that is not JSON-RPC: {line}", self.label)
                }
                Err(RecvTimeoutError::Timeout) => return Err(expired(id, timeout)),
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("`{}` closed its stdout", self.label)
                }
            }
        }
    }

    fn take_notifications(&mut self) -> Vec<Value> {
        // Poll whatever the reader thread has already delivered: frames that
        // arrived while the connection sat idle are classified exactly like
        // the ones shelved mid-request. A reply to another request is
        // stashed for its own round trip; a framing error is held for the
        // next round trip to refuse (see `pending_error`).
        loop {
            match self.replies.try_recv() {
                Ok(Ok(value)) => match value.get("id").and_then(Value::as_u64) {
                    Some(other) => {
                        self.stashed.insert(other, value);
                    }
                    None => self.pending.push_back(value),
                },
                Ok(Err(line)) => {
                    if self.pending_error.is_none() {
                        self.pending_error = Some(line);
                    }
                }
                Err(_) => break,
            }
        }
        self.pending.drain(..).collect()
    }

    fn notify(&mut self, message: &Value, _timeout: Duration) -> Result<()> {
        // A notification has no id: write it and do not wait for a reply.
        self.write_line(message)
    }

    fn listen_capability(&self) -> ListenCapability {
        // Stdio behaviour is unchanged by the listen work: the reader
        // thread above already queues every unsolicited frame (a tools
        // change announcement included) into `pending` for the client to
        // classify, so freshness on this transport already flows without
        // a subscription. Asking the child process for a held
        // subscription stream is deferred, not attempted half-way.
        ListenCapability::Unavailable
    }

    fn describe(&self) -> String {
        format!("stdio:{}", self.label)
    }

    fn stderr_tail(&self) -> Vec<String> {
        match self.stderr.lock() {
            Ok(tail) => tail.iter().cloned().collect(),
            Err(poisoned) => poisoned.into_inner().iter().cloned().collect(),
        }
    }

    fn startup_stderr(&mut self) -> Option<String> {
        // The write to a dead server can fail before the thread reading its
        // last words has run.
        let deadline = Instant::now() + STARTUP_STDERR_WAIT;
        while self
            .stderr_reader
            .as_ref()
            .is_some_and(|reader| !reader.is_finished())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        let lines: Vec<String> = self
            .stderr_tail()
            .iter()
            .map(|line| presentable(line, &self.secrets))
            .filter(|line| !line.is_empty())
            .collect();
        let recent = &lines[lines.len().saturating_sub(STARTUP_STDERR_LINES)..];
        (!recent.is_empty()).then(|| recent.join(" | "))
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        // A server that outlives the client is a leaked process on someone's machine. A `.cmd`
        // wrapper or a shell around the real server can leave grandchildren holding the pipes,
        // so kill the whole tree/process group, not only the direct child.
        #[cfg(windows)]
        {
            let pid = self.child.id().to_string();
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid, "/T", "/F"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        #[cfg(unix)]
        {
            let pid = self.child.id().to_string();
            let _ = std::process::Command::new("sh")
                .args(["-c", &format!("kill -KILL -{pid} 2>/dev/null")])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        // A kill that fails means it already exited — the normal case on the error path — so
        // only an unexpected failure is reported.
        if let Err(error) = self.child.kill()
            && error.kind() != std::io::ErrorKind::InvalidInput
        {
            eprintln!(
                "memnoth-mcp-client: could not stop `{}`: {error}",
                self.label
            );
        }
        if let Err(error) = self.child.wait() {
            eprintln!(
                "memnoth-mcp-client: could not reap `{}`: {error}",
                self.label
            );
        }
    }
}

// ---------------------------------------------------------------- Streamable HTTP

/// The most one HTTP reply may hold.
const MAX_HTTP_BODY: usize = 8 * 1024 * 1024;

/// One POST per message, with a JSON or SSE reply. Stateless: no session id
/// is issued or sent; the named revision travels in the
/// `MCP-Protocol-Version` header on every request.
pub struct HttpTransport {
    client: reqwest::blocking::Client,
    url: String,
    label: String,
    /// Static headers pasted from a host config.
    headers: BTreeMap<String, String>,
    /// Env var holding the bearer token, resolved at request time.
    token_env: Option<String>,
    /// Version negotiated by `initialize`, or the stateless revision by default.
    protocol_version: String,
    /// Id-less frames carried beside a reply on its event stream, awaiting
    /// classification by the client (see `StdioTransport::pending`).
    pending: VecDeque<Value>,
}

impl HttpTransport {
    pub fn new(
        url: impl Into<String>,
        headers: BTreeMap<String, String>,
        token_env: Option<String>,
    ) -> Result<Self> {
        let url = url.into();
        let client = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .context("cannot build the HTTP client")?;
        Ok(Self {
            label: url.clone(),
            client,
            url,
            headers,
            token_env,
            protocol_version: crate::protocol::PROTOCOL_VERSION.to_string(),
            pending: VecDeque::new(),
        })
    }

    /// Build the headers for one request. Pure apart from reading the token
    /// env var, so the auth shape is testable without opening a socket.
    ///
    /// A token is never placed in an error message or in `describe()`: the only
    /// thing a log may learn is that a token was expected and absent.
    pub(crate) fn request_headers(&self) -> Result<reqwest::header::HeaderMap> {
        let mut map = reqwest::header::HeaderMap::new();
        map.insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        // The spec requires both: a server may answer either way, per request.
        map.insert(
            reqwest::header::ACCEPT,
            reqwest::header::HeaderValue::from_static("application/json, text/event-stream"),
        );
        map.insert(
            reqwest::header::HeaderName::from_static("mcp-protocol-version"),
            reqwest::header::HeaderValue::from_str(&self.protocol_version)
                .context("cannot encode the protocol version as a header value")?,
        );
        for (name, value) in &self.headers {
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .with_context(|| format!("invalid header name `{name}`"))?;
            let value = reqwest::header::HeaderValue::from_str(value)
                .with_context(|| format!("invalid value for header `{name}`"))?;
            map.insert(name, value);
        }
        if let Some(env_name) = &self.token_env {
            let token = crate::runtime_token(env_name)
                .or_else(|| std::env::var(env_name).ok())
                .map(|token| token.trim().to_string())
                .filter(|token| !token.is_empty())
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "MCP server `{}` expects its token in ${env_name}, which is unset or empty",
                        self.label
                    )
                })?;
            let authorization = format!("Bearer {token}");
            map.insert(
                reqwest::header::AUTHORIZATION,
                reqwest::header::HeaderValue::from_str(&authorization)
                    .context("cannot encode the bearer token as a header value")?,
            );
            // The hosted MCP server requires same-origin proof when called by a
            // browser-driven host. Sending it unconditionally is harmless for a
            // bearer-only client and keeps one code path for every endpoint.
            map.insert(
                reqwest::header::HeaderName::from_static("x-memnoth-csrf"),
                reqwest::header::HeaderValue::from_static("1"),
            );
        }
        Ok(map)
    }

    fn post(&mut self, message: &Value, timeout: Duration) -> Result<reqwest::blocking::Response> {
        let request = self
            .client
            .post(&self.url)
            .timeout(timeout)
            .headers(self.request_headers()?)
            .json(message);
        let response = request
            .send()
            .with_context(|| format!("cannot reach `{}`", self.label))?;
        Ok(response)
    }
}

fn http_exchange(
    client: &reqwest::blocking::Client,
    url: &str,
    headers: reqwest::header::HeaderMap,
    message: &Value,
    timeout: Duration,
    label: &str,
    id: u64,
) -> Result<(Value, Vec<Value>)> {
    let request = client
        .post(url)
        .timeout(timeout)
        .headers(headers.clone())
        .json(message);
    let deadline = Instant::now() + timeout;
    let mut response = request
        .send()
        .with_context(|| format!("cannot reach `{label}`"))?;
    let status = response.status();
    let content_type = match response.headers().get("content-type") {
        Some(value) => match value.to_str() {
            Ok(value) => value.to_string(),
            Err(_) => String::new(),
        },
        None => String::new(),
    };
    if status.is_redirection() {
        bail!(
            "`{label}` answered with a redirect ({status}); redirects are refused for MCP endpoints"
        );
    }
    if status.is_success() && content_type.contains("text/event-stream") {
        return read_event_stream(response, label, id, |answer| {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let sent = client
                .post(url)
                .timeout(remaining)
                .headers(headers.clone())
                .json(answer)
                .send();
            // If this fails the server may still reply, so keep reading.
            drop(sent);
        });
    }
    let mut body = String::new();
    {
        use std::io::Read as _;
        response
            .by_ref()
            .take((MAX_HTTP_BODY + 1) as u64)
            .read_to_string(&mut body)
            .with_context(|| format!("cannot read the reply from `{label}`"))?;
    }
    if body.len() > MAX_HTTP_BODY {
        bail!(
            "`{label}` reply exceeds the {} MiB MCP response limit",
            MAX_HTTP_BODY / (1024 * 1024)
        );
    }
    if !status.is_success() {
        bail!("`{label}` answered {status}: {}", first_line_of(&body));
    }
    parse_http_body_with_notifications(&body, &content_type, id)
        .with_context(|| format!("`{label}` sent a reply this client cannot read"))
}

/// Read events until the reply to `id` arrives, handing `answer` what the
/// server's own requests are owed. Returns the reply and the notifications
/// seen before it.
///
/// The stream is read as it comes, not to its end: a server may hold the
/// reply back until it has our answer, or keep the stream open after it.
fn read_event_stream(
    stream: impl std::io::Read,
    label: &str,
    id: u64,
    answer: impl Fn(&Value),
) -> Result<(Value, Vec<Value>)> {
    let mut events = BufReader::new(stream.take((MAX_HTTP_BODY + 1) as u64));
    let mut notifications = Vec::new();
    let mut read = 0;
    loop {
        let mut line = String::new();
        let count = events
            .read_line(&mut line)
            .with_context(|| format!("cannot read the reply from `{label}`"))?;
        read += count;
        if read > MAX_HTTP_BODY {
            bail!(
                "`{label}` reply exceeds the {} MiB MCP response limit",
                MAX_HTTP_BODY / (1024 * 1024)
            );
        }
        if count == 0 {
            bail!(
                "`{label}` sent a reply this client cannot read: \
                 the event stream carried no reply for request {id}"
            );
        }
        let Some(value) = event_data(&line) else {
            continue;
        };
        if let Some(reply) = answer_to_server(&value) {
            answer(&reply);
        } else if value.get("id").and_then(Value::as_u64) == Some(id) {
            return Ok((value, notifications));
        } else if value.get("id").is_none() {
            notifications.push(value);
        }
    }
}

fn http_send_notification(
    client: &reqwest::blocking::Client,
    url: &str,
    headers: reqwest::header::HeaderMap,
    message: &Value,
    label: &str,
) -> Result<()> {
    let request = client
        .post(url)
        .timeout(Duration::from_secs(5))
        .headers(headers)
        .json(message);
    let _ = request
        .send()
        .with_context(|| format!("cannot reach `{label}` to cancel"))?;
    Ok(())
}

impl Transport for HttpTransport {
    fn round_trip(&mut self, message: &Value, timeout: Duration) -> Result<Value> {
        let id = reply_id(message)?;
        let headers = self.request_headers()?;
        let (reply, notifications) = http_exchange(
            &self.client,
            &self.url,
            headers,
            message,
            timeout,
            &self.label,
            id,
        )?;
        self.pending.extend(notifications);
        Ok(reply)
    }

    fn round_trip_cancellable(
        &mut self,
        message: &Value,
        timeout: Duration,
        cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<Value> {
        let Some(cancel) = cancel else {
            return self.round_trip(message, timeout);
        };
        if cancel() {
            bail!("request cancelled before it was sent");
        }
        let id = reply_id(message)?;
        let headers = self.request_headers()?;
        let message = message.clone();
        let client = self.client.clone();
        let url = self.url.clone();
        let label = self.label.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let exchange_headers = headers.clone();
        std::thread::spawn(move || {
            let result = http_exchange(
                &client,
                &url,
                exchange_headers,
                &message,
                timeout,
                &label,
                id,
            );
            let _ = tx.send(result);
        });
        let deadline = Instant::now() + timeout;
        loop {
            if cancel() {
                let cancel_client = self.client.clone();
                let cancel_url = self.url.clone();
                let cancel_label = self.label.clone();
                let cancel_headers = headers.clone();
                let notification = cancelled_notification(id, "cancelled by client");
                std::thread::spawn(move || {
                    let _ = http_send_notification(
                        &cancel_client,
                        &cancel_url,
                        cancel_headers,
                        &notification,
                        &cancel_label,
                    );
                });
                bail!("request {id} cancelled");
            }
            let remaining = match deadline.checked_duration_since(Instant::now()) {
                Some(remaining) if !remaining.is_zero() => remaining,
                _ => return Err(expired(id, timeout)),
            };
            match rx.recv_timeout(remaining.min(Duration::from_millis(25))) {
                Ok(Ok((reply, notifications))) => {
                    self.pending.extend(notifications);
                    return Ok(reply);
                }
                Ok(Err(error)) => return Err(error),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("`{}` closed before answering request {id}", self.label)
                }
            }
        }
    }

    fn take_notifications(&mut self) -> Vec<Value> {
        self.pending.drain(..).collect()
    }

    fn notify(&mut self, message: &Value, timeout: Duration) -> Result<()> {
        // A notification gets an empty 202 from a stateless server. Send it and
        // ignore the body; there is no id to correlate a reply with.
        let _ = self.post(message, timeout)?;
        Ok(())
    }

    fn set_protocol_version(&mut self, version: &str) {
        self.protocol_version = version.to_string();
    }

    fn listen_capability(&self) -> ListenCapability {
        // This transport parses a request-scoped event stream when a
        // reply arrives as one (see `parse_http_body_with_notifications`),
        // but it has no incremental reader that could hold a listen
        // stream open while the connection sits idle, and no shutdown
        // path for such a reader. Holding one is deferred; until then a
        // single bounded probe request is the whole listen attempt, and
        // a refusal leaves the stale flag and TTL expiry in charge.
        ListenCapability::ProbeOnly
    }

    fn describe(&self) -> String {
        format!("http:{}", self.url)
    }
}

/// Read a reply that may arrive as JSON or as a request-scoped SSE stream.
///
/// Pure, so the two shapes are tested without a server. SSE frames are `data:` lines; the one whose
/// `id` matches is the reply. Id-less frames before it are notifications riding
/// the request stream (`progress` for this call, a `list_changed` the server
/// chose to announce here): they are returned beside the reply for the client
/// to classify — never silently dropped. A frame with some other `id` is a
/// reply to a request this stream does not belong to and stays skipped, as
/// before, as are frames after the reply.
pub fn parse_http_body_with_notifications(
    body: &str,
    content_type: &str,
    id: u64,
) -> Result<(Value, Vec<Value>)> {
    if content_type.contains("text/event-stream") {
        let mut notifications = Vec::new();
        for line in body.lines() {
            let Some(value) = event_data(line) else {
                continue;
            };
            if answer_to_server(&value).is_some() {
                continue;
            }
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return Ok((value, notifications));
            }
            if value.get("id").is_none() {
                notifications.push(value);
            }
        }
        bail!("the event stream carried no reply for request {id}");
    }
    Ok((
        serde_json::from_str(body).context("the reply body is not JSON")?,
        Vec::new(),
    ))
}

/// The JSON on one `data:` line of an event stream, if it carries any.
fn event_data(line: &str) -> Option<Value> {
    serde_json::from_str(line.trim().strip_prefix("data:")?.trim()).ok()
}

/// The reply alone, for callers that do not classify notifications. Kept so
/// existing call sites and tests keep their exact behaviour; the transport
/// itself uses [`parse_http_body_with_notifications`].
pub fn parse_http_body(body: &str, content_type: &str, id: u64) -> Result<Value> {
    Ok(parse_http_body_with_notifications(body, content_type, id)?.0)
}

fn first_line_of(body: &str) -> String {
    let line = match body.lines().next() {
        Some(line) => line.trim(),
        None => "",
    };
    line.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_transport_is_probe_only_for_listen_until_it_can_hold_a_stream() {
        // No socket is opened: construction only builds the client. The
        // assertion pins the assessed capability so a future held-stream
        // reader has to change this test deliberately.
        let mut transport =
            HttpTransport::new("https://example.test/mcp", BTreeMap::new(), None).unwrap();
        assert_eq!(
            transport.listen_capability(),
            ListenCapability::ProbeOnly,
            "request-scoped event-stream parsing is not a held stream"
        );
        assert_eq!(SUBSCRIPTIONS_LISTEN, "subscriptions/listen");
        let refused = transport
            .open_listen_stream(
                &serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": SUBSCRIPTIONS_LISTEN }),
                Duration::from_millis(50),
            )
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("cannot hold"),
            "a probe-only transport refuses to open a held stream: {refused}"
        );
    }

    /// The server asks for the roots under the very id of our call, then pings,
    /// and finishes the call only if both answers are right.
    #[cfg(unix)]
    #[test]
    fn a_stdio_server_gets_answers_to_its_own_requests() {
        let script = r#"
            read -r _; echo '{"jsonrpc":"2.0","id":2,"result":{"protocolVersions":["2026-07-28"]}}'
            read -r _; echo '{"jsonrpc":"2.0","id":3,"method":"roots/list"}'
            read -r roots; echo '{"jsonrpc":"2.0","id":"srv-1","method":"ping"}'
            read -r ping
            case "$roots" in *-32601*'"id":3'*) ;; *) exit 1 ;; esac
            case "$ping" in *'"id":"srv-1"'*'"result":{}'*) ;; *) exit 1 ;; esac
            echo '{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"done"}]}}'
            read -r _
        "#;
        let transport = StdioTransport::spawn(
            "sh",
            &["-c".to_string(), script.to_string()],
            &BTreeMap::new(),
        )
        .unwrap();
        let mut client =
            crate::Client::connect(Box::new(transport), Duration::from_secs(5)).unwrap();
        let outcome = client.call("any", serde_json::json!({})).unwrap();
        assert_eq!(outcome.text(), "done");
    }

    /// The same over HTTP: the reply comes only after the answer to a `ping`
    /// on its stream, and the stream then stays open.
    #[test]
    fn an_http_server_gets_answers_while_its_stream_is_open() {
        use std::io::Read as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let (answered, answers) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut open = None;
            for stream in listener.incoming() {
                let mut stream = BufReader::new(stream.unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    stream.read_line(&mut line).unwrap();
                    let line = line.trim().to_ascii_lowercase();
                    if let Some(value) = line.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                let message: Value = serde_json::from_slice(&body).unwrap();
                let mut stream = stream.into_inner();
                let event = |value: Value| format!("event: message\ndata: {value}\n\n");
                if message["method"] == "tools/call" {
                    let ping = serde_json::json!({ "jsonrpc": "2.0", "id": message["id"], "method": "ping" });
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{}",
                        event(ping)
                    )
                    .unwrap();
                    open = Some((stream, message["id"].clone()));
                } else if message["method"].is_null() {
                    answered.send(message).unwrap();
                    write!(
                        stream,
                        "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                    let (call, id) = open.as_mut().unwrap();
                    let reply = serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": {
                        "content": [{ "type": "text", "text": "done" }],
                    } });
                    write!(call, "{}", event(reply)).unwrap();
                } else {
                    let reply =
                        serde_json::json!({ "jsonrpc": "2.0", "id": message["id"], "result": {
                        "protocolVersions": [crate::protocol::PROTOCOL_VERSION],
                    } })
                        .to_string();
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .unwrap();
                }
            }
        });
        let transport = HttpTransport::new(url, BTreeMap::new(), None).unwrap();
        let policy = crate::RecoveryPolicy {
            call_timeout: Duration::from_secs(10),
            ..Default::default()
        };
        let mut client = crate::Client::connect_with_policy(Box::new(transport), policy).unwrap();
        // A call that can be cancelled takes its own path through the transport.
        for cancellable in [false, true] {
            if cancellable {
                client.set_cancel_check(Some(Arc::new(|| false)));
            }
            let outcome = client.call("any", serde_json::json!({})).unwrap();
            assert_eq!(outcome.text(), "done");
            assert_eq!(answers.recv().unwrap()["result"], serde_json::json!({}));
        }
    }
}
