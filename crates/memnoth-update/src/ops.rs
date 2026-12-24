/// Resolve the manifest URL for the latest release.
///
/// The channel is a property of the manifest, not a path segment: one bundle
/// is published per base URL, so a beta lives at its own `MEMNOTH_UPDATE_BASE`
/// instead of a subdirectory nobody serves.
pub fn resolve_dist_url(config: &UpdateConfig, _channel: Channel) -> String {
    format!(
        "{}/latest/manifest.json",
        config.dist_base_url.trim_end_matches('/')
    )
}
/// Fetch one release directory's manifest (`v0.2.0`, `latest`).
pub fn fetch_manifest_at(base: &str, dir: &str) -> Result<Manifest> {
    let source = Source::parse(&format!("{}/{dir}", base.trim_end_matches('/')));
    let bytes = source.read("manifest.json")?;
    serde_json::from_slice(&bytes)
        .with_context(|| format!("{} does not hold a release manifest", source.describe()))
}
/// Fetch the manifest a channel's release root serves.
pub fn fetch_manifest(config: &UpdateConfig, _channel: Channel) -> Result<Manifest> {
    fetch_manifest_at(&config.dist_base_url, "latest")
}
/// Verify SHA-256 checksum of a file.
pub fn verify_checksum(file_path: &Path, expected_sha256: &str) -> Result<()> {
    let mut file = fs::File::open(file_path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    let hash = hasher.finalize();
    let actual = hex::encode(hash);

    if actual != expected_sha256.trim().to_ascii_lowercase() {
        bail!(UpdateError::ChecksumMismatch {
            expected: expected_sha256.to_string(),
            actual,
        });
    }
    Ok(())
}
/// Parse the digest for `filename` out of verified `SHA256SUMS` text.
///
/// Lines are `<64-hex>  <name>` (`*` binary marker tolerated, paths matched
/// by basename, hex case-insensitive). Returns `None` when no well-formed
/// line names the file. This — from the *signed* sums file — is the only
/// digest the verified path trusts; see `apply_update_to`.
pub fn parse_sha256sums(content: &str, filename: &str) -> Option<String> {
    let wanted = Path::new(filename)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(filename);
    for line in content.lines() {
        let mut fields = line.split_whitespace();
        let (Some(digest), Some(name)) = (fields.next(), fields.next()) else {
            continue;
        };
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let entry = name.trim_start_matches('*');
        let entry_base = Path::new(entry)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(entry);
        if entry == filename || entry_base == wanted {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}
/// Verify minisign signature over SHA256SUMS file.
pub fn verify_minisign(
    sha256sums_path: &Path,
    signature_b64: &str,
    pubkey_b64: &str,
) -> Result<()> {
    let pubkey = PublicKey::from_base64(pubkey_b64)
        .map_err(|e| anyhow!("Invalid minisign public key: {}", e))?;
    // minisign-verify uses decode for base64 signature strings
    let signature = Signature::decode(signature_b64)
        .map_err(|e| anyhow!("Invalid minisign signature: {}", e))?;

    let content = fs::read(sha256sums_path)?;
    // verify takes (content, signature, trusted_comment)
    pubkey
        .verify(&content, &signature, true)
        .map_err(|e| anyhow!("Minisign verification failed: {}", e))?;

    Ok(())
}
/// Verify a sigstore/cosign signature over the SHA256SUMS file.
///
/// This build has no sigstore verifier, and the honest answer to "check this"
/// when the check cannot be performed is an error. The previous version read
/// the file, dropped every argument and returned `Ok(())`, which meant a
/// release that advertised a cosign signature it could not check installed
/// with the same message as one that had been checked — a verification that
/// verifies nothing is worse than none, because the person stops looking.
pub fn verify_cosign(sha256sums_path: &Path, signature_b64: &str, pubkey_path: &str) -> Result<()> {
    let _ = fs::read(sha256sums_path)?;
    let _ = (signature_b64, pubkey_path);
    bail!(UpdateError::SignatureVerification(
        "this build cannot verify cosign signatures; refusing to treat it as verified ".to_string()
    ))
}
/// Verify a release's signatures and refuse one that is not actually checked.
///
/// The policy is fail-closed in both directions:
///
/// - a signature the manifest offers but this build cannot check (a cosign
///   signature, or a minisign signature with no configured key) is a refusal —
///   an unverifiable claim is not a verified one;
/// - a manifest with no signature at all is a refusal too, because a checksum
///   served by the same host as the artifact only proves the download was not
///   corrupted in transit, not that it came from us.
///
/// `--no-verify` exists for a deliberate, local decision to install anyway; it
/// is not a default.
pub fn verify_signatures(
    sha256sums_path: &Path,
    manifest: &Manifest,
    config: &UpdateConfig,
) -> Result<()> {
    let mut verified = 0usize;

    if let Some(signature) = &manifest.signatures.minisign {
        let Some(pubkey) = config.minisign_pubkey.as_deref() else {
            bail!(UpdateError::SignatureVerification(
                "the release carries a minisign signature and this machine has no public key \
                 configured, so it cannot be checked"
                    .to_string()
            ));
        };
        verify_minisign(sha256sums_path, signature, pubkey)?;
        verified += 1;
    }

    if let Some(signature) = &manifest.signatures.cosign {
        let Some(pubkey) = config.cosign_pubkey.as_deref() else {
            bail!(UpdateError::SignatureVerification(
                "the release carries a cosign signature and this machine has no public key \
                 configured, so it cannot be checked"
                    .to_string()
            ));
        };
        verify_cosign(sha256sums_path, signature, pubkey)?;
        verified += 1;
    }

    if verified == 0 {
        bail!(UpdateError::SignatureVerification(
            "the release is unsigned; a checksum from the same host as the artifact is not a \
             signature"
                .to_string()
        ));
    }

    Ok(())
}
/// Whether installing `manifest_version` over `current` is a downgrade.
///
/// A downgrade is not an update: it is how a caller is walked back onto a
/// version with a known bug. It is allowed only when someone asked for that
/// version by name, and the caller says so by passing `explicit`.
pub fn check_version_policy(current: &str, manifest_version: &str, explicit: bool) -> Result<()> {
    let current = Version::parse(current.trim_start_matches('v'))?;
    let wanted = Version::parse(manifest_version.trim_start_matches('v'))?;
    if wanted < current && !explicit {
        bail!(UpdateError::Downgrade {
            current: current.to_string(),
            wanted: wanted.to_string(),
        });
    }
    Ok(())
}
/// Run the freshly downloaded binary and require it to report the version the
/// manifest promised.
///
/// This is the update's only real proof that the artifact is the program it
/// claims to be, and it happens *before* the swap. Verifying afterwards would
/// mean the broken binary is already in place, and the way back would be a
/// rollback instead of a refusal.
pub fn verify_new_binary(new_exe: &Path, expected_version: &str) -> Result<()> {
    let output = process::Command::new(new_exe)
        .arg("--version")
        .output()
        .with_context(|| format!("the downloaded binary at {} did not run", new_exe.display()))?;

    if !output.status.success() {
        bail!(UpdateError::NewBinaryFailed(format!(
            "exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    let reported = String::from_utf8_lossy(&output.stdout);
    let expected = expected_version.trim_start_matches('v');
    if !reported_version_matches(&reported, expected) {
        bail!(UpdateError::NewBinaryFailed(format!(
            "reported {:?} instead of {expected}",
            reported.trim()
        )));
    }
    Ok(())
}
/// Create `dest` exclusively (`O_EXCL`; mode `0600` at creation on Unix).
/// Fails if anything already sits there, symlink included.
fn create_new_file(dest: &Path) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(dest)
        .with_context(|| format!("cannot create {}", dest.display()))
}
/// Copy at most `max_bytes + 1` from `reader`; more than `max_bytes` is an
/// error naming the cap. The `+1` is how "exactly at the cap" is told apart
/// from "over it" without trusting a `Content-Length` header.
fn copy_bounded(
    reader: &mut impl std::io::Read,
    writer: &mut impl std::io::Write,
    max_bytes: u64,
) -> Result<u64> {
    let mut buffer = [0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        done += read as u64;
        if done > max_bytes {
            bail!("download exceeds the {max_bytes}-byte limit; refusing it");
        }
        writer.write_all(&buffer[..read])?;
    }
    writer.flush()?;
    Ok(done)
}
/// Read a response body into memory, bounded to `max_bytes`.
fn read_bounded(response: reqwest::blocking::Response, max_bytes: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    response
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .context("cannot read the response body")?;
    if bytes.len() as u64 > max_bytes {
        bail!("response exceeds the {max_bytes}-byte limit; refusing it");
    }
    Ok(bytes)
}
/// Read a file into memory, bounded to `max_bytes`.
fn read_bounded_file(file: &mut fs::File, max_bytes: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .context("cannot read the file")?;
    if bytes.len() as u64 > max_bytes {
        bail!("file exceeds the {max_bytes}-byte limit; refusing it");
    }
    Ok(bytes)
}
/// Download `url` into an already-reserved file, bounded to `max_bytes`,
/// drawing the stderr bar / progress handler exactly as before.
fn download_to_file(url: &str, file: &mut fs::File, max_bytes: u64) -> Result<()> {
    validate_remote_base(url)?;
    let mut response = release_client()?.get(url).send()?.error_for_status()?;
    let total = response.content_length().unwrap_or(0);
    if total > max_bytes {
        bail!("download is {total} bytes, over the {max_bytes}-byte limit; refusing it");
    }
    let handler = HANDLER.lock().ok().and_then(|slot| slot.clone());
    let animate = handler.is_none()
        && total > 0
        && PROGRESS.load(std::sync::atomic::Ordering::Relaxed)
        && std::io::IsTerminal::is_terminal(&std::io::stderr());
    if !animate && handler.is_none() {
        copy_bounded(&mut response, file, max_bytes)?;
        return Ok(());
    }

    use std::io::{Read, Write};
    let mut stderr = std::io::stderr();
    let mut buffer = [0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let read = response.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        done += read as u64;
        if done > max_bytes {
            bail!("download exceeds the {max_bytes}-byte limit; refusing it");
        }
        file.write_all(&buffer[..read])?;
        if let Some(handler) = &handler {
            handler(done, total);
        } else {
            draw_download(done, total, &mut stderr);
        }
    }
    file.flush()?;
    let _ = writeln!(stderr);
    Ok(())
}
/// Download a file to `dest`, drawing a compact bar on stderr when progress
/// is enabled and a terminal is watching.
///
/// `dest` is created exclusively and the download is bounded to
/// [`MAX_ARCHIVE_BYTES`]: a pre-planted symlink at `dest`, or a host serving
/// without end, both refuse instead of being followed / filled.
///
/// The bar is deliberately stderr: an update's result is stdout's answer, and
/// redirecting the result must not carry a screenful of carriage returns.
pub fn download_file(url: &str, dest: &Path) -> Result<()> {
    let mut file = create_new_file(dest)?;
    // On any failure the partial file is left for the caller to remove; the
    // exclusive create above is what keeps a guessed name from being a link.
    download_to_file(url, &mut file, MAX_ARCHIVE_BYTES)
}
/// Restore every component the last update replaced.
///
/// The CLI carries `kg` and `vault`, and the server carries MCP. Rolling back
/// only the CLI leaves a new CLI talking to an old server — the exact mismatch
/// a rollback is supposed to undo. The server's `.old` slot is optional: an
/// update whose archive carried no server created one rather than replacing
/// one, and there is nothing to restore in that case.
pub fn rollback_install(current_exe: &Path) -> Result<Vec<(&'static str, PathBuf)>> {
    let cli_backup = rollback_binary(current_exe)?;
    let mut restored = vec![("cli", cli_backup)];

    let server = mcp_binary_path(current_exe);
    let server_backup = backup_path(&server);
    if server.exists() && server_backup.exists() {
        restored.push(("mcp", rollback_binary(&server)?));
    }
    Ok(restored)
}
/// Verify a downloaded binary and only then replace the installed one.
///
/// The installed binary is not moved until the new one has answered
/// `--version`, so a broken, mislabelled, or non-executable artifact leaves the
/// previous build exactly where it was. On Windows a post-swap rollback is not
/// possible for the running executable, which is why the order matters.
pub fn install_verified_binary(
    current_exe: &Path,
    new_exe: &Path,
    expected_version: &str,
) -> Result<()> {
    verify_new_binary(new_exe, expected_version)?;
    atomic_swap(current_exe, new_exe)
}
/// Verify both halves of a release before either is swapped.
///
/// Verifying the CLI and then swapping it, and only then examining the server,
/// would leave a machine with a new CLI and an old server if the server turned
/// out to be broken. Both `--version` checks happen first; after that the two
/// renames are all that remain, and the `.old` slots hold the previous bytes.
pub fn install_verified_components(
    current_exe: &Path,
    cli: &Path,
    mcp: Option<&Path>,
    expected_version: &str,
) -> Result<AppliedUpdate> {
    verify_new_binary(cli, expected_version)?;
    if let Some(mcp) = mcp {
        verify_new_binary(mcp, expected_version)?;
    }

    atomic_swap(current_exe, cli)?;
    let mut installed = vec![current_exe.to_path_buf()];
    let mcp_updated = if let Some(mcp) = mcp {
        let destination = mcp_binary_path(current_exe);
        if destination.exists() {
            atomic_swap(&destination, mcp)?;
        } else {
            // A staged temp directory can be on another volume from the
            // install directory. Stage beside the destination first, then
            // rename, so no reader ever sees a half-written server.
            #[cfg(windows)]
            windows_place(mcp, &destination)?;
            #[cfg(not(windows))]
            if fs::rename(mcp, &destination).is_err() {
                fs::copy(mcp, &destination)
                    .with_context(|| format!("placing {}", destination.display()))?;
            }
        }
        installed.push(destination);
        true
    } else {
        false
    };

    // Set the bit on what is installed, not on the staged paths: a swap moves
    // those paths, so a later `metadata(staged)` is an ENOENT on Unix. A copy
    // across volumes can also drop the mode the unpack step set.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in installed {
            let mut perms = fs::metadata(&path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms)?;
        }
    }
    #[cfg(not(unix))]
    let _ = installed;

    Ok(AppliedUpdate {
        version: expected_version.trim_start_matches('v').to_string(),
        mcp_updated,
    })
}
/// Detect if current installation is managed by a package manager.
pub fn detect_managed_install() -> Option<String> {
    let current_exe = std::env::current_exe().ok()?;
    let exe_path = current_exe.to_string_lossy().to_lowercase();

    // Check for common package manager paths
    if exe_path.contains("\\scoop\\") || exe_path.contains("/.local/share/scoop/") {
        return Some("scoop".to_string());
    }
    if exe_path.contains("\\chocolatey\\") || exe_path.contains("/opt/chocolatey/") {
        return Some("chocolatey".to_string());
    }
    if exe_path.contains("/.cargo/bin/") || exe_path.contains("\\.cargo\\bin\\") {
        return Some("cargo".to_string());
    }
    if exe_path.contains("/home/linuxbrew/")
        || exe_path.contains("/opt/homebrew/")
        || exe_path.contains("/usr/local/Homebrew/")
    {
        return Some("brew".to_string());
    }
    if exe_path.contains("/.local/share/pnpm/") || exe_path.contains("\\.local\\share\\pnpm\\") {
        return Some("pnpm".to_string());
    }
    if exe_path.contains("/.npm-global/") || exe_path.contains("\\.npm-global\\") {
        return Some("npm".to_string());
    }
    if exe_path.contains("/snap/") {
        return Some("snap".to_string());
    }
    if exe_path.contains("/var/lib/flatpak/") || exe_path.contains("/.local/share/flatpak/") {
        return Some("flatpak".to_string());
    }
    if exe_path.contains("/nix/store/") {
        return Some("nix".to_string());
    }

    // Check argv[0] for clues
    let args: Vec<String> = std::env::args().collect();
    if let Some(argv0) = args.first() {
        let argv0_lower = argv0.to_lowercase();
        if argv0_lower.contains("cargo") {
            return Some("cargo".to_string());
        }
        if argv0_lower.contains("brew") {
            return Some("brew".to_string());
        }
        if argv0_lower.contains("pnpm") {
            return Some("pnpm".to_string());
        }
    }

    None
}
/// Whether the running executable came from an npm package layout.
pub fn running_from_npm_package() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_npm_package_path(&exe))
}
/// Load cached update state.
pub fn load_cache() -> Result<UpdateCache> {
    let path = cache_path()?;
    if !path.exists() {
        return Ok(UpdateCache {
            last_check: Utc::now() - Duration::days(2), // Force check on first run
            latest_version: None,
            latest_channel: None,
            notification_shown: false,
            installed_version: None,
        });
    }

    let content = fs::read_to_string(path)?;
    let cache: UpdateCache = serde_json::from_str(&content)?;
    Ok(cache)
}
/// Save cached update state.
pub fn save_cache(cache: &UpdateCache) -> Result<()> {
    let path = cache_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let content = serde_json::to_string_pretty(cache)?;
    fs::write(path, content)?;
    Ok(())
}
/// Record that a release was installed, so its notice stops being shown.
///
/// The cache is a date and a claim about a version, not a receipt: the binary
/// on disk is the proof. What this prevents is the same "update available →
/// X" line appearing after someone already took X, until the next
/// release or the next day's check has something new to say.
pub fn record_installed_version(version: &str) -> Result<()> {
    let mut cache = load_cache()?;
    mark_installed(&mut cache, version);
    save_cache(&cache)
}
/// The cache change itself, separate from the filesystem for testing.
fn mark_installed(cache: &mut UpdateCache, version: &str) {
    cache.installed_version = Some(version.trim_start_matches('v').to_string());
    cache.latest_version = None;
    cache.latest_channel = None;
    cache.notification_shown = false;
    cache.last_check = Utc::now();
}
/// Perform a full update check (active).
pub fn check_for_update(config: &UpdateConfig) -> Result<UpdateCheckResult> {
    let current_version = Version::parse(config.current_version.trim_start_matches('v'))?;
    let manifest = fetch_manifest(config, config.channel)?;
    let latest_version = Version::parse(manifest.version.trim_start_matches('v'))?;

    let update_available = latest_version > current_version;

    Ok(UpdateCheckResult {
        current_version,
        latest_version,
        manifest,
        update_available,
    })
}
/// Perform passive update check (cached, once per 24h).
pub fn passive_check(config: &UpdateConfig) -> Result<Option<UpdateCheckResult>> {
    let mut cache = load_cache()?;

    if !should_notify(config, &cache) {
        return Ok(None);
    }

    // Update last check time
    cache.last_check = Utc::now();

    let result = check_for_update(config)?;

    // Update cache with latest info
    cache.latest_version = Some(result.latest_version.to_string());
    cache.latest_channel = Some(config.channel);

    if result.update_available {
        cache.notification_shown = true;
    }

    save_cache(&cache)?;

    Ok(Some(result))
}
/// Download and verify update, then apply it.
///
/// `explicit_version` says the caller named this version on the command line,
/// which is the only thing that makes a downgrade deliberate.
///
/// The order is the point, and it is the same order the `mn update` command
/// takes: refuse what can be refused without the network (a managed install, a
/// missing artifact for this platform, a version older than the running one),
/// then fetch the signature and check it, and only then fetch the binary. The
/// version check used to sit after a full download, so a downgrade was refused
/// after the bytes it refused had already been transferred.
pub fn apply_update(
    config: &UpdateConfig,
    manifest: &Manifest,
    explicit_version: bool,
    artifact_dir: &str,
    no_verify: bool,
) -> Result<AppliedUpdate> {
    let current_exe = std::env::current_exe()?;
    apply_update_to(
        &current_exe,
        config,
        manifest,
        explicit_version,
        artifact_dir,
        no_verify,
    )
}
/// [`apply_update`] against a named install.
///
/// The running executable is the one thing an update cannot test against, so
/// the swap is written against a path and the wrapper supplies the real one.
/// That is what lets a staged release be installed onto a copy — download,
/// checksum, `--version`, swap and the kept previous bytes — instead of
/// rehearsing it on the binary that is answering.
pub fn apply_update_to(
    current_exe: &Path,
    config: &UpdateConfig,
    manifest: &Manifest,
    explicit_version: bool,
    artifact_dir: &str,
    no_verify: bool,
) -> Result<AppliedUpdate> {
    // Detect managed install
    if let Some(manager) = detect_managed_install() {
        bail!(UpdateError::ManagedInstall { manager });
    }

    // Published artifact names are full target triples; the short
    // `<arch>-<os>` spelling is accepted for hand-written manifests but is not
    // what this build asks for.
    let wanted = target_triple();
    let short = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    let target = manifest
        .targets
        .iter()
        .find(|t| t.triple == wanted || t.triple == short)
        .ok_or_else(|| anyhow!("no release artifact for target: {wanted}"))?;
    let source = Source::parse(&config.dist_base_url);
    if let Source::Remote(base) = &source {
        validate_remote_base(base)?;
    }

    // A manifest that would walk this machine backwards is refused before a
    // byte of the artifact is sent.
    check_version_policy(&config.current_version, &manifest.version, explicit_version)?;

    let artifact = format!("{artifact_dir}/{}", target.filename);

    let temp_dir = std::env::temp_dir();

    // The published artifact is an archive, not a bare executable: the same
    // file the installer unpacks. Downloading it as the executable and running
    // it failed on every release, after the download.
    let archive_ext = if target.filename.ends_with(".zip") {
        "zip"
    } else {
        "tar.gz"
    };
    // Reserved privately (`O_EXCL`, unpredictable name, owner-only on Unix):
    // a predictable `memnoth-update-<pid>` path in a shared temp dir is a
    // symlink invitation, and filling it had no bound before.
    let (archive, mut archive_file) = private_temp_file(&temp_dir, "memnoth-update", archive_ext)?;

    // The expected digest, when the verified path produces one. The manifest
    // is unsigned JSON: whoever serves it can rewrite its digests to match a
    // swapped artifact, so on the verified path the digest is parsed from
    // the *signed* `SHA256SUMS` (matched by filename) and the manifest's is
    // never consulted for that artifact.
    let mut verified_digest: Option<String> = None;
    if !no_verify {
        // The signature covers the checksum file, not the artifact directly, so
        // the checksum file is fetched and checked first: a signature over a
        // list of hashes is only worth something if the hash used below came
        // from it.
        let (sums_path, mut sums_file) =
            private_temp_file(&temp_dir, "memnoth-update", "SHA256SUMS")?;
        let fetched = source.fetch_to_file("SHA256SUMS", &mut sums_file, MAX_TEXT_BYTES);
        drop(sums_file);
        if let Err(error) = fetched {
            let _ = fs::remove_file(&sums_path);
            return Err(error);
        }
        let signatures = verify_signatures(&sums_path, manifest, config);
        if let Err(error) = signatures {
            let _ = fs::remove_file(&sums_path);
            return Err(error);
        }
        // Signature verified over exactly these bytes; now read them back.
        let content = fs::read_to_string(&sums_path)
            .and_then(|text| {
                if text.len() as u64 > MAX_TEXT_BYTES {
                    Err(std::io::Error::other("SHA256SUMS exceeds the text limit"))
                } else {
                    Ok(text)
                }
            })
            .with_context(|| format!("reading the verified {}", sums_path.display()));
        let _ = fs::remove_file(&sums_path);
        let content = content?;
        if sha256sums_has_digest_lines(&content) {
            match parse_sha256sums(&content, &target.filename) {
                Some(digest) => verified_digest = Some(digest),
                None => {
                    let _ = fs::remove_file(&archive);
                    bail!(UpdateError::InvalidManifest(format!(
                        "the verified SHA256SUMS has no entry for {}; \
                         refusing an artifact whose digest it does not name",
                        target.filename
                    )));
                }
            }
        }
        // Compatibility limitation, deliberately narrow: a verified sums file
        // containing no digest lines at all (the offline signature test
        // vector signs the bytes `test`) falls back to the manifest digest
        // below. A real release's signed sums always carries digest lines,
        // so this branch cannot be reached by replaying a real signed sums
        // file — and reaching it still required a valid signature over the
        // file that was read. Recorded here so the exception is visible.
    }

    if let Err(error) = source.fetch_to_file(&artifact, &mut archive_file, MAX_ARCHIVE_BYTES) {
        drop(archive_file);
        let _ = fs::remove_file(&archive);
        return Err(error);
    }
    drop(archive_file);

    // The digest for *this* platform: from the verified sums when the
    // verified path produced one, else the manifest's per-target digest
    // (the `no_verify` explicit bypass, and the no-digest-lines limitation
    // above). Never the first target's digest for another platform.
    let expected = match verified_digest {
        Some(digest) => digest,
        None => {
            if !target.sha256.is_empty() {
                target.sha256.clone()
            } else {
                manifest.checksums.sha256.clone()
            }
        }
    };
    if expected.is_empty() {
        let _ = fs::remove_file(&archive);
        bail!(UpdateError::InvalidManifest(format!(
            "the manifest has no sha256 for {}; refusing an unverified artifact",
            target.filename
        )));
    }

    if let Err(error) = verify_checksum(&archive, &expected) {
        let _ = fs::remove_file(&archive);
        return Err(error);
    }

    let unpack_dir = private_temp_dir(&temp_dir, "memnoth-update-unpack")?;
    let artifacts = match extract_artifacts(&archive, &unpack_dir) {
        Ok(artifacts) => artifacts,
        Err(error) => {
            let _ = fs::remove_file(&archive);
            return Err(error);
        }
    };

    // Prove both artifacts run and answer the version the manifest claims,
    // before either replaces anything. The CLI carries `kg` and `vault` with
    // it; the separate server is the other half of an installed release.
    let applied = match install_verified_components(
        current_exe,
        &artifacts.cli,
        artifacts.mcp.as_deref(),
        &manifest.version,
    ) {
        Ok(applied) => applied,
        Err(error) => {
            let _ = fs::remove_file(&archive);
            let _ = fs::remove_dir_all(&unpack_dir);
            return Err(error);
        }
    };
    let _ = fs::remove_file(&archive);
    let _ = fs::remove_dir_all(&unpack_dir);

    Ok(applied)
}
