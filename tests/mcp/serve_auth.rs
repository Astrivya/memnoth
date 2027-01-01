//! End-to-end auth regression for `mn serve`.
//!
//! The bearer check, the loopback Host / DNS-rebinding check and the private
//! token file are also covered by unit tests in `src/serve.rs`, but a unit test
//! cannot catch a wire-level regression: a guard that is never mounted, a route
//! that is accidentally left open, a banner that names a port nothing binds.
//! This suite starts the real `mn` binary on `serve --port 0`, reads the port it
//! announces on stderr, and speaks raw HTTP/1.1 to it with `TcpStream`.
//!
//! Two refusal codes are deliberate and different:
//!   * 401 Unauthorized — the bearer token is missing, wrong, or a prefix of
//!     the real one;
//!   * 403 Forbidden — the `Host` names something other than this machine.
//!
//! Both are refusals. The Host guard runs first, so a rebound name is rejected
//! even when the caller presents the correct token.
//!
//! Nothing here touches the developer's vault: every server gets an isolated
//! `MEMNOTH_HOME` tempdir, and every child is killed and reaped when its guard
//! drops, pass or fail.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// The binary under test, as cargo built it. `mn` `include!`s the same
/// `main.rs` as `memnoth`, so this is the real server, not a second path.
const BINARY: &str = env!("CARGO_BIN_EXE_mn");

/// A generous startup budget: a loaded CI runner is slow, not wrong.
const START_BUDGET: Duration = Duration::from_secs(25);

/// A distinctive token so a wrong/prefix token cannot accidentally match.
const TOKEN: &str = "serve-auth-regression-9f3c21ab7d";

const LOOPBACK_HOST: &str = "127.0.0.1";

/// A running `mn serve` plus everything needed to clean it up.
struct ServeGuard {
    // Declared first so the child is killed and reaped before the tempdir that
    // holds its state directory is removed.
    child: Option<Child>,
    addr: SocketAddr,
    stderr: Arc<Mutex<String>>,
    _dir: tempfile::TempDir,
}

impl Drop for ServeGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl ServeGuard {
    /// Start a loopback server on an OS-assigned port.
    ///
    /// `token_arg` selects the CLI token source (empty means "use the env or
    /// the file"); `env_token` supplies `MEMNOTH_SERVE_TOKEN` when present.
    fn start(token_arg: &[&str], env_token: Option<&str>) -> Self {
        let dir = tempfile::tempdir().expect("a temp home");
        Self::start_in(dir, &["--host", LOOPBACK_HOST], token_arg, env_token)
    }

    /// Start with no `--host` flag, so the CLI's default bind is exercised.
    fn start_default(token_arg: &[&str], env_token: Option<&str>) -> Self {
        let dir = tempfile::tempdir().expect("a temp home");
        Self::start_in(dir, &[], token_arg, env_token)
    }

    /// Start with an existing temp home (already holding vault data or a
    /// saved token file).
    fn start_in(
        dir: tempfile::TempDir,
        extra_args: &[&str],
        token_arg: &[&str],
        env_token: Option<&str>,
    ) -> Self {
        Self::start_with_env(dir, extra_args, token_arg, env_token, &[])
    }

    fn start_with_env(
        dir: tempfile::TempDir,
        extra_args: &[&str],
        token_arg: &[&str],
        env_token: Option<&str>,
        envs: &[(&str, &str)],
    ) -> Self {
        let mut command = Command::new(BINARY);
        command
            .arg("--trust-folder")
            .arg("serve")
            .args(extra_args)
            .args(["--port", "0"])
            .args(token_arg)
            .current_dir(dir.path())
            .env("MEMNOTH_HOME", dir.path())
            .env_remove("MEMNOTH_VAULT")
            .env_remove("MEMNOTH_GRAPH")
            // Never inherit a token from the test runner: each case controls
            // its own source explicitly, including the "no token" cases.
            .env_remove("MEMNOTH_SERVE_TOKEN")
            .env_remove("MEMNOTH_INCOGNITO")
            .envs(envs.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(value) = env_token {
            command.env("MEMNOTH_SERVE_TOKEN", value);
        }

        let mut child = command
            .spawn()
            .unwrap_or_else(|error| panic!("cannot spawn {BINARY} serve: {error}"));
        let stderr_pipe = child.stderr.take().expect("piped stderr");

        // Drain stderr on a thread. The bound address line is sent over a
        // channel; the thread keeps reading to EOF so the pipe stays open for
        // the life of the process (dropping it early makes the server's next
        // eprintln! fail on a broken pipe before it ever accepts, notably on
        // Windows).
        let captured = Arc::new(Mutex::new(String::new()));
        let thread_captured = Arc::clone(&captured);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut announced = false;
            for line in BufReader::new(stderr_pipe).lines().map_while(Result::ok) {
                {
                    let mut buffer = thread_captured
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    buffer.push_str(&line);
                    buffer.push('\n');
                }
                if announced {
                    continue;
                }
                // The banner is "Server listening on http://HOST:PORT".
                if let Some((_, address)) = line.split_once("http://")
                    && let Ok(address) = address.trim().parse::<SocketAddr>()
                {
                    announced = true;
                    let _ = tx.send(address);
                }
            }
        });

