//! Offline checks for scripts/install.sh.
//!
//! These build a synthetic dist tree on disk and run the real installer against
//! it with `MEMNOTH_INSTALL_BASE` pointing at that tree. No network, no signing
//! key and no real release are involved. The fake payload is a tiny shell
//! script named `memnoth` that answers `--version`; the installer is allowed to
//! run that, and the test never asks it to do anything else.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Git Bash's `sh` understands `/d/...`; the Windows native tools do not. Pass
/// POSIX-style paths to the installer on every platform.
fn posix(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let bytes = text.as_bytes();
    if bytes.len() >= 3 && bytes[1] == b':' && bytes[2] == b'/' && bytes[0].is_ascii_alphabetic() {
        format!("/{}{}", (bytes[0] as char).to_ascii_lowercase(), &text[2..])
    } else {
        text
    }
}

fn find_shells() -> Option<(PathBuf, PathBuf)> {
    if let Ok(bash) = which("bash") {
        let sh = if cfg!(windows) {
            bash.with_file_name("sh.exe")
        } else {
            bash.with_file_name("sh")
        };
        if sh.is_file() {
            return Some((bash, sh));
        }
    }
    // Windows: Git Bash is not always on PATH, but its install location is.
    for dir in [
        r"C:\Program Files\Git\bin",
        r"C:\Program Files\Git\usr\bin",
        r"C:\Program Files (x86)\Git\bin",
    ] {
        let bash = Path::new(dir).join("bash.exe");
        let sh = Path::new(dir).join("sh.exe");
        if bash.is_file() && sh.is_file() {
            return Some((bash, sh));
        }
    }
    None
}

fn which(name: &str) -> std::io::Result<PathBuf> {
    let output = if cfg!(windows) {
        Command::new("cmd")
            .args(["/C", &format!("where {name}")])
            .output()?
    } else {
        Command::new("sh")
            .args(["-c", &format!("command -v {name}")])
            .output()?
    };
    if !output.status.success() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{name} not found"),
        ));
    }
    let first = String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    if first.is_empty() {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{name} not found"),
        ))
    } else {
        Ok(PathBuf::from(first))
    }
}

/// Run a command line inside the same shell the installer will use, so `tar`
/// and `sha256sum` resolve exactly as they do for the installer itself.
fn sh_run(sh: &Path, script: &str) -> Output {
    Command::new(sh)
        .arg("-c")
        .arg(script)
        .output()
        .expect("run sh")
}

