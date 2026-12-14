//! The command surface of `memnoth`.
//!
//! One binary answers to every verb the product has, and the shape here is the
//! contract the rest of the crate is written against:
//!
//! ```text
//! memnoth                              # the session (TUI)
//! memnoth --resume payments            # a named session, resumed
//! memnoth vault init|status|asof|history|contradictions|remember|recall
//! memnoth kg index|status|impact|search
//! memnoth mcp serve|doctor|add|call|selftest
//! memnoth doctor
//! ```
//!
//! `--root`, `--vault`, `--namespace`, `--json` and `--quiet` are global so they
//! can be written after the verb (`memnoth kg index --root ../other`, which is
//! how `SKILL.md` tells agents to call it) or before it.
//!
//! A typo in a profile name is refused here, by [`crate::commands`], before a
//! server is started: the profile decides which tools a host is told about, so
//! falling back to `full` on a typo would silently widen the surface.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

/// The product in one binary: session, vault, code graph, MCP server.
#[derive(Debug, Parser)]
#[command(
    name = "memnoth",
    version,
    disable_help_subcommand = true,
    about = "Terminal agent, bi-temporal vault, code graph and MCP server",
    long_about = "One binary for the whole local product.\n\n\
                  With no verb it opens the session against the current directory: the \
                  transcript, the vault and what the graph knows, in one screen. Every verb \
                  answers as text for a person, or as JSON with --json for a program — the \
                  same shapes the MCP tools return, so a script and an agent read one \
                  representation rather than two that can drift.",
    after_help = "Run `memnoth doctor` when something is not wired: it reports the \
                  vault, the graph, the MCP server binary it can find and the clients \
                  whose config it can read."
)]
pub struct Cli {
    /// Workspace to read. Defaults to the current directory.
    #[arg(long, global = true, value_name = "DIR")]
    pub root: Option<PathBuf>,

    /// Vault database. Defaults to `~/.memnoth/vault.db`.
    #[arg(long, global = true, value_name = "PATH")]
    pub vault: Option<PathBuf>,

    /// Vault namespace (`default`, or a name that selects `vault-<name>.db`).
    #[arg(long, global = true, value_name = "NAME", default_value = "default")]
    pub namespace: String,

    /// Machine-readable output: one JSON envelope on stdout.
    #[arg(long, global = true)]
    pub json: bool,

    /// Suppress progress lines; keep the answer.
    #[arg(long, global = true)]
    pub quiet: bool,

    /// Trust this folder without asking first.
    #[arg(long, global = true)]
    pub trust_folder: bool,

    /// Resume the named session instead of starting a new one.
    #[arg(long, global = true, value_name = "NAME")]
    pub resume: Option<String>,

    #[command(subcommand)]
    pub verb: Option<Verb>,
}

/// A top-level verb. Without one, the CLI opens the session.
#[derive(Debug, Subcommand)]
pub enum Verb {
    /// Open the session (the default when no verb is given).
    Session(SessionArgs),
    /// Ask one question and print the answer; no TUI.
    Ask(AskArgs),
    /// Create, read, and correct the temporal vault.
    Vault(VaultArgs),
    /// Import an external memory export as vault proposals.
    #[command(hide = true)]
    Import(ImportArgs),
    /// Build and query the code graph.
    Kg(KgArgs),
    /// Serve the graph over MCP, and register clients for it.
    Mcp(McpArgs),
    /// Authentication: login, logout, status, whoami.
    Auth(AuthArgs),
    /// Encrypted vault sync: status, now, pause, restore (beta).
    #[command(hide = true)]
    Sync(SyncTopArgs),
    /// Team operations: join an organization via invite code.
    #[command(hide = true)]
    Teams(TeamsArgs),
    /// Local-only team surface: namespaces, proposals and attribution (on this machine).
    #[command(hide = true)]
    Team(TeamArgs),
    /// Configuration: get, set, list, edit.
    Config(ConfigArgs),
    /// Cloud operations: sync, profile, billing, credits.
    #[command(hide = true)]
    Cloud(CloudArgs),
    /// Check for and apply updates.
    Update(UpdateArgs),
    /// Install this build into the install directory.
    #[command(hide = true)]
    Install(InstallArgs),
    /// Uninstall memnoth.
    #[command(hide = true)]
    Uninstall(UninstallArgs),
    /// First-run setup: vault, code graph, auth, MCP, provider, config.
    #[command(hide = true)]
    Setup(SetupArgs),
    /// Shell completion: generate or install completions.
    Completion(CompletionArgs),
    /// Report what is wired: paths, versions, profiles, clients.
    Doctor(DoctorArgs),
    /// Print the version, build target and commit.
    Version(VersionArgs),
    /// Print help, including hidden verbs with `--all`.
    #[command(hide = true)]
    Help(HelpArgs),
    /// Print the command registry as JSON, with a drift check.
    #[command(hide = true)]
    Schema(SchemaArgs),
    /// Record, show and verify what an authorised agent changed.
    #[command(hide = true)]
    Receipt(ReceiptArgs),
    /// Show, verify and export the hash-chained memory audit trail.
    #[command(hide = true)]
    Audit(AuditArgs),
    /// Show telemetry status and toggle collection.
    #[command(hide = true)]
    Telemetry(TelemetryArgs),
    /// Privacy: show what leaves machine, toggle telemetry, set metadata-only default.
    #[command(hide = true)]
    Privacy(PrivacyArgs),
    /// Billing: invoices, plan, limits.
    #[command(hide = true)]
    Billing(BillingCommands),
    /// Cloud projects: list, create, rename, delete.
    #[command(hide = true)]
    Projects(ProjectsArgs),
    /// API keys for this org: list, create, revoke.
    #[command(hide = true)]
    Keys(KeysArgs),
    /// The organization: show, rename, members, invites.
    #[command(hide = true)]
    Org(OrgArgs),
    /// Open a deep-link to the memnoth cloud console.
    #[command(hide = true)]
    Open(OpenArgs),
    /// Skill management: add, list, remove, run, edit.
    #[command(name = "skills", alias = "skill")]
    Skills(SkillArgs),
    /// Set UI theme.
    #[command(hide = true)]
    SetTheme(crate::tui::app::Theme),
    /// Set screen reader mode.
    #[command(hide = true)]
    SetScreenReader(crate::tui::app::ScreenReaderMode),
    /// Send feedback to memnoth cloud.
    #[command(hide = true)]
    Feedback(FeedbackArgs),
    /// Configure a model provider, or watch agent hosts and register local MCP.
    #[command(hide = true)]
    Connect(ConnectArgs),
    /// Automation: git hooks, GitHub Actions and CI indexing.
    #[command(hide = true)]
    Automation(AutomationArgs),
    /// Remove AI attribution from one commit message file.
    #[command(hide = true)]
    CommitMsg(CommitMsgArgs),
    /// Git worktrees: create, list, clean and diff.
    #[command(hide = true)]
    Worktree(WorktreeArgs),
    /// Fan a task out across isolated worktrees.
    #[command(hide = true)]
    Batch(BatchCmdArgs),
    /// Run one command in parallel across worktrees.
    #[command(hide = true)]
    Parallel(ParallelArgs),
    /// Generate command documentation from the registry.
    #[command(hide = true)]
    Docs(DocsArgs),
    /// Serve the graph and vault over a local HTTP API.
    #[command(hide = true)]
    Serve(ServeArgs),
    /// Watch files and reindex incrementally.
    #[command(hide = true)]
    Watch(WatchArgs),
    /// Run reproducible proof benchmarks (MTS-60, TRS, KG).
    #[command(hide = true)]
    Bench(crate::bench::BenchArgs),
    /// Headless agents: list, run, result, unpack.
    #[command(hide = true)]
    Agents(AgentsArgs),
    /// Offline "why is this code like this?" demo.
    #[command(hide = true)]
    Demo,
    /// Snapshot code, conversation, and vault metadata.
    #[command(hide = true)]
    Checkpoint(CheckpointArgs),
    /// Undo the last turn (conversation only).
    #[command(hide = true)]
    Undo,
    /// Redo the last undone turn.
    #[command(hide = true)]
    Redo,
    /// Delegate a task to a scoped subagent.
    #[command(hide = true)]
    Delegate(DelegateArgs),
    /// Merge a child branch, surfacing belief conflicts.
    #[command(hide = true)]
    Merge(MergeArgs),
    /// Bundle a session for transfer to another machine.
    #[command(hide = true)]
    Handoff(HandoffTopArgs),
    /// Compact context, keeping exact facts.
    #[command(hide = true)]
    Compact(CompactArgs),
    /// Side question; not persisted in the transcript.
    #[command(hide = true)]
    Btw(BtwArgs),
    /// One-line session summary.
    #[command(hide = true)]
    Recap,
    /// Export session transcript with tool calls and receipts.
    #[command(hide = true)]
    Export(ExportArgs),
    /// Rename the current session, keeping its id and path.
    #[command(hide = true)]
    Rename(RenameArgs),
    /// View and remap key bindings.
    #[command(hide = true)]
    Keymap(KeymapArgs),
    /// Replayable first-run onboarding card.
    #[command(hide = true)]
    Onboarding,
    /// Session brief: one primary action, three-fact pulse, quickstart.
    #[command(hide = true)]
    Brief,
    /// Agent Communication Protocol server mode: stateless, one turn per connection.
    #[command(hide = true)]
    Acp(AcpArgs),
    /// Extension management: new, list, uninstall, doctor.
    #[command(hide = true)]
    Extension(ExtensionArgs),
    /// Show how the current work drifts from the plan.
    #[command(hide = true)]
    Drift(DriftArgs),
    /// Simulate a change without applying it.
    #[command(hide = true)]
    Simulate(SimulateArgs),
    /// Trace an entity's provenance.
    #[command(hide = true)]
    Lineage(LineageArgs),
    /// Why a symbol is believed, in code and in the vault.
    #[command(hide = true)]
    Why(WhyArgs),
    /// Blast radius of a symbol.
    #[command(hide = true)]
    Impact(ImpactArgs),
    /// Set or show the session plan.
    #[command(hide = true)]
    Plan(PlanArgs),
    /// Set or show the session goal condition.
    #[command(hide = true)]
    Goal(GoalArgs),
    /// Run a command in the sandbox, or set the sandbox up.
    #[command(hide = true)]
    Sandbox(SandboxArgs),
    /// Show token budget usage.
    #[command(hide = true)]
    Budget(BudgetArgs),
    /// Trust: list trusted folders, or forget one.
    #[command(hide = true)]
    Trust(TrustArgs),
    /// Compose the evidence chain for one subject: belief, author, approval, commit, impact.
    #[command(hide = true)]
    Evidence(EvidenceArgs),
    /// Change this session's working directory (user-only, never a tool).
    #[command(hide = true)]
    Cd(CdArgs),
    /// Print this session's working directory.
    #[command(hide = true)]
    Pwd(PwdArgs),
    /// Resolve one setting across org, team and project scopes (F146).
    #[command(hide = true)]
    OrgHierarchy(OrgHierarchyArgs),
    /// Admit or refuse one MCP server budget charge (F111).
    #[command(hide = true)]
    ServerBudget(ServerBudgetArgs),
    /// Run a named session whose passing leaves no trace.
    #[command(hide = true)]
    Incognito(crate::incognito::IncognitoArgs),
    /// Show the context access audit ledger, recording the read itself.
    #[command(hide = true)]
    ContextAccessAudit,
    /// Build, preview or apply a team context pack.
    #[command(hide = true)]
    TeamPack(crate::team_pack_verb::TeamPackArgs),
    /// Replay a named counterfactual branch over a named trunk state.
    #[command(hide = true)]
    Counterfactual(crate::counterfactual_verb::CounterfactualArgs),
    /// Search team context across supplied rows, with a receipt per row.
    #[command(hide = true)]
    TeamContextSearch(TeamContextSearchArgs),
    /// Glossary: sync terms from the local vault; accept or decline a proposal.
    #[command(hide = true)]
    Glossary(GlossaryArgs),
    /// Seal or verify a bi-temporal proof pack from one JSON argument.
    #[command(hide = true)]
    BitemporalProof(crate::bitemporal_proof_verb::BitemporalProofArgs),
    /// Run the pack passport exit drill over one JSON argument.
    #[command(hide = true)]
    PackPassport(crate::pack_passport_verb::PackPassportArgs),
    /// Human-gated dreaming over one JSON argument: propose, approve, recall.
    #[command(hide = true)]
    Dreaming(DreamingArgs),
    /// Poisoned-memory antibiotics over one JSON argument: detect, quarantine, rollback.
    #[command(hide = true)]
    Antibiotics(AntibioticsArgs),
    /// Breaking-change oracle over one JSON argument: before and after declarations.
    #[command(hide = true)]
    BreakingOracle(BreakingOracleArgs),
    /// Capability auction over one JSON argument: bids in, winner receipt out.
    #[command(hide = true)]
    CapabilityAuctions(CapabilityAuctionsArgs),
    /// Overnight agent shifts over one JSON argument: a brief gates the morning decision.
    #[command(hide = true)]
    OvernightShifts(OvernightShiftsArgs),
    /// Simulated incident rehearsals over one JSON argument: predict, then replay.
    #[command(hide = true)]
    Rehearsals(RehearsalsArgs),
    /// Distill one bi-temporal assertion into its canonical believed(V,K) statement.
    #[command(hide = true)]
    TemporalDistill(TemporalDistillArgs),
    /// Inject named tool faults over one JSON argument and name any invariant breach.
    #[command(hide = true)]
    ToolChaos(ToolChaosArgs),
    /// MCP market maker viability over one JSON argument: packs in, receipt out.
    #[command(hide = true)]
    MarketMaker(MarketMakerArgs),
    /// Fleet kernel verify-before-integrate over one JSON argument: spec, verified.
    #[command(hide = true)]
    FleetKernel(FleetKernelArgs),
    /// Empirical calibration bins from labelled outcomes (report only).
    #[command(hide = true)]
    Calibration(CalibrationArgs),
    /// Consent-aware routing of a question to candidate experts.
    #[command(hide = true)]
    ExpertRouting(ExpertRoutingArgs),
    /// Import a code-index export as a reconciled receipt (exit ramp).
    #[command(hide = true)]
    ExitRamp(ExitRampArgs),
    /// Check, revoke or list consent receipts for retrieval, from one JSON argument.
    #[command(hide = true)]
    ConsentReceipts(ConsentReceiptsArgs),
    /// Shadow-mode predictive prefetch receipt from observed turn signals.
    #[command(hide = true)]
    Prefetch(PrefetchArgs),
    /// Propose-only watchdog evaluation of watch signals from a JSON file.
    #[command(hide = true)]
    Watchdog(WatchdogArgs),
    /// Compile a task-context manifest into shown and trimmed pieces.
    #[command(hide = true)]
    ContextCompile(crate::context_compile_verb::CompileArgs),
    /// Re-derive a settled turn's context receipt from its session file.
    #[command(hide = true)]
    ContextVerify(ContextVerifyArgs),
    /// Rolling-origin world-model backtest over an observed history.
    #[command(hide = true)]
    WorldModels(WorldModelsArgs),
    /// Rank speculative branches by quality per token.
    #[command(hide = true)]
    BranchTournaments(BranchTournamentsArgs),
    /// Local-first audit export over one JSON argument: events in, anchored envelope out.
    #[command(hide = true)]
    AuditExport(SignedAuditExportArgs),
    /// Ambient consent receipt over one JSON argument: capture, check, revoke or list.
    #[command(hide = true)]
    AmbientConsent(AmbientConsentArgs),
    /// Community proof tours over one JSON argument: unaided reruns only count.
    #[command(hide = true)]
    ProofTours(ProofToursArgs),
    /// Buyer evidence room over one claims JSON argument: stale claims demote.
    #[command(hide = true)]
    EvidenceRoom(EvidenceRoomArgs),
    /// Tool genome fingerprint over one JSON argument: name plus schema.
    #[command(hide = true)]
    ToolGenome(ToolGenomeArgs),
    /// Report host compatibility against the bundled protocol manifest.
    #[command(hide = true)]
    HarnessCompatMatrix(crate::harness_compat_matrix_verb::CompatArgs),
    /// Merge offline and incoming sync logs into a conflict receipt.
    #[command(hide = true)]
    SyncConflicts(crate::sync_conflicts_verb::SyncConflictsArgs),
    /// Agent-tool negotiation over one JSON argument: tier plus needed.
    #[command(hide = true)]
    ToolNegotiation(ToolNegotiationArgs),
    /// Incident write-approval wall over one JSON argument: write, hash, approval.
    #[command(hide = true)]
    IncidentCommander(IncidentCommanderArgs),
    /// Code-review jury over one JSON argument: jurors, plus optional score/baseline.
    #[command(hide = true)]
    ReviewJury(ReviewJuryArgs),
    /// Count live registry listings per shelf from a listings JSON batch.
    #[command(hide = true)]
    RegistryListings(RegistryListingsArgs),
    /// Forget verification: probe named surfaces for a forgotten subject.
    #[command(hide = true)]
    ForgetProof(ForgetProofArgs),
    /// Context freshness verdict over one JSON argument: fresh or stale, with a reversible demote receipt.
    #[command(hide = true)]
    Freshness(FreshnessArgs),
    /// Onboarding as proved state over one JSON steps argument: written is not verified.
    #[command(hide = true)]
    OnboardingProved(OnboardingProvedArgs),
    /// Fold team rule contributions into one gate verdict from JSON.
    #[command(hide = true)]
    TeamRules(TeamRulesArgs),
    /// Walk a delegation provenance chain from links JSON.
    #[command(hide = true)]
    DelegationProvenance(DelegationProvenanceArgs),
    /// Autonomous tool repair over one JSON argument: broken plus candidate in, receipt out.
    #[command(hide = true)]
    ToolRepair(ToolRepairArgs),
    /// Deprecation radar over one tools JSON argument: nearing sunsets named, nothing written.
    #[command(hide = true)]
    DeprecationRadar(DeprecationRadarArgs),
    /// Scoped guest or contractor sharing over one JSON argument: admit or deny with real expiry.
    #[command(hide = true)]
    GuestSharing(GuestSharingArgs),
    /// Incognito zero-trace report over one JSON argument: probe surfaces in, receipt out.
    #[command(hide = true)]
    IncognitoReport(IncognitoReportArgs),
    /// Review inbox over action, id and inbox JSON: approve, decline or undo an inferred memory.
    #[command(hide = true)]
    ReviewInbox(ReviewInboxArgs),
    /// Verifiable deletion certificates over one JSON argument: issue or verify.
    #[command(hide = true)]
    DeletionCertificate(DeletionCertificateArgs),
    /// Verified-fact expiry over one JSON argument: a fact and its current evidence.
    #[command(hide = true)]
    VerifiedExpiry(VerifiedExpiryArgs),
    /// Zero-charge metering over one JSON argument: admitted charges,
    /// refused and discovery are free.
    #[command(hide = true)]
    ZeroCharge(ZeroChargeArgs),
    /// No-token-tax receipt over one JSON argument: the offer partitions
    /// into served, blocked and skipped, and the tax is zero.
    #[command(hide = true)]
    NoTokenTax(NoTokenTaxArgs),
    /// Explain environment keys: names and provenance only, never values.
    #[command(hide = true)]
    Env(EnvArgs),
    /// Replay the offline retrieval experiments and print the receipt.
    #[command(hide = true)]
    RetrievalExperiments(RetrievalExperimentsArgs),
    /// Regenerate a cited team wiki from supplied vault and graph sources.
    #[command(hide = true)]
    AutoWiki(AutoWikiArgs),
    /// Resolve a committed repo binding to the one namespace vault it names.
    #[command(hide = true)]
    CrossHostNamespace(CrossHostNamespaceArgs),
    /// Reconcile per-host tool counts into one ledger: offered must equal served + blocked + skipped.
    #[command(hide = true)]
    ToolRoaming(ToolRoamingArgs),
    /// Order consolidation proposals by policy; propose only, nothing committed (F03).
    #[command(hide = true)]
    ConsolidationScheduler(ConsolidationSchedulerArgs),
    /// Stage or owner-accept dead symbols for resurrection; staging alone never revives (F20).
    #[command(hide = true)]
    DeadResurrection(DeadResurrectionArgs),
    /// Render one embedded-host recipe from one JSON argument (F74).
    #[command(hide = true, alias = "host-recipes")]
    HostRecipe(HostRecipeArgs),
    /// Score a local MCP fleet from one JSON argument (F135).
    #[command(hide = true)]
    LocalMcpScan(LocalMcpScanArgs),
    /// Admit benchmark-arena bundle entries: hash and denominator gate only.
    #[command(hide = true)]
    BenchmarkArena(BenchmarkArenaArgs),
    /// Admit or refuse one MCP server call against the team catalog (F137).
    #[command(hide = true)]
    TeamMcpRegistry(TeamMcpRegistryArgs),
    /// Rank context sources from one offer JSON argument (F134).
    #[command(hide = true)]
    UsageAnalytics(UsageAnalyticsArgs),
    /// Architecture drift alarms over one JSON argument: raise, ack, suppress (F14).
    #[command(hide = true)]
    DriftAlarms(DriftAlarmsArgs),
    /// MCP firewall admission over one JSON argument: tool, class and policy (F25).
    #[command(hide = true)]
    McpFirewall(McpFirewallArgs),
    /// Learn lessons from repeated corrections over one JSON argument (F38).
    #[command(hide = true)]
    Apprenticeship(ApprenticeshipArgs),
    /// Simulate a change over before/after declaration snapshots (F12).
    #[command(hide = true)]
    ChangeSimulation(ChangeSimulationArgs),
    /// Ownership inference from explicit attestations only (F18).
    #[command(hide = true)]
    OwnershipInference(OwnershipInferenceArgs),
    /// Parcel shipping: build or verify one content-hashed shard manifest (F19).
    #[command(hide = true)]
    ParcelShipping(ParcelShippingArgs),
    /// Walk a sealed provenance receipt chain from steps JSON: genesis to terminal.
    #[command(hide = true)]
    ProvenanceChain(ProvenanceChainArgs),
    /// Heal a code-graph edge set from edges JSON: placeholders removed, nothing invented.
    #[command(hide = true)]
    SelfHealingGraph(SelfHealingGraphArgs),
}

