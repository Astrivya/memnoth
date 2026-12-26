//! Discovery of the `mn` / `memnoth` binaries a shell can actually run.
//!
//! A CLI update replaces the running image, but a shell resolves whichever
//! copy appears first on `PATH`. When an npm install and an installer copy
//! coexist, the command a person types can stay on the other copy after an
//! update. Doctor reports the copies and the winner; the updater adds the same
//! warning to a successful update so the mismatch is not silent.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// One CLI command file found on `PATH`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliBinary {
    /// Command name without extension: `mn` or `memnoth`.
    pub command: &'static str,
    /// The executable or shim file that was found.
    pub path: PathBuf,
    /// Whether this is the first match for its command name on `PATH`.
    pub winner: bool,
    /// Whether this file is the binary currently running.
    pub current: bool,
}

/// Discover every distinct `mn` and `memnoth` command file on `PATH`.
///
/// `windows` is a parameter so the candidate ordering can be tested on every
/// host. Only the first existing candidate per command per directory is kept,
/// which matches how a shell resolves `mn.exe` before `mn.cmd`, and duplicate
/// directories are collapsed by their physical location.
pub fn discover_on_path(
    search_path: Option<&OsStr>,
    current_exe: Option<&Path>,
    windows: bool,
) -> Vec<CliBinary> {
    let Some(search_path) = search_path else {
        return Vec::new();
    };
    let current_real = current_exe.and_then(crate::context::physical_path);
    let mut seen: HashSet<(&'static str, PathBuf)> = HashSet::new();
    let mut winners: HashSet<&'static str> = HashSet::new();
    let mut found = Vec::new();
    for dir in std::env::split_paths(search_path) {
        for command in ["mn", "memnoth"] {
            let Some(path) = candidates(command, windows)
                .into_iter()
                .map(|name| dir.join(name))
                .find(|candidate| candidate.is_file())
            else {
                continue;
            };
            let identity = crate::context::physical_path(&path).unwrap_or_else(|| path.clone());
            if !seen.insert((command, identity.clone())) {
                continue;
            }
            let winner = winners.insert(command);
            let current = current_real
                .as_ref()
                .is_some_and(|running| crate::context::same_path_location(running, &identity));
            found.push(CliBinary {
                command,
                path,
                winner,
                current,
            });
        }
    }
    found
}

/// Discover the CLI commands on this process's `PATH`.
pub fn discover_cli_binaries(current_exe: Option<&Path>) -> Vec<CliBinary> {
    let path = std::env::var_os("PATH");
    discover_on_path(path.as_deref(), current_exe, cfg!(windows))
}

fn candidates(command: &str, windows: bool) -> Vec<String> {
    if windows {
        vec![
            format!("{command}.exe"),
            format!("{command}.cmd"),
            format!("{command}.bat"),
            command.to_string(),
        ]
    } else {
        vec![command.to_string()]
    }
}

/// The version a CLI binary reports for `--version`, bounded by a short
/// timeout so a broken shim on `PATH` cannot stall doctor.
pub fn version_at(path: &Path) -> Option<String> {
    let mut command = version_command(path);
    let output = output_with_timeout(&mut command, Duration::from_millis(1_500))?;
    if !output.status.success() {
        return None;
    }
    parse_version_output(&String::from_utf8_lossy(&output.stdout))
}

/// Parse the version token out of `memnoth <version>` or `mn <version>`.
pub fn parse_version_output(text: &str) -> Option<String> {
    let line = text.lines().find(|line| !line.trim().is_empty())?;
    let mut words = line.split_whitespace();
    let product = words.next()?;
    if product != "memnoth" && product != "mn" {
        return None;
    }
    words.next().map(str::to_string)
}

fn output_with_timeout(command: &mut Command, timeout: Duration) -> Option<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(windows)]
fn version_command(path: &Path) -> Command {
    use std::os::windows::process::CommandExt as _;
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "cmd" || extension == "bat" {
        // `CreateProcess` cannot start a batch file directly. Quote the path
        // for cmd's own parser so one with spaces stays one argument.
        let mut command = Command::new("cmd");
        command.arg("/C");
        command.raw_arg(format!("\"{}\" --version", path.display()));
        return command;
    }
    let mut command = Command::new(path);
    command.arg("--version");
    command
}

#[cfg(not(windows))]
fn version_command(path: &Path) -> Command {
    let mut command = Command::new(path);
    command.arg("--version");
    command
}

/// The command name a running executable answers for, when it is a CLI copy.
pub fn command_name_for(path: &Path) -> Option<&'static str> {
    let stem = path.file_stem()?.to_string_lossy().to_ascii_lowercase();
    match stem.as_str() {
        "mn" => Some("mn"),
        "memnoth" => Some("memnoth"),
        _ => None,
    }
}

