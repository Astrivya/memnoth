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

/// A server that can answer anything gets one deadline per request, not one per session.
fn expired(id: u64, timeout: Duration) -> anyhow::Error {
    anyhow::anyhow!("timed out after {timeout:?} waiting for the reply to request {id}")
}

// ---------------------------------------------------------------- stdio

/// A child process speaking newline-delimited JSON-RPC on its stdin/stdout.
pub struct StdioTransport {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<Result<Value, String>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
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
            Some(stdin) => stdin,
            None => bail!("`{command}` has no stdin to write to"),
        };
        let stdout = match child.stdout.take() {
            Some(stdout) => BufReader::new(stdout),
            None => bail!("`{command}` has no stdout to read"),
        };

        let (tx, replies) = std::sync::mpsc::channel();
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
                if tx.send(Ok(message)).is_err() {
                    return;
                }
            }
        });

        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(stream) = child.stderr.take() {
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
            });
        }

        Ok(Self {
            child,
            stdin,
            replies,
            stderr,
            stashed: HashMap::new(),
            pending: VecDeque::new(),
            pending_error: None,
            label: command.to_string(),
        })
    }

    fn write_line(&mut self, message: &Value) -> Result<()> {
        let mut line = serde_json::to_string(message).context("cannot serialise a request")?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.flush())
            .with_context(|| format!("cannot write to `{}`", self.label))
    }
}

