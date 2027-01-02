//! Shell completion commands for memnoth.

use anyhow::{Context, Result};
use std::fs;
use std::io;
use std::path::PathBuf;

pub use clap_complete::aot::Shell;

/// Parse a shell name spelled on the command line. Unlike clap-complete's
/// detection helpers this never guesses: an unknown value is `None`, so the
/// caller can refuse it instead of silently falling back to bash.
pub fn parse_shell(name: &str) -> Option<Shell> {
    Some(match name {
        "bash" => Shell::Bash,
        "zsh" => Shell::Zsh,
        "fish" => Shell::Fish,
        "powershell" => Shell::PowerShell,
        "elvish" => Shell::Elvish,
        _ => return None,
    })
}

/// Detect the user's current shell from the SHELL environment variable.
pub fn detect_shell() -> Option<Shell> {
    Shell::from_env()
}

/// Home used to resolve completion paths. `MEMNOTH_COMPLETION_HOME` lets tests
/// and advanced setups redirect completion files without touching the real user
/// profile (notably on Windows, where the fallback resolves via the known folder
/// API and cannot be redirected with `USERPROFILE`). Production leaves
/// it unset, so completions install into the normal user home.
fn completion_home() -> Option<PathBuf> {
    std::env::var_os("MEMNOTH_COMPLETION_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
}

/// Get the standard completion directory for a given shell.
fn completion_dir(shell: Shell) -> Result<PathBuf> {
    match shell {
        Shell::Bash => {
            // bash: ~/.local/share/bash-completion/completions or /usr/share/bash-completion/completions
            if let Some(home) = completion_home() {
                Ok(home.join(".local/share/bash-completion/completions"))
            } else {
                Err(anyhow::anyhow!("Could not determine home directory"))
            }
        }
        Shell::Zsh => {
            // zsh: ~/.zsh/completions or any directory in $fpath
            if let Some(home) = completion_home() {
                Ok(home.join(".zsh/completions"))
            } else {
                Err(anyhow::anyhow!("Could not determine home directory"))
            }
        }
        Shell::Fish => {
            // fish: ~/.config/fish/completions
            if let Some(home) = completion_home() {
                Ok(home.join(".config/fish/completions"))
            } else {
                Err(anyhow::anyhow!("Could not determine home directory"))
            }
        }
        Shell::PowerShell => {
            // PowerShell: ~/.config/powershell/ or ~/Documents/WindowsPowerShell/
            if let Some(home) = completion_home() {
                #[cfg(windows)]
                {
                    Ok(home.join("Documents/WindowsPowerShell"))
                }
                #[cfg(not(windows))]
                {
                    Ok(home.join(".config/powershell"))
                }
            } else {
                Err(anyhow::anyhow!("Could not determine home directory"))
            }
        }
        Shell::Elvish => {
            // Elvish: ~/.config/elvish/lib
            if let Some(home) = completion_home() {
                Ok(home.join(".config/elvish/lib"))
            } else {
                Err(anyhow::anyhow!("Could not determine home directory"))
            }
        }
        _ => Err(anyhow::anyhow!("Unsupported shell: {:?}", shell)),
    }
}

/// Get the completion file name for a given shell.
fn completion_filename(shell: Shell) -> &'static str {
    match shell {
        Shell::Bash => "memnoth.bash",
        Shell::Zsh => "_memnoth",
        Shell::Fish => "memnoth.fish",
        Shell::PowerShell => "memnoth.ps1",
        Shell::Elvish => "memnoth.elv",
        _ => "memnoth",
    }
}

/// Where the completion for `shell` lives.
///
/// One definition, used by `completion install`, `doctor` and the completion
/// check, so a file can never be reported installed in one place and missing in
/// another.
pub fn completion_path(shell: Shell) -> Result<PathBuf> {
    Ok(completion_dir(shell)?.join(completion_filename(shell)))
}

/// Whether the completion for `shell` is already on disk.
pub fn is_installed(shell: Shell) -> Result<bool> {
    Ok(completion_path(shell)?.is_file())
}

/// Copy a file aside before it is overwritten, never clobbering an older backup.
fn backup_if_exists(path: &std::path::Path) -> Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    let mut candidate = {
        let mut name = path.as_os_str().to_os_string();
        name.push(".bak");
        PathBuf::from(name)
    };
    let mut n = 1;
    while candidate.exists() {
        let mut name = path.as_os_str().to_os_string();
        name.push(format!(".bak.{n}"));
        candidate = PathBuf::from(name);
        n += 1;
        if n > 99 {
            anyhow::bail!("too many backups beside {}", path.display());
        }
    }
    fs::copy(path, &candidate)
        .with_context(|| format!("back up {} to {}", path.display(), candidate.display()))?;
    Ok(Some(candidate))
}