/// Arguments for `mn cd` / `/cd`.
///
/// A bare `/cd` reports the current root, its trust state and the usage line;
/// it never means "go home". Paths are resolved against the session root,
/// never the process cwd.
#[derive(Debug, Args, Default)]
pub struct CdArgs {
    /// Directory: absolute, relative to the session root, `~`, a leading
    /// `%VAR%`/`$VAR`, or `-` for the previous directory. On Windows a
    /// drive-relative path (`C:foo`) resolves against the session root when
    /// it is on that drive.
    #[arg(value_name = "DIRECTORY")]
    pub path: Option<String>,
}

/// Arguments for `mn pwd` / `/pwd` (prints the root, its trust state, and the
/// previous directory when there is one).
#[derive(Debug, Args, Default)]
pub struct PwdArgs {}

/// Arguments for `mn auto-wiki --sources '<json>'`: the vault and graph
/// sources to regenerate the cited wiki from. Converted to
/// `crate::auto_wiki::Args` at dispatch.
#[derive(Debug, Args)]
pub struct AutoWikiArgs {
    /// Sources as JSON: an array of `{"id": "...", "text": "..."}` objects
    /// (or `[id, text]` pairs, or an `{"id": "text"}` map, or an object with
    /// a `sources` array). Uncited and unresolved claims are refused.
    #[arg(long, value_name = "JSON")]
    pub sources: String,
}

/// Arguments for `mn cross-host-namespace`: committed repo bindings as JSON
/// plus the directory to resolve from. Converted to
/// `crate::cross_host_namespace::Args` at dispatch.
#[derive(Debug, Args)]
pub struct CrossHostNamespaceArgs {
    /// Bindings as a JSON array of `{"repo": "...", "vault": "...", "hash":
    /// "..."}` objects (or an object with a `bindings` array). Explicit
    /// `--bindings` wins over `--input`.
    #[arg(long, value_name = "JSON")]
    pub bindings: Option<String>,
    /// Directory to resolve from; defaults to the workspace root. Explicit
    /// `--cwd` wins over `--input`.
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<String>,
    /// Whole call as one JSON object: `{"bindings": [...], "cwd": "..."}`.
    #[arg(long, value_name = "JSON")]
    pub input: Option<String>,
}

/// Arguments for `mn tool-roaming`: per-host tool counts as JSON. Converted
/// to `crate::tool_roaming` counts ([offered, served, blocked, skipped] per
/// host) at dispatch.
#[derive(Debug, Args)]
pub struct ToolRoamingArgs {
    /// Per-host counts as JSON: an array of `{"host": "...", "offered": N,
    /// "served": N, "blocked": N, "skipped": N}` objects, a
    /// `{"host": {"offered": ...}}` map, or an object with a `hosts` array.
    /// Explicit `--hosts` wins over `--input`.
    #[arg(long, value_name = "JSON")]
    pub hosts: Option<String>,
    /// Whole call as one JSON object: `{"hosts": [...]}`.
    #[arg(long, value_name = "JSON")]
    pub input: Option<String>,
}

/// Arguments for `mn consolidation-scheduler`: consolidation items plus a
/// named policy, as one JSON object or as explicit `--items`/`--policy`.
/// Converted to `crate::consolidation_scheduler::Value` at dispatch.
#[derive(Debug, Args)]
pub struct ConsolidationSchedulerArgs {
    /// Whole call as one JSON object: `{"items": [...], "policy": "..."}`.
    /// Each item is an `[id, score]` pair or an `{"id": "...", "score": N}`
    /// object (`weight` is accepted for `score`). Explicit `--items` and
    /// `--policy` win over this object.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Items as a JSON array of `[id, score]` pairs or `{id, score}` objects.
    #[arg(long, value_name = "JSON")]
    pub items: Option<String>,
    /// Policy name: `priority`, `recency`, `age`, `id` and their aliases.
    /// An unknown policy is refused; it is never guessed.
    #[arg(long, value_name = "POLICY")]
    pub policy: Option<String>,
}

/// Arguments for `mn dead-resurrection '<json>'`: one JSON object for the
/// dead-resurrection core. `{"op": "stage", "symbols": [...]}` stages
/// owner-labelled proposals; `{"op": "accept", "staged": [...], "name":
/// "..."}` accepts one as its owner. Staging alone never revives a symbol.
#[derive(Debug, Args)]
pub struct DeadResurrectionArgs {
    /// JSON object with `op` (`stage` or `accept`) plus `symbols` for stage,
    /// or `staged` and `name` for accept.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn benchmark-arena`: JSON bundle files and/or one inline
/// bundle JSON to run through the arena admission gate. Converted to
/// `crate::benchmark_arena::ArenaArgs` at dispatch.
#[derive(Debug, Args)]
pub struct BenchmarkArenaArgs {
    /// JSON bundle file to read: an array of entries, or an object with an
    /// `entries` array. Repeat for each bundle.
    #[arg(long, value_name = "PATH")]
    pub bundle: Vec<PathBuf>,
    /// Inline bundle as JSON: an array of `{"runner", "report", "sha256"}`
    /// entries, or an object with an `entries` array.
    #[arg(long, value_name = "JSON")]
    pub input: Option<String>,
}

/// Arguments for `mn host-recipe '<json>'`: one embedded-host recipe as
/// JSON. Converted to `crate::host_recipes::RunArgs` at dispatch.
#[derive(Debug, Args)]
pub struct HostRecipeArgs {
    /// Recipe as a JSON object: `{"host": "...", "argv": ["mn", ...],
    /// "env": {"NAME": "value"}}`, or the same object under a `recipe` key.
    /// `env` may also be `[name, value]` pairs or `{name, value}` objects.
    /// Only env names are rendered, as `$NAME` references.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn local-mcp-scan '<json>'`: one scan as JSON, passed to
/// `crate::local_mcp_scan::run` at dispatch.
#[derive(Debug, Args)]
pub struct LocalMcpScanArgs {
    /// Scan as a JSON object with optional `names` (array of tool names),
    /// `schema_bytes` (one integer for every name, or a name-to-count map)
    /// and `canary` (a `{target, launches, findings}` observation).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn apprenticeship '<json>'`: corrections as JSON, passed
/// to `crate::apprenticeship::run` at dispatch.
#[derive(Debug, Args)]
pub struct ApprenticeshipArgs {
    /// Corrections as one JSON object: `{"corrections": [[context,
    /// correction], ...]}`, or the bare corrections array. A correction seen
    /// at least twice in the same context becomes a lesson.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Corrections array as JSON, as an alternative to the positional
    /// object. Explicit `--corrections` wins over the positional argument.
    #[arg(long, value_name = "JSON")]
    pub corrections: Option<String>,
}

/// Arguments for `mn change-simulation '<json>'`: before/after declaration
/// snapshots as JSON, passed to `crate::change_simulation::run` at dispatch.
#[derive(Debug, Args)]
pub struct ChangeSimulationArgs {
    /// Simulation as one JSON object: `{"before": ["fn alpha() {}"],
    /// "after": ["fn alpha(i32) {}"]}` — declaration strings on each side.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Before snapshot as a JSON array of declaration strings. Explicit
    /// `--before` wins over the positional argument.
    #[arg(long, value_name = "JSON")]
    pub before: Option<String>,
    /// After snapshot as a JSON array of declaration strings. Explicit
    /// `--after` wins over the positional argument.
    #[arg(long, value_name = "JSON")]
    pub after: Option<String>,
}

/// Arguments for `mn team-mcp-registry`: one MCP server call checked against
/// the team's approved catalog. The catalog arrives as JSON; the principal's
/// own install approval is evidence on the receipt, never call permission.
#[derive(Debug, Args)]
pub struct TeamMcpRegistryArgs {
    /// The MCP server whose call is being admitted or refused.
    #[arg(long, value_name = "NAME")]
    pub server: String,
    /// The team's approved catalog as JSON: an array of server names, or an
    /// object with an `approved` array. Membership is the only gate on calling.
    #[arg(long, value_name = "JSON")]
    pub approved: String,
    /// The principal installed / individually approved this server. Recorded
    /// as evidence; it never admits a server absent from the team catalog.
    #[arg(long = "principal-approved")]
    pub principal_approved: bool,
}

/// Arguments for `mn usage-analytics '<json>'`: one offer JSON object for
/// the usage-analytics core. Counts are `offered`, `shown` and `skipped`,
/// flat at the top level or nested under `offer`.
#[derive(Debug, Args)]
pub struct UsageAnalyticsArgs {
    /// JSON object with integer `offered`, `shown` and `skipped` counts,
    /// nested under `offer` or flat at the top level.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn drift-alarms '<json>'`: one JSON object for the
/// drift-alarms core.
#[derive(Debug, Args)]
pub struct DriftAlarmsArgs {
    /// JSON object with an optional `rules` array of rule names to raise and
    /// an optional `actions` array of `{"op": "ack"|"suppress", "rule": "..."}`
    /// applied in order.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn mcp-firewall '<json>'`: one JSON object for the
/// MCP firewall core.
#[derive(Debug, Args)]
pub struct McpFirewallArgs {
    /// JSON object with `tool` and `class` strings, a `policy` array of
    /// `[key, allowed]` rules, and an optional `pivot` boolean recording
    /// that the session already consumed a private source.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn ownership-inference --paths '<json>'`: the paths to
/// resolve owners for, as JSON. Passed to
/// `crate::ownership_inference::run` at dispatch.
#[derive(Debug, Args)]
pub struct OwnershipInferenceArgs {
    /// Paths as JSON: an object with a `paths` array of strings, or the
    /// bare array. A path may carry an explicit `|owner=<name>` attestation;
    /// a path without one abstains and is never assigned an owner.
    #[arg(long, value_name = "JSON")]
    pub paths: String,
}

/// Arguments for `mn parcel-shipping '<json>'`: one JSON object that either
/// builds a parcel manifest (`paths`) or verifies one parcel (`verify`).
/// Passed to `crate::parcel_shipping::run` at dispatch.
#[derive(Debug, Args)]
pub struct ParcelShippingArgs {
    /// JSON object: `{"paths": [["shard", "content"], ...]}` to build, or
    /// `{"verify": {"id": "...", "shard": "...", "hash": "...",
    /// "content": "..."}}` to verify.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn env`. Converted to
/// `crate::env_file_verb::EnvArgs` at dispatch.
#[derive(Debug, Args, Default)]
pub struct EnvArgs {
    /// Render only key names, without provenance rows or precedence prose.
    #[arg(long = "names-only")]
    pub names_only: bool,

    /// Look for a `.env` file only in this directory.
    #[arg(long, value_name = "DIR")]
    pub dir: Option<PathBuf>,
}

/// Arguments for `mn retrieval-experiments`. Converted to
/// `crate::retrieval_experiments_verb::RetrievalArgs` at dispatch.
#[derive(Debug, Args)]
pub struct RetrievalExperimentsArgs {
    /// Arm to replay, or `all` for every declared arm.
    #[arg(long, value_name = "ARM", default_value = "all")]
    pub arm: String,

    /// Fixture to replay: `committed`, `no-held-out` or `empty`.
    #[arg(long, value_name = "FIXTURE")]
    pub fixture: Option<String>,
}

/// Arguments for `mn org-hierarchy`: scope declarations as JSON, one key.
#[derive(Debug, Args)]
pub struct OrgHierarchyArgs {
    /// Scope declarations as a JSON array of strings, widest first, each
    /// `<scope>:<key>=<allow|deny>` (for example
    /// `["org:share=allow","team:share=deny"]`).
    #[arg(long, value_name = "JSON")]
    pub scopes: String,
    /// The setting key to resolve across the scopes.
    #[arg(long, value_name = "KEY")]
    pub key: String,
}

/// Arguments for `mn server-budget`: one server charge against one budget.
#[derive(Debug, Args)]
pub struct ServerBudgetArgs {
    /// The MCP server being charged.
    #[arg(long, value_name = "NAME")]
    pub server: String,
    /// Tokens this charge asks to spend.
    #[arg(long, value_name = "N")]
    pub cost: u64,
    /// Budget as a JSON object with `ceiling`, plus optional `spent` and
    /// optional `server` (defaults to `--server`).
    #[arg(long, value_name = "JSON")]
    pub budget: String,
}

/// Arguments for `mn team-rules '<json>'`: rule contributions as JSON.
#[derive(Debug, Args)]
pub struct TeamRulesArgs {
    /// Contributions as JSON: an array of `{name, effect}` objects or
    /// `[name, effect]` pairs, or an object with a `rules` array.
    #[arg(value_name = "JSON")]
    pub rules: String,
}

/// Arguments for `mn delegation-provenance '<json>'`: delegation links as JSON.
#[derive(Debug, Args)]
pub struct DelegationProvenanceArgs {
    /// Links as JSON: an object with a `links` array, or a bare links array.
    /// Each link carries `parent` (string or null), `child` and `grant_ms`.
    #[arg(value_name = "JSON")]
    pub links: String,
}

/// Arguments for `mn team-context-search`: a question plus the rows to search.
///
/// Each `--row` is `SOURCE=CONTENT`: the source names the repository (or a
/// cited file inside one) and the content is the claim that repo contributes.
/// A source beginning with `!` is denied to the viewer — accounted for on its
/// receipt, never searched and never shown.
#[derive(Debug, Args)]
pub struct TeamContextSearchArgs {
    /// The org-wide question, as one or more words.
    #[arg(value_name = "QUERY", num_args = 1..)]
    pub query: Vec<String>,

    /// One index row as `SOURCE=CONTENT`; repeat for each repository in scope.
    #[arg(long = "row", value_name = "SOURCE=CONTENT")]
    pub rows: Vec<String>,
}

/// Arguments for `mn glossary`: report terms, or record a verdict on one.
///
/// `sync` (the default) reads the local vault and reports every term with its
/// provenance, precision and queue age. `accept` and `decline` persist a
/// verdict for one term; both need `--term` and `--by`.
#[derive(Debug, Args)]
pub struct GlossaryArgs {
    /// Action: `sync`, `accept` or `decline`.
    #[arg(
        value_name = "ACTION",
        default_value = "sync",
        value_parser = ["sync", "accept", "decline"]
    )]
    pub action: String,

    /// Normalized term, as `glossary sync` reports it. Required to accept or decline.
    #[arg(long, value_name = "TERM")]
    pub term: Option<String>,

    /// Team scope id; the organization scope when omitted.
    #[arg(long, value_name = "ID")]
    pub scope: Option<String>,

