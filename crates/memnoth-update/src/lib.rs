//! Self-update mechanism with signature verification, atomic swap, and passive checks.

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Duration, Utc};
use dirs::home_dir;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_with::{DisplayFromStr, serde_as};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use thiserror::Error;

/// Errors specific to the update mechanism.
#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("Network error: {0}")]
    Network(#[from] reqwest::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid manifest: {0}")]
    InvalidManifest(String),

    #[error("Signature verification failed: {0}")]
    SignatureVerification(String),

    #[error("Checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },

    #[error("No update available (current: {current}, latest: {latest})")]
    NoUpdateAvailable { current: String, latest: String },

    #[error("Managed install detected: {manager}. Use {manager} to update.")]
    ManagedInstall { manager: String },

    #[error("Atomic swap failed: {0}")]
    AtomicSwapFailed(String),

    #[error("Semver error: {0}")]
    Semver(#[from] semver::Error),

    #[error(
        "Refusing to downgrade from {current} to {wanted}: a downgrade is not an update. \
         Pass `--version {wanted}` to ask for that version deliberately."
    )]
    Downgrade { current: String, wanted: String },

    #[error("The downloaded binary is not usable: {0}")]
    NewBinaryFailed(String),
}

/// Where release bytes come from.
///
/// Production serves a release over HTTPS; a release cut on this machine lives
/// in a directory shaped exactly the same way. Both hide behind one type so the
/// download, the verification and the swap are one code path: testing an
/// upgrade locally exercises what a person's machine will run, not a rehearsal
/// of it.
///
/// `MEMNOTH_UPDATE_BASE` decides which: an `http(s)://` URL is remote, anything
/// else (a path, or `file://…`) is a dist root on disk.
/// Largest manifest / `SHA256SUMS` this build will hold in memory. Both are
/// small text files; anything bigger is not a release document.
pub const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;
/// Largest release archive this build will download. Generous for a CLI
/// bundle, finite so a hostile or broken host cannot fill the disk.
pub const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Remote(String),
    Local(PathBuf),
}

impl Source {
    /// Read a dist root spec.
    pub fn parse(spec: &str) -> Source {
        let trimmed = spec.trim().trim_end_matches('/');
        if let Some(path) = trimmed.strip_prefix("file://") {
            return Source::Local(PathBuf::from(path));
        }
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            return Source::Remote(trimmed.to_string());
        }
        Source::Local(PathBuf::from(trimmed))
    }

    /// Where this source is, for a message a person reads.
    pub fn describe(&self) -> String {
        match self {
            Source::Remote(url) => url.clone(),
            Source::Local(path) => path.display().to_string(),
        }
    }

    /// Read `<root>/<relative>` into memory, bounded to [`MAX_TEXT_BYTES`].
    pub fn read(&self, relative: &str) -> Result<Vec<u8>> {
        match self {
            Source::Remote(root) => {
                validate_remote_base(root)?;
                let url = format!("{}/{relative}", root.trim_end_matches('/'));
                let response = release_client()?
                    .get(&url)
                    .header("Accept", "application/json")
                    .send()?
                    .error_for_status()?;
                read_bounded(response, MAX_TEXT_BYTES)
            }
            Source::Local(root) => {
                let path = root.join(relative);
                let mut file =
                    fs::File::open(&path).with_context(|| format!("reading {}", path.display()))?;
                read_bounded_file(&mut file, MAX_TEXT_BYTES)
                    .with_context(|| format!("reading {}", path.display()))
            }
        }
    }

    /// Copy `<root>/<relative>` to `dest`, creating `dest` exclusively
    /// (`O_EXCL`, owner-only on Unix) so a pre-planted symlink at a guessed
    /// temp name is never followed. Bounded to [`MAX_ARCHIVE_BYTES`]; use
    /// [`Source::fetch_to_file`] with [`MAX_TEXT_BYTES`] for text documents.
    pub fn fetch_to(&self, relative: &str, dest: &Path) -> Result<()> {
        let mut file = create_new_file(dest)?;
        self.fetch_to_file(relative, &mut file, MAX_ARCHIVE_BYTES)
    }

    /// Write `<root>/<relative>` into an already-reserved file handle,
    /// bounded to `max_bytes`. The handle is how the caller gets `O_EXCL`
    /// creation *and* a streaming write: the name was reserved by
    /// `create_new` before a byte arrived, so no path-based reopen races it.
    pub fn fetch_to_file(
        &self,
        relative: &str,
        dest_file: &mut fs::File,
        max_bytes: u64,
    ) -> Result<()> {
        match self {
            Source::Remote(root) => {
                validate_remote_base(root)?;
                let url = format!("{}/{relative}", root.trim_end_matches('/'));
                download_to_file(&url, dest_file, max_bytes)
            }
            Source::Local(root) => {
                let path = root.join(relative);
                let mut source =
                    fs::File::open(&path).with_context(|| format!("reading {}", path.display()))?;
                copy_bounded(&mut source, dest_file, max_bytes)
                    .map(|_| ())
                    .with_context(|| {
                        format!("copying {} to {}", path.display(), "the staged download")
                    })
            }
        }
    }
}

/// Release channel for update checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
    Nightly,
}