/// The generated script, in memory.
///
/// One renderer feeds stdout, the installed file and `--check`; a check that
/// generated a second, slightly different script would be worse than none.
///
/// The script is built from the command registry (`build_completions`), not
/// from the clap tree: the registry is the surface the docs, the man page and
/// the schema are generated from, so a verb added to the registry reaches the
/// shell completions in the same change. `tests/registry_parity.rs` holds the
/// registry and the parser together, so the two cannot drift apart silently.
pub fn render_completions(shell: Shell) -> Result<Vec<u8>> {
    let registry = memnoth_command::build_p0_registry().build();
    Ok(registry.build_completions(shell).into_bytes())
}

/// Render a deterministic summary of a list of shells.
///
/// Pure: it only formats its input. The first line is the count, followed by
/// one line per shell in the exact order given. An empty list renders as just
/// `completions=0` (no trailing newline).
pub fn render_completion_summary(shells: &[String]) -> String {
    let mut lines = Vec::with_capacity(shells.len() + 1);
    lines.push(format!("completions={}", shells.len()));
    lines.extend(shells.iter().cloned());
    lines.join("\n")
}

/// Render a plain list of shell names, one per line in input order.
///
/// Pure: it only formats its input, with no I/O and no clock access. An
/// empty list renders as the single line `no shells`.
pub fn render_shell_list(shells: &[String]) -> String {
    if shells.is_empty() {
        "no shells".to_string()
    } else {
        shells.join("\n")
    }
}

/// Print completions to stdout.
pub fn print_completions(shell: Shell) -> Result<()> {
    use std::io::Write;
    io::stdout()
        .write_all(&render_completions(shell)?)
        .context("cannot write completions to stdout")?;
    Ok(())
}

/// Install completions to the standard location for the given shell.
pub fn install_completions(shell: Shell) -> Result<PathBuf> {
    let dir = completion_dir(shell)
        .with_context(|| format!("Failed to find completion directory for {:?}", shell))?;

    // Create directory if it doesn't exist
    fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create completion directory: {}", dir.display()))?;

    let file_path = dir.join(completion_filename(shell));
    if let Some(backup) = backup_if_exists(&file_path)? {
        eprintln!("Backed up {} to {}", file_path.display(), backup.display());
    }
    let mut file = fs::File::create(&file_path)
        .with_context(|| format!("Failed to create completion file: {}", file_path.display()))?;

    use std::io::Write;
    file.write_all(&render_completions(shell)?)
        .with_context(|| format!("Failed to write completion file: {}", file_path.display()))?;

    Ok(file_path)
}
/// Remove installed completions for the given shell.
pub fn uninstall_completions(shell: Shell) -> Result<PathBuf> {
    let path = completion_path(shell)?;
    if path.is_file() {
        fs::remove_file(&path)
            .with_context(|| format!("Failed to remove completion file: {}", path.display()))?;
    }
    Ok(path)
}

/// Uninstall completions for the detected or specified shell.
pub fn uninstall(shell_opt: Option<Shell>) -> Result<()> {
    let shell = shell_opt.or_else(detect_shell).unwrap_or(Shell::Bash);
    let path = uninstall_completions(shell)?;
    println!(
        "Uninstalled completions for {:?} from: {}",
        shell,
        path.display()
    );
    Ok(())
}

/// Show completions for a specific shell (prints to stdout).
pub fn show_completions(shell: Shell) -> Result<()> {
    print_completions(shell)
}

