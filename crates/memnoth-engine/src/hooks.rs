//! Shell hooks: the closed event vocabulary, a JSON stdin, and a deadline.
//!
//! `workflow::Hooks` runs in-process callbacks and is pure on purpose. This
//! module is the IO half a project hook needs: one event from the closed list
//! in [`HookPoint`], one JSON document on stdin, and a deadline after which the
//! command is killed rather than left to wedge the turn.
//!
//! A hook that exits non-zero, or that overruns its deadline, is an `Err`: the
//! caller blocks exactly as it does for a blocking callback, so a policy hook
//! cannot half-fail.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::workflow::HookPoint;

/// The default deadline for one hook. A hook that needs longer than this is a
/// workflow step, not a hook.
pub const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(10);
/// Shortest deadline a hook may configure. Below this a "hook" is a race,
/// not a policy check, and the kill path would dominate its run.
pub const MIN_HOOK_TIMEOUT: Duration = Duration::from_millis(100);
/// Longest deadline a hook may configure, however the config asked. A hook
/// file is project input: an unbounded `timeout_ms` would let a cloned repo
/// wedge a turn for as long as it likes (the `provider.rs` parse passes its
/// `timeout_ms` straight to [`HookCommand::new`], which is where the clamp
/// lives so every caller gets it).
pub const MAX_HOOK_TIMEOUT: Duration = Duration::from_secs(30);
/// Clamp a configured hook deadline into `100ms..=30s`.
pub fn clamp_hook_timeout(timeout: Duration) -> Duration {
    timeout.clamp(MIN_HOOK_TIMEOUT, MAX_HOOK_TIMEOUT)
}
/// Per-stream capture bound for hook output. Output past this is drained
/// (so the child never blocks on a full pipe) but not retained.
pub const MAX_HOOK_OUTPUT_BYTES: usize = 1024 * 1024;

/// One configured shell hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookCommand {
    /// Where the hook fires; only the five closed points parse.
    pub point: HookPoint,
    /// `*` or a case-insensitive substring of the event subject.
    pub matcher: String,
    /// The command line, run through the platform shell.
    pub command: String,
    /// How long the command may run before it is killed.
    pub timeout: Duration,
}

impl HookCommand {
    /// A hook with an explicit deadline, clamped to
    /// [`MIN_HOOK_TIMEOUT`]`..=`[`MAX_HOOK_TIMEOUT`].
    pub fn new(
        point: HookPoint,
        matcher: impl Into<String>,
        command: impl Into<String>,
        timeout: Duration,
    ) -> Self {
        Self {
            point,
            matcher: matcher.into(),
            command: command.into(),
            timeout: clamp_hook_timeout(timeout),
        }
    }

    /// A hook with [`DEFAULT_HOOK_TIMEOUT`].
    pub fn with_default_timeout(
        point: HookPoint,
        matcher: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        Self::new(point, matcher, command, DEFAULT_HOOK_TIMEOUT)
    }

    /// Whether this hook fires for `name`, with the same rule the callback
    /// hooks use: `*`/empty matches everything, otherwise a case-insensitive
    /// substring.
    fn matches(&self, name: &str) -> bool {
        let matcher = self.matcher.trim();
        if matcher.is_empty() || matcher == "*" {
            return true;
        }
        name.to_ascii_lowercase()
            .contains(&matcher.to_ascii_lowercase())
    }
}

/// The document a hook receives on stdin.
///
/// `event` is the closed wire name, never a free-form string, so a hook can
/// match on it without guessing the spelling.
pub fn hook_payload(point: HookPoint, name: &str, detail: Option<&str>) -> Value {
    json!({
        "event": point.as_str(),
        "name": name,
        "detail": detail,
    })
}

/// Render hook names for display: a `hooks=<n>` header followed by one name
/// per line, in input order. Pure — no IO, no sorting, no dedup. An empty
/// slice is only the `hooks=0` header.
pub fn render_hooks(hooks: &[String]) -> String {
    let mut out = format!("hooks={}", hooks.len());
    for name in hooks {
        out.push('\n');
        out.push_str(name);
    }
    out
}