fn fixture_root() -> PathBuf {
    let base = Path::new(r"D:\memnoth-builds-cache");
    let base = if base.is_dir() {
        base.to_path_buf()
    } else {
        std::env::temp_dir()
    };
    let unique = format!(
        "memnoth-install-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    base.join(unique)
}

/// Write a dist tree shaped exactly like `dist.sh` publishes: `<v>/…` plus a
/// `latest/` copy, with a manifest that carries per-target digests.
fn make_dist(sh: &Path, root: &Path, version: &str) -> PathBuf {
    let archive_name = "memnoth-x86_64-unknown-linux-gnu.tar.gz";
    let payload_dir = root.join("payload");
    let version_dir = root.join("dist").join(format!("v{version}"));
    let latest_dir = root.join("dist").join("latest");
    fs::create_dir_all(&payload_dir).expect("payload dir");
    fs::create_dir_all(&version_dir).expect("version dir");
    fs::create_dir_all(&latest_dir).expect("latest dir");

    let fake = payload_dir.join("memnoth");
    fs::write(
        &fake,
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'memnoth 9.8.7'; exit 0; fi\necho 'fake payload'\nexit 0\n",
    )
    .expect("write fake binary");

    let archive = version_dir.join(archive_name);
    let made = sh_run(
        sh,
        &format!(
            "tar -czf '{}' -C '{}' memnoth",
            posix(&archive),
            posix(&payload_dir)
        ),
    );
    assert!(
        made.status.success(),
        "tar failed: {}",
        String::from_utf8_lossy(&made.stderr)
    );

    let hashed = sh_run(sh, &format!("sha256sum '{}'", posix(&archive)));
    assert!(
        hashed.status.success(),
        "sha256sum failed: {}",
        String::from_utf8_lossy(&hashed.stderr)
    );
    let digest = String::from_utf8_lossy(&hashed.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    assert_eq!(digest.len(), 64, "expected a 64-hex digest, got {digest:?}");

    fs::write(
        version_dir.join(format!("{archive_name}.sha256")),
        format!("{digest}  {archive_name}\n"),
    )
    .expect("write sidecar");

    let manifest = format!(
        concat!(
            "{{\n",
            "  \"version\": \"{version}\",\n",
            "  \"channel\": \"stable\",\n",
            "  \"previous_versions\": [],\n",
            "  \"targets\": [\n",
            "    {{\"triple\": \"x86_64-unknown-linux-gnu\", \"filename\": \"{name}\", \"sha256\": \"{digest}\"}}\n",
            "  ],\n",
            "  \"checksums\": {{\"sha256\": \"{digest}\"}},\n",
            "  \"signatures\": {{\"minisign\": null, \"cosign\": null}},\n",
            "  \"published_at\": \"2026-11-20T00:00:00Z\",\n",
            "  \"notes\": null\n",
            "}}\n"
        ),
        version = version,
        name = archive_name,
        digest = digest,
    );
    fs::write(version_dir.join("manifest.json"), &manifest).expect("write manifest");

    for name in [
        archive_name,
        &format!("{archive_name}.sha256"),
        "manifest.json",
    ] {
        fs::copy(version_dir.join(name), latest_dir.join(name)).expect("copy to latest");
    }

    root.join("dist")
}

fn run_installer(
    sh: &Path,
    dist: &Path,
    version: &str,
    install_dir: &Path,
    temp_dir: &Path,
) -> Output {
    let script = repo_root().join("scripts").join("install.sh");
    Command::new(sh)
        .arg(posix(&script))
        .env("MEMNOTH_INSTALL_BASE", posix(dist))
        .env("MEMNOTH_VERSION", version)
        .env("MEMNOTH_TARGET", "x86_64-unknown-linux-gnu")
        .env("MEMNOTH_INSTALL_DIR", posix(install_dir))
        .env("MEMNOTH_TEMP_DIR", posix(temp_dir))
        .output()
        .expect("run install.sh")
}

/// Same installer, but with an isolated `HOME`/`SHELL` and extra overrides so
/// the PATH-profile write can be observed without touching a real profile.
fn run_installer_isolated(
    sh: &Path,
    dist: &Path,
    install_dir: Option<&Path>,
    temp_dir: &Path,
    home: &Path,
    shell: &str,
    extra: &[(&str, &str)],
) -> Output {
    let script = repo_root().join("scripts").join("install.sh");
    let mut cmd = Command::new(sh);
    cmd.arg(posix(&script))
        .env("MEMNOTH_INSTALL_BASE", posix(dist))
        .env("MEMNOTH_VERSION", "latest")
        .env("MEMNOTH_TARGET", "x86_64-unknown-linux-gnu")
        .env_remove("MEMNOTH_INSTALL_DIR")
        .env("MEMNOTH_TEMP_DIR", posix(temp_dir))
        .env("HOME", posix(home))
        .env("SHELL", shell)
        .env("NO_COLOR", "1")
        .env_remove("MEMNOTH_PROGRESS")
        .env_remove("MEMNOTH_NO_PROGRESS");
    if let Some(dir) = install_dir {
        cmd.env("MEMNOTH_INSTALL_DIR", posix(dir));
    }
    for (key, value) in extra {
        cmd.env(key, value);
    }
    cmd.output().expect("run install.sh isolated")
}

fn assert_ok(output: &Output, what: &str) -> (String, String) {
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "{what} failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    (stdout, stderr)
}

#[test]
fn install_from_local_dist_prefers_manifest_and_installs_both_names() {
    let Some((bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let _ = bash;
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let bin = fixture.root.join("bin");
    let tmp = fixture.root.join("tmp");
    fs::create_dir_all(&tmp).expect("temp dir");

    let output = run_installer(&sh, &dist, "latest", &bin, &tmp);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "installer failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stdout.contains("using manifest target"), "{stdout}");
    assert!(stdout.contains("checksum from manifest"), "{stdout}");
    assert!(stdout.contains("checksum ok"), "{stdout}");
    // An unsigned release must be announced, not silently accepted as signed.
    assert!(stderr.contains("unsigned"), "{stderr}");

    let installed = bin.join("memnoth");
    let alias = bin.join("mn");
    assert!(installed.is_file(), "missing {installed:?}");
    assert!(alias.exists(), "missing {alias:?}");

    for name in [&installed, &alias] {
        let ran = Command::new(&sh)
            .arg(posix(name))
            .arg("--version")
            .output()
            .expect("run installed payload");
        assert!(
            ran.status.success(),
            "{} did not run: {}",
            name.display(),
            String::from_utf8_lossy(&ran.stderr)
        );
        assert!(
            String::from_utf8_lossy(&ran.stdout).contains("9.8.7"),
            "{} reported the wrong version",
            name.display()
        );
    }

    // The manifest digest describes the archive; the installed file must be
    // the payload that archive carried, byte for byte.
    let payload = fs::read(fixture.root.join("payload").join("memnoth")).expect("read payload");
    assert_eq!(
        fs::read(&installed).expect("read installed"),
        payload,
        "installed file is not the archive payload"
    );
}

#[test]
fn a_corrupted_archive_is_rejected_and_nothing_is_installed() {
    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let archive = dist
        .join("latest")
        .join("memnoth-x86_64-unknown-linux-gnu.tar.gz");
    fs::write(
        &archive,
        b"this is not the archive the manifest describes\n",
    )
    .expect("corrupt archive");

    let bin = fixture.root.join("corrupt-bin");
    let tmp = fixture.root.join("corrupt-tmp");
    fs::create_dir_all(&tmp).expect("temp dir");
    let output = run_installer(&sh, &dist, "latest", &bin, &tmp);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "a corrupted archive must not install\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stderr.contains("checksum mismatch"),
        "expected an explicit checksum failure\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        !bin.join("memnoth").exists(),
        "corrupt binary was installed"
    );
    assert!(!bin.join("mn").exists(), "corrupt alias was installed");
}

#[test]
fn the_animated_path_prints_a_step_summary_when_forced() {
    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let bin = fixture.root.join("pretty-bin");
    let tmp = fixture.root.join("pretty-tmp");
    fs::create_dir_all(&tmp).expect("temp dir");

    let script = repo_root().join("scripts").join("install.sh");
    let output = Command::new(&sh)
        .arg(posix(&script))
        .env("MEMNOTH_INSTALL_BASE", posix(&dist))
        .env("MEMNOTH_VERSION", "latest")
        .env("MEMNOTH_TARGET", "x86_64-unknown-linux-gnu")
        .env("MEMNOTH_INSTALL_DIR", posix(&bin))
        .env("MEMNOTH_TEMP_DIR", posix(&tmp))
        // The same branch a terminal takes, without needing a pty. The flat
        // path is asserted above; this is the one a person actually sees.
        .env("MEMNOTH_PROGRESS", "1")
        .env_remove("NO_COLOR")
        .env_remove("MEMNOTH_NO_PROGRESS")
        .output()
        .expect("run install.sh");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "animated install failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stdout.contains("installer"), "{stdout}");
    // Each row is `✓ <label>` with a colour reset between the mark and the
    // label, so assert the pieces rather than one contiguous string.
    assert!(stdout.contains("checksum"), "{stdout}");
    assert!(stdout.contains("installed"), "{stdout}");
    assert!(stdout.contains("version"), "{stdout}");
    assert!(stdout.matches('✓').count() >= 3, "{stdout}");
    assert!(bin.join("memnoth").is_file());
    assert!(bin.join("mn").exists());
}

/// curl creates its output file only when the first bytes arrive, so the
/// progress loop starts before there is a file to measure. A stand-in `curl`
/// makes that gap long enough to see on any machine. (#177)
#[cfg(unix)]
#[test]
fn a_slow_first_byte_prints_progress_and_no_shell_errors() {
    use std::os::unix::fs::PermissionsExt;

    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let bin = fixture.root.join("slow-bin");
    let tmp = fixture.root.join("slow-tmp");
    let tools = fixture.root.join("tools");
    fs::create_dir_all(&tmp).expect("temp dir");
    fs::create_dir_all(&tools).expect("tools dir");

    let curl = tools.join("curl");
    fs::write(
        &curl,
        r#"#!/bin/sh
out= url= head=0
while [ $# -gt 0 ]; do
    case "$1" in
        -o | --output) out=$2; shift ;;
        --connect-timeout | --max-time | --write-out) shift ;;
        -sIL) head=1 ;;
        -*) ;;
        *) url=$1 ;;
    esac
    shift
done
file="$FAKE_DIST/${url#https://mirror.invalid/}"
if [ "$head" -eq 1 ]; then
    printf 'content-length: %s\r\n' "$(wc -c < "$file" | tr -d ' ')"
    exit 0
fi
case "$url" in *.tar.gz) sleep 1 ;; esac
cp "$file" "$out" && printf 200
"#,
    )
    .expect("write stand-in curl");
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).expect("make curl executable");
    let path = format!(
        "{}:{}",
        tools.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // `sh` is dash on some systems and bash on others, and the reported run
    // piped the script into bash. Cover whichever of them exist here.
    for shell in [sh.as_path(), Path::new("/bin/bash"), Path::new("/bin/dash")] {
        if !shell.is_file() {
            continue;
        }
        let output = run_installer_isolated(
            shell,
            Path::new("https://mirror.invalid"),
            Some(&bin),
            &tmp,
            &fixture.root,
            "/bin/sh",
            &[
                ("MEMNOTH_PROGRESS", "1"),
                ("NO_COLOR", ""),
                ("MEMNOTH_NO_PATH", "1"),
                ("FAKE_DIST", &posix(&dist)),
                ("PATH", &path),
            ],
        );
        let what = format!("slow install under {}", shell.display());
        let (stdout, stderr) = assert_ok(&output, &what);
        assert!(!stderr.contains("No such file"), "{what}\n{stderr}");
        for percent in ["  0%", "100%"] {
            assert!(stdout.contains(percent), "{what}: no {percent}\n{stdout}");
        }
        assert!(bin.join("memnoth").is_file(), "{what}");
    }
}