    /// Who attests (`accept`) or decides (`decline`); recorded as the verdict's provenance.
    #[arg(long, value_name = "NAME")]
    pub by: Option<String>,
}

/// Arguments for `mn world-models`: an observed history as JSON, plus the
/// fixed base rate the rolling-origin predictor is scored against.
#[derive(Debug, Args)]
pub struct WorldModelsArgs {
    /// Observed history as JSON: `[[origin, outcome], ...]`, or objects with
    /// unsigned-integer `origin` and `outcome` fields.
    #[arg(long, value_name = "JSON")]
    pub observed: String,
    /// Fixed base rate to beat.
    #[arg(long, value_name = "N")]
    pub baseline: u64,
}

/// Arguments for `mn branch-tournaments`: branch scorecards as JSON.
#[derive(Debug, Args)]
pub struct BranchTournamentsArgs {
    /// Branch scorecards as JSON: `[[name, quality, tokens], ...]`, or
    /// objects with `name`, `quality` and `tokens` fields.
    #[arg(long, value_name = "JSON")]
    pub branches: String,
}

/// Arguments for `mn proof-tours '<json>'`: one JSON object of recorded tours.
#[derive(Debug, Args)]
pub struct ProofToursArgs {
    /// JSON object: `{"tours": [{"steps": [...], "aide": false}]}` or one flat
    /// tour `{"steps": [...], "aide": false}`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn evidence-room '<json>'`: one JSON object of claims.
#[derive(Debug, Args)]
pub struct EvidenceRoomArgs {
    /// JSON object: `{"now_ms": ..., "claims": [{"id": ..., "artefact": ...,
    /// "expires_at_ms": ...}]}`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn exit-ramp <path>`: import a code-index export.
#[derive(Debug, Args)]
pub struct ExitRampArgs {
    /// Code-index export file to read and receipt.
    #[arg(value_name = "PATH")]
    pub path: PathBuf,
}

/// Arguments for `mn consent-receipts '<json>'`: one JSON object for the
/// consent-receipts core.
#[derive(Debug, Args)]
pub struct ConsentReceiptsArgs {
    /// JSON object with `action` (`check`, `revoke` or `list`), `subject`,
    /// `now_ms`, and a `consents` array of `{subject, scope, revoked_at_ms}`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn dreaming '<json>'`: one JSON object for the dreaming core.
#[derive(Debug, Args)]
pub struct DreamingArgs {
    /// JSON object with `action` (propose, approve or recall), a `drafts`
    /// array, plus `content` for propose or `id` for approve.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn antibiotics '<json>'`: one JSON object for the antibiotics core.
#[derive(Debug, Args)]
pub struct AntibioticsArgs {
    /// JSON object with `action` (detect, quarantine or rollback), a `corpus`
    /// array of `[key, text]` pairs, or `clean` plus `stash` for rollback.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn breaking-oracle '<json>'`: one JSON object for the oracle core.
#[derive(Debug, Args)]
pub struct BreakingOracleArgs {
    /// JSON object with `before` and `after` declaration strings, one
    /// capability per line, optionally `name:kind` for a declared shape.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn capability-auctions '<json>'`: one JSON object for the auction core.
#[derive(Debug, Args)]
pub struct CapabilityAuctionsArgs {
    /// JSON object with a `bids` array of `[name, amount]` pairs or
    /// `{name, amount}` objects.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tool-genome '<json>'`: one JSON object for the genome core.
#[derive(Debug, Args)]
pub struct ToolGenomeArgs {
    /// JSON object with `name` and `schema` strings, plus optional `observed`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn zero-charge '<json>'`: one JSON object with an
/// `outcome` string (`admitted`, `refused` or `discovery`) for F99.
#[derive(Debug, Args)]
pub struct ZeroChargeArgs {
    /// JSON object with an `outcome` string: `admitted` is charged 200
    /// micros; `refused` and `discovery` are free.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn no-token-tax '<json>'`: one JSON object naming an
/// `offer` (or flat counts) for F100.
#[derive(Debug, Args)]
pub struct NoTokenTaxArgs {
    /// JSON object with integer `offered`, `served`, `blocked` and
    /// `skipped` counts, nested under `offer` or flat at the top level.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tool-negotiation '<json>'`: one JSON object for the lease core.
#[derive(Debug, Args)]
pub struct ToolNegotiationArgs {
    /// JSON object with integer `tier` and `needed` fields.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tool-repair '<json>'`: one JSON object for the repair core.
#[derive(Debug, Args)]
pub struct ToolRepairArgs {
    /// JSON object with `broken` and `candidate` definitions to draft a
    /// proposal, a bare proposal, or a `{proposal, canary, approve}` envelope.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn guest-sharing '<json>'`: one JSON object for the
/// guest-sharing core.
#[derive(Debug, Args)]
pub struct GuestSharingArgs {
    /// JSON object with a `grant` object (`scope`, `expires_at_ms`) or the
    /// same fields flat, plus `now_ms`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn incognito-report '<json>'`: one JSON object for the
/// incognito-report core.
#[derive(Debug, Args)]
pub struct IncognitoReportArgs {
    /// JSON object with a `surfaces` array of `[surface, residue]` pairs or
    /// `{surface, residue}` objects (a bare array of either is also accepted).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn review-inbox`: one inferred memory decided by action.
#[derive(Debug, Args)]
pub struct ReviewInboxArgs {
    /// Action: `approve`, `decline` or `undo`.
    #[arg(long, value_name = "ACTION")]
    pub action: String,
    /// Id of the inferred memory in the inbox.
    #[arg(long, value_name = "ID")]
    pub id: String,
    /// Inbox as a JSON array of `{id, disposition}` rows or
    /// `[id, disposition]` pairs.
    #[arg(long, value_name = "JSON")]
    pub inbox: String,
}

/// Arguments for `mn deprecation-radar '<json>'`: one JSON object for the radar core.
#[derive(Debug, Args)]
pub struct DeprecationRadarArgs {
    /// JSON object with a `tools` array of `[name, days]` pairs or
    /// `{name, days}` objects, plus optional `threshold_days`, `migrate`
    /// and `target` fields.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn incident-commander '<json>'`: one JSON object for the
/// write-approval wall.
#[derive(Debug, Args)]
pub struct IncidentCommanderArgs {
    /// JSON object with `write` and `hash` strings and a `human_approved`
    /// boolean: the exact write, the digest it is bound to, and whether a
    /// named human approved that exact packet.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn review-jury '<json>'`: one JSON object for the jury core.
#[derive(Debug, Args)]
pub struct ReviewJuryArgs {
    /// JSON object with a `jurors` array (rows or `[name, approve, rationale]`
    /// triples), plus optional integer `score` and `baseline` together.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn audit-export '<json>'`: events in, anchored envelope out.
///
/// The JSON is an array of audit events, or an object with an `events` array.
/// The answer is the export envelope itself: schema, honest event count,
/// chain hash over the events, the events, and a digest anchoring all four.
#[derive(Debug, Args)]
pub struct SignedAuditExportArgs {
    /// JSON array of audit events (or an object with an `events` array).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn ambient-consent '<json>'`: one JSON object for the
/// ambient-consent core — `action` (capture, check, revoke or list), a
/// `subject`, a `scope` for capture, `now_ms`, and any stored `consents`.
/// Every other field is ignored, so no raw material can leak into a receipt.
#[derive(Debug, Args)]
pub struct AmbientConsentArgs {
    /// JSON object describing the consent call.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn overnight-shifts '<json>'`: one JSON object for the
/// overnight-shift core. `action` is `shift` (with an optional `brief` string;
/// no brief means no action) or `merge` (with a `src` string; always refused,
/// because there are zero overnight merges).
#[derive(Debug, Args)]
pub struct OvernightShiftsArgs {
    /// JSON object with `action` (`shift` or `merge`) plus `brief` or `src`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn rehearsals '<json>'`: one JSON object for the rehearsal
/// core. Give it an `incident` bundle string (directives: `incident:`, `expect:`
/// and `signal:` lines) to predict and replay, or a whole `mn-rehearsals/1`
/// receipt to replay as-is.
#[derive(Debug, Args)]
pub struct RehearsalsArgs {
    /// JSON object with an `incident` bundle string, or a prediction receipt.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn temporal-distill '<json>'`: one JSON object holding an
/// assertion — flat (`valid_ms`, `known_ms`, `text`) or nested under `assert`,
/// with an optional `raw` answer to check for equivalence.
#[derive(Debug, Args)]
pub struct TemporalDistillArgs {
    /// JSON object with `valid_ms`, `known_ms` and `text`, plus optional `raw`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tool-chaos '<json>'`: one JSON value naming the fault
/// kinds to inject — a `kind` string, a `faults` array of strings, or a bare
/// array of kind strings.
#[derive(Debug, Args)]
pub struct ToolChaosArgs {
    /// JSON object with a `kind` string or a `faults` array of fault kinds.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn context-verify <session> [--turn N]`: the session tape
/// and the settled turn to re-derive. Converted to
/// `crate::context_verify_verb::VerifyArgs` at dispatch.
#[derive(Debug, Args)]
pub struct ContextVerifyArgs {
    /// Path to the `.jsonl` session file holding the settled turn.
    #[arg(value_name = "PATH")]
    pub session: PathBuf,
    /// Zero-based receipt index; omitted selects the most recent settled turn.
    #[arg(long, value_name = "N")]
    pub turn: Option<usize>,
}

/// Arguments for `mn market-maker '<json>'`: one JSON value for the market maker core.
#[derive(Debug, Args)]
pub struct MarketMakerArgs {
    /// JSON with a `packs` array of `[name, weight]` pairs or `{name, weight}`
    /// objects; a bare packs array is also accepted. An empty set is a kill.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn fleet-kernel '<json>'`: one JSON object for the fleet kernel core.
#[derive(Debug, Args)]
pub struct FleetKernelArgs {
    /// JSON object with a non-blank `spec` string and a boolean `verified`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn deletion-certificate '<json>'`: one JSON object for the
/// deletion-certificate core.
#[derive(Debug, Args)]
pub struct DeletionCertificateArgs {
    /// JSON object with `op` (`issue` or `verify`, default `issue`), a
    /// `subject` and `surfaces` array for issue, or `certificate` for verify,
    /// plus the shared `secret` both paths require.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn verified-expiry '<json>'`: one JSON object for the
/// verified-expiry core.
#[derive(Debug, Args)]
pub struct VerifiedExpiryArgs {
    /// JSON object with a `fact` (`id`, `evidence_hash`, `expires_at`) and the
    /// required `current_evidence_hash` string.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn calibration`: labelled observations as JSON, plus an
/// optional JSON array of verified outcomes for the no-promotion check.
#[derive(Debug, Args)]
pub struct CalibrationArgs {
    /// Labelled observations as a JSON array.
    #[arg(long, value_name = "JSON")]
    pub labels: String,
    /// Verified outcomes as a JSON array; omitted means none.
    #[arg(long, value_name = "JSON")]
    pub outcomes: Option<String>,
}

/// Arguments for `mn expert-routing`: a question and its subject, the
/// candidates who consented to disclosure, and those who declined.
#[derive(Debug, Args)]
pub struct ExpertRoutingArgs {
    /// The question being routed.
    #[arg(long, value_name = "QUESTION")]
    pub question: String,
    /// The subject the question is about; scopes every pair, never a person-wide score.
    #[arg(long, value_name = "SUBJECT")]
    pub subject: String,
    /// Consented candidate names; comma-separated or repeated.
    #[arg(long, value_name = "NAME", value_delimiter = ',')]
    pub candidates: Vec<String>,
    /// Candidate names who declined disclosure; comma-separated or repeated.
    #[arg(long, value_name = "NAME", value_delimiter = ',')]
    pub declined: Vec<String>,
}

/// Arguments for `mn registry-listings`: the listings batch as JSON.
#[derive(Debug, Args, Default)]
pub struct RegistryListingsArgs {
    /// Listings batch as JSON: an object with a `listings` array, or the
    /// array itself. Each row is `{name, version, verified}`. Omit for an
    /// empty batch.
    #[arg(long, value_name = "JSON")]
    pub listings: Option<String>,
}

/// Arguments for `mn forget-proof`: the forgotten subject, plus every
/// named surface to probe for it.
#[derive(Debug, Args)]
pub struct ForgetProofArgs {
    /// The forgotten subject to look for on every surface.
    #[arg(long, value_name = "SUBJECT")]
    pub forgotten: String,
    /// A named surface as `name:content`; repeat for each surface to probe.
    #[arg(long = "surface", value_name = "NAME:CONTENT")]
    pub surfaces: Vec<String>,
}

/// Arguments for `mn freshness '<json>'`: one freshness JSON object,
/// `{"owner": ..., "ttl_ms": ..., "observed_at": ..., "now_ms": ...}`.
/// `now_ms` is optional and defaults to the current time.
#[derive(Debug, Args)]
pub struct FreshnessArgs {
    /// Freshness JSON object with `owner`, `ttl_ms` and `observed_at`,
    /// plus an optional `now_ms` to evaluate against.
    #[arg(value_name = "JSON")]
    pub freshness: String,
}

/// Arguments for `mn onboarding-proved '<json>'`: a steps JSON array of
/// `{"name": ..., "verified": ...}` objects, or an object with a `steps` array.
#[derive(Debug, Args)]
pub struct OnboardingProvedArgs {
    /// Steps JSON array; each step names its proof and whether it was verified.
    #[arg(value_name = "JSON")]
    pub steps: String,
}

/// Arguments for `mn provenance-chain '<json>'`: a sealed receipt chain as
/// steps JSON. Each step is `{id, from, to, hash}`; `from` is the
/// predecessor's hash (empty only at genesis) and `to` is the successor's id
/// (empty only at the terminal).
#[derive(Debug, Args)]
pub struct ProvenanceChainArgs {
    /// Steps JSON: a bare array of step objects, or an object with a `steps`
    /// array plus an optional `secret` (seals steps given without a `hash`)
    /// and `verify_id` (the one step to re-verify offline).
    #[arg(value_name = "JSON")]
    pub steps: String,
}

/// Arguments for `mn self-healing-graph '<json>'`: a code-graph edge set as
/// edges JSON. Each edge is a `[source, target, tier]` row; healing removes
/// fabricated placeholder and model-suggested rows and keeps every real edge
/// exactly as given.
#[derive(Debug, Args)]
pub struct SelfHealingGraphArgs {
    /// Edges JSON: a bare array of `[source, target, tier]` rows, or an
    /// object with an `edges` array.
    #[arg(value_name = "JSON")]
    pub edges: String,
}

/// Arguments for `mn prefetch`: observed turn signals as JSON, plus the
/// outcome counters the next prompt settled against the emitted candidates.
#[derive(Debug, Args)]
pub struct PrefetchArgs {
    /// Observed turn signals as a JSON array of
    /// `{piece_ref, kind, used, at_ms}` objects; kind is one of
    /// `symbol_slice`, `blast_row`, `test_ref`, `decision`, `fact`,
    /// `doc_ref`, `rule_block`. Omitted means no history.
    #[arg(long, value_name = "JSON")]
    pub signals: Option<String>,
    /// Offered pieces the next prompt actually used.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub used: u64,
    /// Offered pieces that were given room but never used.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub wasted: u64,
    /// Needed pieces that were not predicted at all.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub missed: u64,
    /// A candidate needs a per-reference rate strictly above this.
    #[arg(long, value_name = "RATE", default_value_t = 0.5)]
    pub threshold: f64,
    /// Minimum per-reference support before a candidate is emitted.
    #[arg(long, value_name = "N", default_value_t = 1)]
    pub min_support: usize,
    /// Graph generation the candidates are compiled against.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub graph_generation: u64,
    /// Git HEAD the candidates are compiled against.
    #[arg(long, value_name = "HEAD", default_value = "")]
    pub git_head: String,
    /// Vault as-of time (Unix seconds) the candidates are compiled against.
    #[arg(long, value_name = "SECONDS", default_value_t = 0)]
    pub vault_as_of: i64,
}

/// Arguments for `mn watchdog`: identity and precision bar on the command
/// line, the signals (and any existing proposal pool) in a JSON file.
#[derive(Debug, Args)]
pub struct WatchdogArgs {
    /// Identity of the watchdog contract being evaluated.
    #[arg(long, value_name = "ID", default_value = "watchdog")]
    pub id: String,
    /// Precision bar for admitting a new proposal: low, medium or high.
    #[arg(
        long,
        value_name = "LEVEL",
        default_value = "medium",
        value_parser = ["low", "medium", "high"]
    )]
    pub precision_floor: String,
    /// JSON file to read: a signals array, or an object with `signals`,
    /// optional `existing` proposals and optional `now_ms`. Omitted means
    /// an empty sweep.
    #[arg(long, value_name = "PATH")]
    pub input: Option<PathBuf>,
}

/// Arguments for `mn import …`: an external memory export importer.
///
/// The source subcommand is the functional interoperability name of the
/// external service. The action subcommand is optional: omitting it is a
/// dry run, which writes nothing.
#[derive(Debug, Args, Default)]
pub struct ImportArgs {
    #[command(subcommand)]
    pub source: Option<ImportSourceCommand>,
    #[command(flatten)]
    pub shared: ExternalImportOptions,
}

/// External import sources. The subcommand name is the external service's
/// own name, kept only as the parsed verb argument.
#[derive(Debug, Subcommand)]
pub enum ImportSourceCommand {
    /// Import from an external memory export.
    #[command(name = "supermemory")]
    External(ExternalImportArgs),
}

/// Arguments for the external import source: shared options plus an action.
/// With no action, the verb is a dry run.
#[derive(Debug, Args, Default)]
pub struct ExternalImportArgs {
    #[command(flatten)]
    pub shared: ExternalImportOptions,
    #[command(subcommand)]
    pub action: Option<ExternalImportAction>,
}

/// Actions for the external importer.
#[derive(Debug, Subcommand)]
pub enum ExternalImportAction {
    /// Read the source and report its shape and counts; writes nothing.
    #[command(name = "probe")]
    Probe(ExternalImportOptions),
    /// Report what an apply would do; writes nothing. This is the default.
    #[command(name = "dry-run")]
    DryRun(ExternalImportOptions),
    /// Create review proposals for imported memories and profile lines.
    #[command(name = "apply")]
    Apply(ExternalImportOptions),
}

/// Options shared by every action of the external importer. They may be
/// written before or after the action word; the nearer one wins.
#[derive(Debug, Args, Default, Clone)]
pub struct ExternalImportOptions {
    /// External export JSON file to read.
    #[arg(long = "from-file", visible_alias = "from", value_name = "FILE")]
    pub from_file: Option<PathBuf>,
    /// Base URL of the external API. Probe only in this slice.
    #[arg(long = "api-base", value_name = "URL")]
    pub api_base: Option<String>,
    /// External namespace to read over the API. Named `--external-namespace`
    /// because `--namespace` already selects the vault namespace globally;
    /// the field name differs for the same reason (clap binds by field id).
    #[arg(long = "external-namespace", value_name = "NAME")]
    pub external_namespace: Option<String>,
}

/// Arguments for `mn drift`.
#[derive(Debug, Args)]
pub struct DriftArgs {
    /// Only show drift since this instant.
    #[arg(long, value_name = "SINCE")]
    pub since: Option<String>,
}

/// Arguments for `mn simulate`.
#[derive(Debug, Args)]
pub struct SimulateArgs {
    /// The change to simulate, in words.
    #[arg(value_name = "CHANGE")]
    pub change: String,
}

/// Arguments for `mn lineage`.
#[derive(Debug, Args)]
pub struct LineageArgs {
    /// The entity to trace.
    #[arg(value_name = "ENTITY")]
    pub entity: String,
    /// How far back to trace.
    #[arg(long, value_name = "N", default_value_t = 3)]
    pub depth: usize,
}

/// Arguments for `mn why`.
#[derive(Debug, Args)]
pub struct WhyArgs {
    /// The symbol to explain.
    #[arg(value_name = "SYMBOL")]
    pub symbol: String,
    /// Reconstruct the belief at this instant.
    #[arg(long, value_name = "WHEN")]
    pub at: Option<String>,
}

/// Arguments for `mn impact`.
#[derive(Debug, Args)]
pub struct ImpactArgs {
    /// The symbol whose blast radius to show.
    #[arg(value_name = "SYMBOL")]
    pub symbol: String,
    /// How far to walk the graph.
    #[arg(long, value_name = "N", default_value_t = 2)]
    pub depth: usize,
    /// Show the diff form.
    #[arg(long)]
    pub diff: bool,
}

/// Arguments for `mn evidence`.
#[derive(Debug, Args)]
pub struct EvidenceArgs {
    /// The symbol or entity whose evidence chain to compose.
    #[arg(value_name = "SUBJECT")]
    pub subject: String,
}

/// Arguments for `mn goal`.
#[derive(Debug, Args)]
pub struct GoalArgs {
    /// The completion condition to set, or omit to show it.
    #[arg(value_name = "CONDITION")]
    pub condition: Option<String>,
}

/// Arguments for `mn sandbox`.
#[derive(Debug, Args)]
pub struct SandboxArgs {
    #[command(subcommand)]
    pub command: SandboxCommand,
}

/// Sandbox subcommands.
#[derive(Debug, Subcommand)]
pub enum SandboxCommand {
    /// Run a command through the sandbox test harness.
    #[command(name = "test")]
    Test {
        /// The command to run.
        #[arg(value_name = "COMMAND")]
        command: String,
    },
    /// Set the sandbox up for this workspace.
    #[command(name = "setup")]
    Setup,
}

/// Arguments for `mn budget`.
#[derive(Debug, Args)]
pub struct BudgetArgs {}

/// Arguments for `mn trust`.
#[derive(Debug, Args)]
pub struct TrustArgs {
    #[command(subcommand)]
    pub action: TrustCommand,
}

/// Trust subcommands.
#[derive(Debug, Subcommand)]
pub enum TrustCommand {
    /// List trusted folders.
    #[command(name = "list")]
    List,
    /// Forget a trusted folder.
    #[command(name = "forget")]
    Forget(TrustForgetArgs),
}

/// Arguments for `mn trust forget`.
#[derive(Debug, Args)]
pub struct TrustForgetArgs {
    /// The folder to forget.
    #[arg(value_name = "PATH")]
    pub path: String,
}
/// Arguments for `mn checkpoint`.
#[derive(Debug, Args)]
pub struct CheckpointArgs {
    /// Name for the checkpoint.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
}

/// Arguments for `mn delegate`.
#[derive(Debug, Args)]
pub struct DelegateArgs {
    /// Who to delegate to.
    #[arg(value_name = "NAME")]
    pub name: String,
    /// The task to hand over.
    #[arg(value_name = "TASK")]
    pub task: String,
}

/// Arguments for `mn merge`.
#[derive(Debug, Args)]
pub struct MergeArgs {
    /// The branch to merge in.
    #[arg(value_name = "BRANCH")]
    pub branch: String,
}

/// Arguments for `mn compact`.
#[derive(Debug, Args)]
pub struct CompactArgs {
    /// What to focus the compaction on.
    #[arg(long, value_name = "FOCUS")]
    pub focus: Option<String>,
}

/// Arguments for `mn btw`.
#[derive(Debug, Args)]
pub struct BtwArgs {
    /// The side question.
    #[arg(value_name = "QUESTION")]
    pub question: String,
}

/// Arguments for `mn export`.
#[derive(Debug, Args)]
pub struct ExportArgs {
    /// Where to write the export.
    #[arg(long, value_name = "PATH")]
    pub path: Option<String>,
}

/// Arguments for `mn rename`.
#[derive(Debug, Args)]
pub struct RenameArgs {
    /// The new session name.
    #[arg(value_name = "NAME")]
    pub name: String,
}

/// `mn connect` — configure a model provider, or watch agent hosts.
///
/// With no subcommand this verb runs the opt-in host watcher: one detection
/// pass by default, or a foreground polling loop with `--watch`. The provider
/// subcommands below keep their original meaning.
#[derive(Debug, Args)]
pub struct ConnectArgs {
    /// Provider action. Omit it to run the host watcher.
    #[command(subcommand)]
    pub action: Option<ConnectCommand>,
    /// Run a foreground watcher instead of a single detection pass.
    /// Opt-in: without this flag nothing runs in the background.
    #[arg(long)]
    pub watch: bool,
    /// Seconds between detection passes while watching (default 300).
    #[arg(long, value_name = "SECONDS", default_value_t = 300)]
    pub interval: u64,
    /// Report what would be registered without writing any config.
    #[arg(long)]
    pub dry_run: bool,
    /// Force a single detection pass even when `--watch` is set.
    #[arg(long)]
    pub once: bool,
}

/// Connect subcommands.
#[derive(Debug, Subcommand)]
pub enum ConnectCommand {
    /// Add or update a provider configuration.
    #[command(name = "add")]
    Add(ConnectAddArgs),
    /// List configured providers.
    #[command(name = "list")]
    List(ConnectListArgs),
    /// Remove a provider configuration.
    #[command(name = "remove")]
    Remove(ConnectRemoveArgs),
    /// Test connection to a provider.
    #[command(name = "test")]
    Test(ConnectTestArgs),
}

/// Arguments for `mn connect add`.
#[derive(Debug, Args)]
pub struct ConnectAddArgs {
    /// Provider name (e.g., anthropic, openai, openrouter).
    #[arg(long, value_name = "NAME")]
    pub provider: Option<String>,
    /// API key for the provider.
    #[arg(long, value_name = "KEY")]
    pub api_key: Option<String>,
    /// Base URL for the provider (for custom endpoints/gateways).
    #[arg(long, value_name = "URL")]
    pub base_url: Option<String>,
    /// Model ID to use with this provider.
    #[arg(long, value_name = "ID")]
    pub model: Option<String>,
    /// Connect without a credential (local servers and routers that need none).
    #[arg(long)]
    pub no_key: bool,
    /// How the credential is sent: bearer, token, x-api-key, api-key, none,
    /// or header:<name>. Defaults to the preset's own style.
    #[arg(long, value_name = "STYLE")]
    pub auth_style: Option<String>,
    /// Extra request header as NAME=VALUE; repeat for more than one.
    #[arg(long, value_name = "NAME=VALUE")]
    pub header: Vec<String>,
    /// Model discovery path, relative to the base URL (default /models).
    #[arg(long, value_name = "PATH")]
    pub models_endpoint: Option<String>,
    /// Allow a private-network endpoint you control (LAN, Tailscale). Loopback
    /// needs no flag. Off by default.
    #[arg(long)]
    pub allow_local_network: bool,
    /// Run in non-interactive mode (requires --provider and --api-key).
    #[arg(long)]
    pub non_interactive: bool,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn connect list`.
#[derive(Debug, Args)]
pub struct ConnectListArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn connect remove <name>`.
#[derive(Debug, Args)]
pub struct ConnectRemoveArgs {
    /// Provider name to remove.
    #[arg(value_name = "NAME")]
    pub name: String,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn connect test`.
#[derive(Debug, Args)]
pub struct ConnectTestArgs {
    /// Provider name to test (defaults to current configured provider).
    #[arg(long, value_name = "NAME")]
    pub provider: Option<String>,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}
/// `memnoth doctor` — report what is wired.
#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// Apply fixes for detected issues (vault init, kg index, config defaults, PATH, completions, auth).
    #[arg(long)]
    pub fix: bool,

    /// Non-interactive: apply all fixes without prompting.
    #[arg(long, requires = "fix")]
    pub yes: bool,

    /// Print the fixes without applying any of them.
    #[arg(long, requires = "fix")]
    pub dry_run: bool,

    /// Write a redacted support bundle to this path.
    ///
    /// The bundle carries counts and versions, never a path, a credential, a
    /// prompt or vault content. It is safe to attach to a bug report.
    #[arg(long, value_name = "PATH")]
    pub bundle: Option<String>,
}

/// `mn audit …` — the governance trail.
#[derive(Debug, Args)]
pub struct AuditArgs {
    #[command(subcommand)]
    pub action: AuditCommand,
}

/// Audit subcommands.
#[derive(Debug, Subcommand)]
pub enum AuditCommand {
    /// List the most recent events.
    Show(AuditShowArgs),
    /// Verify the hash chain and exit non-zero on the first break.
    Verify(AuditVerifyArgs),
    /// Write the trail unchanged as JSONL.
    Export(AuditExportArgs),
}

/// Arguments for `mn audit show`.
#[derive(Debug, Args)]
pub struct AuditShowArgs {
    /// Maximum events to print; 0 prints all.
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
    /// Print the events as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn audit verify`.
#[derive(Debug, Args)]
pub struct AuditVerifyArgs {
    /// Print the verdict as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn audit export`.
#[derive(Debug, Args)]
pub struct AuditExportArgs {
    /// Destination file; without it the JSONL goes to stdout.
    #[arg(long, value_name = "PATH")]
    pub out: Option<String>,
    /// Print the export summary as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn receipt …` — the change receipt.
#[derive(Debug, Args)]
pub struct ReceiptArgs {
    #[command(subcommand)]
    pub action: ReceiptCommand,
}

/// Receipt subcommands.
#[derive(Debug, Subcommand)]
pub enum ReceiptCommand {
    /// Measure `HEAD` (or --commit) and write its receipt.
    Write(ReceiptWriteArgs),
    /// Print the receipt for a commit.
    Show(ReceiptShowArgs),
    /// Verify a receipt against the commit it describes.
    Verify(ReceiptVerifyArgs),
}

/// Arguments for `mn receipt write`.
#[derive(Debug, Args)]
pub struct ReceiptWriteArgs {
    /// Revision to measure; defaults to HEAD.
    #[arg(long, value_name = "REV")]
    pub commit: Option<String>,
    /// Print the receipt as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn receipt show`.
#[derive(Debug, Args)]
pub struct ReceiptShowArgs {
    /// Revision to show; defaults to HEAD.
    #[arg(long, value_name = "REV")]
    pub commit: Option<String>,
    /// Print the receipt as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn receipt verify`.
#[derive(Debug, Args)]
pub struct ReceiptVerifyArgs {
    /// Revision to verify; defaults to HEAD.
    #[arg(long, value_name = "REV")]
    pub commit: Option<String>,
    /// Print the verification as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}
/// `memnoth ask` — one prompt, one answer, scriptable.
#[derive(Debug, Args)]
pub struct AskArgs {
    /// Prompt words. Quote them, or leave empty and pipe the prompt on stdin.
    #[arg(value_name = "PROMPT", num_args = 0..)]
    pub words: Vec<String>,

