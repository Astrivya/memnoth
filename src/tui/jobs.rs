//! Background jobs for the session rail.
//!
//! A job is a real child process, not a progress bar that never moves. The
//! session starts it with the same shell it uses for `!cmd`, keeps reading its
//! output on two threads, and polls the child on the frame tick. Nothing here
//! blocks the UI: `start` returns as soon as the process exists, and `poll`
//! only calls the non-blocking `try_wait`.
//!
//! The command is not passed through the sandbox rules. That is deliberate and
//! narrow: `/tasks` is for work the person explicitly asked to run in the
//! background, and the rail shows the exact command line next to its output.
//! `!cmd`, which runs in the foreground, still goes through the rule set.

use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Shared handle to the session's background runs. The TUI and the agent
/// toolbox hold clones of the same Arc, so a server started by a tool call is
/// the same job the Work deck shows and can stop.
pub type JobsHandle = Arc<Mutex<Jobs>>;

/// How many output lines one job keeps. Enough to read a failure, bounded so a
/// chatty job cannot grow the session without limit.
const KEPT_LINES: usize = 500;

/// The platform shell that runs one command line.
///
/// The same pair `!cmd` uses, so an unconfined job and an unconfined passthrough
/// fail in the same way on the same machine.
pub fn shell_argv(command: &str) -> (String, Vec<String>) {
    if cfg!(target_os = "windows") {
        (
            "cmd".to_string(),
            vec!["/C".to_string(), command.to_string()],
        )
    } else {
        (
            "sh".to_string(),
            vec!["-c".to_string(), command.to_string()],
        )
    }
}

/// Where a job is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl JobStatus {
    /// The word the rail and `/tasks status` print.
    pub fn label(self) -> &'static str {
        match self {
            JobStatus::Running => "running",
            JobStatus::Completed => "done",
            JobStatus::Failed => "failed",
            JobStatus::Cancelled => "cancelled",
        }
    }

    /// Whether the job can still be cancelled.
    pub fn is_live(self) -> bool {
        matches!(self, JobStatus::Running)
    }
}

/// One background process and the output collected from it.
#[derive(Debug)]
pub struct Job {
    pub id: String,
    pub command: String,
    pub status: JobStatus,
    pub started_at: String,
    pub exit: Option<i32>,
    lines: Arc<Mutex<VecDeque<String>>>,
    child: Option<Child>,
    _readers: Vec<JoinHandle<()>>,
    cancelled: bool,
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
    scrubbed: bool,
}

impl Job {
    /// The most recent `limit` lines across any live jobs, oldest first.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(|child| child.id())
    }

    /// The last `limit` lines, oldest first.
    pub fn tail(&self, limit: usize) -> Vec<String> {
        let lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        let skip = lines.len().saturating_sub(limit);
        lines.iter().skip(skip).cloned().collect()
    }
}

/// The session's jobs, newest last.
#[derive(Debug, Default)]
pub struct Jobs {
    next_id: u32,
    items: Vec<Job>,
    /// Incremented whenever a job starts, is cancelled, or changes status.
    /// Callers that cache observations of workspace state compare it to know
    /// a background run changed something since the observation.
    revision: u64,
}

impl Drop for Jobs {
    fn drop(&mut self) {
        // Last owner leaving (TUI exit or end of a headless run) must not
        // leave dev servers or shells running in the background.
        let live: Vec<String> = self
            .items
            .iter()
            .filter(|job| job.status.is_live() || job.child.is_some())
            .map(|job| job.id.clone())
            .collect();
        for id in live {
            let _ = self.cancel(&id);
        }
    }
}