#[test]
fn a_bare_semver_finds_the_v_prefixed_release_directory() {
    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let bin = fixture.root.join("explicit-bin");
    let tmp = fixture.root.join("explicit-tmp");
    fs::create_dir_all(&tmp).expect("temp dir");

    let output = run_installer(&sh, &dist, "9.8.7", &bin, &tmp);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "bare version did not resolve\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(bin.join("memnoth").is_file());
    assert!(bin.join("mn").exists());
}

// ---------------------------------------------------------------------------
// PATH persistence. A message telling the user to edit their profile is not
// persistence: a fresh shell must actually find `mn`. No real HOME is touched.
// ---------------------------------------------------------------------------

#[test]
fn posix_installer_uses_a_writable_directory_already_on_path() {
    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let home = fixture.root.join("autopath-home");
    let on_path = fixture.root.join("autopath-bin");
    let tmp = fixture.root.join("autopath-tmp");
    for dir in [&home, &on_path, &tmp] {
        fs::create_dir_all(dir).expect("create isolated dir");
    }
    let path = format!(
        "{}:{}",
        posix(&on_path),
        std::env::var("PATH").unwrap_or_default()
    );

    let output = run_installer_isolated(
        &sh,
        &dist,
        None,
        &tmp,
        &home,
        "/bin/bash",
        &[("PATH", path.as_str())],
    );
    let (stdout, stderr) = assert_ok(&output, "auto-PATH install");

    // Both names really landed in the directory that was already on PATH.
    for name in ["memnoth", "mn"] {
        assert!(
            on_path.join(name).exists(),
            "{name} was not installed into the on-PATH directory\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }
    assert!(
        !home.join(".bashrc").exists(),
        "an on-PATH install must not touch the shell profile"
    );
    assert!(
        stdout.contains("already on PATH") && stdout.contains("no terminal restart needed"),
        "installer did not say the no-restart path was taken:\n{stdout}"
    );
    assert!(
        stdout.contains("mn works here and in new shells"),
        "installer did not confirm mn works without a restart:\n{stdout}"
    );
    assert!(
        stdout.contains("Verify with: mn --version"),
        "the exact verification command is missing:\n{stdout}"
    );
    // And `mn` really resolves from that PATH in a clean shell.
    let resolved = Command::new(&sh)
        .arg("-c")
        .arg("command -v mn")
        .env("PATH", &path)
        .output()
        .expect("resolve mn");
    assert!(
        resolved.status.success(),
        "mn is not on PATH after install: {}",
        String::from_utf8_lossy(&resolved.stderr)
    );
}

#[test]
fn posix_installer_auto_path_prefers_the_conventional_user_bin() {
    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let home = fixture.root.join("localbin-home");
    let localbin = home.join(".local/bin");
    let tmp = fixture.root.join("localbin-tmp");
    fs::create_dir_all(&localbin).expect("create ~/.local/bin");
    fs::create_dir_all(&tmp).expect("create temp dir");
    let path = format!(
        "{}:{}",
        posix(&localbin),
        std::env::var("PATH").unwrap_or_default()
    );

    let output = run_installer_isolated(
        &sh,
        &dist,
        None,
        &tmp,
        &home,
        "/bin/bash",
        &[("PATH", path.as_str())],
    );
    let (stdout, stderr) = assert_ok(&output, "~/.local/bin auto-PATH install");
    assert!(
        localbin.join("mn").exists(),
        "~/.local/bin should have been selected\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        !home.join(".bashrc").exists(),
        "no profile write should happen when ~/.local/bin is already on PATH"
    );
}

#[test]
fn posix_installer_writes_a_path_export_to_the_detected_shell_profile() {
    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let bin = fixture.root.join("path-bin");
    let tmp = fixture.root.join("path-tmp");
    let home = fixture.root.join("path-home");
    fs::create_dir_all(&tmp).expect("temp dir");
    fs::create_dir_all(&home).expect("home dir");
    let profile = home.join(".bashrc");
    fs::write(&profile, "# existing rc\n").expect("seed profile");

    let output = run_installer_isolated(&sh, &dist, Some(&bin), &tmp, &home, "/bin/bash", &[]);
    let (stdout, stderr) = assert_ok(&output, "posix PATH install");
    let text = fs::read_to_string(&profile).expect("read profile");
    let expected = format!("export PATH='{}':$PATH", posix(&bin));
    assert!(
        text.contains(&expected),
        "profile did not get the PATH export\nexpected line: {expected}\nprofile:\n{text}\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        text.contains("# existing rc"),
        "the existing profile was clobbered"
    );
    assert!(
        text.contains("memnoth: PATH"),
        "no marker comment in profile"
    );
    assert!(
        stdout.contains("added") && stdout.contains("PATH"),
        "installer did not say it wrote PATH:\n{stdout}"
    );
    // A new shell is required: this one cannot reload the profile.
    assert!(
        stdout.contains("NEW terminal"),
        "installer did not say a new shell is needed:\n{stdout}"
    );
    assert!(
        stdout.contains("Verify with: mn --version"),
        "the exact verification command is missing:\n{stdout}"
    );
}

#[test]
fn posix_installer_path_write_is_idempotent_and_uses_a_zsh_override() {
    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let bin = fixture.root.join("idem-bin");
    let tmp = fixture.root.join("idem-tmp");
    let home = fixture.root.join("idem-home");
    fs::create_dir_all(&tmp).expect("temp dir");
    fs::create_dir_all(&home).expect("home dir");
    let profile = home.join("custom-zshrc");
    let profile_override = posix(&profile);

    for _ in 0..2 {
        let output = run_installer_isolated(
            &sh,
            &dist,
            Some(&bin),
            &tmp,
            &home,
            "/bin/zsh",
            &[("MEMNOTH_SHELL_PROFILE", profile_override.as_str())],
        );
        let _ = assert_ok(&output, "idempotent posix install");
    }

    let text = fs::read_to_string(&profile).expect("read overridden profile");
    let expected = format!("export PATH='{}':$PATH", posix(&bin));
    assert_eq!(
        text.matches(&expected).count(),
        1,
        "reinstall duplicated the PATH export:\n{text}"
    );
    assert!(
        !text.contains(".bashrc"),
        "the override was ignored and the wrong profile was written:\n{text}"
    );
}

#[test]
fn posix_installer_respects_no_path_optout_without_touching_a_profile() {
    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let bin = fixture.root.join("nop-path-bin");
    let tmp = fixture.root.join("nop-path-tmp");
    let home = fixture.root.join("nop-path-home");
    fs::create_dir_all(&tmp).expect("temp dir");
    fs::create_dir_all(&home).expect("home dir");

    let output = run_installer_isolated(
        &sh,
        &dist,
        Some(&bin),
        &tmp,
        &home,
        "/bin/bash",
        &[("MEMNOTH_NO_PATH", "1")],
    );
    let (stdout, stderr) = assert_ok(&output, "no-path install");
    assert!(
        !home.join(".bashrc").exists(),
        "--no-path must not create a profile"
    );
    assert!(
        stdout.contains("Add it yourself")
            || stdout.contains("not on PATH")
            || stderr.contains("Add it yourself"),
        "no-path install gave no manual PATH guidance:\n{stdout}\n{stderr}"
    );
}

#[test]
fn reinstalled_names_report_the_same_version() {
    let Some((_bash, sh)) = find_shells() else {
        eprintln!("skipping: no bash/sh found; install.sh needs a POSIX shell");
        return;
    };
    let fixture = Fixture {
        root: fixture_root(),
    };
    let dist = make_dist(&sh, &fixture.root, "9.8.7");
    let bin = fixture.root.join("reinstall-bin");
    let tmp = fixture.root.join("reinstall-tmp");
    let home = fixture.root.join("reinstall-home");
    fs::create_dir_all(&tmp).expect("temp dir");
    fs::create_dir_all(&home).expect("home dir");

    for _ in 0..2 {
        let output = run_installer_isolated(&sh, &dist, Some(&bin), &tmp, &home, "/bin/bash", &[]);
        let _ = assert_ok(&output, "reinstall");
    }

    let mut versions = Vec::new();
    for name in ["memnoth", "mn"] {
        let ran = Command::new(&sh)
            .arg(posix(&bin.join(name)))
            .arg("--version")
            .output()
            .expect("run installed name");
        assert!(ran.status.success(), "{name} --version failed");
        versions.push(String::from_utf8_lossy(&ran.stdout).trim().to_string());
    }
    assert_eq!(
        versions[0], versions[1],
        "memnoth and mn disagree after reinstall: {versions:?}"
    );
    assert!(versions[0].contains("9.8.7"), "wrong version: {versions:?}");
}

#[test]
fn installers_use_stable_lines_and_never_clear_the_terminal() {
    let sh = fs::read_to_string(repo_root().join("scripts").join("install.sh"))
        .expect("read install.sh");
    for code in ["printf '\\r", "\\033[K", "1049h", "1049l", "\\033[2J"] {
        assert!(
            !sh.contains(code),
            "install.sh still uses a transient/clear sequence {code:?}"
        );
    }
    assert!(
        sh.contains("DP_LAST_MILESTONE"),
        "no stable milestone progress left in install.sh"
    );

    let ps1 = fs::read_to_string(repo_root().join("scripts").join("install.ps1"))
        .expect("read install.ps1");
    assert!(
        !ps1.contains("Write-Progress -Activity"),
        "install.ps1 still draws a transient progress bar"
    );
    assert!(
        ps1.contains("[Environment]::SetEnvironmentVariable('Path', $newPath, 'User')"),
        "install.ps1 no longer persists the User PATH in the registry"
    );
    assert!(
        ps1.contains("$env:Path = \"$env:Path;$installDirNormalized\""),
        "install.ps1 no longer updates the current process PATH"
    );
    let bare_exits: Vec<&str> = ps1
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            trimmed.starts_with("exit ") && !trimmed.starts_with('#')
        })
        .collect();
    assert!(
        bare_exits.is_empty(),
        "install.ps1 calls `exit` at top level (kills an iex host): {bare_exits:?}"
    );
    assert!(
        ps1.contains("Verify with: mn --version"),
        "PowerShell installer has no exact verification command"
    );
    assert!(
        ps1.contains("open a new terminal"),
        "PowerShell installer does not explain the new-shell requirement"
    );
}