    /// The prompt as one argument; with no positional words, stdin is read.
    #[arg(short = 'p', long = "prompt", value_name = "TEXT")]
    pub prompt: Option<String>,

    /// Output shape: text, json (one envelope), or jsonl (one event per line).
    #[arg(
        long,
        value_name = "FORMAT",
        default_value = "text",
        value_parser = ["text", "json", "jsonl"]
    )]
    pub output_format: String,
}

/// `memnoth session`.
#[derive(Debug, Args)]
pub struct SessionArgs {
    #[command(subcommand)]
    pub action: SessionCommand,
}

/// `memnoth session ...` subcommands.
#[derive(Debug, Subcommand)]
pub enum SessionCommand {
    /// Start a new session (or resume an existing one with --resume).
    Start(StartArgs),
    /// Resume an existing named session.
    Resume(ResumeArgs),
    /// List all saved sessions.
    List(ListArgs),
    /// Show status of a session (current or named).
    Status(StatusArgs),
    /// Stop (save and close) a session.
    Stop(StopArgs),
    /// Set reasoning effort budget for the session.
    Effort(EffortArgs),
    /// Deterministically replay a session from its transcript.
    Replay(ReplayArgs),
    /// Attach session for handoff to another machine.
    Attach(AttachArgs),
    /// Hand off session to another machine (pair with attach).
    Handoff(HandoffArgs),
    /// Import a Claude Code session JSONL.
    FromClaude(FromClaudeArgs),
    /// Import a Codex session JSONL.
    FromCodex(FromCodexArgs),
    /// Import an OMP session JSONL.
    FromOmp(FromOmpArgs),
    /// Run a command under the policy engine (sandbox).
    Exec(ExecArgs),
}

/// `memnoth session start` — start a new session.
#[derive(Debug, Args)]
pub struct StartArgs {
    /// Session name. Defaults to `session`; `--resume` loads it instead.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Resume an existing session instead of starting fresh.
    #[arg(long, value_name = "NAME")]
    pub resume: Option<String>,
    /// Model ID to record in the session header.
    #[arg(long, value_name = "ID")]
    pub model: Option<String>,
}

/// `memnoth session resume` — resume an existing session.
#[derive(Debug, Args)]
pub struct ResumeArgs {
    /// Session name to resume.
    #[arg(value_name = "NAME")]
    pub name: String,
}

/// `memnoth session list` — list all sessions.
#[derive(Debug, Args)]
pub struct ListArgs {
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `memnoth session status` — show session status.
#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Session name (defaults to current session).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}
/// `memnoth session stop` — stop and save a session.
#[derive(Debug, Args)]
pub struct StopArgs {
    /// Session name (defaults to current session).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Force stop without saving.
    #[arg(long)]
    pub force: bool,
}

/// `memnoth session run` — run a scripted session non-interactively.
#[derive(Debug, Args)]
pub struct RunArgs {
    /// Path to the script file (one user prompt per line, or JSON array).
    #[arg(value_name = "SCRIPT")]
    pub script: String,
    /// Session name (defaults to "session").
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Model to use.
    #[arg(long, value_name = "ID")]
    pub model: Option<String>,
    /// Output format: text, json, markdown.
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    pub format: String,
    /// Maximum turns to run.
    #[arg(long, value_name = "N")]
    pub max_turns: Option<usize>,
    /// Stop on first error.
    #[arg(long)]
    pub stop_on_error: bool,
}

/// `memnoth session fork` — fork at a turn to try a direction.
#[derive(Debug, Args)]
pub struct ForkArgs {
    /// Session name (defaults to current session).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Turn index to fork from (0 = latest turn).
    #[arg(long, value_name = "N")]
    pub turn: Option<usize>,
    /// Label for the checkpoint/fork.
    #[arg(long, value_name = "LABEL")]
    pub label: Option<String>,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `memnoth session branch` — branch from a checkpoint.
#[derive(Debug, Args)]
pub struct BranchArgs {
    /// Session name (defaults to current session).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Checkpoint label or index to branch from.
    #[arg(long, value_name = "LABEL")]
    pub checkpoint: String,
    /// Name for the new branch session.
    #[arg(long = "branch", value_name = "NAME")]
    pub branch_name: Option<String>,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `memnoth session plan` — enter plan mode (approve before edits).
#[derive(Debug, Args)]
pub struct PlanArgs {
    /// Session name (defaults to current session).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Append a step to the plan artifact.
    #[arg(long, value_name = "TEXT")]
    pub step: Option<String>,
    /// Enable/disable plan mode.
    #[arg(long, action = clap::ArgAction::SetTrue)]
    pub enable: bool,
    #[arg(long, action = clap::ArgAction::SetTrue)]
    pub disable: bool,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `memnoth session background` — manage long-running background tasks.
#[derive(Debug, Args)]
pub struct BackgroundArgs {
    /// Session name (defaults to current session).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    #[command(subcommand)]
    pub action: BackgroundAction,
}

/// Background task actions.
#[derive(Debug, Subcommand)]
pub enum BackgroundAction {
    /// Start a background task.
    Start(BackgroundStartArgs),
    /// List background tasks.
    List(BackgroundListArgs),
    /// Show status of a background task.
    Status(BackgroundStatusArgs),
    /// Cancel a background task.
    Cancel(BackgroundCancelArgs),
    /// Wait for a background task to complete.
    Wait(BackgroundWaitArgs),
}

/// `memnoth session background start` — start a background task.
#[derive(Debug, Args)]
pub struct BackgroundStartArgs {
    /// Task description/prompt.
    #[arg(value_name = "TASK")]
    pub task: String,
    /// Working directory (defaults to session's workspace).
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<String>,
    /// Model to use.
    #[arg(long, value_name = "ID")]
    pub model: Option<String>,
}

/// `memnoth session background list` — list background tasks.
#[derive(Debug, Args)]
pub struct BackgroundListArgs {
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `memnoth session background status` — show background task status.
#[derive(Debug, Args)]
pub struct BackgroundStatusArgs {
    /// Task ID.
    #[arg(value_name = "ID")]
    pub id: String,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `memnoth session background cancel` — cancel a background task.
#[derive(Debug, Args)]
pub struct BackgroundCancelArgs {
    /// Task ID.
    #[arg(value_name = "ID")]
    pub id: String,
}

/// `memnoth session background wait` — wait for background task.
#[derive(Debug, Args)]
pub struct BackgroundWaitArgs {
    /// Task ID.
    #[arg(value_name = "ID")]
    pub id: String,
    /// Timeout in seconds.
    #[arg(long, value_name = "SECONDS")]
    pub timeout: Option<u64>,
}

/// `memnoth session batch` — fan out a task across worktrees.
#[derive(Debug, Args)]
pub struct SessionBatchArgs {
    /// Task description.
    #[arg(value_name = "TASK")]
    pub task: String,
    /// Number of worktrees to fan out to.
    #[arg(long, value_name = "N", default_value = "4")]
    pub workers: usize,
    /// Model to use for each worker.
    #[arg(long, value_name = "ID")]
    pub model: Option<String>,
    /// Working directory (workspace root).
    #[arg(long, value_name = "DIR")]
    pub root: Option<String>,
    /// Output format: text, json.
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    pub format: String,
}

/// `memnoth session effort` — set reasoning effort budget.
#[derive(Debug, Args)]
pub struct EffortArgs {
    /// Session name (defaults to current session).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Effort level: low, medium, high, max.
    #[arg(value_name = "LEVEL")]
    pub level: String,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `mn replay <session>` — deterministically replay a session.
#[derive(Debug, Args)]
pub struct ReplayArgs {
    /// Session name to replay.
    #[arg(value_name = "NAME")]
    pub name: String,
    /// Turn to start replay from (0 = beginning).
    #[arg(long, value_name = "N", default_value = "0")]
    pub from_turn: usize,
    /// Maximum turns to replay.
    #[arg(long, value_name = "N")]
    pub max_turns: Option<usize>,
    /// Model to use for replay (defaults to session's model).
    #[arg(long, value_name = "ID")]
    pub model: Option<String>,
    /// Output format: text, json.
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    pub format: String,
    /// Output file (defaults to stdout).
    #[arg(long, value_name = "PATH")]
    pub output: Option<String>,
    /// Show diff between original and replayed.
    #[arg(long)]
    pub diff: bool,
}

/// `memnoth session attach` — prepare session for handoff.
#[derive(Debug, Args)]
pub struct AttachArgs {
    /// Session name to attach.
    #[arg(value_name = "NAME")]
    pub name: String,
    /// Output bundle file (defaults to <name>.memnoth-bundle).
    #[arg(long, value_name = "PATH")]
    pub output: Option<String>,
    /// Include vault snapshot.
    #[arg(long)]
    pub include_vault: bool,
    /// Include code graph snapshot.
    #[arg(long)]
    pub include_kg: bool,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `memnoth session handoff` — receive session on another machine.
#[derive(Debug, Args)]
pub struct HandoffArgs {
    /// Bundle file to receive.
    #[arg(value_name = "BUNDLE")]
    pub bundle: String,
    /// New session name (defaults to original name).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Target workspace directory.
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<String>,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `mn handoff` — bundle a session for transfer to another machine.
#[derive(Debug, Args)]
pub struct HandoffTopArgs {
    /// Where to write the bundle.
    #[arg(long, value_name = "PATH")]
    pub path: Option<String>,
}

/// `memnoth session exec` — run command under policy engine.
#[derive(Debug, Args)]
pub struct ExecArgs {
    /// Command to execute.
    #[arg(value_name = "CMD", num_args = 1..)]
    pub cmd: Vec<String>,
    /// Session name for context (defaults to current).
    #[arg(long, value_name = "NAME")]
    pub session: Option<String>,
    /// Policy profile: strict, balanced, permissive.
    #[arg(long, value_name = "PROFILE", default_value = "balanced")]
    pub policy: String,
    /// Allow network access.
    #[arg(long)]
    pub network: bool,
    /// Allow filesystem writes outside workspace.
    #[arg(long)]
    pub write_outside: bool,
    /// Timeout in seconds.
    #[arg(long, value_name = "SECONDS", default_value = "300")]
    pub timeout: u64,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `memnoth session from-claude <path>` — import Claude Code session JSONL.
#[derive(Debug, Args)]
pub struct FromClaudeArgs {
    /// Path to the Claude Code session JSONL file.
    #[arg(value_name = "PATH")]
    pub path: String,
    /// Session name to import into (defaults to source filename stem).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
}

/// `memnoth session from-codex <path>` — import Codex session JSONL.
#[derive(Debug, Args)]
pub struct FromCodexArgs {
    /// Path to the Codex session JSONL file.
    #[arg(value_name = "PATH")]
    pub path: String,
    /// Session name to import into (defaults to source filename stem).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
}

/// `memnoth session from-omp <path>` — import OMP session JSONL.
#[derive(Debug, Args)]
pub struct FromOmpArgs {
    /// Path to the OMP session JSONL file.
    #[arg(value_name = "PATH")]
    pub path: String,
    /// Session name to import into (defaults to source filename stem).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
}
/// `mn teams …` — team operations.
#[derive(Debug, Args)]
pub struct TeamsArgs {
    #[command(subcommand)]
    pub action: TeamsCommand,
}

/// Team subcommands.
#[derive(Debug, Subcommand)]
pub enum TeamsCommand {
    /// Accept an invite code and join an organization.
    Join(TeamsJoinArgs),
    /// List the org's teams.
    #[command(name = "list")]
    List(TeamsListArgs),
    /// Create a team inside the org.
    #[command(name = "create")]
    Create(TeamsCreateArgs),
    /// Show one team: its people and the projects it reaches.
    #[command(name = "members")]
    Members(TeamsMembersArgs),
    /// Rename a team you manage.
    #[command(name = "rename")]
    Rename(TeamsRenameArgs),
    /// Delete a team you manage. Its projects are untouched.
    #[command(name = "delete")]
    Delete(TeamsDeleteArgs),
    /// Add an org member to a team by email.
    #[command(name = "add-member")]
    AddMember(TeamsAddMemberArgs),
    /// Remove a member from a team, or leave it yourself.
    #[command(name = "remove-member")]
    RemoveMember(TeamsRemoveMemberArgs),
    /// Claim a task from the shared board.
    Claim(TeamClaimArgs),
    /// Release a claimed task.
    Release(TeamReleaseArgs),
    /// List tasks on the shared board.
    Tasks(TeamTasksArgs),
    /// Show messages in your inbox.
    Inbox(TeamInboxArgs),
    /// Show team presence (active sessions).
    Presence(TeamPresenceArgs),
    /// Lock a file path for exclusive editing.
    Lock(TeamLockArgs),
    /// Hand off a task to another team member.
    Handoff(TeamHandoffArgs),
    /// Request a review for a task.
    Review(TeamReviewArgs),
    /// Run an audit of team activity.
    Audit(TeamAuditArgs),
    /// Show or set the team vault namespace.
    #[command(name = "namespace")]
    Namespace(TeamsNamespaceArgs),
    /// Show where team memories came from.
    #[command(name = "provenance")]
    Provenance(TeamsProvenanceArgs),
    /// Show disputed team memories.
    #[command(name = "disputed")]
    Disputed(TeamsDisputedArgs),
    /// Enforce team quotas.
    #[command(name = "enforce")]
    Enforce(TeamsEnforceArgs),
    /// Import or export a session transcript.
    #[command(name = "import-export")]
    ImportExport(TeamsImportExportArgs),
}

/// Arguments for `mn teams namespace`.
#[derive(Debug, Args)]
pub struct TeamsNamespaceArgs {
    /// The namespace action: show, or a name to set.
    #[arg(value_name = "ACTION")]
    pub action: Option<String>,
}

/// Arguments for `mn teams provenance`.
#[derive(Debug, Args)]
pub struct TeamsProvenanceArgs {
    /// How many rows to show.
    #[arg(long, value_name = "LIMIT")]
    pub limit: Option<usize>,
}

/// Arguments for `mn teams disputed`.
#[derive(Debug, Args)]
pub struct TeamsDisputedArgs {}

/// Arguments for `mn teams enforce`.
#[derive(Debug, Args)]
pub struct TeamsEnforceArgs {}

/// Arguments for `mn teams import-export`.
#[derive(Debug, Args)]
pub struct TeamsImportExportArgs {
    /// Import a Claude session transcript from this path.
    #[arg(long, value_name = "PATH")]
    pub from_claude: Option<String>,
    /// Import a Codex session transcript from this path.
    #[arg(long, value_name = "PATH")]
    pub from_codex: Option<String>,
    /// Import an OMP session transcript from this path.
    #[arg(long, value_name = "PATH")]
    pub from_omp: Option<String>,
    /// Export the session to this path.
    #[arg(long, value_name = "PATH")]
    pub export: Option<String>,
    /// Export format.
    #[arg(long, value_name = "FORMAT", default_value = "markdown")]
    pub format: String,
}

/// `mn team …` — the local-only team surface (D28).
///
/// Every answer is about this machine: local vault namespaces, a local
/// proposal review inbox, local attribution, and an honest note that team
/// memory needs a two-machine restore and is not available. There is no
/// account, no organization claim and no remote screen here.
#[derive(Debug, Args)]
pub struct TeamArgs {
    #[command(subcommand)]
    pub action: Option<TeamLocalCommand>,
}

/// Local-only team subcommands. Each one answers about this machine.
#[derive(Debug, Subcommand)]
pub enum TeamLocalCommand {
    /// Vault namespaces that exist on this machine.
    Namespace,
    /// Proposal review inbox kept on this machine.
    Inbox,
    /// Attribution recorded on this machine.
    Attribution,
    /// Team memory availability on this machine.
    Memory,
}

/// Arguments for `mn teams join`.
#[derive(Debug, Args)]
pub struct TeamsJoinArgs {
    /// The invite code (XXXX-XXXX format, hyphen optional).
    #[arg(value_name = "CODE")]
    pub code: String,
}

/// Arguments for `mn teams list`.
#[derive(Debug, Args)]
pub struct TeamsListArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn teams create`.
#[derive(Debug, Args)]
pub struct TeamsCreateArgs {
    /// Team name.
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn teams members`.
#[derive(Debug, Args)]
pub struct TeamsMembersArgs {
    /// Team id, as `mn teams list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn teams rename`.
#[derive(Debug, Args)]
pub struct TeamsRenameArgs {
    /// Team id, as `mn teams list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// The new name.
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn teams delete`.
#[derive(Debug, Args)]
pub struct TeamsDeleteArgs {
    /// Team id, as `mn teams list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Delete without asking for confirmation.
    #[arg(long)]
    pub yes: bool,

