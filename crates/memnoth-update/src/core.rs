/// Whether a host names loopback literally (the only `http` allowed).
fn host_is_loopback(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare == "localhost"
        || bare.ends_with(".localhost")
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}
/// Whether a remote base names loopback literally (the only `http` allowed).
fn remote_is_loopback(base: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base) else {
        return false;
    };
    url.host_str().is_some_and(host_is_loopback)
}
/// A remote release source must be `https`, or `http` to a literal loopback
/// host (a staged local release server). Plain `http` to any other host —
/// and any URL with embedded credentials — would let the network rewrite the
/// artifact, the manifest and the checksums in one move.
pub fn validate_remote_base(base: &str) -> Result<()> {
    let url = reqwest::Url::parse(base).with_context(|| format!("not a URL: {base}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        bail!("release base URLs with embedded credentials are refused");
    }
    match url.scheme() {
        "https" => Ok(()),
        "http" if remote_is_loopback(base) => Ok(()),
        other => {
            bail!("release base scheme {other:?} is refused; use https, or http to a loopback host")
        }
    }
}
/// A redirect policy for release fetches: at most five hops, each staying on
/// `https` (or loopback `http`), never downgrading `https` to `http`, never
/// carrying credentials. The socket resolver is the system's; what this
/// policy owns is the scheme/host shape of every hop.
fn release_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("too many redirects");
        }
        let url = attempt.url();
        if !url.username().is_empty() || url.password().is_some() {
            return attempt.error("redirect to a URL with embedded credentials refused");
        }
        let downgrades = attempt
            .previous()
            .first()
            .is_some_and(|first| first.scheme() == "https" && url.scheme() == "http");
        if downgrades {
            return attempt.error("redirect downgrades https to http");
        }
        let ok = match url.scheme() {
            "https" => true,
            "http" => url.host_str().is_some_and(host_is_loopback),
            _ => false,
        };
        if ok {
            attempt.follow()
        } else {
            attempt.error("redirect refused: not https or loopback")
        }
    })
}
fn release_client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .redirect(release_redirect_policy())
        .no_proxy()
        .build()
        .context("cannot build the release client")
}
/// The public key baked into this build, if the release was built with one.
///
/// A key compiled into the binary is what makes signature verification
/// meaningful: a key read from the same host as the manifest would be signed
/// by whoever served the manifest.
pub fn compiled_in_pubkey() -> Option<String> {
    option_env!("MEMNOTH_MINISIGN_PUBKEY")
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_string)
}
/// The release artifact name this build would install.
///
/// `env::consts::OS` is not a target triple (`windows`, not
/// `pc-windows-msvc`), and the strings are computed at compile time so the
/// only honest mapping is an explicit table. The installer, the manifest and
/// the updater have to agree on it: when they disagree the update fails after
/// the download, with a message about a target the release does have.
pub fn target_triple() -> String {
    let arch = std::env::consts::ARCH;
    let os = std::env::consts::OS;
    match (arch, os) {
        ("x86_64", "windows") => "x86_64-pc-windows-msvc".to_string(),
        ("x86_64", "linux") => "x86_64-unknown-linux-gnu".to_string(),
        ("aarch64", "linux") => "aarch64-unknown-linux-gnu".to_string(),
        ("x86_64", "macos") => "x86_64-apple-darwin".to_string(),
        ("aarch64", "macos") => "aarch64-apple-darwin".to_string(),
        _ => format!("{arch}-{os}"),
    }
}
/// Allow (or forbid) the download bar for this process. Last writer wins; the
/// update path runs one download at a time.
pub fn set_progress(enabled: bool) {
    PROGRESS.store(enabled, std::sync::atomic::Ordering::Relaxed);
}
/// Install (or remove) the byte-count sink for downloads. Last writer wins, as
/// with [`set_progress`].
pub fn set_progress_handler(handler: Option<ProgressHandler>) {
    if let Ok(mut slot) = HANDLER.lock() {
        *slot = handler;
    }
}
fn unique_token() -> (u32, u128, u64) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let counter = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    (process::id(), nanos, counter)
}
/// Reserve a private temp file in `dir` (`O_EXCL`, `0600` on Unix) under an
/// unpredictable name and return its path and handle. No new dependency:
/// `pid + time-nanos + counter`, retried on the vanishingly unlikely clash.
fn private_temp_file(dir: &Path, prefix: &str, ext: &str) -> Result<(PathBuf, fs::File)> {
    for _ in 0..100 {
        let (pid, nanos, counter) = unique_token();
        let path = dir.join(format!("{prefix}-{pid}-{nanos}-{counter}.{ext}"));
        match create_new_file(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error)
                if error.chain().any(|cause| {
                    cause
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::AlreadyExists)
                }) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    bail!("cannot reserve a unique temp file in {}", dir.display())
}
/// Create a private temp directory in `dir` (exclusive `create_dir`).
fn private_temp_dir(dir: &Path, prefix: &str) -> Result<PathBuf> {
    for _ in 0..100 {
        let (pid, nanos, counter) = unique_token();
        let path = dir.join(format!("{prefix}-{pid}-{nanos}-{counter}"));
        match fs::create_dir(&path) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("cannot create {}", path.display()));
            }
        }
    }
    bail!("cannot create a unique temp directory in {}", dir.display())
}
/// Where the binary an update replaced is kept, so a rollback has something to
/// restore.
///
/// One name on every platform: `<exe>.old` next to the executable. It is a
/// file the updater owns, and `mn update --rollback` is the only thing that
/// moves it back.
pub fn backup_path(current_exe: &Path) -> PathBuf {
    let name = current_exe
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "memnoth".to_string());
    current_exe.with_file_name(format!("{name}.old"))
}
/// `current_exe` canonicalized when it exists, else as given. Operating on
/// the canonical path means a symlinked `mn` swaps the real `memnoth` beside
/// it, not the link target's neighbour by accident.
fn canonical_or(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
/// Copy `source` to a uniquely-named staging file beside `destination` and
/// return the staging path. Beside-the-destination is the point: `rename(2)`
/// and Windows `MoveFileEx` both fail across volumes (`EXDEV`), and an
/// extracted artifact in `%TEMP%` can live on another drive from the install.
/// The staging file is `O_EXCL`-created, never a guessed predictable name.
#[cfg(not(windows))]
fn stage_beside(source: &Path, destination: &Path) -> Result<PathBuf> {
    let name = destination
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "memnoth".to_string());
    for _ in 0..100 {
        let (pid, nanos, counter) = unique_token();
        let staging = destination.with_file_name(format!(".{name}.new-{pid}-{nanos}-{counter}"));
        match create_new_file(&staging) {
            Ok(mut file) => {
                let mut input = fs::File::open(source)
                    .with_context(|| format!("reading {}", source.display()))?;
                std::io::copy(&mut input, &mut file).with_context(|| {
                    format!(
                        "staging {} beside {}",
                        source.display(),
                        destination.display()
                    )
                })?;
                drop(file);
                make_executable(&staging)?;
                return Ok(staging);
            }
            Err(error)
                if error.chain().any(|cause| {
                    cause
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::AlreadyExists)
                }) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    bail!(
        "cannot reserve a staging name beside {}",
        destination.display()
    )
}
/// Refresh the sibling `mn`/`memnoth` alias after a swap or rollback.
///
/// The two names ship from one door, but they are not always the same file:
/// on Unix `mn` is usually a symlink to `memnoth` (which rename-over keeps
/// valid, and which is re-pointed here if it was a copy), while on Windows
/// `mn.exe` is a *copy* of the build — swapping `memnoth.exe` alone leaves
/// `mn.exe` running the old version forever. When the sibling exists as a
/// regular file it is replaced with the new bytes (staged beside it, moved
/// aside first on Windows where a running image cannot be overwritten); when
/// it is a symlink on Unix it is re-pointed at the canonical file name; when
/// it does not exist nothing is created. Best-effort at call sites: the swap
/// has already landed, so a stale alias must not turn a good update into a
/// reported failure.
pub fn refresh_sibling_alias(current_exe: &Path) -> Result<()> {
    let canon = canonical_or(current_exe);
    let Some(name) = canon
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
    else {
        return Ok(());
    };
    let suffix = std::env::consts::EXE_SUFFIX;
    let stem = name.strip_suffix(suffix).unwrap_or(&name);
    let alias_stem = match stem {
        "memnoth" => "mn",
        "mn" => "memnoth",
        _ => return Ok(()),
    };
    let alias = canon.with_file_name(format!("{alias_stem}{suffix}"));
    let Ok(meta) = fs::symlink_metadata(&alias) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            let target = canon
                .file_name()
                .map(|n| n.to_os_string())
                .unwrap_or_default();
            for _ in 0..100 {
                let (pid, nanos, counter) = unique_token();
                let staging =
                    alias.with_file_name(format!(".{alias_stem}.new-{pid}-{nanos}-{counter}"));
                match std::os::unix::fs::symlink(&target, &staging) {
                    Ok(()) => {
                        fs::rename(&staging, &alias)
                            .with_context(|| format!("re-pointing alias {}", alias.display()))?;
                        return Ok(());
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        continue;
                    }
                    Err(error) => return Err(error).context("creating the alias staging link"),
                }
            }
            bail!(
                "cannot reserve an alias staging name beside {}",
                alias.display()
            );
        }
        #[cfg(not(unix))]
        {
            // A symlink names its target by path, so a rename-swapped target
            // is what it already points at; nothing to refresh.
            Ok(())
        }
    } else {
        #[cfg(windows)]
        {
            let (pid, nanos, counter) = unique_token();
            let aside = alias.with_file_name(format!(
                "{alias_stem}{suffix}.alias-old-{pid}-{nanos}-{counter}"
            ));
            fs::rename(&alias, &aside)
                .with_context(|| format!("moving alias {} aside", alias.display()))?;
            match windows_place(&canon, &alias) {
                Ok(()) => {
                    let _ = fs::remove_file(&aside);
                    Ok(())
                }
                Err(error) => {
                    let _ = fs::rename(&aside, &alias);
                    Err(error)
                }
            }
        }
        #[cfg(not(windows))]
        {
            // Unix (and fallback): stage beside the alias, then rename over
            // it — atomic, same-volume, and a reader never sees half a copy.
            let staging = stage_beside(&canon, &alias)?;
            match fs::rename(&staging, &alias) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let _ = fs::remove_file(&staging);
                    Err(error).with_context(|| format!("refreshing alias {}", alias.display()))
                }
            }
        }
    }
}
/// Perform atomic swap of binary on Unix, keeping the replaced binary.
///
/// The new bytes are staged beside the destination first (never renamed
/// across filesystems), the installed binary is renamed to its `.old` slot,
/// and the staged file is renamed into place. If that second rename fails
/// the previous binary is renamed back: a failed update leaves the install
/// exactly as it was, never missing.
#[cfg(unix)]
pub fn atomic_swap_unix(current_exe: &Path, new_exe: &Path) -> Result<()> {
    let current = canonical_or(current_exe);
    let staging = stage_beside(new_exe, &current)?;
    let backup = backup_path(&current);
    let _ = fs::remove_file(&backup);
    if let Err(error) = fs::rename(&current, &backup) {
        let _ = fs::remove_file(&staging);
        return Err(error).with_context(|| format!("Failed to keep {}", current.display()));
    }
    match fs::rename(&staging, &current) {
        Ok(()) => {
            let _ = refresh_sibling_alias(&current);
            Ok(())
        }
        Err(error) => {
            let restored = fs::rename(&backup, &current).is_ok();
            let _ = fs::remove_file(&staging);
            Err(error).with_context(|| {
                format!(
                    "Failed to atomically replace {} (previous binary {})",
                    current.display(),
                    if restored {
                        "restored; nothing was changed"
                    } else {
                        "left at the .old slot; run `mn update --rollback`"
                    }
                )
            })
        }
    }
}
/// Place `source` at `destination` on Windows, tolerating both a stale handle
/// and a source on another volume.
///
/// `fs::rename` alone fails in two real installs: `%TEMP%` can be on a
/// different drive from an npm vendor directory (`ERROR_NOT_SAME_DEVICE`), and
/// an antivirus or an npm child that just ran `source --version` can hold the
/// file for a few hundred milliseconds. Staging beside the destination keeps
/// the final move on one volume, and a short retry absorbs the transient lock.
#[cfg(windows)]
fn windows_place(source: &Path, destination: &Path) -> Result<()> {
    let name = destination
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "memnoth.exe".to_string());
    let (pid, nanos, counter) = unique_token();
    let staging = destination.with_file_name(format!(".{name}.new-{pid}-{nanos}-{counter}"));
    fs::copy(source, &staging).with_context(|| {
        format!(
            "staging {} next to {}",
            source.display(),
            destination.display()
        )
    })?;

    let mut last_error = None;
    for _ in 0..20 {
        match fs::rename(&staging, destination) {
            Ok(()) => return Ok(()),
            Err(error) => {
                last_error = Some(error);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    let error = last_error.unwrap_or_else(|| std::io::Error::other("rename did not run"));
    let _ = fs::remove_file(&staging);
    Err(error).with_context(|| format!("Failed to move new exe to {}", destination.display()))
}
/// Perform atomic swap of binary on Windows (rename running exe to .old then move new).
///
/// Windows refuses to write over a running image, but it does allow the image
/// file to be *renamed*: the running process keeps its handle and the name is
/// free for the new build. So an update installs while a session is open, and
/// that session finishes on the build it started with.
#[cfg(windows)]
pub fn atomic_swap_windows(current_exe: &Path, new_exe: &Path) -> Result<()> {
    let canonical = canonical_or(current_exe);
    let current_exe = canonical.as_path();
    let old_path = backup_path(current_exe);

    // A previous update may have left a `.old` that is still mapped by another
    // running copy. Failing here would refuse a perfectly good update over a
    // file nobody is reading, so the stale one is moved aside instead.
    if old_path.exists() && fs::remove_file(&old_path).is_err() {
        let aside = current_exe.with_file_name(format!(
            "{}.{}",
            old_path.file_name().unwrap_or_default().to_string_lossy(),
            Utc::now().timestamp_millis()
        ));
        fs::rename(&old_path, aside).with_context(|| {
            format!(
                "cannot clear the previous backup {} (it is in use)",
                old_path.display()
            )
        })?;
    }

    // Rename current exe to .old
    fs::rename(current_exe, &old_path)
        .with_context(|| format!("Failed to rename {} to .old", current_exe.display()))?;

    // Move new exe into place. A failed move must put the old bytes back:
    // leaving the install directory with only `memnoth.exe.old` turns a
    // recoverable update error into an unusable `mn` on the next launch.
    if let Err(error) = windows_place(new_exe, current_exe) {
        let restored = fs::rename(&old_path, current_exe).is_ok();
        return Err(error.context(format!(
            "the previous binary was {}",
            if restored {
                "restored; nothing was changed"
            } else {
                "left at the .old slot; run `mn update --rollback`"
            }
        )));
    }

    // The previous binary stays at `backup_path` rather than being deleted: a
    // release that answers `--version` can still be wrong for the machine, and
    // `mn update --rollback` is the way back.

    // `mn.exe` beside `memnoth.exe` is a copy, not a link: refresh it so the
    // short name runs the new build too.
    let _ = refresh_sibling_alias(current_exe);
    Ok(())
}
/// Cross-platform atomic swap.
pub fn atomic_swap(current_exe: &Path, new_exe: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        atomic_swap_unix(current_exe, new_exe)
    }
    #[cfg(windows)]
    {
        atomic_swap_windows(current_exe, new_exe)
    }
    #[cfg(not(any(unix, windows)))]
    {
        // Fallback for other platforms: same stage-beside + restore shape.
        let current = canonical_or(current_exe);
        let staging = stage_beside(new_exe, &current)?;
        let backup = backup_path(&current);
        let _ = fs::remove_file(&backup);
        fs::rename(&current, &backup)
            .with_context(|| format!("Failed to keep {}", current.display()))?;
        match fs::rename(&staging, &current) {
            Ok(()) => {
                let _ = refresh_sibling_alias(&current);
                Ok(())
            }
            Err(error) => {
                let restored = fs::rename(&backup, &current).is_ok();
                let _ = fs::remove_file(&staging);
                Err(error).with_context(|| {
                    format!(
                        "previous binary {}",
                        if restored {
                            "restored"
                        } else {
                            "left at the .old slot"
                        }
                    )
                })
            }
        }
    }
}
/// Restore the binary the last update replaced.
///
/// Unix renames the backup over the running executable, which the kernel
/// allows. Windows cannot replace a running image, so the move is handed to a
/// short-lived shell that waits for this process to exit. The running image is
/// renamed aside first: NTFS permits that, and without it `move` cannot write
/// over the live file. The returned path is the backup either way; the caller
/// prints what it is about to do so nobody has to guess when the swap lands.
pub fn rollback_binary(current_exe: &Path) -> Result<PathBuf> {
    let backup = backup_path(current_exe);
    if !backup.exists() {
        bail!(
            "no previous binary at {} — nothing to roll back to",
            backup.display()
        );
    }

    #[cfg(unix)]
    {
        fs::rename(&backup, current_exe)
            .with_context(|| format!("Failed to restore {}", current_exe.display()))?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        // `ping` is the portable sleep on a stock Windows install.
        let mut child = std::process::Command::new("cmd")
            .arg("/C")
            .raw_arg(format!(
                "ping -n 3 127.0.0.1 >NUL & move /Y \"{}\" \"{}.pre-rollback\" & move /Y \"{}\" \"{}\"",
                current_exe.display(),
                current_exe.display(),
                backup.display(),
                current_exe.display()
            ))
            .spawn()
            .with_context(|| "Failed to schedule the rollback".to_string())?;
        // Wait for the swap instead of reporting success while the old bytes
        // are still in place. The shell renames the running image aside first,
        // so waiting costs a couple of seconds but makes the receipt honest.
        let status = child
            .wait()
            .with_context(|| "Failed to wait for the rollback".to_string())?;
        if !status.success() {
            bail!("the rollback swap failed with {status}");
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        fs::rename(&backup, current_exe)?;
    }

    // A copy-alias (`mn.exe`) must roll back with the binary it copies.
    let _ = refresh_sibling_alias(current_exe);
    Ok(backup)
}
/// Name of the MCP server beside a CLI binary.
pub fn mcp_binary_path(current_exe: &Path) -> PathBuf {
    current_exe.with_file_name(format!("memnoth-mcp{}", std::env::consts::EXE_SUFFIX))
}
/// Whether a binary path is the vendored binary inside an npm package.
///
/// The full-product package places `memnoth` and `memnoth-mcp` under
/// `node_modules/@astrivya/memnoth/vendor/<platform>-<arch>/`. Those are real
/// binaries the updater can swap in place, so an npm install is not refused as
/// "managed" here: when the release channel does carry a newer signed build,
/// `/update` replaces both halves of the package just as it does an installer
/// install. The no-update answer uses this predicate to point at npm rather
/// than blaming the package for a release mirror that has not caught up.
///
/// Both separator styles are accepted because the same package is installed on
/// Windows and Unix. Bun's default global layout
/// (`~/.bun/install/global/node_modules/...`) matches the same path, so an
/// install through Bun is recognised too. The standalone
/// `@astrivya/memnoth-mcp` package is included so its launcher gets the same
/// honest answer.
pub fn is_npm_package_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().to_lowercase().replace('\\', "/");
    normalized.contains("/node_modules/@astrivya/memnoth/")
        || normalized.contains("/node_modules/@astrivya/memnoth-mcp/")
}
/// Get the cache file path for passive update checks.
fn cache_path() -> Result<PathBuf> {
    let home = home_dir().ok_or_else(|| anyhow!("Could not determine home directory"))?;
    Ok(home.join(".memnoth").join("update.json"))
}
/// Whether a passive check may speak.
///
/// `opted_out` is the environment's answer (`NO_UPDATE_NOTIFIER`, `CI`) passed
/// in rather than read here: a rule that decides whether to interrupt someone
/// is worth a test, and a test that mutates this process's environment is a
/// race against every other test in the binary.
///
/// The window is a day. Ten launches in an afternoon ask the release host once
/// and tell the person once; a check that has not had its turn says nothing and
/// writes nothing.
pub fn wants_notification(config: &UpdateConfig, cache: &UpdateCache, opted_out: bool) -> bool {
    if config.passive_disabled || config.quiet || opted_out {
        return false;
    }
    Utc::now() - cache.last_check >= Duration::hours(24)
}
/// [`wants_notification`] against this process's environment.
pub fn should_notify(config: &UpdateConfig, cache: &UpdateCache) -> bool {
    wants_notification(
        config,
        cache,
        std::env::var("NO_UPDATE_NOTIFIER").is_ok() || std::env::var("CI").is_ok(),
    )
}
/// Which component an archive entry is, by the name the installer uses.
fn archive_component(path: &Path) -> Option<Component> {
    match path.file_name().and_then(|name| name.to_str()) {
        Some("memnoth" | "memnoth.exe") => Some(Component::Cli),
        Some("memnoth-mcp" | "memnoth-mcp.exe") => Some(Component::Mcp),
        _ => None,
    }
}
/// Unpack every component a release archive ships.
///
/// The installer and the updater have to agree about what a release artifact
/// is. They do: one archive per target, containing `memnoth` (or
/// `memnoth.exe`) and its `memnoth-mcp` server. Unpacking here is the only way
/// that agreement survives the download.
fn extract_artifacts(archive: &Path, dir: &Path) -> Result<UpdateArtifacts> {
    fs::create_dir_all(dir)?;
    let mut found = UpdateArtifacts::default();

    let name = archive
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();

    if name.ends_with(".zip") {
        let file = fs::File::open(archive)?;
        let mut zip =
            zip::ZipArchive::new(file).with_context(|| format!("opening {}", archive.display()))?;
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index)?;
            let path = PathBuf::from(entry.name()?.into_owned());
            let out = dir.join(path.file_name().unwrap_or_default());
            // A zip entry must be read through the archive, not opened from
            // disk: only `entry` knows how to decompress it.
            match archive_component(&path) {
                Some(Component::Cli) if found.cli.as_os_str().is_empty() => {
                    let mut target = fs::File::create(&out)?;
                    copy_bounded(&mut entry, &mut target, MAX_ARCHIVE_BYTES)?;
                    make_executable(&out)?;
                    found.cli = out;
                }
                Some(Component::Mcp) if found.mcp.is_none() => {
                    let mut target = fs::File::create(&out)?;
                    copy_bounded(&mut entry, &mut target, MAX_ARCHIVE_BYTES)?;
                    make_executable(&out)?;
                    found.mcp = Some(out);
                }
                _ => {}
            }
        }
    } else {
        let file = fs::File::open(archive)?;
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
        for entry in tar.entries()? {
            let mut entry = entry?;
            let path = entry.path()?.to_path_buf();
            let out = dir.join(path.file_name().unwrap_or_default());
            match archive_component(&path) {
                Some(Component::Cli) if found.cli.as_os_str().is_empty() => {
                    let mut target = fs::File::create(&out)?;
                    copy_bounded(&mut entry, &mut target, MAX_ARCHIVE_BYTES)?;
                    make_executable(&out)?;
                    found.cli = out;
                }
                Some(Component::Mcp) if found.mcp.is_none() => {
                    let mut target = fs::File::create(&out)?;
                    copy_bounded(&mut entry, &mut target, MAX_ARCHIVE_BYTES)?;
                    make_executable(&out)?;
                    found.mcp = Some(out);
                }
                _ => {}
            }
        }
    }

    if found.cli.as_os_str().is_empty() {
        bail!(UpdateError::InvalidManifest(format!(
            "{} does not contain a memnoth binary",
            archive.display()
        )))
    }
    Ok(found)
}