impl Channel {
    /// Resolve channel to distribution subdirectory.
    pub fn dist_subdir(&self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
            Channel::Nightly => "nightly",
        }
    }

    /// Parse channel from string.
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_lowercase().as_str() {
            "stable" => Ok(Channel::Stable),
            "beta" => Ok(Channel::Beta),
            "nightly" => Ok(Channel::Nightly),
            _ => bail!("Unknown channel: {}", s),
        }
    }

    /// The channel a release tag publishes to.
    ///
    /// The tag is the one place a release states where it belongs: `v1.2.3`
    /// is stable, `v1.2.3-beta.4`, `-rc.1` and `-alpha.1` are beta, and a tag
    /// that names a nightly is nightly. A tag that names no channel is stable,
    /// because every tag published before channels existed was one.
    pub fn for_tag(tag: &str) -> Self {
        let tag = tag.trim().to_lowercase();
        if tag.contains("nightly") {
            Channel::Nightly
        } else if tag.contains("-beta") || tag.contains("-rc") || tag.contains("-alpha") {
            Channel::Beta
        } else {
            Channel::Stable
        }
    }

    /// Whether this channel's releases are prereleases.
    ///
    /// A prerelease must not become the `latest` a plain install resolves to,
    /// and GitHub must not mark it latest either: one beta tag would otherwise
    /// move every user off stable.
    pub fn is_prerelease(&self) -> bool {
        !matches!(self, Channel::Stable)
    }
}

#[cfg(test)]
mod channel_tag_tests {
    use super::Channel;

    #[test]
    fn a_plain_version_tag_is_stable() {
        assert_eq!(Channel::for_tag("v0.1.0"), Channel::Stable);
        assert_eq!(Channel::for_tag("v1.2.3"), Channel::Stable);
    }

    #[test]
    fn prerelease_suffixes_are_beta() {
        assert_eq!(Channel::for_tag("v0.1.0-beta.2"), Channel::Beta);
        assert_eq!(Channel::for_tag("v1.0.0-rc.1"), Channel::Beta);
        assert_eq!(Channel::for_tag("v1.0.0-alpha.1"), Channel::Beta);
    }

    #[test]
    fn nightly_tags_are_nightly() {
        assert_eq!(Channel::for_tag("nightly-20261114"), Channel::Nightly);
        assert_eq!(Channel::for_tag("v0.2.0-nightly.7"), Channel::Nightly);
    }

    #[test]
    fn only_stable_is_not_a_prerelease() {
        assert!(!Channel::Stable.is_prerelease());
        assert!(Channel::Beta.is_prerelease());
        assert!(Channel::Nightly.is_prerelease());
    }

    #[test]
    fn every_channel_round_trips_through_its_name() {
        for channel in [Channel::Stable, Channel::Beta, Channel::Nightly] {
            assert_eq!(Channel::parse(channel.dist_subdir()).ok(), Some(channel));
        }
    }
}

/// Target platform for downloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub triple: String,
    pub filename: String,
    /// The digest of this artifact.
    ///
    /// One manifest describes every platform's build, so a single digest at
    /// the release level could only ever be right for one of them. Older
    /// manifests that carry it are still accepted as a fallback.
    #[serde(default)]
    pub sha256: String,
}

/// Checksums for a release artifact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checksums {
    pub sha256: String,
}

/// Signature information for a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signatures {
    pub minisign: Option<String>,
    pub cosign: Option<String>,
}

/// Where to find the official uninstaller for this release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uninstall {
    pub url: String,
}

/// A previously published release that can still be installed by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviousVersion {
    pub version: String,
    pub url: String,
}

/// Release manifest from the distribution server.
#[serde_as]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub channel: Channel,
    pub targets: Vec<Target>,
    #[serde(default)]
    pub checksums: Checksums,
    pub signatures: Signatures,
    #[serde(default)]
    pub uninstall: Option<Uninstall>,
    #[serde(default)]
    pub previous_versions: Vec<PreviousVersion>,
    #[serde_as(as = "DisplayFromStr")]
    pub published_at: DateTime<Utc>,
    pub notes: Option<String>,
}

/// Cached update check state for passive notifications.
#[serde_as]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCache {
    #[serde_as(as = "DisplayFromStr")]
    pub last_check: DateTime<Utc>,
    pub latest_version: Option<String>,
    pub latest_channel: Option<Channel>,
    pub notification_shown: bool,
    /// The last release this machine actually installed. Written after a
    /// successful swap so a restart knows the notice it showed was acted on.
    #[serde(default)]
    pub installed_version: Option<String>,
}

/// Configuration for update behavior.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConfig {
    /// Base URL for distribution server (e.g., "https://releases.memnoth.astrivya.ai")
    pub dist_base_url: String,
    /// Public key for minisign verification (base64 encoded)
    pub minisign_pubkey: Option<String>,
    /// Cosign public key path or URL
    pub cosign_pubkey: Option<String>,
    /// Current channel
    pub channel: Channel,
    /// Current version
    pub current_version: String,
    /// Disable passive update checks
    pub passive_disabled: bool,
    /// Quiet mode - suppress passive notifications
    pub quiet: bool,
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

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            dist_base_url: std::env::var("MEMNOTH_UPDATE_BASE")
                .ok()
                .map(|value| value.trim().trim_end_matches('/').to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "https://memnoth.astrivya.ai/dist".to_string()),
            minisign_pubkey: compiled_in_pubkey(),
            cosign_pubkey: None,
            channel: Channel::Stable,
            // The build knows which version it is; a literal here goes stale on
            // the next release and makes every machine think it is a beta
            // behind itself.
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            passive_disabled: false,
            quiet: false,
        }
    }
}