    /// Report what would be deleted; write nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn teams add-member`.
#[derive(Debug, Args)]
pub struct TeamsAddMemberArgs {
    /// Team id, as `mn teams list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Email of an account that is already a member of the org.
    #[arg(value_name = "EMAIL")]
    pub email: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn teams remove-member`.
#[derive(Debug, Args)]
pub struct TeamsRemoveMemberArgs {
    /// Team id, as `mn teams list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// User id of the member to remove, as `mn teams members` reports it.
    #[arg(value_name = "USER_ID")]
    pub user_id: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn team claim`.
#[derive(Debug, Args)]
pub struct TeamClaimArgs {
    /// The task ID to claim.
    #[arg(value_name = "TASK_ID")]
    pub task_id: String,
}

/// Arguments for `mn team release`.
#[derive(Debug, Args)]
pub struct TeamReleaseArgs {
    /// The task ID to release.
    #[arg(value_name = "TASK_ID")]
    pub task_id: String,
}

/// Arguments for `mn team tasks`.
#[derive(Debug, Args)]
pub struct TeamTasksArgs {
    /// Show only pending tasks.
    #[arg(long)]
    pub pending: bool,
    /// Show only in-progress tasks.
    #[arg(long)]
    pub in_progress: bool,
    /// Show only done tasks.
    #[arg(long)]
    pub done: bool,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn team inbox`.
#[derive(Debug, Args)]
pub struct TeamInboxArgs {
    /// Include broadcast messages.
    #[arg(long)]
    pub broadcast: bool,
    /// Acknowledge all messages after reading.
    #[arg(long)]
    pub ack: bool,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn team presence`.
#[derive(Debug, Args)]
pub struct TeamPresenceArgs {
    /// Show stale sessions only.
    #[arg(long)]
    pub stale: bool,
    /// Check cloud identity reachability; local presence remains local.
    #[arg(long)]
    pub sync: bool,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn team lock`.
#[derive(Debug, Args)]
pub struct TeamLockArgs {
    /// The file path glob to lock.
    #[arg(value_name = "PATH")]
    pub path: String,
    /// TTL in seconds (default: 1800 = 30 min).
    #[arg(long, default_value = "1800")]
    pub ttl: u64,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn team handoff`.
#[derive(Debug, Args)]
pub struct TeamHandoffArgs {
    /// The task ID to hand off.
    #[arg(value_name = "TASK_ID")]
    pub task_id: String,
    /// The target session/user to hand off to.
    #[arg(value_name = "TARGET")]
    pub target: String,
    /// Message to include with handoff.
    #[arg(long)]
    pub message: Option<String>,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn team review`.
#[derive(Debug, Args)]
pub struct TeamReviewArgs {
    /// The task ID to request review for.
    #[arg(value_name = "TASK_ID")]
    pub task_id: String,
    /// The reviewer session/user.
    #[arg(value_name = "REVIEWER")]
    pub reviewer: String,
    /// Review message.
    #[arg(long)]
    pub message: Option<String>,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn team audit`.
#[derive(Debug, Args)]
pub struct TeamAuditArgs {
    /// Time range for audit (e.g., "24h", "7d", "30d").
    #[arg(long, default_value = "24h")]
    pub range: String,
    /// Filter by session ID.
    #[arg(long)]
    pub session: Option<String>,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn config …` — configuration commands.
#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: ConfigCommand,
}

/// `mn setup` — interactive setup wizard.
#[derive(Debug, Args)]
pub struct SetupArgs {
    /// Skip specific steps (comma-separated: vault,graph,auth,mcp,completions,provider,config,sandbox).
    #[arg(long, value_delimiter = ',', value_name = "STEPS")]
    pub skip: Vec<String>,
    /// Non-interactive mode: accept defaults, don't prompt.
    #[arg(long)]
    pub yes: bool,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
    /// Interactive host-selection wizard.
    #[arg(long)]
    pub wizard: bool,
    /// Show the plan without writing any config.
    #[arg(long)]
    pub dry_run: bool,
    /// Serve a browser setup console on 127.0.0.1 instead of using stdin.
    #[arg(long)]
    pub web: bool,
}
/// Configuration subcommands.
#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Get a configuration value.
    Get(ConfigGetArgs),
    /// Set a configuration value.
    Set(ConfigSetArgs),
    /// List all configuration values with their sources.
    List(ConfigListArgs),
    /// Open the configuration file in $EDITOR.
    Edit(ConfigEditArgs),
    /// Explain where a configuration value comes from and what would override it.
    Explain(ConfigExplainArgs),
}

/// Arguments for `mn config get`.
#[derive(Debug, Args)]
pub struct ConfigGetArgs {
    /// Configuration key to get.
    #[arg(value_name = "KEY")]
    pub key: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn config set`.
#[derive(Debug, Args)]
pub struct ConfigSetArgs {
    /// Configuration key to set.
    #[arg(value_name = "KEY")]
    pub key: String,

    /// Configuration value to set.
    #[arg(value_name = "VALUE")]
    pub value: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn config list`.
#[derive(Debug, Args)]
pub struct ConfigListArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn config edit`.
#[derive(Debug, Args)]
pub struct ConfigEditArgs {
    /// Output as JSON (prints path instead of opening editor).
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn config explain`.
#[derive(Debug, Args)]
pub struct ConfigExplainArgs {
    /// Configuration key to explain.
    #[arg(value_name = "KEY")]
    pub key: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn telemetry` — show telemetry status and toggle.
#[derive(Debug, Args)]
pub struct TelemetryArgs {
    #[command(subcommand)]
    pub action: TelemetryCommand,
}

/// Telemetry subcommands.
#[derive(Debug, Subcommand)]
pub enum TelemetryCommand {
    /// Show telemetry status (what's collected, current state).
    #[command(name = "status")]
    Status(TelemetryStatusArgs),
    /// Enable telemetry collection.
    #[command(name = "on")]
    On(TelemetryOnArgs),
    /// Disable telemetry collection.
    #[command(name = "off")]
    Off(TelemetryOffArgs),
}

/// Arguments for `mn telemetry status`.
#[derive(Debug, Args)]
pub struct TelemetryStatusArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn telemetry on`.
#[derive(Debug, Args)]
pub struct TelemetryOnArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn telemetry off`.
#[derive(Debug, Args)]
pub struct TelemetryOffArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn privacy` — show what leaves machine, toggle telemetry, set metadata-only default.
#[derive(Debug, Args)]
pub struct PrivacyArgs {
    #[command(subcommand)]
    pub action: PrivacyCommand,
}

#[derive(Debug, Subcommand)]
pub enum PrivacyCommand {
    /// Show privacy status and what data leaves the machine.
    #[command(name = "status")]
    Status(PrivacyStatusArgs),
    /// Enable telemetry collection (default: on while telemetry is in beta).
    #[command(name = "on")]
    On(PrivacyOnArgs),
    /// Disable telemetry collection (no telemetry data leaves machine).
    #[command(name = "off")]
    Off(PrivacyOffArgs),
    /// Set privacy mode: metadata-only, balanced, open.
    #[command(name = "mode")]
    Mode(PrivacyModeArgs),
    /// Show what data would be sent in a sync.
    #[command(name = "show-data")]
    ShowData(PrivacyShowDataArgs),
}

/// Arguments for `mn privacy status`.
#[derive(Debug, Args)]
pub struct PrivacyStatusArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn privacy on`.
#[derive(Debug, Args)]
pub struct PrivacyOnArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn privacy off`.
#[derive(Debug, Args)]
pub struct PrivacyOffArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn privacy mode`.
#[derive(Debug, Args)]
pub struct PrivacyModeArgs {
    /// Privacy mode: metadata-only, balanced, open.
    #[arg(value_name = "MODE")]
    pub mode: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn privacy show-data`.
#[derive(Debug, Args)]
pub struct PrivacyShowDataArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn agents`.
#[derive(Debug, Args)]
pub struct AgentsArgs {
    #[command(subcommand)]
    pub action: AgentsCommand,
}

/// `mn agents` subcommands.
#[derive(Debug, Subcommand)]
pub enum AgentsCommand {
    /// List headless agents in the coordination room.
    #[command(name = "list")]
    List(AgentListArgs),
    /// Run a headless agent task.
    #[command(name = "run")]
    Run(AgentRunArgs),
    /// Show an agent's result.
    #[command(name = "result")]
    Result(AgentResultArgs),
    /// Unpack an agent's result artifacts.
    #[command(name = "unpack")]
    Unpack(AgentUnpackArgs),
}

/// Arguments for `mn agents list`.
#[derive(Debug, Args)]
pub struct AgentListArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn agents run <task>`.
#[derive(Debug, Args)]
pub struct AgentRunArgs {
    /// Task description.
    pub task: String,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn agents result <id>`.
#[derive(Debug, Args)]
pub struct AgentResultArgs {
    /// Agent run id.
    pub id: String,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn agents unpack <id>`.
#[derive(Debug, Args)]
pub struct AgentUnpackArgs {
    /// Agent run id.
    pub id: String,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn billing` — invoices, plan, limits.
#[derive(Debug, Args)]
pub struct BillingCommands {
    #[command(subcommand)]
    pub action: BillingCommand,
}

/// Billing subcommands.
#[derive(Debug, Subcommand)]
pub enum BillingCommand {
    /// Show billing history / invoices link.
    #[command(name = "invoices")]
    Invoices(BillingInvoicesArgs),
    /// Show current plan and quotas.
    #[command(name = "plan")]
    Plan(BillingPlanArgs),
    /// Show rate limits and quotas.
    #[command(name = "limits")]
    Limits(BillingLimitsArgs),
}

/// Arguments for `mn invoices`.
#[derive(Debug, Args)]
pub struct BillingInvoicesArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn plan`.
#[derive(Debug, Args)]
pub struct BillingPlanArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn limits`.
#[derive(Debug, Args)]
pub struct BillingLimitsArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn projects` — the org's projects, as the console lists them.
#[derive(Debug, Args)]
pub struct ProjectsArgs {
    #[command(subcommand)]
    pub action: ProjectsCommand,
}

/// Project subcommands.
#[derive(Debug, Subcommand)]
pub enum ProjectsCommand {
    /// List the projects this credential can see.
    #[command(name = "list")]
    List(ProjectsListArgs),
    /// Create a project.
    #[command(name = "create")]
    Create(ProjectsCreateArgs),
    /// Rename a project.
    #[command(name = "rename")]
    Rename(ProjectsRenameArgs),
    /// Delete a project. Its sessions are kept, unassigned.
    #[command(name = "delete")]
    Delete(ProjectsDeleteArgs),
    /// File every session from this machine under a project.
    #[command(name = "use")]
    Use(ProjectsUseArgs),
    /// List the sessions no project has claimed yet.
    #[command(name = "unassigned")]
    Unassigned(ProjectsUnassignedArgs),
    /// File one already-recorded session under the current project.
    #[command(name = "file")]
    File(ProjectsFileArgs),
    /// Who can reach a project, and at what effective level.
    #[command(name = "access")]
    Access(ProjectsAccessArgs),
    /// Change who can see a project without a grant: `org` or `restricted`.
    #[command(name = "set-visibility")]
    SetVisibility(ProjectsSetVisibilityArgs),
}

/// `mn projects access …` — grants on one project.
#[derive(Debug, Args)]
pub struct ProjectsAccessArgs {
    #[command(subcommand)]
    pub action: ProjectsAccessCommand,
}

/// Project access subcommands.
#[derive(Debug, Subcommand)]
pub enum ProjectsAccessCommand {
    /// List grants and effective levels for one project.
    #[command(name = "list")]
    List(ProjectsAccessListArgs),
    /// Grant a person or a team one level on a project.
    #[command(name = "grant")]
    Grant(ProjectsAccessGrantArgs),
    /// Revoke a person's or a team's grant on a project.
    #[command(name = "revoke")]
    Revoke(ProjectsAccessRevokeArgs),
}

/// Arguments for `mn projects access list`.
#[derive(Debug, Args)]
pub struct ProjectsAccessListArgs {
    /// Project id, as `mn projects list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects access grant`.
#[derive(Debug, Args)]
pub struct ProjectsAccessGrantArgs {
    /// Project id, as `mn projects list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Grant to this user id (exactly one of `--user` / `--team`).
    #[arg(long, value_name = "USER_ID")]
    pub user: Option<String>,

    /// Grant to this team id (exactly one of `--user` / `--team`).
    #[arg(long, value_name = "TEAM_ID")]
    pub team: Option<String>,

    /// Level to grant: viewer, developer or admin.
    #[arg(long, value_name = "LEVEL")]
    pub level: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects access revoke`.
#[derive(Debug, Args)]
pub struct ProjectsAccessRevokeArgs {
    /// Project id, as `mn projects list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Revoke this user id's grant (exactly one of `--user` / `--team`).
    #[arg(long, value_name = "USER_ID")]
    pub user: Option<String>,

    /// Revoke this team id's grant (exactly one of `--user` / `--team`).
    #[arg(long, value_name = "TEAM_ID")]
    pub team: Option<String>,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects set-visibility`.
#[derive(Debug, Args)]
pub struct ProjectsSetVisibilityArgs {
    /// Project id, as `mn projects list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// New visibility: `org` or `restricted`.
    #[arg(value_name = "VISIBILITY")]
    pub visibility: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects list`.
#[derive(Debug, Args)]
pub struct ProjectsListArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects create`.
#[derive(Debug, Args)]
pub struct ProjectsCreateArgs {
    /// Project name.
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Who can see it without a grant: `org` (default) or `restricted`.
    #[arg(long, value_name = "SCOPE")]
    pub visibility: Option<String>,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects rename`.
#[derive(Debug, Args)]
pub struct ProjectsRenameArgs {
    /// Project id.
    #[arg(value_name = "ID")]
    pub id: String,

    /// The new name.
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects delete`.
#[derive(Debug, Args)]
pub struct ProjectsDeleteArgs {
    /// Project id.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Delete without asking for confirmation.
    #[arg(long)]
    pub yes: bool,

    /// Resolve the project and report what would be deleted; write nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects use`.
#[derive(Debug, Args)]
pub struct ProjectsUseArgs {
    /// Project id, as `mn projects list` prints it. Omit it to print the current
    /// choice.
    #[arg(value_name = "ID")]
    pub id: Option<String>,

    /// Stop filing sessions under a project; they report as unassigned again.
    #[arg(long)]
    pub clear: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects unassigned`.
#[derive(Debug, Args)]
pub struct ProjectsUnassignedArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn projects file`.
#[derive(Debug, Args)]
pub struct ProjectsFileArgs {
    /// Session id, as `mn projects unassigned` prints it.
    #[arg(value_name = "SESSION")]
    pub session: String,

