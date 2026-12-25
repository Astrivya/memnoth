//! Removing a person is destructive, so it asks first.
//!
//! `mn teams remove-member` and `mn org remove-member` used to send the DELETE
//! as soon as they parsed, with no `--dry-run`, no `--yes` and no question.
//! These tests pin the contract CONTRIBUTING.md rule 6 states for every
//! destructive verb: print the change, honour `--dry-run`, confirm
//! interactively, accept `--yes`, and refuse when nobody can answer.
//!
//! The plane is a loopback endpoint bound by the test. It records every request
//! line, so "nothing was removed" is proved by the absence of a `DELETE`, not by
//! a message. No real account, member or production resource is touched.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_memnoth")
}

/// A throwaway home, an explicit fake key and a loopback plane. `--json` is
/// always on, because a script is the caller that cannot answer a prompt.
fn run_against(home: &Path, base: &str, args: &[&str]) -> Output {
    Command::new(binary())
        .arg("--json")
        .args(args)
        .env("MEMNOTH_HOME", home)
        .env("MEMNOTH_API_KEY", "qa-phase10-fake-key")
        .env("MEMNOTH_CLOUD_URL", base)
        .env_remove("MEMNOTH_VAULT")
        .env_remove("MEMNOTH_GRAPH")
        .stdin(Stdio::null())
        .output()
        .expect("run memnoth")
}