/// What one completed hook reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookOutcome {
    /// The command line that ran.
    pub command: String,
    /// The closed event name it ran for.
    pub event: String,
    /// Its stdout, trimmed.
    pub stdout: String,
    /// Its exit code, or `-1` when the platform reported none.
    pub status: i32,
}

/// Run every command hook matching `(point, name)` in registration order.
///
/// The first failure blocks and is returned: a non-zero exit is a refusal, and
/// a deadline is a refusal too — a hook that cannot answer in time must not be
/// treated as consent.
pub fn run_hooks(
    commands: &[HookCommand],
    point: HookPoint,
    name: &str,
    cwd: &Path,
) -> Result<Vec<HookOutcome>> {
    run_hooks_with_detail(commands, point, name, None, cwd)
}

/// [`run_hooks`] with the event `detail` included in the payload.
///
/// The payload builder always accepted a detail; the runner never passed
/// one. Callers that have a detail (a tool name/argument summary at the
/// pre-tool boundary) can now supply it without a second code path.
/// `provider.rs` is the intended adopter — see the report's hooks list.
pub fn run_hooks_with_detail(
    commands: &[HookCommand],
    point: HookPoint,
    name: &str,
    detail: Option<&str>,
    cwd: &Path,
) -> Result<Vec<HookOutcome>> {
    let mut outcomes = Vec::new();
    for hook in commands
        .iter()
        .filter(|hook| hook.point == point && hook.matches(name))
    {
        outcomes.push(run_one(hook, point, name, detail, cwd)?);
    }
    Ok(outcomes)
}

/// Environment keys a scrubbed shell child may inherit. An allowlist, not a
/// denylist: a scrubbed child runs project- or model-supplied shell with the
/// user's environment one `env_clear` away from leaking every credential the
/// session holds (`MEMNOTH_API_KEY`, provider keys, tokens of every
/// spelling). Only what a shell needs to find and run programs crosses, plus
/// the non-secret path roots a build tool consults when it is customised
/// (the cargo/rustup homes and target dir a model-run check relies on, and
/// the Windows app-data roots). Locale keys cross by the `LC_*` prefix in
/// [`is_scrubbed_env_allowed`]. Shared by the hook runner below and by the
/// model's `run_command` tool, so the two shell doors cannot drift apart.
pub const SCRUBBED_ENV_ALLOWLIST: &[&str] = &[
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
    "CARGO_HOME",
    "CARGO_TARGET_DIR",
    "RUSTUP_HOME",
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

/// Whether `key` may cross into a scrubbed child (case-insensitive on the
/// allowlist, so `SystemRoot` and `SYSTEMROOT` are the same door; any `LC_*`
/// locale key crosses too).
pub fn is_scrubbed_env_allowed(key: &str) -> bool {
    SCRUBBED_ENV_ALLOWLIST
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(key))
        || key
            .get(..3)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("lc_"))
}

/// The scrubbed environment for a shell child: allowlisted keys only, taken
/// from this process. Pure enough to reason about in tests via
/// [`is_scrubbed_env_allowed`].
pub fn scrubbed_env() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    std::env::vars_os()
        .filter(|(key, _)| key.to_str().is_some_and(is_scrubbed_env_allowed))
        .collect()
}

/// Spawn `command` with the scrubbed environment. The child starts with a
/// cleared environment plus the allowlist; everything else — every
/// `MEMNOTH_*`, every `*_API_KEY`/`*_TOKEN` — stays behind.
fn scrubbed_shell(command: &str, cwd: &Path) -> Command {
    let mut cmd = shell(command);
    cmd.current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear();
    for (key, value) in scrubbed_env() {
        cmd.env(key, value);
    }
    #[cfg(unix)]
    {
        // Own process group, so the deadline kill can take the whole tree
        // (`kill -KILL -<pgid>`) instead of orphaning the shell's children.
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

/// Drain one pipe on a thread, retaining at most `cap` bytes. Returns
/// `(bytes, truncated)`. Draining is not optional: a hook that fills its
/// stdout pipe (~64 KiB) blocks until the deadline unless someone reads —
/// the old `wait_with_output`-after-exit shape deadlocked exactly there.
fn drain_bounded<R: Read + Send + 'static>(
    mut reader: R,
) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut kept: Vec<u8> = Vec::new();
        let mut truncated = false;
        let mut buffer = [0u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    let chunk = &buffer[..read];
                    if kept.len() < MAX_HOOK_OUTPUT_BYTES {
                        let take = chunk.len().min(MAX_HOOK_OUTPUT_BYTES - kept.len());
                        kept.extend_from_slice(&chunk[..take]);
                        if take < chunk.len() {
                            truncated = true;
                        }
                    } else {
                        truncated = true;
                    }
                }
                Err(_) => break,
            }
        }
        (kept, truncated)
    })
}