    /// File into this project instead of the one `mn projects use` stored.
    #[arg(long, value_name = "ID")]
    pub project: Option<String>,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn keys` — the org's API keys. Never their secrets, except once on create.
#[derive(Debug, Args)]
pub struct KeysArgs {
    #[command(subcommand)]
    pub action: KeysCommand,
}

/// Key subcommands.
#[derive(Debug, Subcommand)]
pub enum KeysCommand {
    /// List keys in this org, including revoked ones.
    #[command(name = "list")]
    List(KeysListArgs),
    /// Mint a key. The secret is printed once and never stored.
    #[command(name = "create")]
    Create(KeysCreateArgs),
    /// Revoke one key by id.
    #[command(name = "revoke")]
    Revoke(KeysRevokeArgs),
    /// Revoke every live key in the org (owner or admin).
    #[command(name = "revoke-all")]
    RevokeAll(KeysRevokeAllArgs),
}

/// Arguments for `mn keys list`.
#[derive(Debug, Args)]
pub struct KeysListArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn keys create`.
#[derive(Debug, Args)]
pub struct KeysCreateArgs {
    /// A label so the key can be recognised later.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// The key's authority (`read` | `write` | `admin`); the server decides the default.
    #[arg(long, value_name = "SCOPE")]
    pub scope: Option<String>,

    /// Bind the key to one project id instead of the whole org.
    #[arg(long, value_name = "ID")]
    pub project: Option<String>,

    /// Stop working after this many days.
    #[arg(long, value_name = "DAYS")]
    pub expires_in_days: Option<i64>,

    /// Output as JSON. The secret is in the envelope, so do not pipe it to a log.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn keys revoke`.
#[derive(Debug, Args)]
pub struct KeysRevokeArgs {
    /// Key id, as `mn keys list` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Answer yes without asking.
    #[arg(long)]
    pub yes: bool,

    /// Show what would be revoked without revoking anything.
    #[arg(long)]
    pub dry_run: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn keys revoke-all`.
#[derive(Debug, Args)]
pub struct KeysRevokeAllArgs {
    /// Revoke every key without asking for confirmation.
    #[arg(long)]
    pub yes: bool,

    /// Count the live keys and report what would be revoked; revoke nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn org` — the tenant's identity, its roster and its pending invites.
#[derive(Debug, Args)]
pub struct OrgArgs {
    #[command(subcommand)]
    pub action: OrgCommand,
}

/// Org subcommands.
#[derive(Debug, Subcommand)]
pub enum OrgCommand {
    /// Show the org: name, plan, your role, and its counts.
    #[command(name = "show")]
    Show(OrgShowArgs),
    /// Rename the org (owner or admin).
    #[command(name = "rename")]
    Rename(OrgRenameArgs),
    /// List the org's members.
    #[command(name = "members")]
    Members(OrgMembersArgs),
    /// Add an existing account to the org by email.
    #[command(name = "add-member")]
    AddMember(OrgAddMemberArgs),
    /// Change a member's role: owner, admin or member.
    #[command(name = "set-role")]
    SetRole(OrgSetRoleArgs),
    /// Remove a member, their project grants and their keys.
    #[command(name = "remove-member")]
    RemoveMember(OrgRemoveMemberArgs),
    /// List pending invites.
    #[command(name = "invites")]
    Invites(OrgInvitesArgs),
    /// Invite someone by email; the link and code are shown once.
    #[command(name = "invite")]
    Invite(OrgInviteArgs),
    /// Withdraw a pending invite.
    #[command(name = "withdraw")]
    Withdraw(OrgWithdrawArgs),
    /// Show SSO configuration.
    #[command(name = "sso")]
    Sso(OrgSsoArgs),
    /// Show seat usage.
    #[command(name = "seats")]
    Seats,
    /// Show the IP clause.
    #[command(name = "ip-clause")]
    IpClause(OrgIpClauseArgs),
    /// Show the DPA clause.
    #[command(name = "dpa-clause")]
    DpaClause(OrgDpaClauseArgs),
    /// Install an org extension.
    #[command(name = "extension-install")]
    ExtensionInstall(OrgExtensionInstallArgs),
    /// Uninstall an org extension.
    #[command(name = "extension-uninstall")]
    ExtensionUninstall(OrgExtensionUninstallArgs),
    /// Show or set the vault namespace.
    #[command(name = "namespace")]
    Namespace(OrgNamespaceArgs),
    /// Read this org's audit trail (owner or admin).
    #[command(name = "audit")]
    Audit(OrgAuditArgs),
    /// List the organizations this credential belongs to.
    #[command(name = "orgs")]
    Orgs(OrgOrgsArgs),
    /// Switch a browser session to another organization.
    #[command(name = "switch-org")]
    SwitchOrg(OrgSwitchArgs),
}

/// Arguments for `mn org sso`.
#[derive(Debug, Args)]
pub struct OrgSsoArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org ip-clause`.
#[derive(Debug, Args)]
pub struct OrgIpClauseArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org dpa-clause`.
#[derive(Debug, Args)]
pub struct OrgDpaClauseArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org extension-install`.
#[derive(Debug, Args)]
pub struct OrgExtensionInstallArgs {
    /// The extension spec to install.
    #[arg(value_name = "SPEC")]
    pub spec: String,
}

/// Arguments for `mn org extension-uninstall`.
#[derive(Debug, Args)]
pub struct OrgExtensionUninstallArgs {
    /// The extension name to uninstall.
    #[arg(value_name = "NAME")]
    pub name: String,
}

/// Arguments for `mn org namespace`.
#[derive(Debug, Args)]
pub struct OrgNamespaceArgs {
    #[command(subcommand)]
    pub action: OrgNamespaceAction,
}

/// Org namespace subcommands.
#[derive(Debug, Subcommand)]
pub enum OrgNamespaceAction {
    /// Show the current namespace.
    #[command(name = "show")]
    Show,
    /// Set the namespace.
    #[command(name = "set")]
    Set {
        /// The namespace name.
        #[arg(value_name = "NAME")]
        name: String,
    },
}

/// Arguments for `mn org show`.
#[derive(Debug, Args)]
pub struct OrgShowArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org rename`.
#[derive(Debug, Args)]
pub struct OrgRenameArgs {
    /// The new display name.
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org members`.
#[derive(Debug, Args)]
pub struct OrgMembersArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org add-member`.
#[derive(Debug, Args)]
pub struct OrgAddMemberArgs {
    /// The address of an account that already exists.
    #[arg(value_name = "EMAIL")]
    pub email: String,

    /// Role to grant: owner, admin or member (default: member).
    #[arg(long, value_name = "ROLE")]
    pub role: Option<String>,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org set-role`.
#[derive(Debug, Args)]
pub struct OrgSetRoleArgs {
    /// The member's user id, as `mn org members` reports it.
    #[arg(value_name = "USER_ID")]
    pub user_id: String,

    /// The new role: owner, admin or member.
    #[arg(value_name = "ROLE")]
    pub role: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org remove-member`.
#[derive(Debug, Args)]
pub struct OrgRemoveMemberArgs {
    /// The member's user id.
    #[arg(value_name = "USER_ID")]
    pub user_id: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org invites`.
#[derive(Debug, Args)]
pub struct OrgInvitesArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org invite`.
#[derive(Debug, Args)]
pub struct OrgInviteArgs {
    /// The invitee's email address.
    #[arg(value_name = "EMAIL")]
    pub email: String,

    /// Role the invite carries: admin or member (default: member).
    #[arg(long, value_name = "ROLE")]
    pub role: Option<String>,

    /// Guest invite: the one project it reaches. Requires `--access-level`
    /// and makes the invite a guest invite regardless of `--role`.
    #[arg(long, value_name = "ID")]
    pub project: Option<String>,

    /// Guest invite: the level on that project (viewer, developer or admin).
    #[arg(long, value_name = "LEVEL")]
    pub access_level: Option<String>,

    /// Output as JSON. The link and code are in the envelope.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org withdraw`.
#[derive(Debug, Args)]
pub struct OrgWithdrawArgs {
    /// Invite id, as `mn org invites` reports it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org audit`.
#[derive(Debug, Args)]
pub struct OrgAuditArgs {
    /// Maximum entries to return (server clamps to 1–500).
    #[arg(long, value_name = "LIMIT")]
    pub limit: Option<i64>,