fn run_text(home: &Path, base: &str, args: &[&str]) -> Output {
    Command::new(binary())
        .args(args)
        .env("MEMNOTH_HOME", home)
        .env("MEMNOTH_API_KEY", "qa-phase10-fake-key")
        .env("MEMNOTH_CLOUD_URL", base)
        .env_remove("MEMNOTH_VAULT")
        .env_remove("MEMNOTH_GRAPH")
        .stdin(Stdio::null())
        .output()
        .expect("run memnoth")
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn stdout_json(out: &Output, label: &str) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|error| {
        panic!(
            "{label}: stdout was not JSON ({error}):\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn stderr_json(out: &Output, label: &str) -> Value {
    serde_json::from_slice(&out.stderr).unwrap_or_else(|error| {
        panic!(
            "{label}: stderr was not JSON ({error}):\n{}\nstdout:\n{}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

fn text_of(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

// ── loopback plane ──────────────────────────────────────────────────────────

struct Plane {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Plane {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&requests);
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let read = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]).into_owned();
                let request_line = request.lines().next().unwrap_or("").to_string();
                seen.lock().unwrap().push(request_line.clone());
                let (status, body) = route(&request_line);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        Self {
            base: format!("http://{addr}/api/v1"),
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn total_requests(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn deletes(&self) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("DELETE "))
            .count()
    }

    fn hits(&self, needle: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.contains(needle))
            .count()
    }
}

impl Drop for Plane {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // `base` carries the `/api/v1` path, which is not a socket address.
        let authority = self
            .base
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or("");
        let _ = TcpStream::connect(authority);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Synthetic fixtures only: invented ids and emails.
fn team_detail(members: &[(&str, &str)]) -> Value {
    json!({
        "team": {
            "id": TEAM_ID,
            "name": "Alpha",
            "project_count": 1,
            "member_count": members.len(),
            "is_member": true,
            "can_manage": true,
            "created_by": OTHER_ID,
            "created_by_email": "owner@example.invalid",
            "created_at": "2026-01-01T00:00:00Z"
        },
        "members": members
            .iter()
            .map(|(user_id, email)| json!({
                "user_id": user_id,
                "email": email,
                "name": "Synthetic Example",
                "org_role": "member"
            }))
            .collect::<Vec<_>>(),
        "projects": [],
        "can_manage": true
    })
}

fn route(request_line: &str) -> (&'static str, String) {
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let path = target.split_once('?').map_or(target, |(path, _)| path);

    let team = team_path();
    let member = team_member_path();
    let org_member = org_member_path();

    if method == "GET" && path == team {
        return (
            "200 OK",
            team_detail(&[
                (MEMBER_ID, "beta@example.invalid"),
                (OTHER_ID, "gamma@example.invalid"),
            ])
            .to_string(),
        );
    }
    if method == "DELETE" && path == member {
        return (
            "200 OK",
            team_detail(&[(OTHER_ID, "gamma@example.invalid")]).to_string(),
        );
    }
    if method == "DELETE" && path == org_member {
        return ("200 OK", json!({ "ok": true }).to_string());
    }
    (
        "404 Not Found",
        json!({ "error": "unrecognised path" }).to_string(),
    )
}

// ── synthetic identities ────────────────────────────────────────────────────
//
// The client validates path ids as UUIDs before it builds a URL, so a friendly
// slug would be refused locally and prove nothing about the wire.
const TEAM_ID: &str = "11111111-1111-4111-8111-111111111111";
const MEMBER_ID: &str = "22222222-2222-4222-8222-222222222222";
const OTHER_ID: &str = "33333333-3333-4333-8333-333333333333";

fn team_path() -> String {
    format!("/api/v1/teams/{TEAM_ID}")
}

fn team_member_path() -> String {
    format!("/api/v1/teams/{TEAM_ID}/members/{MEMBER_ID}")
}

fn org_member_path() -> String {
    format!("/api/v1/orgs/members/{MEMBER_ID}")
}

fn scratch_home(dir: &Path) -> std::path::PathBuf {
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    home
}

// ── teams remove-member ─────────────────────────────────────────────────────

#[test]
fn teams_remove_member_refuses_without_a_terminal_and_sends_nothing() {
    let plane = Plane::start();
    let dir = tempfile::tempdir().unwrap();
    let home = scratch_home(dir.path());

    let out = run_against(
        &home,
        &plane.base,
        &["teams", "remove-member", TEAM_ID, MEMBER_ID],
    );

    assert_eq!(code(&out), 2, "a refusal is usage: {}", text_of(&out));
    let error = stderr_json(&out, "refusal");
    assert_eq!(error["ok"], false);
    assert_eq!(error["code"], 2);
    assert!(
        error["fix"]
            .as_str()
            .is_some_and(|fix| fix.contains("--yes")),
        "the refusal must name the flag that resolves it: {error}"
    );
    assert!(
        error["error"]
            .as_str()
            .is_some_and(|message| message.contains("confirmation")),
        "the refusal must say what it could not ask: {error}"
    );
    assert_eq!(plane.deletes(), 0, "an unconfirmed removal sent a DELETE");
    assert_eq!(
        plane.total_requests(),
        0,
        "an unconfirmed removal reached the plane at all"
    );
}

#[test]
fn teams_remove_member_dry_run_names_the_target_and_sends_nothing() {
    let plane = Plane::start();
    let dir = tempfile::tempdir().unwrap();
    let home = scratch_home(dir.path());

    let out = run_against(
        &home,
        &plane.base,
        &["teams", "remove-member", TEAM_ID, MEMBER_ID, "--dry-run"],
    );

    assert_eq!(code(&out), 0, "dry run is a success: {}", text_of(&out));
    let value = stdout_json(&out, "dry run");
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "teams.remove_member");
    assert_eq!(value["data"]["dry_run"], true);
    assert_eq!(value["data"]["would_remove"], true);
    assert_eq!(value["data"]["id"], TEAM_ID);
    assert_eq!(value["data"]["user_id"], MEMBER_ID);
    // The human text is only printed without --json.
    let text_out = run_text(
        &home,
        &plane.base,
        &["teams", "remove-member", TEAM_ID, MEMBER_ID, "--dry-run"],
    );
    assert_eq!(code(&text_out), 0, "{}", text_of(&text_out));
    let text = text_of(&text_out);
    assert!(text.contains(TEAM_ID), "the subject is not named: {text}");
    assert!(text.contains(MEMBER_ID), "the subject is not named: {text}");
    assert!(text.contains("Nothing was removed"), "{text}");

    assert_eq!(plane.deletes(), 0, "a dry run sent a DELETE");
    assert_eq!(
        plane.total_requests(),
        0,
        "a dry run must not reach the plane at all: {:?}",
        plane.requests.lock().unwrap()
    );
}

#[test]
fn teams_remove_member_with_yes_sends_exactly_one_delete() {
    let plane = Plane::start();
    let dir = tempfile::tempdir().unwrap();
    let home = scratch_home(dir.path());

    let out = run_against(
        &home,
        &plane.base,
        &["teams", "remove-member", TEAM_ID, MEMBER_ID, "--yes"],
    );

    assert_eq!(code(&out), 0, "removal failed: {}", text_of(&out));
    let value = stdout_json(&out, "removal");
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "teams.remove_member");
    // The pre-existing shape still answers the same question.
    assert_eq!(value["data"]["team"]["id"], TEAM_ID);
    assert_eq!(value["data"]["members"].as_array().unwrap().len(), 1);
    assert_eq!(value["data"]["can_manage"], true);

    assert_eq!(plane.deletes(), 1, "expected one DELETE");
    assert_eq!(
        plane.hits(&format!("DELETE {}", team_member_path())),
        1,
        "the DELETE must name the intended member: {:?}",
        plane.requests.lock().unwrap()
    );
}

#[test]
fn teams_remove_member_needs_both_ids_before_any_request() {
    let plane = Plane::start();
    let dir = tempfile::tempdir().unwrap();
    let home = scratch_home(dir.path());

    let out = run_against(
        &home,
        &plane.base,
        &["teams", "remove-member", TEAM_ID, "--yes"],
    );

    assert_eq!(code(&out), 2, "a missing id is usage: {}", text_of(&out));
    assert_eq!(plane.total_requests(), 0, "a usage error reached the plane");
}

// ── org remove-member ───────────────────────────────────────────────────────

#[test]
fn org_remove_member_refuses_without_a_terminal_and_sends_nothing() {
    let plane = Plane::start();
    let dir = tempfile::tempdir().unwrap();
    let home = scratch_home(dir.path());

    let out = run_against(&home, &plane.base, &["org", "remove-member", MEMBER_ID]);

    assert_eq!(code(&out), 2, "a refusal is usage: {}", text_of(&out));
    let error = stderr_json(&out, "refusal");
    assert_eq!(error["ok"], false);
    assert_eq!(error["code"], 2);
    assert!(
        error["fix"]
            .as_str()
            .is_some_and(|fix| fix.contains("--yes")),
        "the refusal must name the flag that resolves it: {error}"
    );
    assert_eq!(plane.deletes(), 0, "an unconfirmed removal sent a DELETE");
    assert_eq!(
        plane.total_requests(),
        0,
        "an unconfirmed removal reached the plane at all"
    );
}

#[test]
fn org_remove_member_dry_run_states_the_grants_and_keys_and_sends_nothing() {
    let plane = Plane::start();
    let dir = tempfile::tempdir().unwrap();
    let home = scratch_home(dir.path());

    let out = run_against(
        &home,
        &plane.base,
        &["org", "remove-member", MEMBER_ID, "--dry-run"],
    );

    assert_eq!(code(&out), 0, "dry run is a success: {}", text_of(&out));
    let value = stdout_json(&out, "dry run");
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "org.remove_member");
    assert_eq!(value["data"]["dry_run"], true);
    assert_eq!(value["data"]["would_remove"], true);
    assert_eq!(value["data"]["user_id"], MEMBER_ID);
    let text_out = run_text(
        &home,
        &plane.base,
        &["org", "remove-member", MEMBER_ID, "--dry-run"],
    );
    assert_eq!(code(&text_out), 0, "{}", text_of(&text_out));
    let text = text_of(&text_out);
    assert!(
        text.contains("project grants") && text.contains("API keys"),
        "a dry run must state the consequences: {text}"
    );
    assert!(text.contains("Nothing was removed"), "{text}");
    assert_eq!(plane.deletes(), 0, "a dry run sent a DELETE");
    assert_eq!(
        plane.total_requests(),
        0,
        "a dry run must not reach the plane at all"
    );
}

#[test]
fn org_remove_member_with_yes_sends_exactly_one_delete() {
    let plane = Plane::start();
    let dir = tempfile::tempdir().unwrap();
    let home = scratch_home(dir.path());

    let out = run_against(
        &home,
        &plane.base,
        &["org", "remove-member", MEMBER_ID, "--yes"],
    );

    assert_eq!(code(&out), 0, "removal failed: {}", text_of(&out));
    let value = stdout_json(&out, "removal");
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "org.remove_member");
    // The pre-existing key still answers the same question.
    assert_eq!(value["data"]["removed"]["user_id"], MEMBER_ID);

    assert_eq!(plane.deletes(), 1, "expected one DELETE");
    assert_eq!(
        plane.hits(&format!("DELETE {}", org_member_path())),
        1,
        "the DELETE must name the intended member: {:?}",
        plane.requests.lock().unwrap()
    );
}

#[test]
fn org_remove_member_needs_a_user_id_before_any_request() {
    let plane = Plane::start();
    let dir = tempfile::tempdir().unwrap();
    let home = scratch_home(dir.path());

    let out = run_against(&home, &plane.base, &["org", "remove-member", "--yes"]);

    assert_eq!(code(&out), 2, "a missing id is usage: {}", text_of(&out));
    assert_eq!(plane.total_requests(), 0, "a usage error reached the plane");
}