impl Transport for StdioTransport {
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

/// The header naming the session a lifecycle-era server opened for us.
const SESSION_HEADER: &str = "mcp-session-id";

/// The most closing a session may delay a client that is done with it.
const SESSION_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// A session a server opened in its `initialize` reply.
struct HttpSession {
    /// Whoever holds this id can act in the session, so it is marked
    /// sensitive and never put in an error.
    id: reqwest::header::HeaderValue,
    /// The request that opened it, sent again if the server ends it.
    initialize: Value,
}

/// One POST per message, with a JSON or SSE reply. The named revision travels
/// in the `MCP-Protocol-Version` header on every request. A server that
/// assigns a session id gets it back on every later request; one that does
/// not is spoken to without a session.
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
    session: Option<HttpSession>,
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
            session: None,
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
        if let Some(session) = &self.session {
            map.insert(
                reqwest::header::HeaderName::from_static(SESSION_HEADER),
                session.id.clone(),
            );
        }
        Ok(map)
    }

    /// Keep the session a successful `initialize` reply opened, if it did.
    fn remember_session(&mut self, initialize: &Value, response: &reqwest::blocking::Response) {
        self.session = response
            .status()
            .is_success()
            .then(|| response.headers().get(SESSION_HEADER))
            .flatten()
            .map(|id| {
                let mut id = id.clone();
                id.set_sensitive(true);
                HttpSession {
                    id,
                    initialize: initialize.clone(),
                }
            });
    }

    /// Repeat the handshake after the server ended our session.
    fn renew_session(&mut self, timeout: Duration) -> Result<()> {
        let Some(ended) = self.session.take() else {
            return Ok(());
        };
        let response = self.post(&ended.initialize, timeout)?;
        if !response.status().is_success() {
            bail!(
                "`{}` ended the session and answered {} to a new one",
                self.label,
                response.status()
            );
        }
        self.remember_session(&ended.initialize, &response);
        self.notify(&crate::protocol::initialized(), timeout)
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

impl Transport for HttpTransport {
    fn round_trip(&mut self, message: &Value, timeout: Duration) -> Result<Value> {
        let id = reply_id(message)?;
        let started = Instant::now();
        let mut response = self.post(message, timeout)?;
        if message.get("method").and_then(Value::as_str) == Some("initialize") {
            self.remember_session(message, &response);
        } else if response.status() == reqwest::StatusCode::NOT_FOUND && self.session.is_some() {
            // The spec's answer for a session the server has ended. It refused
            // the request without running it, so sending it once more in a new
            // session cannot apply a change twice.
            self.renew_session(timeout.saturating_sub(started.elapsed()))?;
            response = self.post(message, timeout.saturating_sub(started.elapsed()))?;
        }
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
                "`{}` answered with a redirect ({status}); redirects are refused for MCP endpoints",
                self.label
            );
        }
        const MAX_HTTP_BODY: usize = 8 * 1024 * 1024;
        let mut body = String::new();
        {
            use std::io::Read as _;
            response
                .by_ref()
                .take((MAX_HTTP_BODY + 1) as u64)
                .read_to_string(&mut body)
                .with_context(|| format!("cannot read the reply from `{}`", self.label))?;
        }
        if body.len() > MAX_HTTP_BODY {
            bail!(
                "`{}` reply exceeds the {} MiB MCP response limit",
                self.label,
                MAX_HTTP_BODY / (1024 * 1024)
            );
        }
        if !status.is_success() {
            bail!(
                "`{}` answered {status}: {}",
                self.label,
                first_line_of(&body)
            );
        }
        let (reply, notifications) = parse_http_body_with_notifications(&body, &content_type, id)
            .with_context(|| {
            format!("`{}` sent a reply this client cannot read", self.label)
        })?;
        self.pending.extend(notifications);
        Ok(reply)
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

impl Drop for HttpTransport {
    fn drop(&mut self) {
        // Tell the server it can free the session. Best effort: it may already
        // have ended it, or not support closing.
        if self.session.is_some()
            && let Ok(headers) = self.request_headers()
        {
            let _ = self
                .client
                .delete(&self.url)
                .timeout(SESSION_CLOSE_TIMEOUT)
                .headers(headers)
                .send();
        }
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
            let Some(payload) = line.trim().strip_prefix("data:") else {
                continue;
            };
            let payload = payload.trim();
            if payload.is_empty() {
                continue;
            }
            let value: Value = match serde_json::from_str(payload) {
                Ok(value) => value,
                Err(_) => continue,
            };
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

    /// What a fake session server saw: the method (or `DELETE`) and the
    /// session id sent with it.
    type Seen = Arc<Mutex<Vec<(String, String)>>>;

    /// An HTTP MCP server that opens sessions `s1`, `s2`, ... It refuses a
    /// request without one, and answers 404 for one that ended. The first
    /// `tools/call` ends the session after it was answered.
    fn session_server() -> (String, Seen) {
        use std::io::Read as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let seen: Seen = Arc::default();
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            let (mut opened, mut live, mut calls) = (0, String::new(), 0);
            for stream in listener.incoming() {
                let mut stream = BufReader::new(stream.unwrap());
                let (mut verb, mut length, mut session) = (String::new(), 0, String::new());
                stream.read_line(&mut verb).unwrap();
                loop {
                    let mut line = String::new();
                    stream.read_line(&mut line).unwrap();
                    let Some((name, value)) = line.trim().split_once(':') else {
                        break;
                    };
                    match name.to_ascii_lowercase().as_str() {
                        "content-length" => length = value.trim().parse().unwrap(),
                        SESSION_HEADER => session = value.trim().to_string(),
                        _ => {}
                    }
                }
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                let message: Value = serde_json::from_slice(&body).unwrap_or_default();
                let method = message["method"].as_str().unwrap_or("DELETE").to_string();
                log.lock().unwrap().push((method.clone(), session.clone()));

                let result = match method.as_str() {
                    "initialize" => {
                        opened += 1;
                        live = format!("s{opened}");
                        serde_json::json!({ "protocolVersion": "2025-06-18" })
                    }
                    "tools/list" => serde_json::json!({ "tools": [{ "name": "add" }] }),
                    _ => serde_json::json!({ "content": [{ "type": "text", "text": "done" }] }),
                };
                let status = match method.as_str() {
                    "initialize" => "200 OK",
                    _ if session.is_empty() => "400 Bad Request",
                    _ if session != live => "404 Not Found",
                    _ => "200 OK",
                };
                if method == "tools/call" && status == "200 OK" {
                    calls += 1;
                    if calls == 1 {
                        live = "ended".to_string();
                    }
                }
                let opened_header = match method.as_str() {
                    "initialize" => format!("Mcp-Session-Id: {live}\r\n"),
                    _ => String::new(),
                };
                let reply =
                    serde_json::json!({ "jsonrpc": "2.0", "id": message["id"], "result": result })
                        .to_string();
                write!(
                    stream.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{opened_header}\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
        });
        (url, seen)
    }

    #[test]
    fn an_http_session_is_kept_renewed_and_closed() {
        let (url, seen) = session_server();
        let transport = HttpTransport::new(url, BTreeMap::new(), None).unwrap();
        let mut client =
            crate::Client::connect(Box::new(transport), Duration::from_secs(5)).unwrap();
        for _ in 0..2 {
            let outcome = client.call("add", serde_json::json!({})).unwrap();
            assert_eq!(outcome.text(), "done");
        }
        drop(client);

        let seen = seen.lock().unwrap();
        let seen: Vec<(&str, &str)> = seen
            .iter()
            .map(|(method, session)| (method.as_str(), session.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("server/discover", ""),
                ("initialize", ""),
                ("notifications/initialized", "s1"),
                ("tools/list", "s1"),
                ("tools/call", "s1"),
                // The server ended s1: refused, reopened, sent once more.
                ("tools/call", "s1"),
                ("initialize", ""),
                ("notifications/initialized", "s2"),
                ("tools/call", "s2"),
                ("DELETE", "s2"),
            ]
        );
    }
}