    /// Only entries whose action matches exactly, e.g. `project.created`.
    #[arg(long, value_name = "ACTION")]
    pub action: Option<String>,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org orgs`.
#[derive(Debug, Args)]
pub struct OrgOrgsArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn org switch-org`.
#[derive(Debug, Args)]
pub struct OrgSwitchArgs {
    /// The organization slug, as `mn org orgs` reports it.
    #[arg(value_name = "SLUG")]
    pub slug: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn completions …` — shell completion commands.
#[derive(Debug, Args)]
pub struct CompletionArgs {
    #[command(subcommand)]
    pub action: CompletionCommand,
}

/// Completion subcommands.
#[derive(Debug, Subcommand)]
pub enum CompletionCommand {
    /// Print shell completions to stdout.
    #[command(name = "show")]
    Show(CompletionShowArgs),
    /// Install shell completions to the standard location.
    #[command(name = "install")]
    Install(CompletionInstallArgs),
    /// Remove installed shell completions.
    #[command(name = "uninstall")]
    Uninstall(CompletionUninstallArgs),
}

/// Arguments for `mn completions uninstall`.
#[derive(Debug, Args)]
pub struct CompletionUninstallArgs {
    /// Shell to uninstall for (bash, zsh, fish, powershell, elvish).
    #[arg(long, short = 's', value_name = "SHELL")]
    pub shell: Option<String>,
}

/// Arguments for `mn completions show`.
#[derive(Debug, Args)]
pub struct CompletionShowArgs {
    /// Shell to generate completions for (bash, zsh, fish, powershell).
    #[arg(long, short = 's', value_name = "SHELL", default_value = "bash")]
    pub shell: String,

    /// Write the generated script to this file instead of stdout.
    #[arg(long, short, value_name = "FILE")]
    pub output: Option<PathBuf>,

    /// Compare --output against the generated script; exit non-zero when stale.
    #[arg(long, requires = "output")]
    pub check: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn completions install`.
#[derive(Debug, Args)]
pub struct CompletionInstallArgs {
    /// Shell to install completions for (bash, zsh, fish, powershell).
    /// Auto-detected from SHELL environment variable if not specified.
    #[arg(long, short = 's', value_name = "SHELL")]
    pub shell: Option<String>,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn cloud …` — cloud operations.
#[derive(Debug, Args)]
pub struct CloudArgs {
    #[command(subcommand)]
    pub action: CloudCommand,
}

/// Cloud subcommands.
#[derive(Debug, Subcommand)]
pub enum CloudCommand {
    /// Sync local sessions to the cloud (POST /api/v1/sessions).
    #[command(name = "sync")]
    Sync(SyncArgs),
    /// Manage cloud profile configuration.
    #[command(name = "profile")]
    Profile(ProfileArgs),
    /// Show billing information (credits + pricing).
    #[command(name = "billing")]
    Billing(BillingArgs),
    /// Show credits balance, grants, and expiry.
    #[command(name = "credits")]
    Credits(CreditsArgs),
}

/// Arguments for `mn cloud sync`.
#[derive(Debug, Args)]
pub struct SyncArgs {
    /// Perform a dry run without sending data.
    #[arg(long)]
    pub dry_run: bool,

    /// Continuous sync: watch for changes and sync automatically.
    #[arg(long)]
    pub watch: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn sync …` — the encrypted vault sync surface (beta).
#[derive(Debug, Args)]
pub struct SyncTopArgs {
    #[command(subcommand)]
    pub action: SyncTopCommand,
}

/// Encrypted sync subcommands.
#[derive(Debug, Subcommand)]
pub enum SyncTopCommand {
    /// Show the local cursor and whether sync is paused.
    Status(SyncStatusArgs),
    /// Pull the newest manifest, then push this vault.
    Now(SyncNowArgs),
    /// Stop automatic sync; an explicit `now` still works.
    Pause(SyncPauseArgs),
    /// Restore this vault from the newest manifest.
    Restore(SyncRestoreArgs),
}

/// Arguments for `mn sync status`.
#[derive(Debug, Args)]
pub struct SyncStatusArgs {}

/// Arguments for `mn sync now`.
#[derive(Debug, Args)]
pub struct SyncNowArgs {
    /// Recovery phrase. Falls back to MEMNOTH_SYNC_PHRASE.
    #[arg(long, value_name = "PHRASE")]
    pub phrase: Option<String>,
}

/// Arguments for `mn sync pause`.
#[derive(Debug, Args)]
pub struct SyncPauseArgs {}

/// Arguments for `mn sync restore`.
#[derive(Debug, Args)]
pub struct SyncRestoreArgs {
    /// Recovery phrase. Falls back to MEMNOTH_SYNC_PHRASE.
    #[arg(long, value_name = "PHRASE")]
    pub phrase: Option<String>,
    /// Replace a vault that exists locally.
    #[arg(long)]
    pub force: bool,
}

/// Arguments for `mn cloud profile`.
#[derive(Debug, Args)]
pub struct ProfileArgs {
    #[command(subcommand)]
    pub action: ProfileCommand,
}

/// Profile subcommands.
#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// Show current cloud profile.
    Show(ProfileShowArgs),
    /// Set cloud profile value.
    Set(ProfileSetArgs),
}

/// Arguments for `mn cloud profile show`.
#[derive(Debug, Args)]
pub struct ProfileShowArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn cloud profile set`.
#[derive(Debug, Args)]
pub struct ProfileSetArgs {
    /// Profile key to set (e.g., base_url).
    #[arg(value_name = "KEY")]
    pub key: String,

    /// Profile value to set.
    #[arg(value_name = "VALUE")]
    pub value: String,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn cloud billing`.
#[derive(Debug, Args)]
pub struct BillingArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn cloud credits`.
#[derive(Debug, Args)]
pub struct CreditsArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}
/// `mn update` — check for and apply updates.
#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// Only check for updates, don't apply.
    #[arg(long)]
    pub check: bool,

    /// Release channel to check/use.
    #[arg(long, value_name = "CHANNEL")]
    pub channel: Option<String>,

    /// Specific version to install (e.g., "0.2.0").
    #[arg(long, value_name = "VERSION")]
    pub version: Option<String>,

    /// Install without verifying the release signature (dangerous). The
    /// artifact checksum is still checked, because a corrupted download is a
    /// different failure from an unsigned one.
    #[arg(long)]
    pub no_verify: bool,

    /// Restore the binary the last update replaced, from `<exe>.old`.
    #[arg(long, conflicts_with_all = ["check", "version", "list", "history"])]
    pub rollback: bool,

    /// List the versions this release host advertises, without installing.
    #[arg(long, conflicts_with_all = ["check", "version", "rollback", "history"])]
    pub list: bool,

    /// Show the updates recorded on this machine, without installing.
    #[arg(long, conflicts_with_all = ["check", "version", "rollback", "list"])]
    pub history: bool,
}

/// `mn install` — install this build into the install directory.
#[derive(Debug, Args)]
pub struct InstallArgs {
    /// Force reinstall even if already installed.
    #[arg(long)]
    pub force: bool,
}

/// `mn uninstall` — uninstall memnoth.
#[derive(Debug, Args)]
pub struct UninstallArgs {
    /// Keep configuration and state files.
    #[arg(long)]
    pub keep_state: bool,
    /// Answer yes without asking.
    #[arg(long)]
    pub yes: bool,
    /// Show what would be removed without removing anything.
    #[arg(long)]
    pub dry_run: bool,
}

/// `mn auth …` — authentication commands.
#[derive(Debug, Args)]
pub struct AuthArgs {
    #[command(subcommand)]
    pub action: AuthCommand,
}

/// Authentication subcommands.
#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Start device authorization flow (RFC 8628).
    Login(AuthLoginArgs),
    /// Revoke current token and clear local credentials.
    Logout(AuthLogoutArgs),
    /// Show authentication status: who, org, scopes, expiry.
    Status(AuthStatusArgs),
    /// Print identity one-liner.
    Whoami(WhoamiArgs),
}

/// Arguments for `mn auth login`.
#[derive(Debug, Args)]
pub struct AuthLoginArgs {
    /// Never offer to open a browser: print the link and wait for approval.
    ///
    /// The default already opens nothing. `mn auth login` prints the link and
    /// then waits for a key — Enter opens it, `c` copies it, `q` cancels — so a
    /// browser never appears unasked. This flag is for scripts and headless
    /// machines, where there is nobody to press one.
    #[arg(long)]
    pub no_browser: bool,

    /// Use a pre-existing API token (CI/paste path), skipping device flow.
    #[arg(long, value_name = "TOKEN")]
    pub with_token: Option<String>,

    /// Client name to register (default: hostname-based).
    #[arg(long, value_name = "NAME")]
    pub client_name: Option<String>,

    /// Requested tier (optional).
    #[arg(long, value_name = "TIER")]
    pub tier: Option<String>,
}

/// Arguments for `mn auth logout`.
#[derive(Debug, Args)]
pub struct AuthLogoutArgs {}

/// Arguments for `mn auth status`.
#[derive(Debug, Args)]
pub struct AuthStatusArgs {}

/// Arguments for `mn auth whoami`.
#[derive(Debug, Args)]
pub struct WhoamiArgs {}

/// `memnoth vault …`.
#[derive(Debug, Args)]
pub struct VaultArgs {
    #[command(subcommand)]
    pub action: VaultCommand,
}

/// The temporal vault: facts that carry the date they became true.
#[derive(Debug, Subcommand)]
pub enum VaultCommand {
    /// Create the vault (idempotent; safe to run once per machine).
    Init,
    /// What the vault holds now: namespaces, counts, path, size.
    Status,
    /// Read-only proofs of the ten memory invariants (MI-1 … MI-10).
    ///
    /// A violated rule, or a proof that could not run, exits non-zero: a check
    /// that cannot execute is never a pass. Rules the current schema cannot
    /// express are reported as `not_modelled`, never counted as compliant.
    Invariants {
        /// Machine-readable output on stdout.
        #[arg(long)]
        json: bool,
    },
    /// What the vault believed at an instant.
    ///
    /// `--at` takes RFC 3339 (`2026-09-01T00:00:00Z`), a date
    /// (`2026-09-01`, midnight UTC), or epoch milliseconds. With `--name`
    /// the answer is one entity's state at that instant; without it, every
    /// entity live at that instant, which is the shape `vault asof` is for.
    ///
    /// The name is `asof`, not clap's derived `as-of`: the documented verb is
    /// one word, and a shell script that has to discover the difference is a
    /// broken promise rather than a naming preference.
    #[command(name = "asof")]
    AsOf {
        /// The instant to reconstruct. Defaults to now.
        #[arg(long, value_name = "WHEN")]
        at: Option<String>,
        /// Second clock: only facts the vault had recorded by this instant.
        ///
        /// `--at` asks what was true then; `--knew` asks what we had learned by
        /// then. Both take the same three date forms. A fact whose recording
        /// time was never captured is excluded, never guessed.
        #[arg(long, value_name = "WHEN")]
        knew: Option<String>,
        /// Restrict the answer to one entity.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Maximum entities to print when no `--name` is given.
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// The full chain of versions for one entity, with the reasons they changed.
    History {
        /// Entity name.
        name: String,
    },
    /// Beliefs that were explicitly contradicted, both sources kept.
    ///
    /// `disputed` is the same verb under the name the team docs use; both
    /// spellings are supported so a script never has to discover the alias.
    #[command(visible_alias = "disputed")]
    Contradictions {
        /// Restrict to one entity. Without it, the vault-wide audit.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
    },
    /// Record a fact, decision, lesson or correction.
    Remember {
        /// Entity the fact is about (created if absent).
        name: String,
        /// Observation kind: `fact`, `decision`, `lesson`, `gotcha`, `correction`.
        #[arg(long, default_value = "fact")]
        kind: String,
        /// Confidence, 0.0–1.0.
        #[arg(long)]
        confidence: Option<f64>,
        /// Entity kind when the entity has to be created.
        #[arg(long, default_value = "concept")]
        entity_kind: String,
        /// The fact itself.
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
        /// Who is recording this. Defaults to `MEMNOTH_USER`, then the OS user.
        ///
        /// Stored as provenance `{"user":…,"agent":"cli"}` so a shared vault
        /// can answer "who decided this" rather than only "an agent did".
        #[arg(long, value_name = "USER")]
        author: Option<String>,
    },
    /// Propose a belief without asserting it (the unattended write path).
    ///
    /// A proposal is visible in `vault proposals` and to the team, but it is
    /// **not** a belief: recall, search and asof cannot see it, and nothing
    /// accepts it on your behalf. It expires after 14 days.
    Propose {
        /// Entity the belief is about (created when the proposal is accepted).
        name: String,
        /// Observation kind: `fact`, `decision`, `lesson`, `gotcha`, `correction`.
        #[arg(long, default_value = "fact")]
        kind: String,
        /// Confidence, 0.0–1.0.
        #[arg(long)]
        confidence: Option<f64>,
        /// Entity kind used if acceptance has to create the entity.
        #[arg(long, default_value = "concept")]
        entity_kind: String,
        /// The belief itself.
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
        /// Who is proposing this. Defaults to `MEMNOTH_USER`, then the OS user.
        #[arg(long, value_name = "USER")]
        author: Option<String>,
    },
    /// Beliefs waiting for a decision; expired ones are shown, never accepted.
    Proposals {
        /// Only this status: `proposed`, `accepted`, `rejected` or `expired`.
        #[arg(long, value_name = "STATUS")]
        status: Option<String>,
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
    },
    /// Accept a proposal: it becomes a belief with its proposer's attribution.
    Approve {
        /// Proposal id from `vault proposals`.
        id: i64,
        /// Who is accepting it. Defaults to `MEMNOTH_USER`, then the OS user.
        #[arg(long, value_name = "USER")]
        by: Option<String>,
    },
    /// Reject a proposal, keeping the reason.
    Reject {
        /// Proposal id from `vault proposals`.
        id: i64,
        /// Why it is rejected; required, because "no" without a reason is
        /// exactly the context a team loses.
        #[arg(long, required = true)]
        reason: String,
        /// Who is rejecting it. Defaults to `MEMNOTH_USER`, then the OS user.
        #[arg(long, value_name = "USER")]
        by: Option<String>,
    },
    /// Search the vault (FTS + graph, temporal windows understood).
    Recall {
        /// What to look for.
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        /// How many entities to return.
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Answer as of this instant instead of now.
        #[arg(long, value_name = "DATE")]
        at: Option<String>,
    },

    /// Retract a belief (mark as forgotten with a reason).
    Forget {
        /// Entity name to forget.
        name: String,
        /// Reason for forgetting.
        #[arg(long, required = true)]
        reason: String,
        /// Apply immediately (default: dry run shows what would be forgotten).
        #[arg(long)]
        apply: bool,
    },
    /// Correct/supersede a belief with new content.
    Correct {
        /// Entity name to correct.
        name: String,
        /// New entity name (optional rename).
        #[arg(long)]
        new_name: Option<String>,
        /// New summary (optional).
        #[arg(long)]
        summary: Option<String>,
        /// New confidence 0.0–1.0 (optional).
        #[arg(long)]
        confidence: Option<f64>,
        /// Reason for the correction.
        #[arg(long, required = true)]
        reason: String,
    },
    /// Merge two entities (dedupe), keeping one as canonical.
    Merge {
        /// Source entity name to merge (will be closed).
        from: String,
        /// Target entity name to merge into (kept as canonical).
        into: String,
        /// Reason for the merge.
        #[arg(long, required = true)]
        reason: String,
    },
    /// Show near-duplicate entity candidates.
    Duplicates {
        /// Check as of this instant instead of now.
        #[arg(long, value_name = "WHEN")]
        at: Option<String>,
        /// Show JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Show most-referenced entities (top by reference count).
    Top {
        /// How many to show.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Filter by entity kind.
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// Check as of this instant instead of now.
        #[arg(long, value_name = "WHEN")]
        at: Option<String>,
    },
    /// Chronological feed of vault activity.
    Timeline {
        /// How many entries to show.
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Show from this instant backwards.
        #[arg(long, value_name = "WHEN")]
        at: Option<String>,
        /// Filter by entity kind.
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// Include observations in timeline.
        #[arg(long)]
        include_observations: bool,
    },
    /// Explain why an entity is believed (sources, observations).
    Explain {
        /// Entity name.
        name: String,
        /// Check as of this instant instead of now.
        #[arg(long, value_name = "WHEN")]
        at: Option<String>,
    },
    /// Show entity relations (graph neighborhood).
    Graph {
        /// Entity name.
        name: String,
        /// How many hops to traverse.
        #[arg(long, default_value_t = 2)]
        depth: usize,
        /// Check as of this instant instead of now.
        #[arg(long, value_name = "WHEN")]
        at: Option<String>,
        /// Show JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Create a relation between two entities.
    Link {
        /// Source entity name.
        source: String,
        /// Target entity name.
        target: String,
        /// Relation kind (e.g., depends_on, implements, uses).
        kind: String,
        /// Confidence 0.0–1.0.
        #[arg(long, default_value_t = 1.0)]
        confidence: f64,
        /// Reason for linking.
        #[arg(long, required = true)]
        reason: String,
    },
    /// Remove a relation between two entities.
    Unlink {
        /// Source entity name.
        source: String,
        /// Target entity name.
        target: String,
        /// Relation kind to remove.
        kind: String,
        /// Reason for unlinking.
        #[arg(long, required = true)]
        reason: String,
    },
    /// Search with semantic embeddings.
    Search {
        /// Query text.
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        /// How many entities to return.
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Use semantic (embedding) search.
        #[arg(long)]
        semantic: bool,
        /// Answer as of this instant instead of now.
        #[arg(long, value_name = "WHEN")]
        at: Option<String>,
    },
    /// Export vault to JSON or Markdown.
    Export {
        /// Output file (stdout if omitted).
        #[arg(short, long, value_name = "FILE")]
        output: Option<String>,
        /// Export format: json, markdown.
        #[arg(long, default_value = "json")]
        format: String,
        /// Include superseded entities.
        #[arg(long)]
        include_history: bool,
        /// Filter by entity kind.
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
    },
    /// Import vault from JSON or Markdown.
    Import {
        /// Input file (stdin if omitted).
        #[arg(short, long, value_name = "FILE")]
        input: Option<String>,
        /// Import format: json, markdown.
        #[arg(long, default_value = "json")]
        format: String,
        /// Dry run: validate without writing.
        #[arg(long)]
        dry_run: bool,
        /// Conflict strategy: skip, overwrite, merge.
        #[arg(long, default_value = "skip")]
        on_conflict: String,
    },
    /// Garbage collect: close stale observations.
    Gc {
        /// Observations to keep per entity (newest).
        #[arg(long, default_value_t = 20)]
        keep: usize,
        /// Apply changes (default: dry run).
        #[arg(long)]
        apply: bool,
    },
    /// Prune superseded entities beyond retention.
    Prune {
        /// Keep entities modified within this many days.
        #[arg(long, default_value_t = 365)]
        keep_days: u32,
        /// Apply changes (default: dry run).
        #[arg(long)]
        apply: bool,
    },
    /// Rebuild search indexes (FTS, embeddings).
    Reindex {
        /// Rebuild embeddings.
        #[arg(long)]
        embeddings: bool,
        /// Full rebuild (drop and recreate).
        #[arg(long)]
        full: bool,
    },
    /// Vault statistics (counts, growth, size).
    Stats {
        /// Output JSON.
        #[arg(long)]
        json: bool,
        /// Show growth over time (buckets).
        #[arg(long)]
        growth: bool,
    },
    /// Create a vault snapshot backup.
    Backup {
        /// Output file.
        #[arg(short, long, value_name = "FILE")]
        output: String,
        /// Include WAL/shm files for point-in-time recovery.
        #[arg(long)]
        include_wal: bool,
        /// Compress backup (gzip).
        #[arg(long)]
        compress: bool,
    },
    /// Restore vault from backup.
    Restore {
        /// Backup file.
        #[arg(short, long, value_name = "FILE")]
        input: String,
        /// Verify integrity before restore.
        #[arg(long, default_value_t = true)]
        verify: bool,
        /// Force restore even if vault exists.
        #[arg(long)]
        force: bool,
    },
    /// Audit trail: chronological feed of vault activity with author, timestamp, action.
    Audit {
        /// How many entries to show (newest first).
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Filter by entity kind.
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// Show JSON output.
        #[arg(long)]
        json: bool,
    },
}

/// `memnoth kg …`.
#[derive(Debug, Args)]
pub struct KgArgs {
    #[command(subcommand)]
    pub action: KgCommand,
}

/// The code graph.
#[derive(Debug, Subcommand)]
pub enum KgCommand {
    /// Build or update the graph from the workspace.
    Index {
        /// Discard the previous graph and rebuild from scratch.
        #[arg(long)]
        full: bool,
        /// Structure only: skip embeddings (search stays lexical until a later run).
        #[arg(long)]
        no_embed: bool,
    },
    /// What was built, when, and from where.
    Status,
    /// What depends on a symbol: definitions, references, tests, blast radius.
    Impact {
        /// Symbol name (`memnoth_engine::MemoryEngine`, `MemoryEngine`, or `open_vault`).
        symbol: String,
        /// How many hops of references to follow.
        ///
        /// 1 is "who mentions this symbol". 2 adds a hop through symbols
        /// declared in those files, which is a weak signal: on a real component
        /// it turned 2 mentions into 380 rows. Ask for it deliberately.
        #[arg(long, default_value_t = 1)]
        depth: u32,
    },
    /// Find symbols by name.
    Search {
        /// Name fragment.
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        /// Maximum symbols.
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Explore a symbol: definition, snippet, references, callers, callees.
    Explore {
        /// Symbol name to explore.
        symbol: String,
    },
    /// Show references to a symbol.
    Refs {
        /// Symbol name.
        symbol: String,
        /// Maximum references to show.
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Show callers of a symbol (functions that call it).
    Callers {
        /// Symbol name.
        symbol: String,
        /// Maximum callers to show.
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show callees of a symbol (functions it calls).
    Callees {
        /// Symbol name.
        symbol: String,
        /// Maximum callees to show.
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show definition of a symbol with snippet.
    Def {
        /// Symbol name.
        symbol: String,
    },
    /// Show impact of unstaged/staged changes.
    DiffImpact {
        /// Show impact of staged changes instead of unstaged.
        #[arg(long)]
        staged: bool,
    },
    /// Structural diff between two git revisions.
    ///
    /// Each revision is indexed fresh from a temporary worktree, then the
    /// two snapshots are compared by declaration identity: symbols added,
    /// removed or changed, with how each one's mentions moved. Uncommitted
    /// changes are in neither snapshot.
    Semdiff {
        /// Base revision: a branch, tag, or sha.
        base: String,
        /// Head revision: a branch, tag, or sha.
        head: String,
    },
    /// Shortest call path between two symbols.
    Callpath {
        /// Source symbol.
        from: String,
        /// Target symbol.
        to: String,
    },
    /// Structural outline of a file.
    Outline {
        /// File path.
        file: String,
    },
    /// Symbol tree for a directory.
    Tree {
        /// Directory path.
        dir: String,
    },
    /// Graph-aware diff review.
    Review {
        /// Review staged changes instead of unstaged.
        #[arg(long)]
        staged: bool,
        /// Review what this branch adds on top of a revision (`main`, a tag, a
        /// sha) instead of the working tree. Refused together with `--staged`:
        /// the two ask different questions.
        #[arg(long, value_name = "REV")]
        base: Option<String>,
    },
    /// Tests that cover a symbol.
    TestsFor {
        /// Symbol name.
        symbol: String,
    },
    /// CODEOWNERS + git blame for a path.
    Owners {
        /// File or directory path.
        path: String,
    },
    /// Unreferenced exports (dead code).
    DeadCode,
    /// Import cycles.
    Cycles,
    /// Churn × complexity hotspots.
    Hotspots,
    /// Unused public exports (API hygiene).
    UnusedExports,
    /// Import graph for a file.
    Deps {
        /// File path.
        file: String,
    },
    /// Watch for changes and reindex incrementally.
    Watch,
    /// Graph DSL query.
    Query {
        /// Query expression.
        expr: String,
    },
    /// Local HTTP/JSON API server.
    Serve {
        /// Port to listen on.
        #[arg(long, default_value_t = 3030)]
        port: u16,
    },
    /// Open an interactive visualization of the indexed code graph.
    Viz {
        /// Maximum symbols to draw (the highest-connection symbols are kept).
        #[arg(long, default_value_t = 1800)]
        limit: usize,
    },
}

/// `memnoth mcp …`.
#[derive(Debug, Args)]
pub struct McpArgs {
    #[command(subcommand)]
    pub action: McpCommand,
}

/// The MCP server and the clients that talk to it.
#[derive(Debug, Subcommand)]
pub enum McpCommand {
    /// Serve the graph over MCP (stdio by default, HTTP with `--http`).
    Serve {
        /// Serve over loopback HTTP instead of stdio.
        #[arg(long)]
        http: bool,
        /// Vault to serve. Defaults to this CLI's resolved vault.
        #[arg(long, value_name = "PATH")]
        db: Option<PathBuf>,
        /// Tool profile: micro, memory, coord, code, full, agent.
        #[arg(long, value_name = "PROFILE")]
        profile: Option<String>,
    },
    /// What is registered, and where — profile, tool counts, client configs.
    Doctor,
    /// Print the machine-readable host manifest (one row per supported agent).
    Manifest {
        /// Emit compact JSON (default is pretty).
        #[arg(long)]
        compact: bool,
    },
    /// Write a client's MCP config for this server.
    Add {
        /// Clients to write: claude, cursor, codex, zed, opencode, vscode. Comma-separated, or
        /// repeat the flag. Omit to detect every client on this machine.
        #[arg(long, value_delimiter = ',', value_name = "CLIENT")]
        clients: Vec<String>,
        /// Tool profile: local defaults to `memory`; remote defaults to `full`.
        #[arg(long, value_name = "PROFILE")]
        profile: Option<String>,
        /// Server endpoint. Defaults to the configured URL.
        #[arg(long, value_name = "URL")]
        url: Option<String>,
        /// Bearer token for the client's header. Defaults to `$MEMNOTH_MCP_TOKEN`.
        /// Never written to memnoth's own config.
        #[arg(long, value_name = "TOKEN")]
        token: Option<String>,
        /// Name of an env var the host should read the token from, for hosts
        /// with a documented indirection (Codex). Avoids writing the token into
        /// the client's config file.
        #[arg(long, value_name = "ENV")]
        token_env: Option<String>,
        /// Register a local stdio server against this vault instead of the
        /// cloud endpoint. No account or token is needed.
        #[arg(long)]
        local: bool,
        /// Team vault: register a shared team vault path instead of the
        /// personal vault. Requires --local.
        #[arg(long, value_name = "TEAM", requires = "local")]
        team: Option<String>,
        /// Vault path for local registration. Defaults to the configured vault.
        #[arg(long, value_name = "PATH")]
        db: Option<PathBuf>,
        /// Allow a local server to write beliefs. Without this flag the
        /// registration is read-only; `--local` is required.
        #[arg(long, requires = "local")]
        allow_writes: bool,
        /// Show what would be written without touching a file.
        #[arg(long)]
        dry_run: bool,
    },
    /// Call one MCP tool without a transport in front of it.
    Call {
        /// Tool name (`kg_status`, `vault_asof`, …).
        tool: String,
        /// Arguments as a JSON object. Defaults to `{}`.
        #[arg(long, value_name = "JSON", default_value = "{}")]
        args: String,
        /// Profile that gates the call.
        #[arg(long, value_name = "PROFILE")]
        profile: Option<String>,
        /// Allow a mutating tool against a read-only registration. Without
        /// this, a known-mutating tool is refused before it is called.
        #[arg(long)]
        allow_writes: bool,
    },
    /// Run the server's own server/discover/tools/list/resources/list probe.
    Selftest,
    /// Remove a client's MCP registration.
    Remove {
        /// Clients to remove: claude, cursor, codex, zed, opencode, vscode. Comma-separated, or
        /// repeat the flag. Omit to remove from every detected client.
        #[arg(long, value_delimiter = ',', value_name = "CLIENT")]
        clients: Vec<String>,
        /// Also remove the token from the client's config.
        #[arg(long)]
        token: bool,
        /// Show what would be removed without touching a file.
        #[arg(long)]
        dry_run: bool,
    },
    /// List all registered MCP clients.
    #[command(alias = "clients")]
    List,
    /// Show local MCP tool calls recorded by this machine's servers.
    Activity {
        /// Output as JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Run tools/list and a real call to verify the server works.
    Test {
        /// Tool to call for the real test (default: a no-argument read-only
        /// status tool the profile advertises, such as `mem_stats`).
        #[arg(long, value_name = "TOOL")]
        tool: Option<String>,
        /// Allow a mutating probe tool against a read-only registration.
        /// Without this, a mutating probe is refused without being called.
        #[arg(long)]
        allow_writes: bool,
        /// Profile to use for the test.
        #[arg(long, value_name = "PROFILE")]
        profile: Option<String>,
        /// Upload the result as a connection receipt after the local probe.
        #[arg(long)]
        upload: bool,
    },
    /// Mint an MCP bearer token from the cloud for this account.
    Token {
        /// Output as JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Show MCP server logs (agent events, lifecycle).
    Logs {
        /// Session to show logs for (default: all sessions).
        #[arg(long, value_name = "SESSION")]
        session: Option<String>,
        /// Number of events to show from the end.
        #[arg(long, value_name = "N", default_value = "50")]
        tail: usize,
        /// Output as JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Manage MCP tool profile.
    Profile {
        #[command(subcommand)]
        action: McpProfileCommand,
    },
    /// Show what tools each profile advertises.
    Exposes {
        /// Output as JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Restart the MCP server.
    Restart {
        /// Server name (for HTTP servers).
        #[arg(long, value_name = "NAME")]
        server: Option<String>,
        /// Force restart even if not running.
        #[arg(long)]
        force: bool,
    },
}

/// MCP profile subcommands.
#[derive(Debug, Subcommand)]
pub enum McpProfileCommand {
    /// Show the current active profile.
    Show {
        /// Output as JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Set the active MCP profile.
    Set {
        /// Profile name: micro, memory, coord, code, full, agent.
        profile: String,
    },
}
/// `mn automation ...` — automation and CI integration.
#[derive(Debug, Args)]
pub struct AutomationArgs {
    #[command(subcommand)]
    pub action: AutomationCommand,
}

/// Automation subcommands.
#[derive(Debug, Subcommand)]
pub enum AutomationCommand {
    /// Install git hooks (pre-commit for kg index).
    #[command(name = "hooks")]
    Hook(HookArgs),
    /// Generate GitHub Actions workflow.
    #[command(name = "action")]
    Action(ActionArgs),
    /// CI environment detection and indexing.
    #[command(name = "ci")]
    Ci(CiArgs),
}

/// `mn hooks ...` — git hooks management.
#[derive(Debug, Args)]
pub struct HookArgs {
    #[command(subcommand)]
    pub action: HookCommand,
}

/// Hook subcommands.
#[derive(Debug, Subcommand)]
pub enum HookCommand {
    /// Install pre-commit hook for kg index.
    #[command(name = "install")]
    Install(HookInstallArgs),
}

/// Arguments for `mn hooks install`.
#[derive(Debug, Args)]
pub struct HookInstallArgs {
    /// Overwrite existing hook.
    #[arg(long)]
    pub force: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn commit-msg` — clean one commit message file.
#[derive(Debug, Args)]
pub struct CommitMsgArgs {
    /// The message file Git passes to the commit-msg hook.
    #[arg(long, value_name = "PATH")]
    pub file: PathBuf,