        let addr = rx.recv_timeout(START_BUDGET).unwrap_or_else(|_| {
            panic!(
                "`mn serve --port 0` announced no address within {START_BUDGET:?}; stderr:\n{}",
                Self::read_stderr(&captured)
            )
        });
        assert_ne!(
            addr.port(),
            0,
            "the banner named the requested port 0 instead of the bound port"
        );

        // The banner is printed just after bind, but give the accept loop a
        // bounded chance to come up before the assertions start firing.
        let host_header = addr.to_string();
        let deadline = Instant::now() + START_BUDGET;
        loop {
            if let Some(health) = http_get_at(addr, "/health", Some(&host_header), None)
                && health.status == 200
            {
                break;
            }
            if Instant::now() >= deadline {
                panic!(
                    "nothing answered GET /health on the announced address {addr}; stderr:\n{}",
                    Self::read_stderr(&captured)
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        Self {
            child: Some(child),
            addr,
            stderr: captured,
            _dir: dir,
        }
    }

    fn port(&self) -> u16 {
        self.addr.port()
    }

    fn addr(&self) -> SocketAddr {
        self.addr
    }

    fn home(&self) -> &Path {
        self._dir.path()
    }

    fn stderr(&self) -> String {
        Self::read_stderr(&self.stderr)
    }

    fn read_stderr(captured: &Arc<Mutex<String>>) -> String {
        captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// A parsed HTTP response. `raw` is kept for diagnostics and body assertions.
struct Response {
    status: u16,
    raw: String,
}

impl Response {
    fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    fn body(&self) -> &str {
        self.raw
            .split_once("\r\n\r\n")
            .map(|(_, body)| body)
            .unwrap_or(&self.raw)
    }

    fn header(&self, name: &str) -> Option<String> {
        let head = self
            .raw
            .split_once("\r\n\r\n")
            .map(|(head, _)| head)
            .unwrap_or(&self.raw);
        head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        })
    }
}

/// One raw `GET` to loopback on `port`.
fn http_get(port: u16, path: &str, host: Option<&str>, token: Option<&str>) -> Option<Response> {
    http_get_at(SocketAddr::from(([127, 0, 0, 1], port)), path, host, token)
}

/// One raw `GET` to an explicit address. `host = None` really omits the Host
/// header; `token` is placed verbatim after "Bearer ", which lets a
/// prefix-length token be tested.
fn http_get_at(
    address: SocketAddr,
    path: &str,
    host: Option<&str>,
    token: Option<&str>,
) -> Option<Response> {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(500)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(1000)))
        .ok()?;
    stream
        .set_write_timeout(Some(Duration::from_millis(1000)))
        .ok()?;

    let mut request = format!("GET {path} HTTP/1.1\r\n");
    if let Some(host) = host {
        request.push_str(&format!("Host: {host}\r\n"));
    }
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("Connection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;

    let mut raw = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => raw.extend_from_slice(&chunk[..count]),
            // A deadline or a reset after the headers is still an answer.
            Err(_) => break,
        }
    }
    if raw.is_empty() {
        return None;
    }
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let status = raw
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())?;
    Some(Response { status, raw })
}

