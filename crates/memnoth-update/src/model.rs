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
/// Whether `download_file` may draw on stderr.
///
/// Off by default: the engine is also called from the TUI, where stderr is the
/// alternate screen. The CLI turns it on only when a person is watching.
static PROGRESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A host that draws its own screen cannot take a bar on stderr; it takes the
/// byte counts instead and paints them where it likes.
pub type ProgressHandler = std::sync::Arc<dyn Fn(u64, u64) + Send + Sync>;
static HANDLER: std::sync::Mutex<Option<ProgressHandler>> = std::sync::Mutex::new(None);
/// Monotonic per-process counter for staging/temp names.
static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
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