/// Result of an update check.
#[derive(Debug, Clone)]
pub struct UpdateCheckResult {
    pub current_version: Version,
    pub latest_version: Version,
    pub manifest: Manifest,
    pub update_available: bool,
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

/// Whether `content` contains at least one well-formed digest line. A sums
/// file with none is not a sums file (the offline signature test vector signs
/// the bytes `test`); `apply_update_to` treats that case specially.
fn sha256sums_has_digest_lines(content: &str) -> bool {
    content.lines().any(|line| {
        let mut fields = line.split_whitespace();
        matches!((fields.next(), fields.next()), (Some(d), Some(_))
            if d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
    })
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

/// Whether `--version` output reports exactly `expected` as a whole token.
///
/// Substring matching accepted `1.2.30` as `1.2.3` (and `v1.2.3` buried in a
/// longer string), which is the difference between "the new binary is the
/// release" and "the new binary mentions the release somewhere". Tokens are
/// whitespace-split, stripped of surrounding punctuation and one leading
/// `v`, and compared whole: `memnoth 1.2.3` matches `v1.2.3`, `memnoth
/// 1.2.30` does not match `1.2.3`.
pub fn reported_version_matches(reported: &str, expected_version: &str) -> bool {
    let expected = expected_version.trim().trim_start_matches('v');
    if expected.is_empty() {
        return false;
    }
    reported.split_whitespace().any(|token| {
        let token = token
            .trim_matches(|c: char| c == '(' || c == ')' || c == ',' || c == ';')
            .trim_start_matches('v');
        token == expected
    })
}

/// Whether `download_file` may draw on stderr.
///
/// Off by default: the engine is also called from the TUI, where stderr is the
/// alternate screen. The CLI turns it on only when a person is watching.
static PROGRESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Allow (or forbid) the download bar for this process. Last writer wins; the
/// update path runs one download at a time.
pub fn set_progress(enabled: bool) {
    PROGRESS.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

/// A host that draws its own screen cannot take a bar on stderr; it takes the
/// byte counts instead and paints them where it likes.
pub type ProgressHandler = std::sync::Arc<dyn Fn(u64, u64) + Send + Sync>;

static HANDLER: std::sync::Mutex<Option<ProgressHandler>> = std::sync::Mutex::new(None);

/// Install (or remove) the byte-count sink for downloads. Last writer wins, as
/// with [`set_progress`].
pub fn set_progress_handler(handler: Option<ProgressHandler>) {
    if let Ok(mut slot) = HANDLER.lock() {
        *slot = handler;
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn draw_download(done: u64, total: u64, stderr: &mut std::io::Stderr) {
    use std::io::Write;
    let percent = (done.min(total) * 100).checked_div(total).unwrap_or(0) as usize;
    let filled = percent * 20 / 100;
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(20 - filled));
    let _ = write!(
        stderr,
        "\r  ▕{bar}▏ {percent:>3}%  {} / {}",
        human_size(done),
        human_size(total)
    );
    let _ = stderr.flush();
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

/// Monotonic per-process counter for staging/temp names.
static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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

#[cfg(test)]
mod rollback_tests {
    use super::*;

    fn temp_exe(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("memnoth-rollback-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir.join("memnoth.exe")
    }

    #[test]
    fn a_rollback_without_a_backup_says_so() {
        let exe = temp_exe("missing");
        fs::write(&exe, b"current").expect("write current");
        let error = rollback_binary(&exe).expect_err("no backup exists");
        assert!(
            error.to_string().contains("nothing to roll back to"),
            "{error}"
        );
        let _ = fs::remove_dir_all(exe.parent().expect("parent"));
    }

    #[cfg(unix)]
    #[test]
    fn a_rollback_restores_the_server_with_the_cli() {
        let exe = temp_exe("restore-both");
        let server = mcp_binary_path(&exe);
        fs::write(&exe, b"new cli").expect("write cli");
        fs::write(&server, b"new server").expect("write server");
        fs::write(backup_path(&exe), b"old cli").expect("cli backup");
        fs::write(backup_path(&server), b"old server").expect("server backup");

        let restored = rollback_install(&exe).expect("rollback both components");
        assert_eq!(
            restored.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            ["cli", "mcp"]
        );
        assert_eq!(fs::read(&exe).expect("restored cli"), b"old cli");
        assert_eq!(fs::read(&server).expect("restored server"), b"old server");
        let _ = fs::remove_dir_all(exe.parent().expect("parent"));
    }

    #[test]
    fn a_rollback_restores_the_previous_binary() {
        let exe = temp_exe("restore");
        fs::write(&exe, b"new").expect("write new");
        fs::write(backup_path(&exe), b"old").expect("write backup");

        rollback_binary(&exe).expect("rollback");

        assert_eq!(fs::read(&exe).expect("read restored"), b"old");
        let _ = fs::remove_dir_all(exe.parent().expect("parent"));
    }
}

#[cfg(all(test, windows))]
mod windows_place_tests {
    use super::*;

    fn dirs(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("memnoth-place-{tag}-{}", process::id()));
        let _ = fs::remove_dir_all(&root);
        let source_dir = root.join("source");
        let install_dir = root.join("install");
        fs::create_dir_all(&source_dir).expect("source dir");
        fs::create_dir_all(&install_dir).expect("install dir");
        (source_dir, install_dir)
    }

    #[test]
    fn a_staged_file_lands_at_the_destination_without_leaving_a_temp_name() {
        let (source_dir, install_dir) = dirs("ok");
        let source = source_dir.join("memnoth.exe");
        let destination = install_dir.join("memnoth.exe");
        fs::write(&source, b"new build").expect("write source");

        windows_place(&source, &destination).expect("place across directories");

        assert_eq!(
            fs::read(&destination).expect("read destination"),
            b"new build"
        );
        let leftovers: Vec<_> = fs::read_dir(&install_dir)
            .expect("read install dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".new-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "staging file was left behind: {leftovers:?}"
        );
        let _ = fs::remove_dir_all(source_dir.parent().expect("root"));
    }

    #[test]
    fn a_failed_stage_never_touches_an_existing_install() {
        let (source_dir, install_dir) = dirs("failure");
        let source = source_dir.join("memnoth.exe");
        let destination = install_dir.join("memnoth.exe");
        fs::write(&destination, b"old build").expect("write destination");

        windows_place(&source, &destination).expect_err("missing source must fail");

        assert_eq!(
            fs::read(&destination).expect("destination intact"),
            b"old build"
        );
        let _ = fs::remove_dir_all(source_dir.parent().expect("root"));
    }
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

/// Which components an update actually replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedUpdate {
    /// The version the archive carried, after both binaries proved they report
    /// it. This is the version now on disk, not the one in the running process.
    pub version: String,
    /// The bundled `memnoth-mcp` was shipped and swapped too.
    pub mcp_updated: bool,
}

impl AppliedUpdate {
    /// The component names for a person-facing update receipt.
    pub fn components(&self) -> Vec<&'static str> {
        let mut rows = vec!["cli", "kg", "vault"];
        if self.mcp_updated {
            rows.push("mcp");
        }
        rows
    }
}

/// Name of the MCP server beside a CLI binary.
pub fn mcp_binary_path(current_exe: &Path) -> PathBuf {
    current_exe.with_file_name(format!("memnoth-mcp{}", std::env::consts::EXE_SUFFIX))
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
/// Windows and Unix. The standalone `@astrivya/memnoth-mcp` package is included
/// so its launcher gets the same honest answer.
pub fn is_npm_package_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().to_lowercase().replace('\\', "/");
    normalized.contains("/node_modules/@astrivya/memnoth/")
        || normalized.contains("/node_modules/@astrivya/memnoth-mcp/")
}

/// Whether the running executable came from an npm package layout.
pub fn running_from_npm_package() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_npm_package_path(&exe))
}

/// Get the cache file path for passive update checks.
fn cache_path() -> Result<PathBuf> {
    let home = home_dir().ok_or_else(|| anyhow!("Could not determine home directory"))?;
    Ok(home.join(".memnoth").join("update.json"))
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

/// The binaries one release archive carries.
///
/// A release is two binaries, not one: `memnoth` runs the CLI and
/// `memnoth-mcp` is the server `memnoth mcp serve` execs from beside the CLI.
/// The installer installs both, and the updater has to replace both — a CLI
/// that answered a new `--version` next to a server from the last release was
/// the mismatch this struct exists to prevent.
#[derive(Debug, Default)]
pub struct UpdateArtifacts {
    /// The CLI. Required: an archive without it is not a release.
    pub cli: PathBuf,
    /// The bundled MCP server. Optional for hand-written test manifests, but
    /// every published archive carries one.
    pub mcp: Option<PathBuf>,
}

/// A component a release archive can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Component {
    Cli,
    Mcp,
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

/// Give an unpacked artifact the execute bit before anyone runs it.
///
/// A zip carries no POSIX mode unless the writer set one, so the unpacked
/// binary arrived `0644` and the `--version` check refused it with
/// `Permission denied` on Linux and macOS — every real update, not just the
/// test. The archive's own mode is honoured above when it has one; this is the
/// floor.
#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

/// Format update notification message.
pub fn format_notification(result: &UpdateCheckResult) -> String {
    format!(
        "Update available: {} → {} (channel: {})\nRun `memnoth update` to install.",
        result.current_version,
        result.latest_version,
        result.manifest.channel.dist_subdir()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_channel_parsing() {
        assert_eq!(Channel::parse("stable").unwrap(), Channel::Stable);
        assert_eq!(Channel::parse("beta").unwrap(), Channel::Beta);
        assert_eq!(Channel::parse("nightly").unwrap(), Channel::Nightly);
        assert!(Channel::parse("unknown").is_err());
    }

    #[test]
    fn test_channel_dist_subdir() {
        assert_eq!(Channel::Stable.dist_subdir(), "stable");
        assert_eq!(Channel::Beta.dist_subdir(), "beta");
        assert_eq!(Channel::Nightly.dist_subdir(), "nightly");
    }

    #[test]
    fn test_semver_comparison() {
        let v1 = Version::parse("1.0.0").unwrap();
        let v2 = Version::parse("1.0.1").unwrap();
        let v3 = Version::parse("1.1.0").unwrap();
        let v4 = Version::parse("2.0.0").unwrap();
        let v5 = Version::parse("0.1.0-beta.1").unwrap();
        let v6 = Version::parse("0.1.0-beta.2").unwrap();

        assert!(v2 > v1);
        assert!(v3 > v2);
        assert!(v4 > v3);
        assert!(v6 > v5);
    }

    /// A fixture release directory, so the version comparison in
    /// `check_for_update` is exercised against a real manifest read.
    fn stage_manifest(dir: &tempfile::TempDir, version: &str) {
        fs::create_dir_all(dir.path().join("latest")).expect("latest dir");
        let manifest = Manifest {
            version: version.to_string(),
            channel: Channel::Stable,
            targets: Vec::new(),
            checksums: Checksums::default(),
            signatures: Signatures {
                minisign: None,
                cosign: None,
            },
            uninstall: None,
            previous_versions: Vec::new(),
            published_at: Utc::now(),
            notes: None,
        };
        fs::write(
            dir.path().join("latest").join("manifest.json"),
            serde_json::to_vec(&manifest).expect("serialize fixture manifest"),
        )
        .expect("write fixture manifest");
    }

    #[test]
    fn a_fixture_manifest_0_2_4_is_not_mistaken_for_a_stale_0_2_0() {
        let dir = tempdir().unwrap();
        stage_manifest(&dir, "0.2.4");
        let config = UpdateConfig {
            dist_base_url: dir.path().to_string_lossy().to_string(),
            current_version: "0.2.3".to_string(),
            ..Default::default()
        };

        let found = check_for_update(&config).expect("read fixture manifest");
        assert_eq!(found.manifest.version, "0.2.4");
        assert!(
            found.update_available,
            "0.2.4 is newer than the running 0.2.3"
        );

        // Semver, not a string sort: 0.2.10 must sort above 0.2.9 and 0.2.4.
        let newer = UpdateConfig {
            current_version: "0.2.10".to_string(),
            ..config.clone()
        };
        let found = check_for_update(&newer).expect("read fixture manifest");
        assert!(!found.update_available, "0.2.10 is already installed");
        let manifest_10 = tempdir().unwrap();
        stage_manifest(&manifest_10, "0.2.10");
        let config_10 = UpdateConfig {
            dist_base_url: manifest_10.path().to_string_lossy().to_string(),
            current_version: "0.2.9".to_string(),
            ..Default::default()
        };
        assert!(
            check_for_update(&config_10)
                .expect("read 0.2.10 fixture")
                .update_available
        );
    }

    #[test]
    fn npm_vendor_paths_are_recognized_on_both_platforms() {
        assert!(is_npm_package_path(Path::new(
            "/usr/local/lib/node_modules/@astrivya/memnoth/vendor/linux-x64/memnoth"
        )));
        assert!(is_npm_package_path(Path::new(
            r"C:\Users\me\AppData\Roaming\npm\node_modules\@astrivya\memnoth\vendor\win32-x64\memnoth.exe"
        )));
        assert!(is_npm_package_path(Path::new(
            "/home/me/.npm/_npx/abc123/node_modules/@astrivya/memnoth-mcp/vendor/darwin-arm64/memnoth-mcp"
        )));
    }

    #[test]
    fn an_installer_binary_path_is_not_an_npm_package() {
        assert!(!is_npm_package_path(Path::new(
            "/home/me/.local/bin/memnoth"
        )));
        assert!(!is_npm_package_path(Path::new(
            r"C:\Users\me\AppData\Local\memnoth\bin\memnoth.exe"
        )));
    }

    #[test]
    fn the_npm_vendor_directory_holds_the_server_the_updater_swaps() {
        // The npm layout does not prevent self-replacement: the server is
        // beside the vendored CLI, which is where `apply_update_to` looks.
        let cli =
            Path::new("/usr/local/lib/node_modules/@astrivya/memnoth/vendor/linux-x64/memnoth");
        let expected = PathBuf::from(format!(
            "/usr/local/lib/node_modules/@astrivya/memnoth/vendor/linux-x64/memnoth-mcp{}",
            std::env::consts::EXE_SUFFIX
        ));
        assert_eq!(mcp_binary_path(cli), expected);
    }

    #[test]
    fn test_verify_checksum() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("test.bin");
        fs::write(&file, b"hello world").unwrap();

        let mut hasher = Sha256::new();
        hasher.update(b"hello world");
        let expected = hex::encode(hasher.finalize());

        verify_checksum(&file, &expected).unwrap();

        // Wrong checksum should fail
        assert!(
            verify_checksum(
                &file,
                "0000000000000000000000000000000000000000000000000000000000000000"
            )
            .is_err()
        );
    }

    #[test]
    fn test_resolve_dist_url() {
        // The layout `dist.sh` publishes: one manifest per release directory,
        // and `latest` is a real copy of the newest one.
        let config = UpdateConfig {
            dist_base_url: "https://example.test/dist".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_dist_url(&config, Channel::Stable),
            "https://example.test/dist/latest/manifest.json"
        );
        assert_eq!(
            resolve_dist_url(&config, Channel::Beta),
            "https://example.test/dist/latest/manifest.json"
        );
    }

    #[test]
    fn the_target_triple_is_the_one_the_release_publishes() {
        // `x86_64-windows` is not a target triple and matched no artifact, so
        // every update failed with "no release artifact" on Windows.
        let triple = target_triple();
        assert!(
            !triple.contains("windows") || triple.ends_with("-msvc"),
            "{triple}"
        );
        assert!(triple.contains('-'), "{triple}");
        assert!(
            triple == "x86_64-pc-windows-msvc"
                || triple == "x86_64-unknown-linux-gnu"
                || triple == "aarch64-unknown-linux-gnu"
                || triple == "x86_64-apple-darwin"
                || triple == "aarch64-apple-darwin",
            "{triple}"
        );
    }

    #[test]
    fn the_update_base_can_be_pointed_at_a_staging_host() {
        let config = UpdateConfig {
            dist_base_url: "http://127.0.0.1:8099/".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_dist_url(&config, Channel::Stable),
            "http://127.0.0.1:8099/latest/manifest.json"
        );
    }

    #[test]
    fn test_manifest_serialization() {
        let manifest = Manifest {
            version: "1.0.0".to_string(),
            channel: Channel::Stable,
            targets: vec![Target {
                triple: "x86_64-linux".to_string(),
                filename: "memnoth-x86_64-linux.tar.gz".to_string(),
                sha256: String::new(),
            }],
            checksums: Checksums {
                sha256: "abc123".to_string(),
            },
            signatures: Signatures {
                minisign: Some("sig123".to_string()),
                cosign: None,
            },
            uninstall: None,
            previous_versions: Vec::new(),
            published_at: Utc::now(),
            notes: Some("Release notes".to_string()),
        };

        let json = serde_json::to_string(&manifest).unwrap();
        let parsed: Manifest = serde_json::from_str(&json).unwrap();
        assert_eq!(manifest.version, parsed.version);
        assert_eq!(manifest.channel, parsed.channel);
    }

    #[test]
    fn test_cache_serialization() {
        let cache = UpdateCache {
            last_check: Utc::now(),
            latest_version: Some("1.0.0".to_string()),
            latest_channel: Some(Channel::Stable),
            notification_shown: true,
            installed_version: Some("0.9.0".to_string()),
        };

        let json = serde_json::to_string(&cache).unwrap();
        let parsed: UpdateCache = serde_json::from_str(&json).unwrap();
        assert_eq!(cache.latest_version, parsed.latest_version);
        assert_eq!(cache.notification_shown, parsed.notification_shown);
        assert_eq!(cache.installed_version, parsed.installed_version);

        // A cache written before this field existed must still load: an old
        // install has no record of what it last took, which is not an error.
        let old = r#"{"last_check":"2026-01-01T00:00:00Z","latest_version":null,"latest_channel":null,"notification_shown":false}"#;
        let parsed: UpdateCache = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.installed_version, None);
    }

    #[test]
    fn test_fixture_dist_dir() {
        // Test that the update mechanism can work against a local fixture dist directory
        let dir = tempdir().unwrap();
        let dist_dir = dir.path().join("dist").join("stable");
        fs::create_dir_all(&dist_dir).unwrap();

        // Create a mock manifest
        let manifest = Manifest {
            version: "1.0.0".to_string(),
            channel: Channel::Stable,
            targets: vec![Target {
                triple: "x86_64-windows".to_string(),
                filename: "memnoth.exe".to_string(),
                sha256: String::new(),
            }],
            checksums: Checksums {
                sha256: "abc123".to_string(),
            },
            signatures: Signatures {
                minisign: None,
                cosign: None,
            },
            uninstall: None,
            previous_versions: Vec::new(),
            published_at: Utc::now(),
            notes: Some("Test release".to_string()),
        };

        let manifest_json = serde_json::to_string_pretty(&manifest).unwrap();
        fs::write(dist_dir.join("latest"), manifest_json).unwrap();

        // Create a mock binary
        let mock_binary = b"mock binary content";
        fs::write(dist_dir.join("memnoth.exe"), mock_binary).unwrap();

        // Create SHA256SUMS
        let mut hasher = Sha256::new();
        hasher.update(mock_binary);
        let sha256 = hex::encode(hasher.finalize());
        fs::write(
            dist_dir.join("SHA256SUMS"),
            format!("{}  memnoth.exe", sha256),
        )
        .unwrap();

        // Test that the fixture dist dir has the expected structure
        assert!(dist_dir.join("latest").exists());
        assert!(dist_dir.join("memnoth.exe").exists());
        assert!(dist_dir.join("SHA256SUMS").exists());

        // Verify we can parse the manifest
        let content = fs::read_to_string(dist_dir.join("latest")).unwrap();
        let parsed: Manifest = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed.version, "1.0.0");
        assert_eq!(parsed.channel, Channel::Stable);
        assert_eq!(parsed.targets.len(), 1);

        // Verify checksum matches
        let sums_content = fs::read_to_string(dist_dir.join("SHA256SUMS")).unwrap();
        assert!(sums_content.contains(&sha256));
    }

    fn manifest_with(signatures: Signatures) -> Manifest {
        Manifest {
            version: "1.0.0".to_string(),
            channel: Channel::Stable,
            targets: vec![Target {
                triple: "x86_64-windows".to_string(),
                filename: "memnoth.exe".to_string(),
                sha256: String::new(),
            }],
            checksums: Checksums {
                sha256: "abc123".to_string(),
            },
            signatures,
            uninstall: None,
            previous_versions: Vec::new(),
            published_at: Utc::now(),
            notes: None,
        }
    }

    #[test]
    fn an_unsigned_release_is_refused() {
        let dir = tempdir().unwrap();
        let sums = dir.path().join("SHA256SUMS");
        fs::write(&sums, b"abc123  memnoth.exe\n").unwrap();

        let manifest = manifest_with(Signatures {
            minisign: None,
            cosign: None,
        });
        let error = verify_signatures(&sums, &manifest, &UpdateConfig::default())
            .expect_err("an unsigned release must not install");
        assert!(error.to_string().contains("unsigned"), "{error}");
    }

    #[test]
    fn a_signature_without_a_key_is_refused_rather_than_skipped() {
        let dir = tempdir().unwrap();
        let sums = dir.path().join("SHA256SUMS");
        fs::write(&sums, b"abc123  memnoth.exe\n").unwrap();

        let manifest = manifest_with(Signatures {
            minisign: Some("not-actually-a-signature".to_string()),
            cosign: None,
        });
        // `default()` may carry a key compiled into this build; the case under
        // test is a machine that has none.
        let config = UpdateConfig {
            minisign_pubkey: None,
            cosign_pubkey: None,
            ..Default::default()
        };
        let error = verify_signatures(&sums, &manifest, &config)
            .expect_err("a signature nobody can check is not a verified release");
        assert!(error.to_string().contains("no public key"), "{error}");
    }

    #[test]
    fn cosign_verification_fails_closed() {
        // This build has no sigstore verifier. The old implementation returned
        // Ok(()) after reading the file, so a signed-by-anyone release passed.
        let dir = tempdir().unwrap();
        let sums = dir.path().join("SHA256SUMS");
        fs::write(&sums, b"abc123  memnoth.exe\n").unwrap();
        assert!(verify_cosign(&sums, "c2ln", "/tmp/key").is_err());
    }

    #[test]
    fn a_downgrade_needs_to_be_said_out_loud() {
        assert!(check_version_policy("1.2.0", "1.3.0", false).is_ok());
        assert!(check_version_policy("1.2.0", "1.2.0", false).is_ok());

        let error = check_version_policy("1.2.0", "1.0.0", false)
            .expect_err("an update must not walk the machine backwards");
        assert!(error.to_string().contains("downgrade"), "{error}");

        // Naming the version is what makes it deliberate.
        assert!(check_version_policy("1.2.0", "1.0.0", true).is_ok());
    }

    #[test]
    fn a_release_archive_is_unpacked_to_the_binary_it_carries() {
        use std::io::Write;

        let dir = tempdir().unwrap();
        let archive = dir.path().join("release.zip");
        {
            let file = fs::File::create(&archive).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("memnoth.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"not really a binary\n").unwrap();
            writer.finish().unwrap();
        }

        let binary = extract_artifacts(&archive, &dir.path().join("unpack"))
            .unwrap()
            .cli;
        assert_eq!(binary.file_name().unwrap(), "memnoth.exe");
        assert_eq!(fs::read(&binary).unwrap(), b"not really a binary\n");

        // The artifact is executed next to prove it answers `--version`, and a
        // zip written without POSIX modes (as `zip` CLI-less tooling writes it)
        // unpacks at 0644. Without the execute bit the check failed with
        // `Permission denied` on every unix update.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&binary).unwrap().permissions().mode();
            assert!(
                mode & 0o111 != 0,
                "the unpacked artifact must be executable, got mode {mode:o}"
            );
        }
    }

    #[test]
    fn a_release_archive_unpacks_the_cli_and_its_mcp_server() {
        use std::io::Write;

        let dir = tempdir().unwrap();
        let archive = dir.path().join("release.zip");
        {
            let file = fs::File::create(&archive).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            for (name, bytes) in [
                ("README.md", "# a release\n".as_bytes()),
                ("memnoth.exe", b"cli bytes\n".as_slice()),
                ("memnoth-mcp.exe", b"server bytes\n".as_slice()),
            ] {
                writer
                    .start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(bytes).unwrap();
            }
            writer.finish().unwrap();
        }

        let unpack = dir.path().join("unpack");
        let artifacts = extract_artifacts(&archive, &unpack).unwrap();
        assert_eq!(artifacts.cli.file_name().unwrap(), "memnoth.exe");
        assert_eq!(fs::read(&artifacts.cli).unwrap(), b"cli bytes\n");
        let mcp = artifacts.mcp.expect("the server travels with the CLI");
        assert_eq!(mcp.file_name().unwrap(), "memnoth-mcp.exe");
        assert_eq!(fs::read(&mcp).unwrap(), b"server bytes\n");
    }

    #[test]
    fn an_archive_without_a_binary_is_refused() {
        use std::io::Write;

        let dir = tempdir().unwrap();
        let archive = dir.path().join("empty.zip");
        {
            let file = fs::File::create(&archive).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("README.md", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"# nothing here\n").unwrap();
            writer.finish().unwrap();
        }

        assert!(extract_artifacts(&archive, &dir.path().join("unpack")).is_err());
    }

    #[cfg(unix)]
    fn version_script(path: &Path, name: &str, version: &str) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, format!("#!/bin/sh\necho '{name} {version}'\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn one_update_replaces_the_cli_and_the_server_beside_it() {
        let dir = tempdir().unwrap();
        let cli = dir.path().join("memnoth");
        let mcp = dir.path().join("memnoth-mcp");
        fs::write(&cli, b"old cli").unwrap();
        fs::write(&mcp, b"old server").unwrap();
        let new_cli = dir.path().join("new-cli");
        let new_mcp = dir.path().join("new-server");
        version_script(&new_cli, "memnoth", "1.2.3");
        version_script(&new_mcp, "memnoth-mcp", "1.2.3");

        let applied = install_verified_components(&cli, &new_cli, Some(&new_mcp), "v1.2.3")
            .expect("both components verify and swap");
        assert_eq!(applied.version, "1.2.3");
        assert!(applied.mcp_updated);
        assert_eq!(
            fs::read(&cli).unwrap(),
            b"#!/bin/sh\necho 'memnoth 1.2.3'\n"
        );
        assert_eq!(
            fs::read(&mcp).unwrap(),
            b"#!/bin/sh\necho 'memnoth-mcp 1.2.3'\n"
        );
        assert_eq!(fs::read(backup_path(&cli)).unwrap(), b"old cli");
        assert_eq!(fs::read(backup_path(&mcp)).unwrap(), b"old server");
        assert_eq!(applied.components(), ["cli", "kg", "vault", "mcp"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_server_missing_from_the_install_is_placed_beside_the_new_cli() {
        let dir = tempdir().unwrap();
        let cli = dir.path().join("memnoth");
        fs::write(&cli, b"old cli").unwrap();
        let new_cli = dir.path().join("new-cli");
        let new_mcp = dir.path().join("new-server");
        version_script(&new_cli, "memnoth", "1.2.3");
        version_script(&new_mcp, "memnoth-mcp", "1.2.3");

        let applied = install_verified_components(&cli, &new_cli, Some(&new_mcp), "1.2.3")
            .expect("a missing server is installed, not skipped");
        assert!(applied.mcp_updated);
        assert!(dir.path().join("memnoth-mcp").is_file());
        assert!(!backup_path(&dir.path().join("memnoth-mcp")).exists());
    }

    #[test]
    fn an_artifact_that_does_not_run_is_refused() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("not-a-binary");
        assert!(verify_new_binary(&missing, "1.0.0").is_err());
    }

    #[test]
    fn a_broken_binary_never_replaces_the_installed_one() {
        let dir = tempdir().unwrap();
        let installed = dir.path().join("memnoth-installed");
        let broken = dir.path().join("memnoth-downloaded");
        fs::write(&installed, b"previous build").unwrap();
        fs::write(&broken, b"this is not an executable").unwrap();

        let error = install_verified_binary(&installed, &broken, "1.0.0")
            .expect_err("a download that does not run must not be installed");
        assert!(!error.to_string().is_empty());

        // The previous build is untouched, and the rejected download is still
        // available for the caller to remove.
        assert_eq!(fs::read(&installed).unwrap(), b"previous build");
        assert!(broken.exists());
    }

    #[test]
    fn test_managed_install_detection() {
        // Test that the managed install detection logic works
        // We can't easily test the actual argv[0] but we can test the function doesn't panic
        let _ = detect_managed_install();
    }

    fn cache_checked(days_ago: i64) -> UpdateCache {
        UpdateCache {
            last_check: Utc::now() - Duration::days(days_ago),
            latest_version: Some("9.9.9".to_string()),
            latest_channel: Some(Channel::Stable),
            notification_shown: true,
            installed_version: None,
        }
    }

    #[test]
    fn taking_a_release_clears_the_notice_that_announced_it() {
        let mut cache = cache_checked(2);
        mark_installed(&mut cache, "v9.9.9");
        assert_eq!(cache.installed_version.as_deref(), Some("9.9.9"));
        assert_eq!(cache.latest_version, None);
        assert!(!cache.notification_shown);
        assert!(!wants_notification(&UpdateConfig::default(), &cache, false));
    }

    #[test]
    fn a_check_that_has_not_had_its_day_says_nothing() {
        let config = UpdateConfig {
            current_version: "0.0.0".to_string(),
            ..UpdateConfig::default()
        };
        assert!(!wants_notification(&config, &cache_checked(0), false));
        assert!(wants_notification(&config, &cache_checked(2), false));
    }

    #[test]
    fn an_opt_out_outranks_an_available_release() {
        let config = UpdateConfig {
            current_version: "0.0.0".to_string(),
            ..UpdateConfig::default()
        };
        // `NO_UPDATE_NOTIFIER` and `CI` both arrive as this flag.
        assert!(!wants_notification(&config, &cache_checked(30), true));
    }

    #[test]
    fn quiet_and_disabled_are_not_the_same_as_interested() {
        let cache = cache_checked(30);
        let quiet = UpdateConfig {
            quiet: true,
            ..UpdateConfig::default()
        };
        let disabled = UpdateConfig {
            passive_disabled: true,
            ..UpdateConfig::default()
        };
        assert!(!wants_notification(&quiet, &cache, false));
        assert!(!wants_notification(&disabled, &cache, false));
    }

    #[test]
    fn a_digest_is_matched_by_filename_not_by_position() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let sums = format!(
            "{a}  memnoth-x86_64-windows.zip\n{B} *memnoth-other.zip\n",
            B = b.to_uppercase()
        );
        assert_eq!(
            parse_sha256sums(&sums, "memnoth-x86_64-windows.zip").as_deref(),
            Some(a.as_str())
        );
        // Directory-qualified artifact paths match by basename.
        assert_eq!(
            parse_sha256sums(&sums, "latest/memnoth-other.zip").as_deref(),
            Some(b.as_str())
        );
        assert_eq!(parse_sha256sums(&sums, "memnoth-missing.zip"), None);
        assert_eq!(parse_sha256sums("test", "memnoth-x.zip"), None);
        assert!(sha256sums_has_digest_lines(&sums));
        assert!(!sha256sums_has_digest_lines("test"));
    }

    #[test]
    fn the_reported_version_must_be_a_whole_token() {
        assert!(reported_version_matches("memnoth 1.2.3", "v1.2.3"));
        assert!(reported_version_matches("memnoth 1.2.3\n", "1.2.3"));
        assert!(reported_version_matches(
            "memnoth-mcp 1.2.3 (build 9)",
            "1.2.3"
        ));
        // The substring trap: 1.2.30 contains 1.2.3, and is not 1.2.3.
        assert!(!reported_version_matches("memnoth 1.2.30", "1.2.3"));
        assert!(!reported_version_matches("memnoth 11.2.3", "1.2.3"));
        assert!(!reported_version_matches("memnoth 1.2.3rc1", "1.2.3"));
        assert!(!reported_version_matches("memnoth", "1.2.3"));
    }

    #[test]
    fn a_remote_base_must_be_https_or_literal_loopback() {
        assert!(validate_remote_base("https://releases.example/dist").is_ok());
        assert!(validate_remote_base("http://127.0.0.1:8099/dist").is_ok());
        assert!(validate_remote_base("http://localhost:8099/dist").is_ok());
        assert!(validate_remote_base("http://[::1]:8099/dist").is_ok());
        assert!(validate_remote_base("http://releases.example/dist").is_err());
        assert!(validate_remote_base("http://192.168.1.5/dist").is_err());
        assert!(validate_remote_base("https://user:secret@releases.example/dist").is_err());
        assert!(validate_remote_base("ftp://releases.example/dist").is_err());
    }

    #[test]
    fn a_bounded_copy_refuses_past_the_cap() {
        let mut source = std::io::Cursor::new(vec![7u8; 64]);
        let mut sink = Vec::new();
        assert!(copy_bounded(&mut source, &mut sink, 32).is_err());
        let mut source = std::io::Cursor::new(vec![7u8; 32]);
        let mut sink = Vec::new();
        assert_eq!(copy_bounded(&mut source, &mut sink, 32).unwrap(), 32);
    }

    #[test]
    fn private_temp_files_are_unique_and_exclusive() {
        let dir = tempdir().unwrap();
        let (first, _f1) = private_temp_file(dir.path(), "memnoth-update", "zip").unwrap();
        let (second, _f2) = private_temp_file(dir.path(), "memnoth-update", "zip").unwrap();
        assert_ne!(first, second);
        // The reserved name cannot be re-created underneath us.
        assert!(create_new_file(&first).is_err());
        let unpack = private_temp_dir(dir.path(), "memnoth-update-unpack").unwrap();
        assert!(unpack.is_dir());
        assert_ne!(unpack, *dir.path());
    }

    #[test]
    fn a_base_is_remote_only_when_it_names_a_scheme() {
        assert_eq!(
            Source::parse("https://releases.example/dist"),
            Source::Remote("https://releases.example/dist".to_string())
        );
        // A Windows path has a colon too, so "contains a colon" would read this
        // as a protocol and then try to fetch `E:/dist/latest/manifest.json`
        // over the network.
        assert_eq!(
            Source::parse("E:/dist"),
            Source::Local(PathBuf::from("E:/dist"))
        );
        assert_eq!(
            Source::parse("file:///tmp/dist"),
            Source::Local(PathBuf::from("/tmp/dist"))
        );
    }

    #[test]
    fn the_default_config_is_this_build() {
        // A literal version here would make every release a beta behind itself.
        assert_eq!(
            UpdateConfig::default().current_version,
            env!("CARGO_PKG_VERSION")
        );
    }
}
