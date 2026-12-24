//! `mn incognito` — a named session whose passing leaves no trace.
//!
//! A normal session is a set of writes: a transcript under `~/.memnoth/sessions`,
//! a vault file, a hash-chained audit line, and a command-usage file that ranks
//! the slash menu. Each of those survives the process. [`run`] resolves the
//! incognito mode the same way the rest of the CLI does, runs the named
//! conversation entirely in memory, and then probes every surface it could have
//! touched. The probe is a receipt: each surface answers `none` or `detected`,
//! with the before and after fingerprints it compared. A detected residue is an
//! error, never a warning — a zero-trace session that wrote anything has failed.
//!
//! The four surfaces are the ones this process controls and can fingerprint:
//!
//! | Surface | Path |
//! |---|---|
//! | `vault` | the namespace's vault file |
//! | `audit` | `~/.memnoth/audit/<namespace>.jsonl` |
//! | `transcript` | `~/.memnoth/sessions/<name>.jsonl` |
//! | `prompt_history` | `~/.memnoth/sessions/commands.json` |
//!
//! # What is measured, not promised
//!
//! Every surface is captured before the first turn and read again after the
//! last. Absence is a fingerprint too: a fresh install has no vault and no
//! audit log, and an incognito run must not create either. The probe compares
//! end-of-run state; it is not a syscall tracer. That gap is closed at the other
//! end: [`IncognitoGuard::authorize_tool`] refuses every write-capable tool
//! before a run can dispatch one, so there is no write to hide between the two
//! fingerprints. No model transport is wired here, which is why the in-memory
//! answers say so rather than inventing a provider reply.
//!
//! # Why the session is built directly
//!
//! [`crate::session::SessionStore::load_or_create`] would resume a real
//! transcript with the same name. An incognito run must never read a prior
//! conversation into memory, so it constructs
//! [`memnoth_session::Session::new_incognito`] itself. That session's
//! [`memnoth_session::Session::save`] refuses by construction, and this module
//! never calls it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::context::{SessionMode, memnoth_home, resolve_incognito_mode_from_env};
use crate::session::{SESSION_MODEL, SessionStore};
use memnoth_session::{Role, Session};

/// The schema a successful incognito receipt carries.
pub const SCHEMA: &str = "mn-incognito/1";

/// The name used when no name is typed. It is a label in memory only.
pub const DEFAULT_SESSION: &str = "incognito";

/// A tool name that can mutate a surface this session promises not to touch.
///
/// The names are the CLI's dotted command paths plus the common host-tool
/// spellings. An MCP-qualified name such as `mcp__memnoth__vault.remember` is
/// normalised to its last `__` segment before the check.
pub const WRITE_TOOLS: &[&str] = &[
    "vault.init",
    "vault.remember",
    "vault.propose",
    "vault.approve",
    "vault.reject",
    "vault.correct",
    "vault.forget",
    "vault.link",
    "vault.unlink",
    "vault.import",
    "vault.export",
    "vault.gc",
    "vault.prune",
    "vault.reindex",
    "kg.index",
    "kg.reindex",
    "session.stop",
    "session.exec",
    "session.rename",
    "session.attach",
    "session.handoff",
    "session.background.start",
    "session.plan",
    "session.goal",
    "config.set",
    "config.edit",
    "mcp.add",
    "mcp.remove",
    "auth.login",
    "auth.logout",
    "receipt.write",
    "audit.export",
    "trust.forget",
    "telemetry.toggle",
    "update.install",
    "install",
    "uninstall",
    "fs.write",
    "fs.edit",
    "file.write",
    "file.edit",
    "write_file",
    "apply_patch",
    "write",
    "edit",
    "shell",
    "exec",
    "bash",
    "run_command",
];

/// `mn incognito …`.
///
/// The hidden path overrides exist so a test can point a run at a scratch home
/// without setting process-wide environment variables. Production leaves them
/// unset and the normal `MEMNOTH_HOME` / vault resolution applies.
#[derive(Debug, clap::Args)]
pub struct IncognitoArgs {
    /// Name of the in-memory session. No file with this name is created.
    #[arg(value_name = "NAME")]
    pub name: Option<String>,
    /// Prompt words for the run. Stdin is not read: the run stays hermetic.
    #[arg(value_name = "PROMPT", num_args = 0..)]
    pub words: Vec<String>,
    /// Use the strict preset (no on-demand recall reads in later slices).
    #[arg(long)]
    pub strict: bool,
    /// Tool names the caller intends to invoke; write tools are refused.
    #[arg(long = "tool", value_name = "NAME", hide = true)]
    pub tools: Vec<String>,
    /// State directory override (hermetic tests and operators only).
    #[arg(long = "incognito-home", value_name = "DIR", hide = true)]
    pub home: Option<PathBuf>,
    /// Vault file override (hermetic tests and operators only).
    #[arg(long = "incognito-vault", value_name = "PATH", hide = true)]
    pub vault: Option<PathBuf>,
    /// Vault namespace to probe (default `default`).
    #[arg(
        long = "incognito-namespace",
        value_name = "NAME",
        default_value = "default"
    )]
    pub namespace: String,
}