#[test]
fn health_is_open_and_every_protected_route_rejects_a_missing_token() {
    let server = ServeGuard::start(&["--token", TOKEN], None);

    let health = http_get(server.port(), "/health", Some(LOOPBACK_HOST), None)
        .unwrap_or_else(|| panic!("GET /health got no response; stderr:\n{}", server.stderr()));
    assert_eq!(
        health.status,
        200,
        "/health must be open; got {}; stderr:\n{}",
        health.status,
        server.stderr()
    );
    assert!(
        health.body().contains("\"status\":\"ok\""),
        "/health did not report ok: {:?}",
        health.body()
    );

    // A representative of each protected family. The auth middleware runs
    // before the handlers, so none of these needs a valid query to be refused.
    for path in [
        "/kg/status",
        "/kg/search?q=x",
        "/vault/asof",
        "/vault/recall?q=x",
        "/vault/history/x",
        "/session/current",
        "/session/list",
        "/session/messages/x",
        "/phone/status",
    ] {
        let response = http_get(server.port(), path, Some(LOOPBACK_HOST), None)
            .unwrap_or_else(|| panic!("GET {path} got no response; stderr:\n{}", server.stderr()));
        assert_eq!(
            response.status,
            401,
            "{path} answered {} without a token; stderr:\n{}",
            response.status,
            server.stderr()
        );
        assert!(
            response.body().contains("unauthorized"),
            "{path} refused without naming the token requirement: {:?}",
            response.body()
        );
    }
}

