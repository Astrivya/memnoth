//! Issue #92: `mn cloud sync` retried the same session every ~100 ms after
//! HTTP 503 and never returned. These tests drive the real binary against a
//! loopback control plane that records each request timestamp.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;

const EXPECTED_ATTEMPTS: usize = 4; // initial attempt + MAX_SYNC_RETRIES (3)

struct FakeCloud {
    base_url: String,
    requests: Arc<Mutex<Vec<Instant>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeCloud {
    /// Answer each request with the next status; once the list is exhausted,
    /// answer 503 so a regression that retries more times is still observable.
    fn start(statuses: Vec<u16>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let port = listener.local_addr().expect("local addr").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let request_log = Arc::clone(&requests);
        let stop_flag = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            let mut index = 0usize;
            while !stop_flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // The listener is non-blocking so the loop can poll the
                        // stop flag; explicitly put each accepted stream back
                        // into blocking mode. Windows can inherit the listener
                        // mode, otherwise a partial request is answered early
                        // and the client retries as a network error.
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        read_request(&mut stream);
                        request_log.lock().unwrap().push(Instant::now());
                        let status = statuses.get(index).copied().unwrap_or(503);
                        index += 1;
                        respond(&mut stream, status);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{port}"),
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn timestamps(&self) -> Vec<Instant> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for FakeCloud {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn respond(stream: &mut TcpStream, status: u16) {
    let (reason, body) = match status {
        200 => ("OK", r#"{"ok":true}"#),
        429 => ("Too Many Requests", r#"{"error":"slow down"}"#),
        503 => ("Service Unavailable", r#"{"error":"Service unavailable"}"#),
        _ => ("Error", r#"{"error":"unexpected"}"#),
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn read_request(stream: &mut TcpStream) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
    }
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
}

struct CliRun {
    success: bool,
    stdout: String,
    stderr: String,
    elapsed: Duration,
}

fn seed_home(home: &Path) {
    let sessions = home.join("sessions");
    std::fs::create_dir_all(&sessions).expect("sessions dir");
    std::fs::write(
        sessions.join("proof.jsonl"),
        "{\"version\":1,\"id\":\"proof-session\",\"model\":\"test\",\"created_ms\":1700000000000}\n",
    )
    .expect("seed session");
}

fn run_cloud_sync(home: &Path, base_url: &str) -> CliRun {
    let mut child = Command::new(env!("CARGO_BIN_EXE_memnoth"))
        .arg("--trust-folder")
        .args(["--json", "cloud", "sync"])
        .current_dir(home)
        .env("MEMNOTH_HOME", home)
        .env("MEMNOTH_CLOUD_URL", base_url)
        .env("MEMNOTH_API_KEY", "dummy-local-test-key")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .env_remove("ALL_PROXY")
        .env_remove("http_proxy")
        .env_remove("https_proxy")
        .env_remove("all_proxy")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn memnoth");

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait child") {
            break status;
        }
        if started.elapsed() > Duration::from_secs(25) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("`mn cloud sync` did not return within 25s; it is still retrying in a loop");
        }
        thread::sleep(Duration::from_millis(25));
    };

    let mut stdout = String::new();
    let mut stderr = String::new();
    child
        .stdout
        .take()
        .expect("stdout")
        .read_to_string(&mut stdout)
        .expect("read stdout");
    child
        .stderr
        .take()
        .expect("stderr")
        .read_to_string(&mut stderr)
        .expect("read stderr");

    CliRun {
        success: status.success(),
        stdout,
        stderr,
        elapsed: started.elapsed(),
    }
}

fn parse_envelope(run: &CliRun) -> Value {
    serde_json::from_str(&run.stdout).unwrap_or_else(|error| {
        panic!(
            "stdout must be one JSON envelope: {error}\nstdout: {}\nstderr: {}",
            run.stdout, run.stderr
        )
    })
}

fn queue_lines(home: &Path) -> Vec<Value> {
    let path = home.join("sync_queue").join("queue.jsonl");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("valid queue row"))
        .collect()
}

#[test]
fn repeated_503_backs_off_then_leaves_the_session_queued_and_returns() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().join("home");
    seed_home(&home);
    let cloud = FakeCloud::start(Vec::new());

    let run = run_cloud_sync(&home, &cloud.base_url);
    let times = cloud.timestamps();

    assert!(
        run.success,
        "pending sync should return success: {}",
        run.stderr
    );
    assert!(
        run.elapsed < Duration::from_secs(25),
        "sync hung for {:?}",
        run.elapsed
    );
    assert_eq!(times.len(), EXPECTED_ATTEMPTS, "bounded retry attempts");
    let gaps: Vec<Duration> = times.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(
        gaps[0] >= Duration::from_millis(1500),
        "first retry waited {:?}",
        gaps[0]
    );
    assert!(
        gaps[1] >= Duration::from_millis(3500),
        "second retry waited {:?}",
        gaps[1]
    );
    assert!(
        gaps[2] >= Duration::from_millis(7500),
        "third retry waited {:?}",
        gaps[2]
    );

    let envelope = parse_envelope(&run);
    assert_eq!(envelope["ok"], true);
    let data = &envelope["data"];
    assert_eq!(data["succeeded"], 0);
    assert_eq!(data["failed"], 1);
    assert_eq!(data["retries"], 3);
    assert_eq!(data["pending"], true);
    assert_eq!(data["pending_items"], 1);
    assert!(
        data["errors"][0]
            .as_str()
            .is_some_and(|error| error.contains("503")),
        "error should name the status: {}",
        data["errors"]
    );
    assert!(
        run.stdout.contains("pending"),
        "outcome must tell the user the upload is pending: {}",
        run.stdout
    );
    assert!(
        run.stderr.contains("retrying in 2s (attempt 1/3)"),
        "stderr must report retries: {}",
        run.stderr
    );

    let queued = queue_lines(&home);
    assert_eq!(queued.len(), 1, "failed session must stay queued");
    assert_eq!(queued[0]["item"]["id"], "proof-session");
    assert_eq!(queued[0]["attempts"], EXPECTED_ATTEMPTS);
    assert!(
        queued[0]["last_error"]
            .as_str()
            .is_some_and(|error| error.contains("503"))
    );
}

#[test]
fn transient_503_then_success_returns_after_backoff_and_clears_the_queue() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().join("home");
    seed_home(&home);
    let cloud = FakeCloud::start(vec![503, 200]);

    let run = run_cloud_sync(&home, &cloud.base_url);
    let times = cloud.timestamps();

    assert!(run.success, "sync failed: {}", run.stderr);
    assert_eq!(times.len(), 2, "one failure then one success");
    let gap = times[1] - times[0];
    assert!(
        gap >= Duration::from_millis(1500),
        "retry waited only {:?}",
        gap
    );
    assert!(
        run.stderr.contains("retrying in 2s (attempt 1/3)"),
        "stderr must report the retry: {}",
        run.stderr
    );

    let envelope = parse_envelope(&run);
    assert_eq!(envelope["ok"], true);
    let data = &envelope["data"];
    assert_eq!(data["succeeded"], 1);
    assert_eq!(data["failed"], 0);
    assert_eq!(data["retries"], 1);
    assert_eq!(data["pending"], false);
    assert_eq!(data["pending_items"], 0);
    assert!(
        queue_lines(&home).is_empty(),
        "delivered item leaves the queue"
    );
}