/// The paths the guard fingerprints, resolved once for a run.
#[derive(Debug, Clone)]
pub struct IncognitoPaths {
    pub home: PathBuf,
    pub vault: PathBuf,
    pub namespace: String,
}

impl IncognitoPaths {
    /// Resolve the state directory, vault and namespace for this invocation.
    ///
    /// `MEMNOTH_INCOGNITO=0` is handled by the mode resolver in [`run`], not
    /// here: a normal-mode answer must refuse the run rather than probe a
    /// different set of paths.
    pub fn resolve(home: Option<PathBuf>, vault: Option<PathBuf>, namespace: &str) -> Result<Self> {
        let home = match home {
            Some(path) if path.as_os_str().is_empty() => bail!("--incognito-home is empty"),
            Some(path) => path,
            None => memnoth_home()?,
        };
        let vault = match vault {
            Some(path) => path,
            None => memnoth_engine::vault_path(&home, namespace)
                .with_context(|| format!("resolve vault for namespace {namespace:?}"))?,
        };
        Ok(Self {
            home,
            vault,
            namespace: namespace.to_string(),
        })
    }

    /// The hash-chained audit destination for this namespace.
    pub fn audit_path(&self) -> PathBuf {
        self.home
            .join("audit")
            .join(format!("{}.jsonl", self.namespace))
    }

    /// Where named transcripts live.
    pub fn sessions_dir(&self) -> PathBuf {
        self.home.join("sessions")
    }

    /// The transcript a normal session with this name would use. It is probed,
    /// never opened for writing. The session module owns the naming rule.
    pub fn transcript_path(&self, name: &str) -> Result<PathBuf> {
        SessionStore::new(self.sessions_dir()).path(name)
    }

    /// The slash-command usage file: the prompt-history surface.
    pub fn prompt_history_path(&self) -> PathBuf {
        self.sessions_dir().join("commands.json")
    }

    /// The four surfaces in a stable order, so receipts are comparable.
    fn surfaces(&self, name: &str) -> Result<Vec<(Surface, PathBuf)>> {
        Ok(vec![
            (Surface::Vault, self.vault.clone()),
            (Surface::Audit, self.audit_path()),
            (Surface::Transcript, self.transcript_path(name)?),
            (Surface::PromptHistory, self.prompt_history_path()),
        ])
    }
}

/// One surface an incognito run must leave untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Surface {
    Vault,
    Audit,
    Transcript,
    PromptHistory,
}

impl Surface {
    /// The stable key used in a receipt.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vault => "vault",
            Self::Audit => "audit",
            Self::Transcript => "transcript",
            Self::PromptHistory => "prompt_history",
        }
    }
}

/// What a surface looked like at a point in time.
///
/// An absent file is a real fingerprint (`exists: false`, empty `sha256`), not
/// an omission: incognito must not create a surface any more than it may edit
/// one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    pub exists: bool,
    pub len: u64,
    pub sha256: String,
}

impl Fingerprint {
    /// Read and hash a surface without creating anything.
    pub fn capture(path: &Path) -> Result<Self> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    exists: false,
                    len: 0,
                    sha256: String::new(),
                });
            }
            Err(error) => {
                return Err(error).with_context(|| format!("fingerprint {}", path.display()));
            }
        };
        Ok(Self {
            exists: true,
            len: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(&bytes)),
        })
    }

    /// The machine-readable form embedded in a residue check.
    pub fn to_value(&self) -> Value {
        json!({
            "exists": self.exists,
            "bytes": self.len,
            "sha256": self.sha256,
        })
    }
}

/// One before/after comparison for a single surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResidueCheck {
    pub surface: Surface,
    pub before: Fingerprint,
    pub after: Fingerprint,
}

impl ResidueCheck {
    /// `none` when the two fingerprints are identical, `detected` otherwise.
    pub fn residue(&self) -> &'static str {
        if self.before == self.after {
            "none"
        } else {
            "detected"
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "surface": self.surface.as_str(),
            "residue": self.residue(),
            "before": self.before.to_value(),
            "after": self.after.to_value(),
        })
    }
}

#[derive(Debug, Clone)]
struct SurfaceSnapshot {
    surface: Surface,
    path: PathBuf,
    before: Fingerprint,
}

/// Holds the before-state of every surface and gates tool dispatch.
///
/// Construct it before the first turn: a guard built after a write cannot
/// prove that the write did not happen.
#[derive(Debug, Clone)]
pub struct IncognitoGuard {
    name: String,
    mode: SessionMode,
    snapshots: Vec<SurfaceSnapshot>,
}