#[test]
fn a_correct_token_reaches_the_handler_but_wrong_and_prefix_tokens_do_not() {
    let server = ServeGuard::start(&["--token", TOKEN], None);

    let valid = http_get(
        server.port(),
        "/kg/status",
        Some(LOOPBACK_HOST),
        Some(TOKEN),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert!(
        valid.is_success(),
        "a correct token must reach the handler; got {}; stderr:\n{}",
        valid.status,
        server.stderr()
    );

    let wrong = http_get(
        server.port(),
        "/kg/status",
        Some(LOOPBACK_HOST),
        Some("definitely-not-the-serve-token"),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert_eq!(
        wrong.status, 401,
        "a wrong token must be refused; got {}",
        wrong.status
    );

    let prefix = &TOKEN[..TOKEN.len() - 1];
    let truncated = http_get(
        server.port(),
        "/kg/status",
        Some(LOOPBACK_HOST),
        Some(prefix),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert_eq!(
        truncated.status, 401,
        "a prefix of the token must not authenticate; got {}",
        truncated.status
    );

    let extended = format!("{TOKEN}x");
    let longer = http_get(
        server.port(),
        "/kg/status",
        Some(LOOPBACK_HOST),
        Some(&extended),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert_eq!(
        longer.status, 401,
        "a token with an extra byte must not authenticate; got {}",
        longer.status
    );
}

#[test]
fn a_rebound_or_missing_host_is_refused_even_with_a_valid_token() {
    let server = ServeGuard::start(&["--token", TOKEN], None);

    // DNS rebinding: the browser reaches 127.0.0.1, but the Host is the
    // attacker's name. The Host guard runs first and rejects with 403, before
    // the (valid) token is ever considered.
    let rebound = http_get(
        server.port(),
        "/kg/status",
        Some("evil.example"),
        Some(TOKEN),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert_eq!(
        rebound.status,
        403,
        "a rebound Host must be refused even with a valid token; got {}; stderr:\n{}",
        rebound.status,
        server.stderr()
    );
    assert!(
        rebound.body().contains("host not allowed"),
        "the refusal must name the Host guard: {:?}",
        rebound.body()
    );

    // HTTP/1.1 without a Host is refused too — hyper answers 400, or the guard
    // answers 403; either way the protected handler is not reached.
    let no_host = http_get(server.port(), "/kg/status", None, Some(TOKEN)).unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert!(
        (400..500).contains(&no_host.status),
        "a request with no Host must be refused; got {}; stderr:\n{}",
        no_host.status,
        server.stderr()
    );

    // Sanity: the same token with a loopback Host is accepted, so the two
    // refusals above are caused by the Host, not by a dead server.
    let good = http_get(
        server.port(),
        "/kg/status",
        Some(LOOPBACK_HOST),
        Some(TOKEN),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert!(
        good.is_success(),
        "the loopback Host with a valid token must succeed; got {}",
        good.status
    );
}

#[test]
fn the_environment_token_is_accepted_in_place_of_the_flag() {
    let server = ServeGuard::start(&[], Some(TOKEN));

    let valid = http_get(
        server.port(),
        "/kg/status",
        Some(LOOPBACK_HOST),
        Some(TOKEN),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert!(
        valid.is_success(),
        "MEMNOTH_SERVE_TOKEN must authenticate; got {}; stderr:\n{}",
        valid.status,
        server.stderr()
    );

    let missing =
        http_get(server.port(), "/kg/status", Some(LOOPBACK_HOST), None).unwrap_or_else(|| {
            panic!(
                "GET /kg/status got no response; stderr:\n{}",
                server.stderr()
            )
        });
    assert_eq!(
        missing.status, 401,
        "a request with no token must be refused"
    );
}

#[test]
fn the_flag_token_takes_precedence_over_the_environment_token() {
    let env_token = "serve-auth-env-token-77aa9301";
    let server = ServeGuard::start(&["--token", TOKEN], Some(env_token));

    let by_flag = http_get(
        server.port(),
        "/kg/status",
        Some(LOOPBACK_HOST),
        Some(TOKEN),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert!(
        by_flag.is_success(),
        "the --token value must be the one in force; got {}",
        by_flag.status
    );

    let by_env = http_get(
        server.port(),
        "/kg/status",
        Some(LOOPBACK_HOST),
        Some(env_token),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert_eq!(
        by_env.status, 401,
        "the environment token must lose to --token"
    );
}

#[test]
fn the_generated_token_file_is_private_and_is_the_token_in_force() {
    // No --token and no MEMNOTH_SERVE_TOKEN: the server creates the file.
    let server = ServeGuard::start(&[], None);
    let path = server.home().join("serve.token");
    let contents = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "no serve token file at {}; stderr:\n{error}\n{}",
            path.display(),
            server.stderr()
        )
    });
    let token = contents.trim();
    assert!(
        !token.is_empty(),
        "the generated token file must not be empty"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)
            .expect("serve token file metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "the serve token file must be 0600, found {mode:o}"
        );
    }
    #[cfg(not(unix))]
    {
        // Windows has no Unix mode bits; the file inherits the user profile's
        // ACL instead (see docs/cli/security.md §7).
        eprintln!(
            "SKIP: the 0600 token-file assertion is Unix-only; Windows uses the \
             user profile ACL"
        );
    }

    // The token in the file is the one the running server actually accepts,
    // and a request without it is still refused.
    let valid = http_get(
        server.port(),
        "/kg/status",
        Some(LOOPBACK_HOST),
        Some(token),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /kg/status got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert!(
        valid.is_success(),
        "the file token must authenticate; got {}; stderr:\n{}",
        valid.status,
        server.stderr()
    );

    let missing =
        http_get(server.port(), "/kg/status", Some(LOOPBACK_HOST), None).unwrap_or_else(|| {
            panic!(
                "GET /kg/status got no response; stderr:\n{}",
                server.stderr()
            )
        });
    assert_eq!(
        missing.status, 401,
        "a request with no token must be refused even when a token file exists"
    );
}

#[test]
fn default_bind_is_still_loopback() {
    let server = ServeGuard::start_default(&["--token", TOKEN], None);
    assert!(
        server.addr().ip().is_loopback(),
        "serve without --host must bind loopback, got {}",
        server.addr()
    );
    let banner = server.stderr();
    assert!(
        banner.contains("Server listening on http://127.0.0.1:"),
        "default banner must name loopback; stderr:\n{banner}"
    );
}

#[test]
fn phone_page_loads_without_a_token_and_holds_no_data() {
    let dir = tempfile::tempdir().expect("a temp home");
    let seeded = Command::new(BINARY)
        .args([
            "--trust-folder",
            "vault",
            "remember",
            "secret-belief-xyz",
            "the secret body zzzz",
        ])
        .current_dir(dir.path())
        .env("MEMNOTH_HOME", dir.path())
        .env_remove("MEMNOTH_VAULT")
        .env_remove("MEMNOTH_GRAPH")
        .output()
        .expect("seed the temp vault");
    assert!(
        seeded.status.success(),
        "seeding the vault failed: {}",
        String::from_utf8_lossy(&seeded.stderr)
    );

    let server = ServeGuard::start_in(dir, &["--host", LOOPBACK_HOST], &["--token", TOKEN], None);
    let page = http_get(server.port(), "/", Some(LOOPBACK_HOST), None)
        .unwrap_or_else(|| panic!("GET / got no response; stderr:\n{}", server.stderr()));
    assert_eq!(page.status, 200, "the page must load without a token");
    let csp = page.header("content-security-policy").unwrap_or_else(|| {
        panic!(
            "GET / has no Content-Security-Policy header; raw:\n{}",
            page.raw
        )
    });
    assert!(csp.contains("default-src 'none'"), "CSP: {csp}");
    assert!(
        csp.contains("sha256-"),
        "CSP must pin the inline blocks: {csp}"
    );
    assert!(!csp.contains("unsafe-inline"), "CSP: {csp}");

    let body = page.body();
    assert!(body.contains("<!doctype html>"), "page markup missing");
    assert!(
        body.contains("textContent"),
        "page must render with textContent"
    );
    assert!(!body.contains("innerHTML"), "page must never use innerHTML");
    assert!(!body.contains(TOKEN), "page must not carry the token");
    assert!(
        !body.contains("secret-belief-xyz") && !body.contains("the secret body"),
        "page must not carry user data"
    );

    // The page is open; the data routes stay protected.
    let sessions = http_get(server.port(), "/session/list", Some(LOOPBACK_HOST), None)
        .expect("GET /session/list responses");
    assert_eq!(sessions.status, 401);
}

#[test]
fn phone_flag_conflicts_are_cli_usage_errors() {
    for (args, conflict) in [
        (["--phone", "--token", "tok"], "--token"),
        (["--phone", "--host", "127.0.0.1"], "--host"),
    ] {
        let dir = tempfile::tempdir().expect("a temp home");
        let output = Command::new(BINARY)
            .args(["--trust-folder", "serve"])
            .args(args)
            .args(["--port", "0"])
            .current_dir(dir.path())
            .env("MEMNOTH_HOME", dir.path())
            .env_remove("MEMNOTH_VAULT")
            .env_remove("MEMNOTH_GRAPH")
            .env_remove("MEMNOTH_SERVE_TOKEN")
            .output()
            .expect("run mn serve");
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?} must exit with the usage code; stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--phone"), "{args:?}: {stderr}");
        assert!(stderr.contains(conflict), "{args:?}: {stderr}");
    }
}

#[test]
fn history_newest_version_shows_the_corrected_summary() {
    let dir = tempfile::tempdir().expect("a temp home");
    let run = |args: &[&str]| {
        let output = Command::new(BINARY)
            .args(["--trust-folder"])
            .args(args)
            .current_dir(dir.path())
            .env("MEMNOTH_HOME", dir.path())
            .env_remove("MEMNOTH_VAULT")
            .env_remove("MEMNOTH_GRAPH")
            .output()
            .expect("run memnoth");
        assert!(
            output.status.success(),
            "{args:?} failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run(&["vault", "init"]);
    run(&["vault", "remember", "Payments", "uses Stripe"]);
    run(&[
        "vault",
        "correct",
        "Payments",
        "--summary",
        "uses Adyen",
        "--reason",
        "moved",
    ]);

    let server = ServeGuard::start_in(dir, &["--host", LOOPBACK_HOST], &["--token", TOKEN], None);
    let history = http_get(
        server.port(),
        "/vault/history/Payments",
        Some(LOOPBACK_HOST),
        Some(TOKEN),
    )
    .unwrap_or_else(|| {
        panic!(
            "GET /vault/history got no response; stderr:\n{}",
            server.stderr()
        )
    });
    assert_eq!(history.status, 200, "history failed: {}", history.body());
    let parsed: serde_json::Value =
        serde_json::from_str(history.body()).expect("history JSON envelope");
    let versions = parsed["data"]["versions"]
        .as_array()
        .expect("versions array");
    let newest = versions.last().expect("at least one version");
    assert!(
        newest["valid_to"].is_null(),
        "the newest version must be the open one: {newest}"
    );
    assert_eq!(
        newest["summary"],
        serde_json::json!("uses Adyen"),
        "the newest version must show the corrected summary: {newest}"
    );
}

/// A non-loopback bind must ask before exposing the server; with no terminal to
/// ask, it must refuse with a usage error rather than binding silently.
#[test]
fn non_loopback_bind_without_yes_refuses_in_noninteractive_run() {
    let dir = tempfile::tempdir().expect("a temp home");
    let output = Command::new(BINARY)
        .arg("--trust-folder")
        .args([
            "serve", "--host", "0.0.0.0", "--token", "tok", "--port", "0",
        ])
        .current_dir(dir.path())
        .env("MEMNOTH_HOME", dir.path())
        .env_remove("MEMNOTH_VAULT")
        .env_remove("MEMNOTH_GRAPH")
        .env_remove("MEMNOTH_SERVE_TOKEN")
        .env_remove("MEMNOTH_INCOGNITO")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn memnoth serve");
    assert_eq!(
        output.status.code(),
        Some(2),
        "non-interactive exposure refusal must be a usage error: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("cannot ask for confirmation") && stderr.contains("--yes"),
        "stderr must name the refusal and the --yes escape hatch:\n{stderr}"
    );
}

/// Needs a real LAN address and live network access. Run with `--ignored`.
#[test]
#[ignore = "needs a real LAN address and live network access"]
fn phone_mode_binds_lan_and_never_reuses_the_saved_token_file() {
    let dir = tempfile::tempdir().expect("a temp home");
    let saved = "saved-token-must-not-be-reused-7f3a";
    std::fs::write(dir.path().join("serve.token"), format!("{saved}\n"))
        .expect("write saved token file");

    let server = ServeGuard::start_in(dir, &["--phone", "--yes"], &[], None);
    let deadline = Instant::now() + Duration::from_secs(3);
    let banner = loop {
        let text = server.stderr();
        if text.contains("Phone URL:") && text.contains('▀') {
            break text;
        }
        if Instant::now() >= deadline {
            panic!("phone banner or QR code missing; stderr:\n{text}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        banner.contains("plain HTTP"),
        "banner must warn about HTTP:\n{banner}"
    );
    assert!(
        banner.contains("trusted Wi-Fi"),
        "banner must limit use to trusted Wi-Fi:\n{banner}"
    );
    assert!(
        banner.contains("VPN") && banner.contains("wrong"),
        "banner must warn that a VPN can make the address wrong:\n{banner}"
    );

    let url = banner
        .lines()
        .find_map(|line| line.trim().strip_prefix("Phone URL:").map(str::trim))
        .unwrap_or_else(|| panic!("no Phone URL line in stderr:\n{banner}"));
    let (base, token) = url
        .split_once("/#token=")
        .unwrap_or_else(|| panic!("token must be in the URL fragment: {url}"));
    assert!(
        !url.contains("?token="),
        "token must never be in the query string: {url}"
    );
    assert_ne!(token, saved, "--phone must generate a fresh token");
    assert!(!token.is_empty(), "fresh token must not be empty");

    let after =
        std::fs::read_to_string(server.home().join("serve.token")).expect("read saved token file");
    assert_eq!(
        after.trim(),
        saved,
        "--phone must not rewrite the saved token file"
    );

    let addr: SocketAddr = base
        .trim_start_matches("http://")
        .parse()
        .expect("a socket address in the phone URL");
    assert_eq!(addr, server.addr());
    assert!(
        !addr.ip().is_loopback(),
        "--phone must bind a LAN address, got {addr}"
    );
    let host = addr.to_string();
    let fresh = http_get_at(addr, "/session/list", Some(&host), Some(token))
        .expect("a response for the fresh token");
    assert!(
        fresh.is_success(),
        "the fresh phone token must work; got {}",
        fresh.status
    );
    let old = http_get_at(addr, "/session/list", Some(&host), Some(saved))
        .expect("a response for the saved token");
    assert_eq!(
        old.status, 401,
        "the saved token file must not authenticate a --phone server"
    );
    assert!(
        banner.matches('▀').count() > 50,
        "terminal QR code missing from the banner"
    );
}

/// One raw `POST` of a JSON body to loopback.
fn http_post(port: u16, path: &str, token: Option<&str>, body: &str) -> Response {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect(address).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    let auth = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {LOOPBACK_HOST}\r\n{auth}Content-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).expect("send request");
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("no status in {raw:?}"));
    Response { status, raw }
}

fn data(response: &Response) -> serde_json::Value {
    let body: serde_json::Value = serde_json::from_str(response.body())
        .unwrap_or_else(|error| panic!("{error}: {}", response.raw));
    body["data"].clone()
}

/// Write a session file, with a torn last line when `damaged`.
fn write_session(home: &Path, name: &str, rows: &[(&str, &str)], damaged: bool) {
    let dir = home.join("sessions");
    std::fs::create_dir_all(&dir).expect("sessions dir");
    let mut text = format!(
        "{}\n",
        serde_json::json!({ "version": 7, "id": name, "model": "m", "created_ms": 1 })
    );
    for (role, content) in rows {
        let row = serde_json::json!({ "role": role, "content": content, "at_ms": 1 });
        text.push_str(&format!("{row}\n"));
    }
    if damaged {
        text.push_str("{\"role\":\"assis");
    }
    std::fs::write(dir.join(format!("{name}.jsonl")), text).expect("write session");
}

/// A loopback model endpoint. It records each request body and answers after
/// `delay`, with `status` and a fixed reply.
fn fake_model(status: u16, delay: Duration) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&bodies);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
            seen.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&body).into_owned());
            std::thread::sleep(delay);
            let reply = serde_json::json!({
                "choices": [{
                    "message": { "role": "assistant", "content": "four" },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 3, "completion_tokens": 5 }
            })
            .to_string();
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .as_bytes(),
            );
        }
    });
    (url, bodies)
}