/// Install completions for the detected or specified shell.
pub fn install(shell_opt: Option<Shell>) -> Result<()> {
    let shell = shell_opt.or_else(detect_shell).unwrap_or(Shell::Bash);
    let path = install_completions(shell)?;
    println!(
        "Installed completions for {:?} to: {}",
        shell,
        path.display()
    );
    println!("\nTo enable completions, restart your shell or source the file:");
    match shell {
        Shell::Bash => {
            println!("  source {}", path.display());
            println!("Or add to ~/.bashrc:");
            println!("  source {}", path.display());
        }
        Shell::Zsh => {
            println!("  source {}", path.display());
            println!(r#"Or add to ~/.zshrc (ensure ~/.zsh/completions is in \$fpath):"#);
            println!(r#"  fpath=(~/.zsh/completions \$fpath)"#);
            println!("  autoload -U compinit && compinit");
        }
        Shell::Fish => {
            println!("Fish completions are auto-loaded from ~/.config/fish/completions/");
        }
        Shell::PowerShell => {
            #[cfg(windows)]
            {
                println!("Add to your PowerShell profile:");
                println!("  . '{}'", path.display());
            }
            #[cfg(not(windows))]
            {
                println!("Add to your PowerShell profile:");
                println!("  . '{}'", path.display());
            }
        }
        Shell::Elvish => {
            println!("Elvish completions are auto-loaded from ~/.config/elvish/lib/");
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supported_shell_renders_public_verbs_and_install_round_trips() {
        let shells = [
            Shell::Bash,
            Shell::Zsh,
            Shell::Fish,
            Shell::PowerShell,
            Shell::Elvish,
        ];
        let verbs = [
            "session",
            "ask",
            "vault",
            "kg",
            "mcp",
            "auth",
            "config",
            "update",
            "completion",
            "doctor",
            "version",
            "skills",
        ];
        let dir = tempfile::tempdir().unwrap();
        let previous = std::env::var_os("MEMNOTH_COMPLETION_HOME");
        // One test owns the env var so parallel tests cannot observe a swapped home.
        unsafe { std::env::set_var("MEMNOTH_COMPLETION_HOME", dir.path()) };
        for shell in shells {
            let script = render_completions(shell).expect("render completions");
            let text = String::from_utf8_lossy(&script);
            assert!(
                !text.trim().is_empty(),
                "{shell:?} rendered an empty script"
            );
            for verb in verbs {
                assert!(
                    text.contains(verb),
                    "{shell:?} completion is missing public verb {verb:?}"
                );
            }
            let path = install_completions(shell).expect("install completions");
            assert_eq!(
                fs::read(&path).unwrap(),
                script,
                "installed {shell:?} script must match render_completions"
            );
            let removed = uninstall_completions(shell).expect("uninstall completions");
            assert_eq!(removed, path);
            assert!(!path.exists(), "{shell:?} completion was not removed");
        }
        match previous {
            Some(value) => unsafe { std::env::set_var("MEMNOTH_COMPLETION_HOME", value) },
            None => unsafe { std::env::remove_var("MEMNOTH_COMPLETION_HOME") },
        }
    }

    #[test]
    fn test_detect_shell_from_env() {
        // This test just ensures the function exists and compiles
        let _ = detect_shell();
    }

    #[test]
    fn parse_shell_rejects_unknown_names_instead_of_guessing() {
        assert_eq!(parse_shell("bash"), Some(Shell::Bash));
        assert_eq!(parse_shell("zsh"), Some(Shell::Zsh));
        assert_eq!(parse_shell("fish"), Some(Shell::Fish));
        assert_eq!(parse_shell("powershell"), Some(Shell::PowerShell));
        assert_eq!(parse_shell("elvish"), Some(Shell::Elvish));
        assert_eq!(parse_shell("tcsh"), None);
        assert_eq!(parse_shell("zshh"), None);
        assert_eq!(parse_shell("Bash"), None);
    }

    #[test]
    fn test_completion_filename() {
        assert_eq!(completion_filename(Shell::Bash), "memnoth.bash");
        assert_eq!(completion_filename(Shell::Zsh), "_memnoth");
        assert_eq!(completion_filename(Shell::Fish), "memnoth.fish");
        assert_eq!(completion_filename(Shell::PowerShell), "memnoth.ps1");
    }

    #[test]
    fn render_completion_summary_empty() {
        assert_eq!(render_completion_summary(&[]), "completions=0");
    }

    #[test]
    fn render_completion_summary_mixed_in_input_order() {
        let shells = vec!["zsh".to_string(), "bash".to_string(), "fish".to_string()];
        assert_eq!(
            render_completion_summary(&shells),
            "completions=3\nzsh\nbash\nfish"
        );
    }

    #[test]
    fn render_shell_list_table_driven() {
        // (input shells, exact expected output)
        let cases: Vec<(Vec<&str>, &str)> = vec![
            (vec![], "no shells"),
            (vec!["bash"], "bash"),
            (vec!["zsh", "bash", "fish"], "zsh\nbash\nfish"),
            (vec!["bash", "bash"], "bash\nbash"),
            (
                vec!["シェル", "bash", "zsh", "シェル"],
                "シェル\nbash\nzsh\nシェル",
            ),
        ];
        for (input, expected) in cases {
            let shells: Vec<String> = input.into_iter().map(String::from).collect();
            assert_eq!(render_shell_list(&shells), expected, "input: {:?}", shells);
        }
    }
}