impl IncognitoGuard {
    /// Snapshot the four surfaces for `name` in `paths`.
    pub fn new(name: &str, mode: SessionMode, paths: &IncognitoPaths) -> Result<Self> {
        let mut snapshots = Vec::new();
        for (surface, path) in paths.surfaces(name)? {
            let before = Fingerprint::capture(&path)?;
            snapshots.push(SurfaceSnapshot {
                surface,
                path,
                before,
            });
        }
        Ok(Self {
            name: name.to_string(),
            mode,
            snapshots,
        })
    }

    /// The label this guard protects.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The resolved mode. Both presets are incognito; only strict is tighter.
    pub fn mode(&self) -> SessionMode {
        self.mode
    }

    /// Compare each surface with its snapshot. Order is stable.
    pub fn probe(&self) -> Result<Vec<ResidueCheck>> {
        let mut checks = Vec::with_capacity(self.snapshots.len());
        for snapshot in &self.snapshots {
            checks.push(ResidueCheck {
                surface: snapshot.surface,
                before: snapshot.before.clone(),
                after: Fingerprint::capture(&snapshot.path)?,
            });
        }
        Ok(checks)
    }

    /// Whether a tool may run in this session. Write tools never may.
    pub fn allows_tool(tool: &str) -> bool {
        !Self::is_write_tool(tool)
    }

    /// Whether a tool name names a mutating surface.
    ///
    /// MCP-qualified names are reduced to their last `__` segment first, so a
    /// host cannot reach `vault.remember` by prefixing it with a server name.
    pub fn is_write_tool(tool: &str) -> bool {
        let name = tool.rsplit("__").next().unwrap_or(tool).trim();
        WRITE_TOOLS.iter().any(|write| {
            name == *write
                || name
                    .strip_prefix(*write)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
    }

    /// Authorize one tool, refusing a write with a named, actionable error.
    pub fn authorize_tool(&self, tool: &str) -> Result<()> {
        if Self::is_write_tool(tool) {
            bail!(
                "incognito session '{}' refuses write tool '{}': a zero-trace session \
                 cannot mutate the vault, audit trail, transcript, prompt history or config",
                self.name,
                tool
            );
        }
        Ok(())
    }
}

fn mode_label(mode: SessionMode) -> &'static str {
    if mode.is_strict() {
        "incognito-strict"
    } else {
        "incognito"
    }
}

/// Run a named incognito session and return its residue receipt.
///
/// The mode is resolved through the same precedence as the rest of the CLI.
/// If `MEMNOTH_INCOGNITO` resolves to normal, this refuses rather than quietly
/// recording the session: a caller that asked for zero trace must never get a
/// written transcript because an environment variable said otherwise.
pub fn run(args: &IncognitoArgs) -> Result<Value> {
    let name = args.name.as_deref().unwrap_or(DEFAULT_SESSION);
    let requested = if args.strict {
        SessionMode::IncognitoStrict
    } else {
        SessionMode::Incognito
    };
    let mode = resolve_incognito_mode_from_env(None, Some(requested))?;
    if !mode.is_incognito() {
        bail!(
            "incognito session '{name}' refused: the mode resolved to normal; \
             unset MEMNOTH_INCOGNITO or set it to 1 or strict"
        );
    }

    let paths = IncognitoPaths::resolve(args.home.clone(), args.vault.clone(), &args.namespace)?;
    // Snapshot first. A guard created after a turn would certify nothing.
    let guard = IncognitoGuard::new(name, mode, &paths)?;

    // Refuse every write the caller declared before the first turn runs. No
    // tool is dispatched by this build, but a future transport passes through
    // the same gate rather than growing a second, weaker one.
    for tool in &args.tools {
        guard.authorize_tool(tool)?;
    }

    // Build in memory. `load_or_create` is deliberately not used: an existing
    // transcript with this name is a different session and must stay unread.
    let mut session = Session::new_incognito(SESSION_MODEL);
    session.id = name.to_string();
    for prompt in &args.words {
        session.push(Role::User, prompt);
        session.push(
            Role::Assistant,
            format!("incognito session '{name}': turn held in memory only; no provider is wired"),
        );
    }

    let checks = guard.probe()?;
    let mut surfaces = serde_json::Map::new();
    let mut residue = Vec::new();
    for check in &checks {
        surfaces.insert(check.surface.as_str().to_string(), check.to_value());
        if check.residue() == "detected" {
            residue.push(check.surface.as_str());
        }
    }
    if !residue.is_empty() {
        bail!(
            "incognito session '{name}' left residue on: {}; the run is not zero-trace",
            residue.join(", ")
        );
    }

    let label = mode_label(mode);
    let turns = session.turns().len();
    Ok(json!({
        "schema": SCHEMA,
        "ok": true,
        "session": name,
        "mode": label,
        "prompts": args.words.len(),
        "turns_in_memory": turns,
        "persisted": false,
        "residue": "none",
        "surfaces": Value::Object(surfaces),
        "text": format!(
            "incognito session '{name}' ({label}): {turns} turn(s) in memory; \
             no residue on vault, audit, transcript or prompt history"
        ),
    }))
}