    /// Refuse the commit instead of rewriting the file.
    #[arg(long)]
    pub strict: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn action ...` — GitHub Actions workflow generation.
#[derive(Debug, Args)]
pub struct ActionArgs {
    #[command(subcommand)]
    pub action: ActionCommand,
}

/// Action subcommands.
#[derive(Debug, Subcommand)]
pub enum ActionCommand {
    /// Generate GitHub Actions workflow for CI.
    #[command(name = "init")]
    Init(ActionInitArgs),
}

/// Arguments for `mn action init`.
#[derive(Debug, Args)]
pub struct ActionInitArgs {
    /// Project name (defaults to directory name).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Include kg index step in workflow.
    #[arg(long, default_value = "true")]
    pub kg_index: bool,

    /// Include cloud sync step in workflow.
    #[arg(long, default_value = "true")]
    pub sync: bool,

    /// Overwrite existing workflow.
    #[arg(long)]
    pub force: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn ci ...` — CI environment commands.
#[derive(Debug, Args)]
pub struct CiArgs {
    #[command(subcommand)]
    pub action: CiCommand,
}

/// CI subcommands.
#[derive(Debug, Subcommand)]
pub enum CiCommand {
    /// Detect CI environment.
    #[command(name = "detect")]
    Detect(CiDetectArgs),
    /// Index code graph in CI.
    #[command(name = "index")]
    Index(CiIndexArgs),
}

/// Arguments for `mn ci detect`.
#[derive(Debug, Args)]
pub struct CiDetectArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn ci index`.
#[derive(Debug, Args)]
pub struct CiIndexArgs {
    /// Full re-index (ignore incremental).
    #[arg(long)]
    pub full: bool,

    /// Skip embedding generation.
    #[arg(long)]
    pub no_embed: bool,

    /// Also sync to cloud after indexing.
    #[arg(long)]
    pub sync: bool,

    /// Force run even outside CI.
    #[arg(long)]
    pub force: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn watch` — watch for file changes and incrementally update the code graph and vault.
#[derive(Debug, Args)]
pub struct WatchArgs {
    /// Port to serve file watch events (optional, for editor integration).
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,

    /// Debounce interval in milliseconds.
    #[arg(long, default_value_t = 500)]
    pub debounce: u64,

    /// Also watch vault files for changes.
    ///
    /// Not plain `--vault`: that is the global vault *path*, and two `vault`
    /// arguments in one command tree made clap panic on every `memnoth watch`
    /// before it ran a line.
    #[arg(long = "vault-changes")]
    pub vault_changes: bool,

    /// Run once and exit (no continuous watch).
    #[arg(long)]
    pub once: bool,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn serve` — serve a local HTTP API for editor integration.
#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Port to listen on.
    #[arg(long, short = 'p', default_value_t = 3030)]
    pub port: u16,

    /// Host to bind to (default: 127.0.0.1).
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,

    /// Enable CORS for all origins.
    #[arg(long)]
    pub cors: bool,

    /// Bearer token every request must present (default: `MEMNOTH_SERVE_TOKEN`,
    /// then `~/.memnoth/serve.token`, created on first use).
    #[arg(long, value_name = "SECRET")]
    pub token: Option<String>,

    /// Path to serve the kg index from (default: workspace .memnoth/graph.db).
    #[arg(long, value_name = "PATH")]
    pub graph_path: Option<String>,

    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn open` — open a deep-link to the memnoth cloud console.
#[derive(Debug, Args)]
pub struct OpenArgs {
    /// Console page to open: dashboard, projects, sessions, settings, usage, org, teams, api-keys, workspaces.
    #[arg(value_name = "PAGE", default_value = "dashboard")]
    pub page: String,

    /// Project ID (for projects page).
    #[arg(long, value_name = "ID")]
    pub project_id: Option<String>,

    /// Session ID (for sessions page).
    #[arg(long, value_name = "ID")]
    pub session_id: Option<String>,

    /// Don't open the browser automatically.
    #[arg(long)]
    pub no_browser: bool,

    /// Output as JSON (prints URL instead of opening).
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn worktree ...` — Git worktree management.
#[derive(Debug, Args)]
pub struct WorktreeArgs {
    #[command(subcommand)]
    pub action: WorktreeCommand,
}

/// Worktree subcommands.
#[derive(Debug, Subcommand)]
pub enum WorktreeCommand {
    /// Create a new worktree.
    #[command(name = "create")]
    Create(WorktreeCreateArgs),
    /// List all worktrees.
    #[command(name = "list")]
    List(WorktreeListArgs),
    /// Remove a worktree.
    #[command(name = "clean")]
    Clean(WorktreeCleanArgs),
    /// Diff between worktrees.
    #[command(name = "diff")]
    Diff(WorktreeDiffArgs),
    /// Remove stale worktrees.
    #[command(name = "prune")]
    Prune(WorktreePruneArgs),
    /// Finish a run: clean its worktree on success, keep it on failure.
    #[command(name = "finish")]
    Finish(WorktreeFinishArgs),
}

/// Arguments for `mn worktree finish`.
///
/// The run outcome is the argument, not something this command infers: a
/// worktree that is kept because git could not answer is indistinguishable from
/// one kept because the run failed, and only the caller knows which happened.
#[derive(Debug, Args)]
pub struct WorktreeFinishArgs {
    /// Run id (the directory name under .memnoth/worktrees/).
    #[arg(value_name = "RUN_ID")]
    pub run_id: String,
    /// `success` removes the worktree and its branch; `failed` keeps both for
    /// inspection.
    #[arg(long, value_name = "OUTCOME", default_value = "success")]
    pub outcome: String,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn worktree prune`.
#[derive(Debug, Args)]
pub struct WorktreePruneArgs {
    /// Show what would be pruned without removing anything.
    #[arg(long)]
    pub dry_run: bool,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn worktree create`.
#[derive(Debug, Args)]
pub struct WorktreeCreateArgs {
    /// Worktree name (directory name under .memnoth/worktrees/).
    #[arg(value_name = "NAME")]
    pub name: String,
    /// Branch to create/check out in the worktree.
    #[arg(long, short = 'b', value_name = "BRANCH")]
    pub branch: Option<String>,
    /// Base branch/commit to create from (default: HEAD).
    #[arg(long, value_name = "BASE")]
    pub base: Option<String>,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn worktree list`.
#[derive(Debug, Args)]
pub struct WorktreeListArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn worktree clean`.
#[derive(Debug, Args)]
pub struct WorktreeCleanArgs {
    /// Worktree name to remove.
    #[arg(value_name = "NAME")]
    pub name: String,
    /// Force removal even with uncommitted changes.
    #[arg(long, short = 'f')]
    pub force: bool,
    /// Answer yes without asking.
    #[arg(long)]
    pub yes: bool,
    /// Show what would be removed without removing anything.
    #[arg(long)]
    pub dry_run: bool,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Arguments for `mn worktree diff`.
#[derive(Debug, Args)]
pub struct WorktreeDiffArgs {
    /// Source worktree/branch name.
    #[arg(value_name = "FROM")]
    pub from: String,
    /// Target worktree/branch name (default: main worktree).
    #[arg(value_name = "TO")]
    pub to: Option<String>,
    /// Paths to diff (default: all).
    #[arg(value_name = "PATHS")]
    pub paths: Vec<String>,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// Skill subcommands.
#[derive(Debug, Subcommand)]
pub enum SkillCommand {
    /// Add a new skill from a SKILL.md file.
    #[command(name = "add")]
    Add(SkillAddArgs),
    /// List all installed skills.
    #[command(name = "list")]
    List(SkillListArgs),
    /// Remove a skill by name.
    #[command(name = "remove")]
    Remove(SkillRemoveArgs),
    /// Run a skill with arguments.
    #[command(name = "run")]
    Run(SkillRunArgs),
    /// Edit a skill's SKILL.md file.
    #[command(name = "edit")]
    Edit(SkillEditArgs),
}

/// Arguments for `mn skill add`.
#[derive(Debug, Args)]
pub struct SkillAddArgs {
    /// Path to the SKILL.md file to add.
    #[arg(value_name = "PATH")]
    pub path: String,
    /// Override the skill name (uses frontmatter name by default).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
}

/// Arguments for `mn skill list`.
#[derive(Debug, Args)]
pub struct SkillListArgs {
    /// Show detailed information for each skill.
    #[arg(long, short)]
    pub detail: bool,
    /// Filter by tag.
    #[arg(long, value_name = "TAG")]
    pub tag: Option<String>,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `mn skill remove`.
#[derive(Debug, Args)]
pub struct SkillRemoveArgs {
    /// Name of the skill to remove.
    #[arg(value_name = "NAME")]
    pub name: String,
    /// Force removal without confirmation.
    #[arg(long, short)]
    pub force: bool,
    /// Answer yes without asking.
    #[arg(long)]
    pub yes: bool,
    /// Show what would be removed without removing anything.
    #[arg(long)]
    pub dry_run: bool,
}

/// Arguments for `mn skill run`.
#[derive(Debug, Args)]
pub struct SkillRunArgs {
    /// Name of the skill to run.
    #[arg(value_name = "NAME")]
    pub name: String,
    /// Arguments to pass to the skill (KEY=VALUE format).
    #[arg(value_name = "KEY=VALUE", trailing_var_arg = true)]
    pub args: Vec<String>,
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `mn skill edit`.
#[derive(Debug, Args)]
pub struct SkillEditArgs {
    /// Name of the skill to edit.
    #[arg(value_name = "NAME")]
    pub name: String,
    /// Editor to use (defaults to $EDITOR or vi).
    #[arg(long, short, value_name = "EDITOR")]
    pub editor: Option<String>,
}

/// `mn skill ...` — Skill management.
#[derive(Debug, Args)]
pub struct SkillArgs {
    #[command(subcommand)]
    pub action: SkillCommand,
}

/// `mn batch <task>` — fan out a task across isolated worktrees.
#[derive(Debug, Args)]
pub struct BatchCmdArgs {
    /// Task description.
    #[arg(value_name = "TASK")]
    pub task: String,
    /// Number of workers to spawn.
    #[arg(long, short = 'w', value_name = "N", default_value = "4")]
    pub workers: usize,
    /// Command to run in each worker (e.g., "cargo test").
    #[arg(long, value_name = "CMD", value_delimiter = ' ', num_args = 1..)]
    pub command: Vec<String>,
    /// Path glob for claims (e.g., "src/**/*.rs").
    #[arg(long, value_name = "GLOB")]
    pub claim_glob: Option<String>,
    /// Claim TTL in seconds.
    #[arg(long, value_name = "SECS", default_value = "1800")]
    pub claim_ttl: u64,
    /// Working directory relative to worktree root.
    #[arg(long, value_name = "DIR")]
    pub workdir: Option<String>,
    /// Output format: text, json.
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    pub format: String,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn parallel <cmd> <targets>` — run a command in parallel across worktree targets.
#[derive(Debug, Args)]
pub struct ParallelArgs {
    /// Command to execute.
    #[arg(value_name = "CMD")]
    pub command: String,
    /// Target worktree names or branches (empty = all non-main worktrees).
    #[arg(value_name = "TARGETS")]
    pub targets: Vec<String>,
    /// Arguments to pass to the command.
    #[arg(value_name = "ARGS", last = true)]
    pub args: Vec<String>,
    /// Maximum concurrent executions.
    #[arg(long, short = 'j', value_name = "N", default_value = "4")]
    pub max_concurrent: usize,
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

/// `mn docs` — generate Markdown documentation from the command registry.
#[derive(Debug, Args)]
pub struct DocsArgs {
    /// Output file path. If not provided, writes to stdout.
    #[arg(long, short, value_name = "FILE")]
    pub output: Option<PathBuf>,

    /// Render a man page instead of the Markdown reference.
    #[arg(long)]
    pub man: bool,

    /// Compare the file against the registry instead of writing it. Exits
    /// non-zero when they disagree, so a CI step can hold the generated
    /// reference still.
    #[arg(long)]
    pub check: bool,
}

/// Arguments for `mn version`.
#[derive(Debug, Args)]
pub struct VersionArgs {
    /// Output as JSON.
    #[arg(long, global = true)]
    pub json: bool,

    /// Include every installed component: cli, kg, vault and the MCP server.
    #[arg(long)]
    pub components: bool,
}

/// Arguments for `mn help`.
#[derive(Debug, Args)]
pub struct HelpArgs {
    /// Verb to describe; omit for the summary.
    #[arg(value_name = "VERB")]
    pub verb: Option<String>,

    /// Include hidden verbs: everything this build still accepts.
    #[arg(long)]
    pub all: bool,
}

/// Arguments for `mn schema`.
#[derive(Debug, Args)]
pub struct SchemaArgs {
    /// Write the registry JSON to this file instead of stdout.
    #[arg(long, short, value_name = "FILE")]
    pub output: Option<PathBuf>,

    /// Compare --output against the registry; exit non-zero when stale.
    #[arg(long)]
    pub check: bool,
}

/// `mn feedback ...` — send feedback to memnoth cloud.
#[derive(Debug, Args)]
pub struct FeedbackArgs {
    #[command(subcommand)]
    pub action: FeedbackCommand,
}

/// Feedback subcommands.
#[derive(Debug, Subcommand)]
pub enum FeedbackCommand {
    /// Send feedback to the memnoth team.
    Send(FeedbackSendArgs),
}

/// Arguments for `mn feedback send <message>`.
#[derive(Debug, Args)]
pub struct FeedbackSendArgs {
    /// Feedback message.
    #[arg(value_name = "MESSAGE")]
    pub message: String,
    /// Feedback category.
    #[arg(long, value_name = "CATEGORY", default_value = "general")]
    pub category: String,
    /// Include session/vault context with feedback.
    #[arg(long)]
    pub include_context: bool,
}
// `mn set-theme` and `mn set-screen-reader` take the TUI's own enums, so that
// the CLI and the `/theme` slash command cannot disagree about the spelling.
// clap needs a variant type to be `Args`, and these two are the only enums in
// the crate that are neither — so the argument is defined once, here, and the
// parse rules stay in `tui::app` where the rest of the product reads them.
impl clap::Args for crate::tui::app::Theme {
    fn augment_args(cmd: clap::Command) -> clap::Command {
        cmd.arg(
            clap::Arg::new("theme")
                .value_name("THEME")
                .required(true)
                .help("default, high-contrast or no-color"),
        )
    }

    fn augment_args_for_update(cmd: clap::Command) -> clap::Command {
        Self::augment_args(cmd)
    }
}

impl clap::FromArgMatches for crate::tui::app::Theme {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let value = matches.get_one::<String>("theme").ok_or_else(|| {
            clap::Error::raw(
                clap::error::ErrorKind::MissingRequiredArgument,
                "a theme name is required".to_string(),
            )
        })?;
        Self::parse(value).map_err(|message| {
            clap::Error::raw(clap::error::ErrorKind::InvalidValue, message.to_string())
        })
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        *self = <Self as clap::FromArgMatches>::from_arg_matches(matches)?;
        Ok(())
    }
}

impl clap::Args for crate::tui::app::ScreenReaderMode {
    fn augment_args(cmd: clap::Command) -> clap::Command {
        cmd.arg(
            clap::Arg::new("mode")
                .value_name("MODE")
                .required(true)
                .help("off or plain"),
        )
    }

    fn augment_args_for_update(cmd: clap::Command) -> clap::Command {
        Self::augment_args(cmd)
    }
}

impl clap::FromArgMatches for crate::tui::app::ScreenReaderMode {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let value = matches.get_one::<String>("mode").ok_or_else(|| {
            clap::Error::raw(
                clap::error::ErrorKind::MissingRequiredArgument,
                "a screen reader mode is required".to_string(),
            )
        })?;
        Self::parse(value).map_err(|message| {
            clap::Error::raw(clap::error::ErrorKind::InvalidValue, message.to_string())
        })
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        *self = <Self as clap::FromArgMatches>::from_arg_matches(matches)?;
        Ok(())
    }
}
/// `mn acp serve` — run the ACP server.
#[derive(Debug, Args)]
pub struct AcpArgs {
    /// Bind host.
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,
    /// Bind port.
    #[arg(short, long, default_value = "8765")]
    pub port: u16,
}

#[derive(Debug, Args)]
pub struct ExtensionArgs {
    #[command(subcommand)]
    pub action: ExtensionCommand,
}

/// Extension subcommands.
#[derive(Debug, Subcommand)]
pub enum ExtensionCommand {
    /// Install an extension from a directory with manifest.json.
    #[command(name = "new")]
    New(ExtensionNewArgs),
    /// List installed extensions.
    List(ExtensionListArgs),
    /// Remove an installed extension.
    #[command(name = "uninstall")]
    Uninstall(ExtensionUninstallArgs),
    /// Verify installed extensions' manifests.
    Doctor(ExtensionDoctorArgs),
    /// Print the prompt one installed command resolves to.
    #[command(name = "run")]
    Run(ExtensionRunArgs),
}

/// `mn extension new <path>` — install an extension.
#[derive(Debug, Args)]
pub struct ExtensionNewArgs {
    /// Path to the extension directory containing manifest.json.
    #[arg(value_name = "PATH")]
    pub path: String,
}

/// `mn extension list` — list installed extensions.
#[derive(Debug, Args)]
pub struct ExtensionListArgs {
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `mn extension uninstall <name>` — remove an extension.
#[derive(Debug, Args)]
pub struct ExtensionUninstallArgs {
    /// Name of the extension to remove.
    #[arg(value_name = "NAME")]
    pub name: String,
}

/// `mn extension doctor` — verify extension manifests.
#[derive(Debug, Args)]
pub struct ExtensionDoctorArgs {
    /// Output as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `mn extension run <EXT>:<COMMAND>` — print the prompt a command resolves to.
#[derive(Debug, Args)]
pub struct ExtensionRunArgs {
    /// Qualified command, as `<extension>:<command>` (an `ext:` prefix is
    /// accepted too, so the spelling from a session works here).
    #[arg(value_name = "EXT:COMMAND")]
    pub command: String,
}

/// `mn keymap` — view, rebind, or reset the agent key layer.
#[derive(Debug, Args, Default)]
pub struct KeymapArgs {
    /// Bind a key, as `KEY=ACTION` (e.g. `alt+d=surface: review`).
    #[arg(long, value_name = "KEY=ACTION")]
    pub set: Option<String>,
    /// Remove a binding.
    #[arg(long, value_name = "KEY")]
    pub unset: Option<String>,
    /// Restore the built-in table and delete the overrides file.
    #[arg(long)]
    pub reset: bool,
}

impl Cli {
    /// The session name this invocation refers to.
    pub fn session_name(&self) -> String {
        match &self.resume {
            Some(name) => name.clone(),
            None => match &self.verb {
                Some(Verb::Session(args)) => match &args.action {
                    SessionCommand::Start(start) => {
                        start.name.clone().unwrap_or_else(|| "session".into())
                    }
                    SessionCommand::Resume(resume) => resume.name.clone(),
                    SessionCommand::Status(status) => {
                        status.name.clone().unwrap_or_else(|| "session".into())
                    }
                    SessionCommand::Stop(stop) => {
                        stop.name.clone().unwrap_or_else(|| "session".into())
                    }
                    // List, Effort, Replay, Attach, Handoff and Exec all act on
                    // `--resume` or on the default session, never on a name of
                    // their own.
                    _ => "session".into(),
                },
                _ => "session".into(),
            },
        }
    }
}