/// The copy of the running command that `PATH` resolves to, when it is not
/// the running binary. `None` means the running binary wins, or the running
/// name is not `mn`/`memnoth` (for example the dev launcher).
pub fn shadowing_binary<'a>(current_exe: &Path, found: &'a [CliBinary]) -> Option<&'a CliBinary> {
    let command = command_name_for(current_exe)?;
    let winner = found
        .iter()
        .find(|binary| binary.command == command && binary.winner)?;
    let same_as_running = crate::context::physical_path(current_exe)
        .zip(crate::context::physical_path(&winner.path))
        .is_some_and(|(running, found)| crate::context::same_path_location(&running, &found));
    (!same_as_running).then_some(winner)
}

/// A warning for a completed update when a new shell would keep running a
/// different copy of the same command.
pub fn shadow_warning(current_exe: &Path) -> Option<String> {
    let found = discover_cli_binaries(Some(current_exe));
    let winner = shadowing_binary(current_exe, &found)?;
    let version = version_at(&winner.path).unwrap_or_else(|| "version unknown".to_string());
    let running_dir = current_exe
        .parent()
        .map(|dir| dir.display().to_string())
        .unwrap_or_else(|| current_exe.display().to_string());
    Some(format!(
        "Note: `{}` on PATH resolves to {} ({version}), not the copy just updated at {}.\n\
         A new shell will keep running that copy until you remove it or put {} first on PATH.",
        winner.command,
        winner.path.display(),
        current_exe.display(),
        running_dir
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_output_is_the_second_word_of_a_memnoth_line() {
        assert_eq!(
            parse_version_output("memnoth 0.3.2\n"),
            Some("0.3.2".to_string())
        );
        assert_eq!(
            parse_version_output("\n  mn 0.2.0\n"),
            Some("0.2.0".to_string())
        );
        assert_eq!(parse_version_output("something else"), None);
        assert_eq!(parse_version_output("memnoth\n"), None);
        assert_eq!(parse_version_output(""), None);
    }

    #[test]
    fn discovery_keeps_the_first_candidate_per_command_and_marks_the_winner() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(first.join("mn.exe"), b"new").unwrap();
        std::fs::write(second.join("mn.exe"), b"old").unwrap();
        std::fs::write(second.join("memnoth.exe"), b"old").unwrap();
        let path = std::env::join_paths([&first, &second]).unwrap();
        let current = first.join("mn.exe");
        let found = discover_on_path(Some(&path), Some(&current), true);
        let mn: Vec<&CliBinary> = found.iter().filter(|row| row.command == "mn").collect();
        assert_eq!(mn.len(), 2, "{found:?}");
        assert!(mn[0].winner, "{found:?}");
        assert!(mn[0].current, "{found:?}");
        assert_eq!(mn[0].path, first.join("mn.exe"));
        assert!(!mn[1].winner, "{found:?}");
        assert_eq!(mn[1].path, second.join("mn.exe"));
        let memnoth: Vec<&CliBinary> = found
            .iter()
            .filter(|row| row.command == "memnoth")
            .collect();
        assert_eq!(memnoth.len(), 1, "{found:?}");
        assert!(memnoth[0].winner);
        assert_eq!(memnoth[0].path, second.join("memnoth.exe"));
        assert!(
            shadowing_binary(&second.join("mn.exe"), &found)
                .is_some_and(|winner| winner.path == first.join("mn.exe")),
            "running the losing copy must warn about the winner"
        );
        assert!(
            shadowing_binary(&current, &found).is_none(),
            "the winning copy shadows nothing"
        );
    }

    #[test]
    fn discovery_prefers_the_windows_executable_extension_over_a_bare_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mn.cmd"), b"shim").unwrap();
        std::fs::write(dir.path().join("mn"), b"bare").unwrap();
        let path = std::env::join_paths([dir.path()]).unwrap();
        let found = discover_on_path(Some(&path), None, true);
        let mn: Vec<&CliBinary> = found.iter().filter(|row| row.command == "mn").collect();
        assert_eq!(mn.len(), 1, "{found:?}");
        assert_eq!(mn[0].path, dir.path().join("mn.cmd"));
    }

    #[test]
    fn a_duplicate_directory_in_path_is_counted_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mn"), b"one").unwrap();
        let path = std::env::join_paths([dir.path(), dir.path()]).unwrap();
        let found = discover_on_path(Some(&path), None, false);
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn a_non_cli_executable_name_is_not_matched_against_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mn"), b"one").unwrap();
        let path = std::env::join_paths([dir.path()]).unwrap();
        let found = discover_on_path(Some(&path), Some(Path::new("/tmp/memnoth-dev")), false);
        assert!(shadowing_binary(Path::new("/tmp/memnoth-dev"), &found).is_none());
    }
}