impl Jobs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a command in the workspace root and return its job id.
    ///
    /// The argv is decided by the caller, not here: `!cmd` and `/tasks` run the
    /// same policy and the same confinement, and a job that built its own shell
    /// line would be the one process on screen that skipped both.
    pub fn start_with(
        &mut self,
        program: &str,
        args: &[String],
        command: &str,
        cwd: &Path,
    ) -> Result<String> {
        self.start_program(program, args, command, cwd, false)
    }

    /// Start an agent-owned command with the scrubbed environment: no
    /// `*_API_KEY`, `*_TOKEN` or `MEMNOTH_*` crosses into the child.
    pub fn start_scrubbed(
        &mut self,
        program: &str,
        args: &[String],
        command: &str,
        cwd: &Path,
    ) -> Result<String> {
        self.start_program(program, args, command, cwd, true)
    }

    fn start_program(
        &mut self,
        program: &str,
        args: &[String],
        command: &str,
        cwd: &Path,
        scrubbed: bool,
    ) -> Result<String> {
        let mut builder = Command::new(program);
        builder.args(args);
        if scrubbed {
            builder.env_clear();
            for (key, value) in memnoth_engine::hooks::scrubbed_env() {
                builder.env(key, value);
            }
        }
        self.start_builder(&mut builder, program, args, command, cwd, scrubbed)
    }

    /// Restart a job with its original program, arguments, cwd and env policy.
    pub fn restart(&mut self, id: &str) -> Result<String> {
        let Some(job) = self.items.iter().find(|job| job.id == id) else {
            anyhow::bail!("no job {id}");
        };
        let program = job.program.clone();
        let args = job.args.clone();
        let command = job.command.clone();
        let cwd = job.cwd.clone();
        let scrubbed = job.scrubbed;
        if job.status.is_live() {
            let _ = self.cancel(id)?;
        }
        self.start_program(&program, &args, &command, &cwd, scrubbed)
    }

    fn start_builder(
        &mut self,
        builder: &mut Command,
        program: &str,
        args: &[String],
        command: &str,
        cwd: &Path,
        scrubbed: bool,
    ) -> Result<String> {
        let command = command.trim();
        if command.is_empty() {
            anyhow::bail!("nothing to run");
        }
        self.next_id += 1;
        let id = format!("job-{}", self.next_id);

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            builder.process_group(0);
        }
        let mut child = builder
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("cannot start {command} in {}", cwd.display()))?;

        let lines = Arc::new(Mutex::new(VecDeque::new()));
        let mut readers = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            readers.push(read_lines(stdout, Arc::clone(&lines), false));
        }
        if let Some(stderr) = child.stderr.take() {
            readers.push(read_lines(stderr, Arc::clone(&lines), true));
        }

        self.items.push(Job {
            id: id.clone(),
            command: command.to_string(),
            status: JobStatus::Running,
            started_at: chrono::Local::now().format("%H:%M:%S").to_string(),
            exit: None,
            lines,
            child: Some(child),
            _readers: readers,
            cancelled: false,
            program: program.to_string(),
            args: args.to_vec(),
            cwd: cwd.to_path_buf(),
            scrubbed,
        });
        self.revision = self.revision.wrapping_add(1);
        Ok(id)
    }

    /// Start a command through the platform shell.
    ///
    /// Kept for the tests and for any caller with no plan in hand; the session
    /// uses [`Jobs::start_with`] so the command is the one the policy decided.
    pub fn start(&mut self, command: &str, cwd: &Path) -> Result<String> {
        let (program, args) = shell_argv(command);
        self.start_with(&program, &args, command, cwd)
    }

    /// Reap finished children. Reader threads finish on EOF off the UI thread
    /// and must never be joined while the session is live.
    pub fn poll(&mut self) {
        let mut changed = false;
        for job in &mut self.items {
            // A cancelled job is no longer live but still owns a child that has
            // to be reaped, so the presence of the child decides, not status.
            if !job.status.is_live() && job.child.is_none() {
                continue;
            }
            let Some(child) = job.child.as_mut() else {
                continue;
            };
            match child.try_wait() {
                Ok(Some(status)) => {
                    job.exit = status.code();
                    if !job.cancelled {
                        job.status = if status.success() {
                            JobStatus::Completed
                        } else {
                            JobStatus::Failed
                        };
                    }
                    job.child = None;
                    changed = true;
                }
                Ok(None) => {}
                Err(_) => {
                    if !job.cancelled {
                        job.status = JobStatus::Failed;
                    }
                    job.child = None;
                    changed = true;
                }
            }
        }
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Kill a running job. Returns whether there was a live job with that id.
    pub fn cancel(&mut self, id: &str) -> Result<bool> {
        let Some(job) = self.items.iter_mut().find(|job| job.id == id) else {
            anyhow::bail!("no job {id}");
        };
        if !job.status.is_live() {
            return Ok(false);
        }
        if let Some(child) = job.child.as_mut() {
            // On Windows the shell is the parent of the real work; killing only
            // the shell leaves the grandchild holding the output pipes open.
            #[cfg(target_os = "windows")]
            {
                let pid = child.id().to_string();
                let _ = std::process::Command::new("taskkill")
                    .args(["/PID", &pid, "/T", "/F"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            #[cfg(unix)]
            {
                // Every job is spawned in its own process group (pgid == child
                // pid), so killing the group reaches the real server under sh.
                let pid = child.id().to_string();
                let _ = std::process::Command::new("sh")
                    .args(["-c", &format!("kill -KILL -{pid} 2>/dev/null")])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            if let Err(error) = child.kill() {
                // `taskkill` above may already have ended it; that is success.
                if error.kind() != std::io::ErrorKind::InvalidInput {
                    return Err(error).with_context(|| format!("cannot stop {}", job.command));
                }
            }
        }
        job.cancelled = true;
        job.status = JobStatus::Cancelled;
        self.revision = self.revision.wrapping_add(1);
        Ok(true)
    }

    /// Monotonic change counter for background activity.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether any background job still has a live child.
    pub fn has_live(&self) -> bool {
        self.items
            .iter()
            .any(|job| job.status.is_live() || job.child.is_some())
    }

    pub fn get(&self, id: &str) -> Option<&Job> {
        self.items.iter().find(|job| job.id == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Job> {
        self.items.iter()
    }

    /// Newest first, which is how the rail reads.
    pub fn newest_first(&self) -> impl Iterator<Item = &Job> {
        self.items.iter().rev()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// One line per job for `/tasks status`.
    pub fn status_text(&self) -> String {
        if self.items.is_empty() {
            return "no background jobs — /tasks run <command> starts one".to_string();
        }
        self.items
            .iter()
            .rev()
            .map(|job| {
                format!(
                    "{}  {:<10} {:<9} {}",
                    job.id,
                    job.status.label(),
                    job.started_at,
                    job.command
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn read_lines<R: std::io::Read + Send + 'static>(
    pipe: R,
    lines: Arc<Mutex<VecDeque<String>>>,
    stderr: bool,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        for line in BufReader::new(pipe).lines() {
            let Ok(line) = line else { break };
            let line = if stderr {
                format!("[err] {line}")
            } else {
                line
            };
            let mut kept = lines.lock().unwrap_or_else(|e| e.into_inner());
            if kept.len() == KEPT_LINES {
                kept.pop_front();
            }
            kept.push_back(line);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_until_done(jobs: &mut Jobs, id: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            jobs.poll();
            let status = jobs.get(id).unwrap().status;
            if !status.is_live() {
                return;
            }
            assert!(Instant::now() < deadline, "job did not finish");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_job_runs_and_its_output_is_kept() {
        let mut jobs = Jobs::new();
        let id = jobs
            .start("echo memnoth-job", &std::env::temp_dir())
            .unwrap();
        wait_until_done(&mut jobs, &id);

        let job = jobs.get(&id).unwrap();
        assert_eq!(job.status, JobStatus::Completed);
        assert_eq!(job.exit, Some(0));
        let output = job.tail(10).join("\n");
        assert!(output.contains("memnoth-job"), "{output:?}");
    }

    #[test]
    fn a_failing_command_is_reported_as_failed() {
        let mut jobs = Jobs::new();
        let command = if cfg!(target_os = "windows") {
            "exit /b 3"
        } else {
            "exit 3"
        };
        let id = jobs.start(command, &std::env::temp_dir()).unwrap();
        wait_until_done(&mut jobs, &id);

        let job = jobs.get(&id).unwrap();
        assert_eq!(job.status, JobStatus::Failed);
        assert_eq!(job.exit, Some(3));
    }

    #[test]
    fn a_running_job_can_be_cancelled() {
        let mut jobs = Jobs::new();
        let command = if cfg!(target_os = "windows") {
            "ping -n 30 127.0.0.1"
        } else {
            "sleep 30"
        };
        let id = jobs.start(command, &std::env::temp_dir()).unwrap();
        assert!(jobs.cancel(&id).unwrap(), "the job was running");

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            jobs.poll();
            let job = jobs.get(&id).unwrap();
            if job.child.is_none() {
                assert_eq!(job.status, JobStatus::Cancelled);
                return;
            }
            assert!(Instant::now() < deadline, "the child was not reaped");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn an_unknown_job_is_an_error_not_a_silent_success() {
        let mut jobs = Jobs::new();
        assert!(jobs.cancel("job-404").is_err());
        assert!(jobs.get("job-404").is_none());
        assert!(jobs.status_text().contains("/tasks run"));
    }
}