fn start_with_prompts(dir: tempfile::TempDir, model_url: &str) -> ServeGuard {
    ServeGuard::start_with_env(
        dir,
        &["--allow-prompts"],
        &["--token", TOKEN],
        None,
        &[
            ("MEMNOTH_PROVIDER", "openai"),
            ("MEMNOTH_API_KEY", "test-key"),
            ("MEMNOTH_MODEL", "fake-model"),
            ("MEMNOTH_PROVIDER_BASE_URL", model_url),
        ],
    )
}

fn send(server: &ServeGuard, chat: Option<&str>, content: &str) -> Response {
    let body = serde_json::json!({ "chat": chat, "content": content }).to_string();
    http_post(server.port(), "/phone/messages", Some(TOKEN), &body)
}

/// Poll a started prompt to its end.
fn finish(server: &ServeGuard, started: &Response) -> serde_json::Value {
    assert_eq!(started.status, 202, "{}", started.raw);
    let path = format!("/phone/turn/{}", data(started)["turn"]);
    let deadline = Instant::now() + START_BUDGET;
    loop {
        let turn = http_get(server.port(), &path, Some(LOOPBACK_HOST), Some(TOKEN))
            .map(|response| data(&response));
        if let Some(turn) = turn
            && turn["running"] == false
        {
            return turn;
        }
        assert!(Instant::now() < deadline, "the prompt never finished");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// The `(role, content)` rows the server returns for a chat.
fn chat_rows(server: &ServeGuard, name: &str) -> Vec<(String, String)> {
    let path = format!("/session/messages/{name}");
    let response = http_get(server.port(), &path, Some(LOOPBACK_HOST), Some(TOKEN)).expect("chat");
    assert_eq!(response.status, 200, "{}", response.raw);
    data(&response)["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|row| {
            let text = |key: &str| row[key].as_str().unwrap_or_default().to_string();
            (text("role"), text("content"))
        })
        .collect()
}

#[test]
fn a_conversation_shows_only_what_was_said_and_survives_damage() {
    let dir = tempfile::tempdir().expect("a temp home");
    let rows = [
        ("system", "private system text"),
        ("user", "hello"),
        ("tool", "API_KEY=private"),
        ("assistant", "hi"),
    ];
    // `list` and `current` are also route names; they must still open.
    for name in ["list", "current"] {
        write_session(dir.path(), name, &rows, false);
    }
    write_session(dir.path(), "torn", &rows, true);
    let server = ServeGuard::start_in(dir, &[], &["--token", TOKEN], None);

    for (name, damaged) in [("list", false), ("current", false), ("torn", true)] {
        let path = format!("/session/messages/{name}");
        let response =
            http_get(server.port(), &path, Some(LOOPBACK_HOST), Some(TOKEN)).expect("chat");
        assert_eq!(response.status, 200, "{name}: {}", response.raw);
        assert!(!response.raw.contains("private"), "{}", response.raw);
        assert_eq!(
            response.header("cache-control").as_deref(),
            Some("no-store")
        );
        let chat = data(&response);
        assert_eq!(chat["messages"].as_array().map(Vec::len), Some(2), "{chat}");
        assert_eq!(chat["hidden"], 2);
        assert_eq!(chat["damaged"], damaged);
    }

    let missing = http_get(
        server.port(),
        "/session/messages/nope",
        Some(LOOPBACK_HOST),
        Some(TOKEN),
    )
    .expect("missing chat");
    assert_eq!(missing.status, 404);
    let home = server.home().display().to_string();
    assert!(!missing.raw.contains(&home), "{}", missing.raw);
}

#[test]
fn prompts_are_refused_unless_the_flag_allows_them() {
    let server = ServeGuard::start(&["--token", TOKEN], None);
    assert_eq!(send(&server, None, "hello").status, 404);
    let status = http_get(
        server.port(),
        "/phone/status",
        Some(LOOPBACK_HOST),
        Some(TOKEN),
    )
    .expect("status");
    assert_eq!(data(&status)["prompts"], false);

    let output = Command::new(BINARY)
        .args(["--trust-folder", "serve", "--port", "0", "--allow-prompts"])
        .env("MEMNOTH_HOME", server.home())
        .env("MEMNOTH_INCOGNITO", "1")
        .output()
        .expect("run serve");
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn a_prompt_is_answered_and_the_chat_can_be_continued() {
    let (url, bodies) = fake_model(200, Duration::ZERO);
    let server = start_with_prompts(tempfile::tempdir().expect("a temp home"), &url);

    let body = r#"{"content":"hello"}"#;
    assert_eq!(
        http_post(server.port(), "/phone/messages", None, body).status,
        401
    );
    assert_eq!(send(&server, None, "  ").status, 400);
    assert_eq!(send(&server, None, &"x".repeat(8_001)).status, 413);
    assert_eq!(send(&server, None, &"x".repeat(70_000)).status, 413);
    assert!(
        bodies.lock().unwrap().is_empty(),
        "no refused prompt is sent"
    );

    let first = finish(&server, &send(&server, None, "what is 2+2?"));
    assert_eq!(first["chat"], "phone-1", "{first}");
    let second = finish(&server, &send(&server, Some("phone-1"), "are you sure?"));
    assert_eq!(second["chat"], "phone-1", "{second}");

    let expected = [
        ("user", "what is 2+2?"),
        ("assistant", "four"),
        ("user", "are you sure?"),
        ("assistant", "four"),
    ]
    .map(|(role, text)| (role.to_string(), text.to_string()));
    assert_eq!(chat_rows(&server, "phone-1"), expected);

    let bodies = bodies.lock().unwrap();
    let last = bodies.last().expect("a model request");
    assert!(last.contains("what is 2+2?"), "history is sent: {last}");
    assert!(last.contains("vault_recall"), "{last}");
    let request: serde_json::Value = serde_json::from_str(last).expect("json request");
    let tools = request["tools"].to_string();
    for tool in ["read_file", "search_text", "edit_file", "run_command"] {
        assert!(!tools.contains(&format!("\"{tool}\"")), "{tool} offered");
    }
}

#[test]
fn a_prompt_to_a_laptop_chat_continues_in_a_copy() {
    let (url, _) = fake_model(200, Duration::ZERO);
    let dir = tempfile::tempdir().expect("a temp home");
    write_session(
        dir.path(),
        "work",
        &[("user", "hello"), ("tool", "output"), ("assistant", "hi")],
        false,
    );
    let file = dir.path().join("sessions/work.jsonl");
    let before = std::fs::read(&file).expect("work chat");
    let server = start_with_prompts(dir, &url);

    let turn = finish(&server, &send(&server, Some("work"), "go on"));
    assert_eq!(turn["chat"], "phone-1", "{turn}");
    assert_eq!(chat_rows(&server, "phone-1").len(), 4);
    assert_eq!(std::fs::read(&file).expect("work chat"), before);

    let turn = finish(&server, &send(&server, Some("nope"), "go on"));
    assert_eq!(turn["error"], "that chat no longer exists");
}

#[test]
fn one_prompt_runs_at_a_time() {
    let (url, _) = fake_model(200, Duration::from_millis(1500));
    let server = start_with_prompts(tempfile::tempdir().expect("a temp home"), &url);
    let first = send(&server, None, "one");
    assert_eq!(send(&server, None, "two").status, 409);
    assert_eq!(finish(&server, &first)["chat"], "phone-1");
    assert_eq!(chat_rows(&server, "phone-1").len(), 2);
    assert_eq!(
        finish(&server, &send(&server, None, "three"))["chat"],
        "phone-2"
    );
}

#[test]
fn a_failed_prompt_reports_the_error_and_saves_nothing() {
    let (url, _) = fake_model(401, Duration::ZERO);
    let server = start_with_prompts(tempfile::tempdir().expect("a temp home"), &url);
    let turn = finish(&server, &send(&server, None, "hello"));
    let error = turn["error"].as_str().expect("an error");
    assert!(error.contains("401"), "{error}");
    assert!(!error.contains("test-key"), "{error}");
    assert!(!server.home().join("sessions/phone-1.jsonl").exists());
}