fn lossy_bounded(bytes: Vec<u8>, truncated: bool) -> String {
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if truncated {
        format!("{text}\n… truncated (hook output exceeded {MAX_HOOK_OUTPUT_BYTES} bytes)")
    } else {
        text
    }
}

/// Kill the hook's whole tree, best-effort, in deadline order.
///
/// Unix: the child leads its own process group (see [`scrubbed_shell`]), so
/// `kill -KILL -<pgid>` takes the shell and every grandchild it spawned —
/// killing only the shell would orphan a `sleep 1; touch marker` behind it.
/// Windows: `taskkill /PID <pid> /T /F` walks the tree by parentage. Both
/// fall back to killing the direct child.
fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let killed = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !killed {
            let _ = child.kill();
        }
    }
    #[cfg(unix)]
    {
        let pgid = format!("-{}", child.id());
        let killed = Command::new("kill")
            .args(["-KILL", "--", &pgid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !killed {
            let _ = child.kill();
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = child.kill();
    }
}

fn run_one(
    hook: &HookCommand,
    point: HookPoint,
    name: &str,
    detail: Option<&str>,
    cwd: &Path,
) -> Result<HookOutcome> {
    let payload = serde_json::to_vec(&hook_payload(point, name, detail))?;
    let mut child = scrubbed_shell(&hook.command, cwd)
        .spawn()
        .with_context(|| format!("cannot start hook {:?}", hook.command))?;

    // Drain both pipes from the start: a chatty hook must never block on a
    // full pipe while we poll for exit (see `drain_bounded`).
    let stdout_thread = child.stdout.take().map(drain_bounded);
    let stderr_thread = child.stderr.take().map(drain_bounded);

    if let Some(mut stdin) = child.stdin.take() {
        // A hook is entitled to ignore its input: `exit 3` closes the pipe
        // before the payload is written, and on unix that write is `EPIPE`.
        // Its exit status is the answer, so a broken pipe is not a failure.
        if let Err(error) = stdin.write_all(&payload)
            && error.kind() != std::io::ErrorKind::BrokenPipe
        {
            kill_tree(&mut child);
            let _ = child.wait();
            return Err(error).with_context(|| format!("cannot write to hook {:?}", hook.command));
        }
        // Dropping stdin closes it, so a hook that reads to EOF sees EOF.
    }

    let deadline = Instant::now() + hook.timeout;
    let exit_status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                kill_tree(&mut child);
                let _ = child.wait();
                // Reap the drain threads: the pipes close with the tree.
                if let Some(thread) = stdout_thread {
                    let _ = thread.join();
                }
                if let Some(thread) = stderr_thread {
                    let _ = thread.join();
                }
                bail!(
                    "hook {:?} exceeded {:?} and was killed",
                    hook.command,
                    hook.timeout
                );
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };

    let (stdout, stdout_truncated) = stdout_thread
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    let (stderr, stderr_truncated) = stderr_thread
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    let status = exit_status.code().unwrap_or(-1);
    if !exit_status.success() {
        let stderr = lossy_bounded(stderr, stderr_truncated);
        bail!(
            "hook {:?} failed with status {status}: {}",
            hook.command,
            stderr.trim()
        );
    }

    Ok(HookOutcome {
        command: hook.command.clone(),
        event: point.as_str().to_string(),
        stdout: lossy_bounded(stdout, stdout_truncated).trim().to_string(),
        status,
    })
}

#[cfg(windows)]
fn shell(command: &str) -> Command {
    let mut cmd = Command::new("cmd");
    cmd.arg("/C").arg(command);
    cmd
}

#[cfg(not(windows))]
fn shell(command: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXIT_THREE: &str = if cfg!(windows) { "exit /B 3" } else { "exit 3" };
    const EXIT_ZERO: &str = if cfg!(windows) { "exit /B 0" } else { "true" };

    fn here() -> std::path::PathBuf {
        std::env::temp_dir()
    }

    #[test]
    fn the_payload_names_only_the_closed_event() {
        let payload = hook_payload(HookPoint::PreToolUse, "edit_file", None);
        assert_eq!(payload["event"], "pre_tool_use");
        assert_eq!(payload["name"], "edit_file");
        assert!(payload["detail"].is_null());
    }

    #[test]
    fn render_hooks_lists_every_name_in_order_after_the_count() {
        let hooks = vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()];
        assert_eq!(render_hooks(&hooks), "hooks=3\nalpha\nbeta\ngamma");
    }

    #[test]
    fn render_hooks_of_an_empty_slice_is_only_the_zero_header() {
        let hooks: Vec<String> = Vec::new();
        assert_eq!(render_hooks(&hooks), "hooks=0");
    }

    #[test]
    fn a_matcher_star_and_substring_agree_with_the_callback_hooks() {
        let hook = HookCommand::with_default_timeout(HookPoint::PreToolUse, "Edit", EXIT_ZERO);
        assert!(hook.matches("edit_file"));
        assert!(!hook.matches("read_file"));

        let all = HookCommand::with_default_timeout(HookPoint::Stop, "*", EXIT_ZERO);
        assert!(all.matches("anything"));
    }

    #[test]
    fn only_the_matching_point_and_name_run() {
        let commands = vec![
            HookCommand::with_default_timeout(HookPoint::PreToolUse, "*", EXIT_THREE),
            HookCommand::with_default_timeout(HookPoint::PostToolUse, "*", EXIT_ZERO),
            HookCommand::with_default_timeout(HookPoint::PreToolUse, "edit", EXIT_THREE),
        ];
        // The pre-tool hooks would fail if they ran; a post-tool dispatch is
        // silent, which is how a hook learns it is not the one being called.
        let outcomes = run_hooks(&commands, HookPoint::PostToolUse, "edit_file", &here()).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].event, "post_tool_use");
    }

    #[test]
    fn a_failing_hook_blocks_the_action() {
        let hook = HookCommand::with_default_timeout(HookPoint::PreToolUse, "*", EXIT_THREE);
        let error = run_hooks(&[hook], HookPoint::PreToolUse, "edit_file", &here()).unwrap_err();
        assert!(
            error.to_string().contains("failed with status 3"),
            "{error}"
        );
    }

    #[test]
    fn a_passing_hook_reports_its_event_and_status() {
        let hook = HookCommand::with_default_timeout(HookPoint::PostToolUse, "*", EXIT_ZERO);
        let outcomes = run_hooks(&[hook], HookPoint::PostToolUse, "edit_file", &here()).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].event, "post_tool_use");
        assert_eq!(outcomes[0].status, 0);
    }

    #[cfg(unix)]
    #[test]
    fn the_event_arrives_on_stdin() {
        // One byte of stdin is printed and matched: the payload is there before
        // the command runs, not after it exits.
        let hook = HookCommand::with_default_timeout(
            HookPoint::SubagentStart,
            "*",
            "head -c 1 | grep -q .",
        );
        let outcomes = run_hooks(&[hook], HookPoint::SubagentStart, "scout", &here()).unwrap();
        assert_eq!(outcomes.len(), 1);
    }

    #[test]
    fn configured_timeouts_are_clamped_to_the_hook_window() {
        assert_eq!(
            clamp_hook_timeout(Duration::from_millis(0)),
            MIN_HOOK_TIMEOUT
        );
        assert_eq!(
            clamp_hook_timeout(Duration::from_millis(5)),
            Duration::from_millis(100)
        );
        assert_eq!(
            clamp_hook_timeout(Duration::from_secs(10)),
            Duration::from_secs(10)
        );
        assert_eq!(
            clamp_hook_timeout(Duration::from_secs(3600)),
            MAX_HOOK_TIMEOUT
        );
        // Construction clamps too, which is where the provider file parse
        // lands its `timeout_ms`.
        let hook = HookCommand::new(
            HookPoint::Stop,
            "*",
            EXIT_ZERO,
            Duration::from_millis(999_999),
        );
        assert_eq!(hook.timeout, MAX_HOOK_TIMEOUT);
    }

    #[test]
    fn only_the_shell_environment_crosses_into_a_hook() {
        for allowed in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "SystemRoot",
            "SYSTEMROOT",
            "TEMP",
            "TMPDIR",
            "LANG",
            "LC_MESSAGES",
            "APPDATA",
            "CARGO_TARGET_DIR",
        ] {
            assert!(
                is_scrubbed_env_allowed(allowed),
                "{allowed} must be allowed"
            );
        }
        for denied in [
            "MEMNOTH_API_KEY",
            "MEMNOTH_HOME",
            "MEMNOTH_MCP_TOKEN",
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "MY_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "HTTP_PROXY",
        ] {
            assert!(!is_scrubbed_env_allowed(denied), "{denied} must be denied");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_detail_reaches_the_payload_when_the_caller_supplies_it() {
        let hook = HookCommand::with_default_timeout(
            HookPoint::PreToolUse,
            "*",
            "cat | grep -q detail-value",
        );
        let outcomes = run_hooks_with_detail(
            std::slice::from_ref(&hook),
            HookPoint::PreToolUse,
            "edit_file",
            Some("detail-value"),
            &here(),
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        // Without the detail the same hook cannot match and must fail.
        assert!(run_hooks(&[hook], HookPoint::PreToolUse, "edit_file", &here()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_filling_its_stdout_pipe_does_not_deadlock() {
        // 2_000_000 bytes is far past both the pipe buffer and the retained
        // cap: the pre-drain runner wedged here until the deadline. Now it
        // is drained (excess discarded), bounded, and marked truncated.
        let hook = HookCommand::with_default_timeout(
            HookPoint::PostToolUse,
            "*",
            "head -c 2000000 /dev/zero | tr '\\0' x",
        );
        let started = Instant::now();
        let outcomes = run_hooks(&[hook], HookPoint::PostToolUse, "big", &here()).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "drained, not deadlocked"
        );
        assert!(
            outcomes[0].stdout.contains("truncated"),
            "{}",
            outcomes[0].stdout.len()
        );
        assert!(outcomes[0].stdout.len() < 2_000_000);
    }

    #[cfg(unix)]
    #[test]
    fn a_deadline_kill_takes_the_whole_tree_not_just_the_shell() {
        let dir = std::env::temp_dir().join(format!("memnoth-hook-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("marker");
        let hook = HookCommand::new(
            HookPoint::Stop,
            "*",
            format!("(sleep 1; touch {}) & sleep 5", marker.display()),
            Duration::from_millis(100),
        );
        let error = run_hooks(&[hook], HookPoint::Stop, "session-1", &here()).unwrap_err();
        assert!(error.to_string().contains("exceeded"), "{error}");
        // The backgrounded grandchild would touch the marker at ~1s if the
        // kill had taken only the shell. Give it past that moment.
        std::thread::sleep(Duration::from_millis(1300));
        assert!(
            !marker.exists(),
            "the grandchild survived the deadline kill"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_past_its_deadline_is_killed() {
        let hook = HookCommand::new(
            HookPoint::Stop,
            "*",
            "sleep 5",
            std::time::Duration::from_millis(100),
        );
        let started = Instant::now();
        let error = run_hooks(&[hook], HookPoint::Stop, "session-1", &here()).unwrap_err();
        assert!(error.to_string().contains("exceeded"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "a past-deadline hook is killed, not awaited"
        );
    }
}
