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

use clap::{Args, CommandFactory, Parser, Subcommand};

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
                  whose config it can read. `mn help --all` lists every verb this build \
                  accepts, including the ones still hidden."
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

/// `display_order` at or above which a visible verb is listed under the
/// `Features:` heading instead of `Commands:` in top-level help.
///
/// The twelve core verbs keep clap's default declaration order. Every
/// wiring-wave tranche verb (`OrgHierarchy` onward in [`Verb`]) carries this
/// order instead of `hide = true`, except five receipt kernels, which
/// stay hidden: they are evidence checkers over caller-supplied JSON,
/// not features a user browses for.
pub const FEATURES_DISPLAY_ORDER: usize = 1000;

/// The top-level command, with help rendered in two sections: the core
/// `Commands:` and, below them, every visible tranche verb under
/// `Features:`.
///
/// Clap 4.6 cannot group subcommands itself: `subcommand_help_heading` sets
/// one heading for a command's *own* subcommands (it is a property of the
/// parent), and `write_subcommands` renders every visible subcommand into a
/// single block sorted by `(display_order, name)`. There is no per-variant
/// grouping to switch on. So the heading partition is applied by generating
/// the help template from the command tree this binary parses: visible
/// subcommands below [`FEATURES_DISPLAY_ORDER`] form `Commands:`, those at
/// or above it form `Features:`, and hidden verbs appear in neither. Because
/// the template is built from the tree, a verb added to [`Verb`] reaches the
/// correct section with no second list to keep in step. Parsing is
/// unchanged; this only shapes the top-level help text. `mn <verb> --help`
/// keeps clap's own rendering for that verb.
pub fn root_command() -> clap::Command {
    let command = Cli::command();
    let mut core: Vec<(usize, String, String)> = Vec::new();
    let mut features: Vec<(usize, String, String)> = Vec::new();
    for sub in command.get_subcommands() {
        if sub.is_hide_set() {
            continue;
        }
        // About text is embedded in a help template, where `{` starts a tag;
        // flatten it to one line and neutralise any brace so a future doc
        // comment cannot break the template or inject a tag.
        let about = sub
            .get_about()
            .or_else(|| sub.get_long_about())
            .map(|text| {
                let text = text.to_string().replace('{', "(");
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            })
            .unwrap_or_default();
        let entry = (sub.get_display_order(), sub.get_name().to_owned(), about);
        if entry.0 >= FEATURES_DISPLAY_ORDER {
            features.push(entry);
        } else {
            core.push(entry);
        }
    }
    core.sort();
    features.sort();

    let width = core
        .iter()
        .chain(&features)
        .map(|(_, name, _)| name.len())
        .max()
        .unwrap_or(0);
    let section = |rows: &[(usize, String, String)]| -> String {
        let mut rendered = String::new();
        for (_, name, about) in rows {
            if about.is_empty() {
                rendered.push_str(&format!("  {name}\n"));
            } else {
                rendered.push_str(&format!("  {name:<width$}  {about}\n"));
            }
        }
        rendered.trim_end().to_owned()
    };

    let template = format!(
        "{{before-help}}{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n\
         Commands:\n{core}\n\nFeatures ({count}):\n{features}\n\nOptions:\n\
         {{options}}{{after-help}}\n",
        core = section(&core),
        features = section(&features),
        count = features.len(),
    );
    command.help_template(template)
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
    SetTheme(crate::tui::theme::Palette),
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
    /// Resolve one setting across org, team and project scopes.
    #[command(display_order = 1000)]
    OrgHierarchy(OrgHierarchyArgs),
    /// Admit or refuse one MCP server budget charge.
    #[command(display_order = 1000)]
    ServerBudget(ServerBudgetArgs),
    /// Run a named session whose passing leaves no trace.
    #[command(display_order = 1000)]
    Incognito(crate::incognito::IncognitoArgs),
    /// Show the context access audit ledger, recording the read itself.
    #[command(display_order = 1000)]
    ContextAccessAudit,
    /// Build, preview or apply a team context pack.
    #[command(display_order = 1000)]
    TeamPack(crate::team_pack_verb::TeamPackArgs),
    /// Replay a named counterfactual branch over a named trunk state.
    #[command(display_order = 1000)]
    Counterfactual(crate::counterfactual_verb::CounterfactualArgs),
    /// Search team context across supplied rows, with a receipt per row.
    #[command(display_order = 1000)]
    TeamContextSearch(TeamContextSearchArgs),
    /// Glossary: sync terms from the local vault; accept or decline a proposal.
    #[command(display_order = 1000)]
    Glossary(GlossaryArgs),
    /// Seal or verify a bi-temporal proof pack from one JSON argument.
    #[command(display_order = 1000)]
    BitemporalProof(crate::bitemporal_proof_verb::BitemporalProofArgs),
    /// Run the pack passport exit drill over one JSON argument.
    #[command(display_order = 1000)]
    PackPassport(crate::pack_passport_verb::PackPassportArgs),
    /// Human-gated dreaming over one JSON argument: propose, approve, recall.
    #[command(display_order = 1000)]
    Dreaming(DreamingArgs),
    /// Poisoned-memory antibiotics over one JSON argument: detect, quarantine, rollback.
    #[command(display_order = 1000)]
    Antibiotics(AntibioticsArgs),
    /// Breaking-change oracle over one JSON argument: before and after declarations.
    #[command(display_order = 1000)]
    BreakingOracle(BreakingOracleArgs),
    /// Capability auction over one JSON argument: bids in, winner receipt out.
    #[command(display_order = 1000)]
    CapabilityAuctions(CapabilityAuctionsArgs),
    /// Overnight agent shifts over one JSON argument: a brief gates the morning decision.
    #[command(display_order = 1000)]
    OvernightShifts(OvernightShiftsArgs),
    /// Simulated incident rehearsals over one JSON argument: predict, then replay.
    #[command(display_order = 1000)]
    Rehearsals(RehearsalsArgs),
    /// Distill one bi-temporal assertion into its canonical believed(V,K) statement.
    #[command(display_order = 1000)]
    TemporalDistill(TemporalDistillArgs),
    /// Inject named tool faults over one JSON argument and name any invariant breach.
    #[command(display_order = 1000)]
    ToolChaos(ToolChaosArgs),
    /// MCP market maker viability over one JSON argument: packs in, receipt out.
    #[command(display_order = 1000)]
    MarketMaker(MarketMakerArgs),
    /// Fleet kernel verify-before-integrate over one JSON argument: spec, verified.
    #[command(display_order = 1000)]
    FleetKernel(FleetKernelArgs),
    /// Empirical calibration bins from labelled outcomes (report only).
    #[command(display_order = 1000)]
    Calibration(CalibrationArgs),
    /// Consent-aware routing of a question to candidate experts.
    #[command(display_order = 1000)]
    ExpertRouting(ExpertRoutingArgs),
    /// Import a code-index export as a reconciled receipt (exit ramp).
    #[command(display_order = 1000)]
    ExitRamp(ExitRampArgs),
    /// Check, revoke or list consent receipts for retrieval, from one JSON argument.
    #[command(display_order = 1000)]
    ConsentReceipts(ConsentReceiptsArgs),
    /// Shadow-mode predictive prefetch receipt from observed turn signals.
    #[command(display_order = 1000)]
    Prefetch(PrefetchArgs),
    /// Propose-only watchdog evaluation of watch signals from a JSON file.
    #[command(display_order = 1000)]
    Watchdog(WatchdogArgs),
    /// Compile a task-context manifest into shown and trimmed pieces.
    #[command(display_order = 1000)]
    ContextCompile(crate::context_compile_verb::CompileArgs),
    /// Re-derive a settled turn's context receipt from its session file.
    #[command(display_order = 1000)]
    ContextVerify(ContextVerifyArgs),
    /// Rolling-origin world-model backtest over an observed history.
    #[command(display_order = 1000)]
    WorldModels(WorldModelsArgs),
    /// Rank speculative branches by quality per token.
    #[command(display_order = 1000)]
    BranchTournaments(BranchTournamentsArgs),
    /// Local-first audit export over one JSON argument: events in, anchored envelope out.
    #[command(display_order = 1000)]
    AuditExport(SignedAuditExportArgs),
    /// Ambient consent receipt over one JSON argument: capture, check, revoke or list.
    #[command(display_order = 1000)]
    AmbientConsent(AmbientConsentArgs),
    /// Community proof tours over one JSON argument: unaided reruns only count.
    #[command(display_order = 1000)]
    ProofTours(ProofToursArgs),
    /// Buyer evidence room over one claims JSON argument: stale claims demote.
    #[command(display_order = 1000)]
    EvidenceRoom(EvidenceRoomArgs),
    /// Tool genome fingerprint over one JSON argument: name plus schema.
    #[command(display_order = 1000)]
    ToolGenome(ToolGenomeArgs),
    /// Report host compatibility against the bundled protocol manifest.
    #[command(display_order = 1000)]
    HarnessCompatMatrix(crate::harness_compat_matrix_verb::CompatArgs),
    /// Merge offline and incoming sync logs into a conflict receipt.
    #[command(display_order = 1000)]
    SyncConflicts(crate::sync_conflicts_verb::SyncConflictsArgs),
    /// Agent-tool negotiation over one JSON argument: tier plus needed.
    #[command(display_order = 1000)]
    ToolNegotiation(ToolNegotiationArgs),
    /// Incident write-approval wall over one JSON argument: write, hash, approval.
    #[command(display_order = 1000)]
    IncidentCommander(IncidentCommanderArgs),
    /// Code-review jury over one JSON argument: jurors, plus optional score/baseline.
    #[command(display_order = 1000)]
    ReviewJury(ReviewJuryArgs),
    /// Count live registry listings per shelf from a listings JSON batch.
    #[command(display_order = 1000)]
    RegistryListings(RegistryListingsArgs),
    /// Forget verification: probe named surfaces for a forgotten subject.
    #[command(display_order = 1000)]
    ForgetProof(ForgetProofArgs),
    /// Context freshness verdict over one JSON argument: fresh or stale, with a reversible demote receipt.
    #[command(display_order = 1000)]
    Freshness(FreshnessArgs),
    /// Classifier auto-review verdict over a changes JSON argument.
    #[command(display_order = 1000)]
    AutoReview(AutoReviewArgs),
    /// Leaf parity between clap leaves and registry rows over one JSON argument.
    #[command(display_order = 1000)]
    LeafParity(LeafParityArgs),
    /// Completion parity between generated and expected shells over one JSON argument.
    #[command(display_order = 1000)]
    CompletionParity(CompletionParityArgs),
    /// Onboarding as proved state over one JSON steps argument: written is not verified.
    #[command(display_order = 1000)]
    OnboardingProved(OnboardingProvedArgs),
    /// Fold team rule contributions into one gate verdict from JSON.
    #[command(display_order = 1000)]
    TeamRules(TeamRulesArgs),
    /// Walk a delegation provenance chain from links JSON.
    #[command(display_order = 1000)]
    DelegationProvenance(DelegationProvenanceArgs),
    /// Autonomous tool repair over one JSON argument: broken plus candidate in, receipt out.
    #[command(display_order = 1000)]
    ToolRepair(ToolRepairArgs),
    /// Deprecation radar over one tools JSON argument: nearing sunsets named, nothing written.
    #[command(display_order = 1000)]
    DeprecationRadar(DeprecationRadarArgs),
    /// Scoped guest or contractor sharing over one JSON argument: admit or deny with real expiry.
    #[command(display_order = 1000)]
    GuestSharing(GuestSharingArgs),
    /// Incognito zero-trace report over one JSON argument: probe surfaces in, receipt out.
    #[command(display_order = 1000)]
    IncognitoReport(IncognitoReportArgs),
    /// Review inbox over action, id and inbox JSON: approve, decline or undo an inferred memory.
    #[command(display_order = 1000)]
    ReviewInbox(ReviewInboxArgs),
    /// Verifiable deletion certificates over one JSON argument: issue or verify.
    #[command(display_order = 1000)]
    DeletionCertificate(DeletionCertificateArgs),
    /// Verified-fact expiry over one JSON argument: a fact and its current evidence.
    #[command(display_order = 1000)]
    VerifiedExpiry(VerifiedExpiryArgs),
    /// Zero-charge metering over one JSON argument: admitted charges,
    /// refused and discovery are free.
    #[command(display_order = 1000)]
    ZeroCharge(ZeroChargeArgs),
    /// No-token-tax receipt over one JSON argument: the offer partitions
    /// into served, blocked and skipped, and the tax is zero.
    #[command(display_order = 1000)]
    NoTokenTax(NoTokenTaxArgs),
    /// Explain environment keys: names and provenance only, never values.
    #[command(display_order = 1000)]
    Env(EnvArgs),
    /// Replay the offline retrieval experiments and print the receipt.
    #[command(display_order = 1000)]
    RetrievalExperiments(RetrievalExperimentsArgs),
    /// Regenerate a cited team wiki from supplied vault and graph sources.
    #[command(display_order = 1000)]
    AutoWiki(AutoWikiArgs),
    /// Resolve a committed repo binding to the one namespace vault it names.
    #[command(display_order = 1000)]
    CrossHostNamespace(CrossHostNamespaceArgs),
    /// Reconcile per-host tool counts into one ledger: offered must equal served + blocked + skipped.
    #[command(display_order = 1000)]
    ToolRoaming(ToolRoamingArgs),
    /// Order consolidation proposals by policy; propose only, nothing committed.
    #[command(display_order = 1000)]
    ConsolidationScheduler(ConsolidationSchedulerArgs),
    /// Stage or owner-accept dead symbols for resurrection; staging alone never revives.
    #[command(display_order = 1000)]
    DeadResurrection(DeadResurrectionArgs),
    /// Render one embedded-host recipe from one JSON argument.
    #[command(display_order = 1000, alias = "host-recipes")]
    HostRecipe(HostRecipeArgs),
    /// Emit the canonical host-client config type matrix from one JSON argument.
    #[command(display_order = 1000)]
    HostTemplates(HostTemplatesArgs),
    /// Classify host candidates into confidence tiers from one JSON argument.
    #[command(display_order = 1000)]
    HostDiscovery(HostDiscoveryArgs),
    /// Apply idempotent headless registration intent from one JSON argument.
    #[command(display_order = 1000)]
    HeadlessRegistration(HeadlessRegistrationArgs),
    /// Quote a Windows command line and check its round trip from one JSON argument.
    #[command(display_order = 1000)]
    WindowsQuoting(WindowsQuotingArgs),
    /// Score a local MCP fleet from one JSON argument.
    #[command(display_order = 1000)]
    LocalMcpScan(LocalMcpScanArgs),
    /// Admit benchmark-arena bundle entries: hash and denominator gate only.
    #[command(display_order = 1000)]
    BenchmarkArena(BenchmarkArenaArgs),
    /// Admit or refuse one MCP server call against the team catalog.
    #[command(display_order = 1000)]
    TeamMcpRegistry(TeamMcpRegistryArgs),
    /// Rank context sources from one offer JSON argument.
    #[command(display_order = 1000)]
    UsageAnalytics(UsageAnalyticsArgs),
    /// Architecture drift alarms over one JSON argument: raise, ack, suppress.
    #[command(display_order = 1000)]
    DriftAlarms(DriftAlarmsArgs),
    /// Host env contract over one JSON argument: merge updates, refuse literal secrets.
    #[command(display_order = 1000)]
    EnvContract(EnvContractArgs),
    /// Host workspace root resolution over one JSON argument.
    #[command(display_order = 1000)]
    WorkspaceResolver(WorkspaceResolverArgs),
    /// Host tool filtering by intersection only over one JSON argument.
    #[command(display_order = 1000)]
    ToolFiltering(ToolFilteringArgs),
    /// Version-skew re-verification over one JSON argument.
    #[command(display_order = 1000)]
    VersionSkew(VersionSkewArgs),
    /// MCP firewall admission over one JSON argument: tool, class and policy.
    #[command(display_order = 1000)]
    McpFirewall(McpFirewallArgs),
    /// Learn lessons from repeated corrections over one JSON argument.
    #[command(display_order = 1000)]
    Apprenticeship(ApprenticeshipArgs),
    /// Simulate a change over before/after declaration snapshots.
    #[command(display_order = 1000)]
    ChangeSimulation(ChangeSimulationArgs),
    /// Ownership inference from explicit attestations only.
    #[command(display_order = 1000)]
    OwnershipInference(OwnershipInferenceArgs),
    /// Parcel shipping: build or verify one content-hashed shard manifest.
    #[command(display_order = 1000)]
    ParcelShipping(ParcelShippingArgs),
    /// Walk a sealed provenance receipt chain from steps JSON: genesis to terminal.
    #[command(display_order = 1000)]
    ProvenanceChain(ProvenanceChainArgs),
    /// Heal a code-graph edge set from edges JSON: placeholders removed, nothing invented.
    #[command(display_order = 1000)]
    SelfHealingGraph(SelfHealingGraphArgs),
    /// Policy allowlist export over one tools JSON argument: only
    /// non-destructive tools are exported as safe, destructive ones named excluded.
    #[command(display_order = 1000)]
    AllowlistExport(AllowlistExportArgs),
    /// Custody badges over one entries JSON argument: names only, never values.
    #[command(display_order = 1000)]
    CustodyBadges(CustodyBadgesArgs),
    /// Hosted capability receipt over one scopes/meter/charged JSON argument:
    /// any token-secret field is ignored and never echoed.
    #[command(display_order = 1000)]
    CapabilityReceipt(CapabilityReceiptArgs),
    /// Sampling, roots and elicitation gate over one JSON argument: admit only when granted and eliciting.
    #[command(display_order = 1000)]
    SamplingGate(SamplingGateArgs),
    /// Routing-header decode over one JSON argument: headers plus expected method, missing or mismatched refused by name.
    #[command(display_order = 1000)]
    RoutingHeaders(RoutingHeadersArgs),
    /// Origin validation over one JSON argument: origin plus allowed list, exact match only.
    #[command(display_order = 1000)]
    OriginValidation(OriginValidationArgs),
    /// Signed catalogue feed probe over one feed JSON argument: signed, reachable and entries decide live or refused.
    #[command(display_order = 1000)]
    CatalogueProbe(CatalogueProbeArgs),
    /// Catalogue entry translation over one JSON argument: npm needs an exact pin, http passes through, other transports refused by name.
    #[command(display_order = 1000)]
    CatalogueEntry(CatalogueEntryArgs),
    /// Cliff identity probe over one probes/deadline JSON argument: identity holds only on a re-resolution before the cliff deadline.
    #[command(display_order = 1000)]
    CliffIdentityProbe(CliffIdentityProbeArgs),
    /// Audience and `kid` admission over one token JSON argument: exact audience, known key, unrevoked sequence.
    #[command(display_order = 1000)]
    AudienceKid(AudienceKidArgs),
    /// Sync-schema pin hash over one JSON argument: name, schema, annotations and an optional pinned hash.
    #[command(display_order = 1000)]
    PinHash(PinHashArgs),
    /// Host schema tax over one tools JSON argument: loaded bytes are the tax, deferred bytes cost 0.
    #[command(display_order = 1000)]
    SchemaTax(SchemaTaxArgs),
    /// MCP picker first frame over one JSON argument: checkbox state is shown before any probe and only checked hosts are written.
    #[command(display_order = 1000)]
    McpsFrame(McpsFrameArgs),
    /// Protocol version negotiation over one JSON argument: a mutual version is picked newest-first, fail-closed when none matches.
    #[command(display_order = 1000)]
    ProtocolNegotiation(ProtocolNegotiationArgs),
    /// Prompts/resources profile gating over one JSON argument: instruction-bearing surfaces are exposed only on an exact profile match.
    #[command(display_order = 1000)]
    PromptGating(PromptGatingArgs),
    /// Tools-schema lint over one JSON argument: named failures across profiles, never a green claim behind an empty input.
    #[command(display_order = 1000)]
    SchemaLint(SchemaLintArgs),
    /// Per-surface trim receipts and preserved conflicts over one JSON argument.
    #[command(display_order = 1000)]
    TeamCompleteness(TeamCompletenessArgs),
    /// Pilot-task cost savings receipt over one tasks JSON argument.
    #[command(display_order = 1000)]
    CostAutopilot(CostAutopilotArgs),
    /// Out-of-band approval bound to one packet hash and expiry, over one JSON argument.
    #[command(display_order = 1000)]
    PushApprovals(PushApprovalsArgs),
    /// Dual-harness receipt over harnesses JSON: both listed, secrets as env refs only.
    #[command(display_order = 1000)]
    DualHarness(DualHarnessArgs),
    /// Enabled/timeout emission over one JSON object: kind, enabled, timeout and direct honoured as given.
    #[command(display_order = 1000)]
    EnabledEmission(EnabledEmissionArgs),
    /// Post-write V2 fields over one fields JSON object: timeout, protocol, cwd, disabled, env refs.
    #[command(display_order = 1000)]
    V2Fields(V2FieldsArgs),
    /// Timeout policy over one JSON object: startup and call timeouts, read-only disables mutating tools.
    #[command(display_order = 1000)]
    TimeoutPolicy(TimeoutPolicyArgs),
    /// Governed-defaults equality over one JSON argument: advertised set must equal callable set.
    #[command(display_order = 1000)]
    GovernedDefaults(GovernedDefaultsArgs),
    /// MCP server health tier over one probe JSON argument plus `now_ms`.
    #[command(display_order = 1000)]
    HealthTiers(HealthTiersArgs),
    /// Tool-browser completeness over one tools JSON argument: only advertised, complete tools are callable.
    #[command(display_order = 1000)]
    ToolBrowser(ToolBrowserArgs),
    /// Mission board over items JSON: running, queued and needs-you lanes.
    #[command(display_order = 1000)]
    MissionBoard(MissionBoardArgs),
    /// Pinned context packs over pin, items and trimmed JSON.
    #[command(display_order = 1000)]
    PinnedPacks(PinnedPacksArgs),
    /// Agent performance-league admission over entrants JSON.
    #[command(display_order = 1000)]
    PerformanceLeagues(PerformanceLeaguesArgs),
    /// GTM programmes readiness over programmes plus `now_ms` JSON.
    #[command(display_order = 1000)]
    GtmProgrammes(GtmProgrammesArgs),
    /// Open-core boundary scan over lines plus forbidden JSON.
    #[command(display_order = 1000)]
    OssBoundary(OssBoundaryArgs),
    /// Procurement-kit readiness over one answers JSON argument.
    #[command(display_order = 1000)]
    ProcurementKit(ProcurementKitArgs),
    /// Shared dreaming fleet proposals over one JSON argument: identical content folds, nothing auto-approved.
    #[command(display_order = 1000)]
    SharedDreaming(SharedDreamingArgs),
    /// Vault inheritance over one JSON argument: a transfer takes effect only after its grace period, never when vetoed.
    #[command(display_order = 1000)]
    VaultInheritance(VaultInheritanceArgs),
    /// Graph time machine over one JSON argument: the as-of snapshot at or before `at_ms`.
    #[command(display_order = 1000)]
    GraphTimeMachine(GraphTimeMachineArgs),
    /// HTTP fallback typing over one JSON argument: kind, transport and scope.
    #[command(display_order = 1000)]
    HttpFallback(HttpFallbackArgs),
    /// Stdio-only refusal over one JSON argument: transport and trust flag.
    #[command(display_order = 1000)]
    StdioOnly(StdioOnlyArgs),
    /// Project-scope template over one JSON argument: scope, server and argv.
    #[command(display_order = 1000)]
    ProjectTemplate(ProjectTemplateArgs),
    /// Comparison pages over rows JSON: dated rows render as fact, undated rows are named gaps.
    #[command(display_order = 1000)]
    ComparisonPages(ComparisonPagesArgs),
    /// Bi-temporal rectangle over op/rect JSON: contains a point, or intersect two rectangles.
    #[command(display_order = 1000)]
    TemporalRectangle(TemporalRectangleArgs),
    /// Shadow checkpoint over op/files JSON: snapshot files, or restore a checkpoint byte for byte.
    #[command(display_order = 1000)]
    ShadowGit(ShadowGitArgs),
    /// Metrics programme payback over one cohort JSON argument: own data only.
    #[command(display_order = 1000)]
    MetricsProgramme(MetricsProgrammeArgs),
    /// Pilot programme receipt over one pilots JSON argument: qualified denominator only.
    #[command(display_order = 1000)]
    PilotProgramme(PilotProgrammeArgs),
    /// Services delivery report over one engagements JSON argument: hours and conversion.
    #[command(display_order = 1000)]
    ServicesDelivery(ServicesDeliveryArgs),
    /// Permission-aware retrieval over one JSON argument: docs and allowed owners.
    #[command(display_order = 1000)]
    PermissionRetrieval(PermissionRetrievalArgs),
    /// Zero-knowledge lane claim matrix over one lanes JSON argument: plaintext and claimed-private flags.
    #[command(display_order = 1000)]
    ZkLaneMatrix(ZkLaneMatrixArgs),
    /// Emit direct-JSON config for one stdio server from server, argv and env refs JSON.
    #[command(display_order = 1000)]
    OmpConfig(OmpConfigArgs),
    /// Merge one server into existing settings JSON text: server and argv, other entries preserved.
    #[command(display_order = 1000)]
    ClineWriter(ClineWriterArgs),
    /// Render and merge one YAML extensions entry from entry and existing JSON.
    #[command(display_order = 1000)]
    GooseWriter(GooseWriterArgs),
    /// Render one standalone YAML server block from server JSON, with its own working directory.
    #[command(display_order = 1000)]
    ContinueBlock(ContinueBlockArgs),
    /// External-agent handshake over agent, protocol and policy_ok JSON.
    #[command(display_order = 1000)]
    AcpHandshake(AcpHandshakeArgs),
    /// LSP tools over method, term and rows JSON.
    #[command(display_order = 1000)]
    LspTools(LspToolsArgs),
    /// Parse-error envelope over text or error JSON.
    #[command(display_order = 1000)]
    ErrorEnvelope(ErrorEnvelopeArgs),
    /// Token-budget receipt over estimator, text and ceiling JSON.
    #[command(display_order = 1000)]
    TokenBudget(TokenBudgetArgs),
    /// Calls-left receipt over balance, per-call and displayed JSON.
    #[command(display_order = 1000)]
    CallsLeft(CallsLeftArgs),
    /// Egress redaction over text JSON: shaped secrets replaced, never echoed.
    #[command(display_order = 1000)]
    EgressRedactor(EgressRedactorArgs),
    /// Decide telemetry collection over one JSON argument: consent, kill-switch, redacted paths.
    #[command(display_order = 1000)]
    TelemetryPrivacy(TelemetryPrivacyArgs),
    /// Measure text display width over one JSON argument: text and max_width.
    #[command(display_order = 1000)]
    TextGeometry(TextGeometryArgs),
    /// Resolve the effective theme over one JSON argument: env, config and no_color.
    #[command(display_order = 1000)]
    ThemeResolver(ThemeResolverArgs),
    /// Serialise one embed config from transport, version and pinned JSON.
    #[command(display_order = 1000)]
    EmbedGenerator(EmbedGeneratorArgs),
    /// Measure the governance add-on attach rate over pilot teams JSON.
    #[command(display_order = 1000)]
    GovernanceAddon(GovernanceAddonArgs),
    /// Sponsored verified packs gate over cohorts JSON.
    #[command(display_order = 1000)]
    SponsoredPacks(SponsoredPacksArgs),
    /// SLO error budget and rate-limit receipt from counts JSON.
    #[command(display_order = 1000)]
    Observability(ObservabilityArgs),
    /// Surface contradictory claims by negation, never merged.
    #[command(display_order = 1000)]
    Contradictions(ContradictionsArgs),
    /// Connector importer dry run from connector and items JSON.
    #[command(display_order = 1000)]
    Integrations(IntegrationsArgs),
    /// Nested instruction chain over one docs JSON argument: root first, nearer keys win.
    #[command(display_order = 1000)]
    NestedInstructions(NestedInstructionsArgs),
    /// Trust operations readiness over one controls JSON argument: missing evidence is a gap.
    #[command(display_order = 1000)]
    TrustOps(TrustOpsArgs),
    /// Pre-merge review-bot suggestions over one findings JSON argument: no receipt, no suggestion.
    #[command(display_order = 1000)]
    ReviewBots(ReviewBotsArgs),
    /// Repomap packing over one syms/budget/map_enabled JSON argument.
    #[command(display_order = 1000)]
    RepomapPacking(RepomapPackingArgs),
    /// Session lifecycle over one op/id/lines JSON argument.
    #[command(display_order = 1000)]
    SessionLifecycle(SessionLifecycleArgs),
    /// Steering interrupts over one ops JSON argument: enqueue/stage/boundary.
    #[command(display_order = 1000)]
    Steering(SteeringArgs),
    /// Stage, verify and swap a restore over one store/live/staged/checksum JSON argument.
    #[command(display_order = 1000)]
    StagedRestore(StagedRestoreArgs),
    /// Shelf-vs-wire honesty diff over one shelf/wire JSON argument.
    #[command(display_order = 1000)]
    ShelfDiff(ShelfDiffArgs),
    /// Planted-corruption check over one edges JSON argument.
    #[command(display_order = 1000)]
    CorruptionFixture(CorruptionFixtureArgs),
    /// Claim-gate receipt over one JSON argument: grades caller-supplied lane evidence by name; not cloud enforcement, not proof a gate passed.
    #[command(name = "claim-gate", hide = true)]
    ClaimGate(ClaimGateArgs),
    /// Identity-denial receipt over one JSON argument: grades caller-supplied principal evidence by named rule; performs no authentication.
    #[command(name = "identity-denial", hide = true)]
    IdentityDenial(IdentityDenialArgs),
    /// Billing-authority receipt over one JSON argument: grades caller-supplied actor and action evidence; moves no money and provisions nothing.
    #[command(name = "billing-authority", hide = true)]
    BillingAuthority(BillingAuthorityArgs),
    /// MCP-audience receipt over one JSON argument: grades caller-supplied credential and surface evidence; verifies no token.
    #[command(name = "mcp-audience", hide = true)]
    McpAudience(McpAudienceArgs),
    /// Device-approval receipt over one JSON argument: grades caller-supplied approver evidence and scope caps by named rule; approves no device and mints no credential.
    #[command(name = "device-approval-receipt", display_order = 1000)]
    DeviceApprovalReceipt(DeviceApprovalReceiptArgs),
    /// Credential-confinement receipt over one JSON argument: grades caller-supplied lanes against one credential by named reason; resolves no principal and serves no request.
    #[command(name = "credential-confinement-receipt", display_order = 1000)]
    CredentialConfinementReceipt(CredentialConfinementReceiptArgs),
    /// SCIM org-scope receipt over one JSON argument: grades caller-supplied token rows and org ids by named reason; verifies no token and reads no directory.
    #[command(name = "scim-org-scope-receipt", display_order = 1000)]
    ScimOrgScopeReceipt(ScimOrgScopeReceiptArgs),
    /// Session primary-key receipt over one JSON argument: grades caller-supplied rows and one report by named outcome; writes no database and runs no migration.
    #[command(name = "session-pk-receipt", display_order = 1000)]
    SessionPkReceipt(SessionPkReceiptArgs),
    /// Paid-window receipt over one JSON argument: grades a caller-supplied mandate and action against the paid-window rule; freezes unpaid writes and floors seats, moving no money. Not cloud enforcement and not proof a gate passed.
    #[command(name = "paid-window-receipt", display_order = 1000)]
    PaidWindowReceipt(PaidWindowReceiptArgs),
    /// Audit dual-write receipt over one JSON argument: grades caller-supplied mutation lanes against the single-writer rule; writes no audit row and reaches no sink. Not cloud enforcement and not proof a gate passed.
    #[command(name = "audit-dual-write-receipt", display_order = 1000)]
    AuditDualWriteReceipt(AuditDualWriteReceiptArgs),
    /// Money-leak receipt over one JSON argument: grades caller-supplied ledger events by idempotency and floor; grants no balance and debits no wallet. Not cloud enforcement and not proof a gate passed.
    #[command(name = "money-leak-receipt", display_order = 1000)]
    MoneyLeakReceipt(MoneyLeakReceiptArgs),
    /// Erasure receipt over one JSON argument: grades a caller-supplied purge plan against the erasure-honesty rule; erases nothing and retains nothing. Not cloud enforcement and not proof a gate passed.
    #[command(name = "erasure-receipt", display_order = 1000)]
    ErasureReceipt(ErasureReceiptArgs),
    /// Host-fixture gate over one JSON argument: grades caller-supplied host fixtures by distinct-host, dated-evidence and count rules; runs no host and opens no socket. A bounded admissibility checker, NOT the full multi-host pilot proof.
    #[command(name = "host-fixture-gate", display_order = 1000)]
    HostFixtureGate(HostFixtureGateArgs),
    /// Docker import plan over image, digest and tools JSON: pinned digest only.
    #[command(display_order = 1000)]
    DockerImportPlan(DockerImportPlanArgs),
    /// Streaming-resilience retry decision over attempt and retries_used JSON: pre-first-delta retry only.
    #[command(display_order = 1000)]
    StreamingRetry(StreamingRetryArgs),
    /// Remembered-grants skip decision over grants, pattern, tier and now JSON: an exact fresh grant at a grantable tier wins unless a deny signal vetoes it.
    #[command(display_order = 1000)]
    RememberedGrants(RememberedGrantsArgs),
    /// Proposals wall over path and facts JSON: only a proposed write is admitted; a direct assert is refused.
    #[command(display_order = 1000)]
    ProposalsWall(ProposalsWallArgs),
    /// Frame scheduling over mark/frame JSON ops: dirty-only draws, coalesced.
    #[command(display_order = 1000)]
    FrameScheduling(FrameSchedulingArgs),
    /// Plain-mode sweep over lines and plain JSON: decorative glyphs stripped.
    #[command(display_order = 1000)]
    PlainMode(PlainModeArgs),
    /// Tool discovery over tools and query JSON: matching schemas loaded, the rest deferred.
    #[command(display_order = 1000)]
    ToolDiscovery(ToolDiscoveryArgs),
    /// Pricing policy pack notice over one change JSON argument: notice period and grandfathering.
    #[command(display_order = 1000)]
    PriceNotice(PriceNoticeArgs),
    /// Tax-inclusive display breakup over one lines JSON argument: lines must sum to the displayed total.
    #[command(display_order = 1000)]
    TaxBreakup(TaxBreakupArgs),
    /// Release-update policy over one policy and available JSON argument: install, report or none.
    #[command(display_order = 1000)]
    UpdatePolicy(UpdatePolicyArgs),
    /// Legal and brand review cadence over one JSON argument: assets plus `now_ms`.
    #[command(display_order = 1000)]
    LegalBrandOps(LegalBrandOpsArgs),
    /// Ops-rota readiness over one JSON argument: runbooks plus `now_ms`.
    #[command(display_order = 1000)]
    OpsRota(OpsRotaArgs),
    /// Documentation drift over one JSON argument: claims checked against code text.
    #[command(display_order = 1000)]
    DocsDrift(DocsDriftArgs),
    /// Import round-trip check over before/after snapshot JSON: lost and added ids named.
    #[command(display_order = 1000)]
    ImportRoundtrip(ImportRoundtripArgs),
    /// Transcript find over lines, needle and seen JSON: matches, next hit, new-below.
    #[command(display_order = 1000)]
    TranscriptFind(TranscriptFindArgs),
    /// Keyboard stack peel over layers and key presses JSON: one press peels one layer.
    #[command(display_order = 1000)]
    KeyStack(KeyStackArgs),
    /// Honest team-routing check over tenant key plus teams JSON: org-keyed keys never claim G8.
    #[command(hide = true)]
    TeamRoutingCheck(TeamRoutingCheckArgs),
    /// Help discovery over rows, q and all JSON: hidden rows only when asked.
    #[command(display_order = 1000)]
    HelpDiscovery(HelpDiscoveryArgs),
    /// Line input editing over text and op/ops JSON: word motions, kill, yank, undo.
    #[command(display_order = 1000)]
    InputEditing(InputEditingArgs),
    /// Registry presence verify over listings JSON: search plus live detail only.
    #[command(display_order = 1000)]
    PresenceVerify(PresenceVerifyArgs),
    /// Plan-mode gate over op/mode/approved JSON: plan stays read-only until approved.
    #[command(display_order = 1000)]
    PlanMode(PlanModeArgs),
    /// Replay pieces over lines JSON: ids re-derived in order, torn tail counted.
    #[command(display_order = 1000)]
    ReplayPieces(ReplayPiecesArgs),
    /// Decide one tool call over tier/mode/autonomy JSON: allow, ask or deny with its rule id.
    #[command(display_order = 1000)]
    PolicyDecide(PolicyDecideArgs),
    /// Classify one tool over tool/elevated JSON: destructive tools are unreachable without elevation.
    #[command(display_order = 1000)]
    ToolClass(ToolClassArgs),
    /// Seal or verify a signed tail checkpoint over op/events/secret JSON.
    #[command(display_order = 1000)]
    TailCheckpoint(TailCheckpointArgs),
    /// Resolve one delegation door over door/write JSON: one delegator, slice-only writes.
    #[command(display_order = 1000)]
    DelegationDoors(DelegationDoorsArgs),
    /// Judge the focus contract over width/footers JSON: no invisible focus, honest footers.
    #[command(display_order = 1000)]
    FocusContract(FocusContractArgs),
    /// Await typed stable waits under one cumulative budget over waits/budget JSON.
    #[command(display_order = 1000)]
    PtyBudget(PtyBudgetArgs),
    /// Run the redacting logs pipeline over lines JSON: shaped secrets replaced, paths relativized.
    #[command(display_order = 1000)]
    LogsPipeline(LogsPipelineArgs),
    /// Claim one fleet worker only when its worktree was really created, over worker/path/create_ok JSON.
    #[command(display_order = 1000)]
    WorktreeSpawn(WorktreeSpawnArgs),
    /// Classify one tool, or audit screen rows, over tool/rows JSON: unknown tools fail closed to write.
    #[command(display_order = 1000)]
    PermissionClass(PermissionClassArgs),
    /// Decide one event against hooks over event/payload/hooks JSON: a malformed verdict denies fail-closed.
    #[command(display_order = 1000)]
    HookMatcher(HookMatcherArgs),
    /// Provider plans for one provider over provider/plans JSON: exact match only, unknown provider yields none.
    #[command(display_order = 1000)]
    ProviderPlans(ProviderPlansArgs),
    /// Model stamp gate over stamped/current JSON: any drift refuses and demands a restamp.
    #[command(display_order = 1000)]
    ModelStamp(ModelStampArgs),
    /// Decision point over tier/autonomy JSON: deny, allow or ask from consent tier and autonomy.
    #[command(display_order = 1000)]
    DecisionPoint(DecisionPointArgs),
    /// Resolve one error code in the remedy table over code/table JSON: unknown codes refused by name.
    #[command(display_order = 1000)]
    RemedyTable(RemedyTableArgs),
    /// Audit recorded spawns for confinement over spawns JSON: unconfined spawns and secret-shaped env named, values never echoed.
    #[command(display_order = 1000)]
    SandboxCorpus(SandboxCorpusArgs),
    /// Check startup trace segments against named budgets over segments/budgets JSON: over-budget and unbudgeted segments named.
    #[command(display_order = 1000)]
    StartupTrace(StartupTraceArgs),
    /// Context loader precedence over files JSON: root files before nested ones, provenance named per piece.
    #[command(display_order = 1000)]
    ContextLoader(ContextLoaderArgs),
    /// Settled evidence over settled/known JSON: captured ids verbatim, unresolvable ids flagged by class and position.
    #[command(display_order = 1000)]
    SettledEvidence(SettledEvidenceArgs),
    /// Graph-query precision floor over rows/floor/cap JSON: only rows at or above the floor, caps labelled.
    #[command(display_order = 1000)]
    GraphQuery(GraphQueryArgs),
    /// Revision-token concurrent-write gate over one JSON argument:
    /// a write applies only while the presented token still matches the
    /// document's checksum; a stale token is refused with both checksums named.
    #[command(display_order = 1000)]
    RevisionGuard(RevisionGuardArgs),
    /// Session-lease fenced claim over current/req JSON: a newer
    /// generation fences the holder out, an equal one needs a fork, and a
    /// redelivered idempotency key is already-applied.
    #[command(display_order = 1000)]
    SessionLease(SessionLeaseArgs),
    /// Migration provenance over records JSON: records with an id and
    /// origin are carried forward verbatim; a missing field is named as dropped.
    #[command(display_order = 1000)]
    MigrationProvenance(MigrationProvenanceArgs),
    /// Confidential-compute measured-cost ship/kill gate over one JSON argument.
    #[command(display_order = 1000)]
    ConfidentialGate(ConfidentialGateArgs),
    /// Reconcile per-host namespace receipts over one JSON argument.
    #[command(display_order = 1000)]
    CrossHostReceipts(CrossHostReceiptsArgs),
    /// Redacted MCP diagnostics bundle over one JSON argument.
    #[command(display_order = 1000)]
    McpDiagnostics(McpDiagnosticsArgs),
    /// Config profile layering over env/project/user JSON: env wins,
    /// a project value counts only when trusted, and an untrusted project is
    /// named as skipped rather than silently ignored.
    #[command(display_order = 1000)]
    ConfigLayers(ConfigLayersArgs),
    /// Versioned config migration over old/new JSON: user edits are
    /// preserved, only named overrides apply, and each transaction retains a
    /// snapshot of the prior intent.
    #[command(display_order = 1000)]
    ConfigMigration(ConfigMigrationArgs),
    /// MCP connect-flow receipt over steps JSON: a host is green only
    /// when previewed, written and probed; rollback is owed only after a write.
    #[command(display_order = 1000)]
    ConnectFlow(ConnectFlowArgs),
    /// Live-host smoke gate over env JSON: a live run is permitted
    /// only when the named gate variable is set; a skipped receipt never
    /// reads as a pass.
    #[command(display_order = 1000)]
    LiveHostSmoke(LiveHostSmokeArgs),
    /// Org-brain cited answers over question/sources JSON: only a
    /// matching source with a citation id may become a claim.
    #[command(display_order = 1000)]
    OrgBrainAnswers(OrgBrainAnswersArgs),
    /// Orphan reaper over procs/live_hosts JSON: names the pids to
    /// tree-kill — alive processes whose owner host is not live.
    #[command(display_order = 1000)]
    OrphanReaper(OrphanReaperArgs),
    /// MCP permissions drill-down over tools JSON: effective allow/
    /// ask/deny per tool, flagging a mutating tool reachable via a floor allow.
    #[command(display_order = 1000)]
    PermissionsDrill(PermissionsDrillArgs),
    /// Sync failure-recovery idempotency gate over one attempt JSON:
    /// a duplicate call id is never re-executed, a connect timeout is retried,
    /// and an idle timeout is surfaced rather than recorded as applied.
    #[command(name = "failure-recovery", display_order = 1000)]
    FailureRecovery(FailureRecoveryArgs),
    /// Per-host e2e harness over fixtures JSON: a host passes only
    /// when registered, tools and vault all answer; the receipt is honest
    /// about being hermetic and names every failing host and aspect.
    #[command(name = "host-e2e-harness", display_order = 1000)]
    HostE2EHarness(HostE2EHarnessArgs),
    /// Sync host upgrade matrix over cells JSON: broken cells are
    /// named as host@version/feature; an empty matrix is reported empty,
    /// never clean.
    #[command(name = "host-upgrade-matrix", display_order = 1000)]
    HostUpgradeMatrix(HostUpgradeMatrixArgs),
    /// Agent labor-marketplace escrow settlement over one listing JSON:
    /// a delivered, undisputed listing pays out; disputed or undelivered
    /// escrow is held, and a zero-funded listing is refused by name.
    #[command(name = "labor-marketplace", display_order = 1000)]
    LaborMarketplace(LaborMarketplaceArgs),
    /// MCP profile intent precedence over layers JSON: deny wins,
    /// then the most-specific present layer decides; silence fails closed.
    #[command(name = "profile-intent", display_order = 1000)]
    ProfileIntent(ProfileIntentArgs),
    /// Host sandbox permission translation over one kind/tier JSON:
    /// tier 0-3 map to deny/allow/ask/prompt-each-time; unknown fails closed.
    #[command(name = "sandbox-perms", display_order = 1000)]
    SandboxPerms(SandboxPermsArgs),
    /// Skill discovery preview/loader parity over one manifest JSON:
    /// only valid and trusted files load, preview and loader cannot drift.
    #[command(name = "skill-discovery", display_order = 1000)]
    SkillDiscovery(SkillDiscoveryArgs),
    /// Sync support-bundle receipt over steps/tail/env JSON: the
    /// tail is capped, secret shapes redacted, env listed by name only.
    #[command(name = "support-bundle", display_order = 1000)]
    SupportBundle(SupportBundleArgs),
    /// Data-trust charter gate over charters JSON: a trust stays live only
    /// with two distinct signed organisations and a funded pool; a kill names
    /// each failed gate.
    #[command(display_order = 1000)]
    CharterGate(CharterGateArgs),
    /// Written toll-refusal policy over requests JSON: a written refusal
    /// forces every request onto the local lane, with a decision per request.
    #[command(display_order = 1000)]
    TollRefusal(TollRefusalArgs),
    /// Evidence-pack pilot-closing gate over pilots JSON: the gate is
    /// live only when two pilots closed using the pack; a kill names its gap.
    #[command(display_order = 1000)]
    PackClosings(PackClosingsArgs),
    /// Published-pilot gate over pilots JSON: the gate is live only when
    /// three pilots published a receipt; a kill names its gap.
    #[command(display_order = 1000)]
    PilotReceipts(PilotReceiptsArgs),
    /// Air-gapped team vault audit over one JSON argument: outbound attempts
    /// are named, an empty pilot fails closed.
    #[command(display_order = 1000)]
    AirgappedVault(AirgappedVaultArgs),
    /// Docs-as-MCP surface over one JSON argument: public pages served,
    /// private pages absent.
    #[command(display_order = 1000)]
    DocsMcp(DocsMcpArgs),
    /// Template gallery over one JSON argument: instantiate placeholders or
    /// list forked templates.
    #[command(display_order = 1000)]
    TemplateGallery(TemplateGalleryArgs),
    /// Integration directory presence over one JSON argument: origin-tagged
    /// activations counted.
    #[command(display_order = 1000)]
    IntegrationDirectory(IntegrationDirectoryArgs),
    /// Routing consent loop over one proposals JSON argument: accept,
    /// decline and pending decisions are recorded; no leaderboard is emitted.
    #[command(display_order = 1000)]
    RoutingConsent(RoutingConsentArgs),
    /// Decision lineage timeline over one decisions JSON argument:
    /// outcomes close decisions and a named reopen reopens them.
    #[command(display_order = 1000)]
    LineageTimeline(LineageTimelineArgs),
    /// Decision lineage titled superset over one decisions JSON argument:
    /// titled decisions whose outcomes close them and a named reopen
    /// reopens them, counted in a receipt.
    #[command(display_order = 1000)]
    DecisionLineage(DecisionLineageArgs),
    /// Onboarding mission ladder over one missions JSON argument: a
    /// day-1 PR receipt is minted only when every mission is done.
    #[command(display_order = 1000)]
    OnboardingLadder(OnboardingLadderArgs),
    /// Offboarding time capsule over one items/canary JSON argument:
    /// seal, canary leak count and a revival of a sealed item.
    #[command(display_order = 1000)]
    CapsuleSeal(CapsuleSealArgs),
    /// Honest tool annotations and hints trust over one JSON argument:
    /// four hints carried through, named claims corrected, and a destructive
    /// tool excluded from the safe-tools and auto-approve admission paths.
    #[command(name = "annotations-hints-trust", display_order = 1000)]
    AnnotationsHintsTrust(AnnotationsHintsTrustArgs),
    /// Notifications resumability over one JSON argument: bounded
    /// cursor replay after `after_seq`, with `list_changed` state echoed.
    #[command(name = "resumability", display_order = 1000)]
    Resumability(ResumabilityArgs),
    /// JSON-RPC pre-dispatch validation over one JSON argument: a
    /// structured refusal instead of dispatching an id-less or unknown call.
    #[command(name = "jsonrpc-validate", display_order = 1000)]
    JsonrpcValidate(JsonrpcValidateArgs),
    /// Bounded cursor-pagination follower over one JSON argument:
    /// repeated and non-string cursors stop the walk and are named.
    #[command(name = "pagination-follower", display_order = 1000)]
    PaginationFollower(PaginationFollowerArgs),
    /// Memory forensics replay over one ops/expected JSON argument:
    /// exact re-derivation of the clean fixture and closed redaction.
    #[command(name = "memory-forensics", display_order = 1000)]
    MemoryForensics(MemoryForensicsArgs),
    /// Epistemic calibration over one samples JSON argument:
    /// Brier-scores asserted vs calibrated confidence on held-out outcomes.
    #[command(name = "epistemic-calibration", display_order = 1000)]
    EpistemicCalibration(EpistemicCalibrationArgs),
    /// Meeting-to-memory over one records JSON argument:
    /// speaker-misattribution ceiling and reviewer-acceptance floor.
    #[command(name = "meeting-to-memory", display_order = 1000)]
    MeetingToMemory(MeetingToMemoryArgs),
    /// Customer context-bundle isolation over one JSON argument:
    /// zero cross-customer leakage, checked conservatively against a roster.
    #[command(name = "customer-isolation", display_order = 1000)]
    CustomerIsolation(CustomerIsolationArgs),
    /// Partner-federated memory over one events/certs JSON argument:
    /// bilateral sign/revoke with a disclosure certificate for every sign.
    #[command(name = "partner-federation-core", display_order = 1000)]
    PartnerFederationCore(PartnerFederationCoreArgs),
    /// Governed defaults + approval tiers T0–T3 over one JSON argument:
    /// one defaults table yields one verdict across every comparison surface.
    #[command(name = "approval-tiers-core", display_order = 1000)]
    ApprovalTiersCore(ApprovalTiersCoreArgs),
    /// OAuth per-grant custody over one JSON argument:
    /// enrol, refresh, step_up and inspect; digests only, never secrets.
    #[command(name = "oauth-grant-core", display_order = 1000)]
    OauthGrantCore(OauthGrantCoreArgs),
    /// Hardened hooks contract over one JSON argument:
    /// scrubbed env, positive timeout and hash trust; nothing is executed.
    #[command(name = "hook-scrub-core", display_order = 1000)]
    HookScrubCore(HookScrubCoreArgs),
    /// Model profile caps over one JSON argument:
    /// exact model match, offers bounded by declared caps, honest price labels.
    #[command(name = "profile-caps-core", display_order = 1000)]
    ProfileCapsCore(ProfileCapsCoreArgs),
    /// Team graph-sync round trip over one JSON argument:
    /// canonical encode/decode must reproduce the supplied operations exactly.
    #[command(name = "graph-sync-roundtrip", display_order = 1000)]
    GraphSyncRoundtrip(GraphSyncRoundtripArgs),
    /// Transcript visibility narrowing over one JSON argument:
    /// a named viewer sees only transcripts that explicitly grant it, in an audit row.
    #[command(name = "transcript-visibility", display_order = 1000)]
    TranscriptVisibility(TranscriptVisibilityArgs),
    /// Per-call figure grounding over one JSON argument:
    /// only counter-sourced figures with a non-zero denominator are grounded.
    #[command(name = "cost-grounding", display_order = 1000)]
    CostGrounding(CostGroundingArgs),
    /// Claim-revision alignment over one JSON argument:
    /// document claims must be backed by lane receipts at the same revision.
    #[command(name = "claim-revision", display_order = 1000)]
    ClaimRevision(ClaimRevisionArgs),
    /// Credits ledger liability fold over one JSON argument:
    /// replay is inert, a void restores only its named spend, liability is non-negative.
    #[command(name = "metering-liability", display_order = 1000)]
    MeteringLiability(MeteringLiabilityArgs),
    /// Palette honesty over one JSON argument: every offered
    /// command must have a runnable counterpart; an unrunable offer is named.
    #[command(name = "palette-honesty", display_order = 1000)]
    PaletteHonesty(PaletteHonestyArgs),
    /// Evidence-change expiry over one JSON argument: the first
    /// differing observation expires a fact; no observations are undecided.
    #[command(name = "evidence-change-expiry", display_order = 1000)]
    EvidenceChangeExpiry(EvidenceChangeExpiryArgs),
    /// Task context load manifest over one JSON argument: each
    /// recorded load states loaded_from, as_of and its trim reasons.
    #[command(name = "task-context-manifest", display_order = 1000)]
    TaskContextManifest(TaskContextManifestArgs),
    /// Selective-disclosure proof bundle over one claims JSON argument:
    /// a denied claim is refused by name and never enters a bundle.
    #[command(name = "disclosure-proof", display_order = 1000)]
    DisclosureProof(DisclosureProofArgs),
    /// Poisoned-memory quarantine gate over one local/hosted scores JSON argument:
    /// propagation ships only on a strictly positive gain.
    #[command(name = "poison-quarantine", display_order = 1000)]
    PoisonQuarantine(PoisonQuarantineArgs),
    /// Regulatory evidence pack over one items JSON argument:
    /// one manifest with a total, per-kind counts and an integrity digest.
    #[command(name = "evidence-pack", display_order = 1000)]
    EvidencePack(EvidencePackArgs),
    /// Dead-man switch check or heartbeat over one switch JSON argument:
    /// the timer alone never releases a key.
    #[command(name = "deadman-switch", display_order = 1000)]
    DeadmanSwitch(DeadmanSwitchArgs),
    /// Proof-carrying summaries over one claims JSON argument:
    /// every line carries a span/ledger proof and tampered descendants are refused.
    #[command(name = "summary-proof", display_order = 1000)]
    SummaryProof(SummaryProofArgs),
    /// Synthetic teammate personas over one cards JSON argument:
    /// a card ships only when explicitly synthetic; anything else halts the run.
    #[command(name = "teammate-persona", display_order = 1000)]
    TeammatePersona(TeammatePersonaArgs),
    /// Autonomous red-team board over one probes JSON argument:
    /// a single sandbox escape is a stop-ship refusal, never averaged in.
    #[command(name = "sandbox-red-team", display_order = 1000)]
    SandboxRedTeam(SandboxRedTeamArgs),
    /// Memory compiler over one slots/budget JSON argument:
    /// retarget diff plus a verified diet fallback when a required slot misses.
    #[command(name = "memory-compile", display_order = 1000)]
    MemoryCompile(MemoryCompileArgs),
    /// Propose-only watchdog proposals feed over one JSON argument:
    /// signals and decisions fold into a precision/futility receipt; never acts.
    #[command(name = "watchdog-proposals", display_order = 1000)]
    WatchdogProposals(WatchdogProposalsArgs),
    /// Cross-editor twin parity over one JSON argument: receipts
    /// must be byte-identical across at least two distinct editors.
    #[command(name = "twin-receipt-parity", display_order = 1000)]
    TwinReceiptParity(TwinReceiptParityArgs),
    /// Exit-ramp dry run over one JSON argument: a resolved index
    /// counts an import plan, with no runtime import performed.
    #[command(name = "index-exit-receipt", display_order = 1000)]
    IndexExitReceipt(IndexExitReceiptArgs),
    /// Local wiki citation gate over one JSON argument: a page
    /// enters only when every citation resolves to a committed file.
    #[command(name = "wiki-citation-gate", display_order = 1000)]
    WikiCitationGate(WikiCitationGateArgs),
    /// Local custody drift board over one grants JSON argument:
    /// a grant is suspended when its pinned digest differs from the observed
    /// one; no secret value is ever reported.
    #[command(name = "custody-grants", display_order = 1000)]
    CustodyGrants(CustodyGrantsArgs),
    /// Scope transitions and subscriptions over one JSON argument:
    /// promotions, demotions and unchanged facts are receipted and a
    /// subscription fires only on change.
    #[command(name = "scope-subscriptions", display_order = 1000)]
    ScopeSubscriptions(ScopeSubscriptionsArgs),
    /// Single query admission surface over one aliases JSON argument:
    /// aliases are admitted only at the declared precision; label drift
    /// and ambiguous names are refused.
    #[command(name = "query-verb-unifier", display_order = 1000)]
    QueryVerbUnifier(QueryVerbUnifierArgs),
    /// Precise-import tier separation over one occurrences JSON argument:
    /// compiler and lexical tiers stay apart and a mismatched
    /// source is refused, never relabelled.
    #[command(name = "scip-separation", display_order = 1000)]
    ScipSeparation(ScipSeparationArgs),
    /// Coverage envelopes over one shards JSON argument:
    /// per-language and per-shard ratios travel with their denominators and an
    /// overstating shard is refused.
    #[command(name = "coverage-envelope", display_order = 1000)]
    CoverageEnvelope(CoverageEnvelopeArgs),
    /// Shared skills/playbooks library over one JSON argument:
    /// export a pinned, provenance-carrying manifest or import one that
    /// refuses a tampered body rather than partially importing.
    #[command(name = "skills-library", display_order = 1000)]
    SkillsLibrary(SkillsLibraryArgs),
    /// Team context API over one JSON argument: an external
    /// scope is admitted only when listed; the eval suite names every
    /// mismatch with its denominator.
    #[command(name = "team-context-api", display_order = 1000)]
    TeamContextApi(TeamContextApiArgs),
    /// Shared sessions over one JSON argument: a provenance
    /// packet enters shared memory only when a distinct approver reviews it.
    #[command(name = "shared-sessions", display_order = 1000)]
    SharedSessions(SharedSessionsArgs),
    /// Community/supply governance over one JSON argument:
    /// policies are counted against their total and audits past cadence
    /// are named overdue.
    #[command(name = "community-governance", display_order = 1000)]
    CommunityGovernance(CommunityGovernanceArgs),
    /// Neural-symbolic promotion gate over one claims JSON argument:
    /// a claim is promoted only on a named verifier's PROVEN verdict, never on its score.
    #[command(name = "neural-symbolic-promotion", display_order = 1000)]
    NeuralSymbolicPromotion(NeuralSymbolicPromotionArgs),
    /// Codebase digital-twin missed-event gate over one JSON argument:
    /// a swept hash snapshot decides whether the twin may claim verified.
    #[command(name = "twin-reconcile-gate", display_order = 1000)]
    TwinReconcileGate(TwinReconcileGateArgs),
    /// Skill-evolution promote/rollback gate over one JSON argument:
    /// a named human promotes; automation may only demote; rollbacks stay in history.
    #[command(name = "skill-evolution-gate", display_order = 1000)]
    SkillEvolutionGate(SkillEvolutionGateArgs),
    /// SCIP precision tiers over one JSON argument: only a
    /// compiler-grade import is labelled precise; lexical stays lexical.
    #[command(name = "scip-tiers", display_order = 1000)]
    ScipTiers(ScipTiersArgs),
    /// Skill-evolution precision core over one JSON argument: per-skill
    /// precision carries its denominator and low-precision skills are named.
    #[command(name = "skill-evolution", display_order = 1000)]
    SkillEvolution(SkillEvolutionArgs),
    /// Synthetic personas over one JSON argument: a labelled persona is
    /// rendered cleanly and a real person id is refused.
    #[command(name = "synthetic-personas", display_order = 1000)]
    SyntheticPersonas(SyntheticPersonasArgs),
    /// Console correctness over one JSON argument: transcript
    /// visibility and switch-org decisions are recorded in an audit read.
    #[command(name = "console-correctness", display_order = 1000)]
    ConsoleCorrectness(ConsoleCorrectnessArgs),
    /// Neural-symbolic promotion core over one JSON argument: only a
    /// verified edge is promoted; an unverified score alone is blocked.
    #[command(name = "neural-symbolic", display_order = 1000)]
    NeuralSymbolic(NeuralSymbolicArgs),
    /// Offboarding capsule over one JSON argument: a sealed capsule
    /// revives only for its named owner.
    #[command(name = "offboarding-capsule", display_order = 1000)]
    OffboardingCapsule(OffboardingCapsuleArgs),
    /// Quarantine service over one JSON argument: local scores gate
    /// hosted scores before they propagate.
    #[command(name = "quarantine-service", display_order = 1000)]
    QuarantineService(QuarantineServiceArgs),
    /// Reference architecture drift over one JSON argument: doc claims
    /// are checked against shipped lanes and every gap is named.
    #[command(name = "reference-architecture", display_order = 1000)]
    ReferenceArchitecture(ReferenceArchitectureArgs),
    /// Causal tier-and-backtest gate over one JSON argument:
    /// tiers come from evidence flags, never a fused confidence value.
    #[command(name = "causal-tier-gate", display_order = 1000)]
    CausalTierGate(CausalTierGateArgs),
    /// Install-onboarding gate over one artifacts JSON argument: an
    /// unsigned artifact refuses the whole set by name; an empty set stays empty.
    #[command(name = "install-gate", display_order = 1000)]
    InstallGate(InstallGateArgs),
    /// Help build-once dedupe over one rows JSON argument: one row per
    /// id, repeats folded, conflicting text refused by name.
    #[command(name = "help-dedupe", display_order = 1000)]
    HelpDedupe(HelpDedupeArgs),
    /// Key-source precedence over one sources JSON argument: the first
    /// present source with a value wins; presence without a value is refused.
    #[command(name = "key-source", display_order = 1000)]
    KeySource(KeySourceArgs),
    /// Offline semantic-diff kernel over one snapshots JSON argument:
    /// a bounded, I/O-free recomputation over two caller-supplied snapshots;
    /// not the full diff subsystem or a pilot gate.
    #[command(name = "semantic-diff", display_order = 1000)]
    SemanticDiff(SemanticDiffArgs),
    /// Shareable receipt-artefact kernel over one JSON argument:
    /// bounded mint/verify of a labelled packet with a recomputable digest;
    /// not the full receipt subsystem or a pilot gate.
    #[command(name = "receipt-artifacts", display_order = 1000)]
    ReceiptArtifacts(ReceiptArtifactsArgs),
    /// Sync-v2 decision kernel over one replay JSON argument:
    /// bounded, I/O-free replay of reservations and commits; not the full sync
    /// transport or a pilot gate.
    #[command(name = "sync-v2", display_order = 1000)]
    SyncV2(SyncV2Args),
    /// Blast-radius v2 kernel over one edges JSON argument:
    /// bounded reverse reachability over caller-supplied evidenced edges;
    /// not the full index-backed subsystem or a pilot gate.
    #[command(name = "blast-radius-v2", display_order = 1000)]
    BlastRadiusV2(BlastRadiusV2Args),
    /// Release-verification kernel over one attestations JSON argument:
    /// bounded, I/O-free fail-closed decisions; not the full release
    /// gate or a pilot gate.
    #[command(name = "release-signature", display_order = 1000)]
    ReleaseSignature(ReleaseSignatureArgs),
    /// Team memory dividends over one contributors JSON argument: a
    /// dividend is earned only when a deposit later changed behaviour.
    #[command(name = "memory-dividends", display_order = 1000)]
    MemoryDividends(MemoryDividendsArgs),
    /// Outcome-based settlement gate over one JSON argument: live only
    /// on a voluntary settlement at or below the caller's dispute-rate bar.
    #[command(name = "outcome-settlements", display_order = 1000)]
    OutcomeSettlements(OutcomeSettlementsArgs),
    /// Memory API pilot verdict over one pilots JSON argument: volume
    /// and duration must both hold for the same pilot.
    #[command(name = "memory-api-pilots", display_order = 1000)]
    MemoryApiPilots(MemoryApiPilotsArgs),
    /// White-label bundle gate over one JSON argument: positive spread
    /// and a bounded support load, with no amount embedded in the code.
    #[command(name = "white-label", display_order = 1000)]
    WhiteLabel(WhiteLabelArgs),
    /// Cliff concierge over one waves/now_ms JSON argument: a wave is
    /// on time only when it completed before its own cliff deadline.
    #[command(name = "cliff-concierge", display_order = 1000)]
    CliffConcierge(CliffConciergeArgs),
    /// Backup/DR drill over one backup/deleted JSON argument: tombstones
    /// and later deletions are replayed, never resurrected by a restore.
    #[command(name = "backup-drills", display_order = 1000)]
    BackupDrills(BackupDrillsArgs),
    /// Eval-ops bundle gate over one frozen/judge-grid JSON argument:
    /// a rerun lands only on the exact bundle that was published.
    #[command(name = "eval-ops", display_order = 1000)]
    EvalOps(EvalOpsArgs),
}

/// Arguments for `mn cd` / `/cd`.
///
/// In a session, a bare `/cd` lists the current root's subdirectories; it
/// never means "go home". The headless `mn cd` command still reports the
/// current root, its trust state and the usage line. Paths are resolved
/// against the session root, never the process cwd.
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

/// Arguments for `mn import-roundtrip`: before/after id snapshots as JSON,
/// passed to `crate::import_roundtrip::run` at dispatch.
#[derive(Debug, Args)]
pub struct ImportRoundtripArgs {
    /// Whole call as one JSON object: `{"before": [...], "after": [...],
    /// "kind": "..."}`. Each snapshot entry is an id string or an object
    /// with a string `id`. Explicit `--before`/`--after`/`--kind` win over
    /// this object.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Before snapshot as a JSON array of id strings or `{id}` objects.
    #[arg(long, value_name = "JSON")]
    pub before: Option<String>,
    /// After snapshot as a JSON array of id strings or `{id}` objects.
    #[arg(long, value_name = "JSON")]
    pub after: Option<String>,
    /// Caller-supplied item kind label (for example `rules`, `memories` or
    /// `config`), echoed into the receipt verbatim.
    #[arg(long, value_name = "KIND")]
    pub kind: Option<String>,
}

/// Arguments for `mn transcript-find`: transcript lines plus a needle as
/// JSON, passed to `crate::transcript_find::run` at dispatch.
#[derive(Debug, Args)]
pub struct TranscriptFindArgs {
    /// Whole call as one JSON object: `{"lines": [...], "needle": "...",
    /// "seen": N, "after": N}`. Explicit `--lines`/`--needle`/`--seen`/
    /// `--after` win over this object.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Transcript lines as a JSON array of strings.
    #[arg(long, value_name = "JSON")]
    pub lines: Option<String>,
    /// Case-sensitive needle to search the lines for.
    #[arg(long, value_name = "NEEDLE")]
    pub needle: Option<String>,
    /// Lines the caller has already seen; omitted defaults to the full
    /// line count, so nothing is claimed new below.
    #[arg(long, value_name = "N")]
    pub seen: Option<usize>,
    /// Line index to step the next match strictly past; wraps to the
    /// first match.
    #[arg(long, value_name = "N")]
    pub after: Option<usize>,
}

/// Arguments for `mn key-stack`: open layers plus key presses as JSON,
/// passed to `crate::key_stack::run` at dispatch.
#[derive(Debug, Args)]
pub struct KeyStackArgs {
    /// Whole call as one JSON object: `{"layers": [...], "key": "esc"}` or
    /// `{"layers": [...], "presses": ["esc", "ctrl_c"]}`. Explicit
    /// `--layers`/`--key`/`--presses` win over this object.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Starting layers as a JSON array of strings, bottom first.
    #[arg(long, value_name = "JSON")]
    pub layers: Option<String>,
    /// One key press: `esc` or `ctrl_c`.
    #[arg(long, value_name = "KEY")]
    pub key: Option<String>,
    /// Press sequence as a JSON array of key names, applied in order.
    #[arg(long, value_name = "JSON")]
    pub presses: Option<String>,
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

/// Arguments for `mn host-templates '<json>'`: one type-matrix request as
/// JSON, passed to `crate::host_templates::run` at dispatch.
#[derive(Debug, Args)]
pub struct HostTemplatesArgs {
    /// JSON object with `action` (`template` or `matrix`), a `kind` for one
    /// template, or a `kinds` array for a matrix over named kinds.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn host-discovery '<json>'`: candidate evidence as JSON,
/// passed to `crate::host_discovery::run` at dispatch.
#[derive(Debug, Args)]
pub struct HostDiscoveryArgs {
    /// A `candidates` array (or the array itself) of objects carrying a
    /// non-blank `path` and the boolean signals `exists`, `version_ok` and
    /// `env_named`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn headless-registration '<json>'`: registration intent
/// as JSON, passed to `crate::headless_registration::run` at dispatch.
#[derive(Debug, Args)]
pub struct HeadlessRegistrationArgs {
    /// JSON object with `desired` entries and optional `existing` entries,
    /// each `{"host": "...", "argv": ["..."]}`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn env-contract '<json>'`: host env merge as JSON,
/// passed to `crate::env_contract::run` at dispatch.
#[derive(Debug, Args)]
pub struct EnvContractArgs {
    /// JSON object with optional `existing` and `updates`, each an object of
    /// string values or an array of `[key, value]` pairs.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn workspace-resolver '<json>'`: host workspace signals as
/// JSON, passed to `crate::workspace_resolver::run` at dispatch.
#[derive(Debug, Args)]
pub struct WorkspaceResolverArgs {
    /// JSON object with optional `pin`, `project_dir`, `workspace_folder`,
    /// `roots` and `cwd` signals.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tool-filtering '<json>'`: host tool sets as JSON,
/// passed to `crate::tool_filtering::run` at dispatch.
#[derive(Debug, Args)]
pub struct ToolFilteringArgs {
    /// JSON object with `admitted`, `profile`, `deny` and `requested`
    /// string lists.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn version-skew '<json>'`: host registrations and current
/// triples as JSON, passed to `crate::version_skew::run` at dispatch.
#[derive(Debug, Args)]
pub struct VersionSkewArgs {
    /// JSON object with optional `registrations` and `current` arrays.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn windows-quoting '<json>'`: one quoting action as JSON,
/// passed to `crate::windows_quoting::run` at dispatch.
#[derive(Debug, Args)]
pub struct WindowsQuotingArgs {
    /// JSON object with `action` (`quote` or `roundtrip`) and `args`, an
    /// array of strings.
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

/// Arguments for `mn legal-brand-ops '<json>'`: legal and brand assets plus
/// the current time as one JSON object. Passed to
/// `crate::legal_brand_ops::run` at dispatch.
#[derive(Debug, Args)]
pub struct LegalBrandOpsArgs {
    /// JSON object: `{"assets": [{"name": "...", "review_due_ms": N,
    /// "reviewed_at_ms": N}], "now_ms": N}`. `now_ms` is required; an empty
    /// calendar measures `0/0` and is never ready.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn ops-rota '<json>'`: incident-response runbooks plus the
/// current time as one JSON object. Passed to `crate::ops_rota::run` at
/// dispatch.
#[derive(Debug, Args)]
pub struct OpsRotaArgs {
    /// JSON object: `{"runbooks": [{"id": "...", "exercised_at_ms": N,
    /// "steps": N}], "now_ms": N}`. `now_ms` is required; a runbook never
    /// exercised is a gap in the receipt, not an error.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn docs-drift '<json>'`: documented claims plus the current
/// code text as one JSON object. Passed to `crate::docs_drift::run` at
/// dispatch.
#[derive(Debug, Args)]
pub struct DocsDriftArgs {
    /// JSON object: `{"claims": [{"path": "...", "claim": "...",
    /// "code_ref": "..."}], "code": [["code_ref", "text"], ...]}` (or a
    /// `code_ref`-to-text map). Every drifted claim is named in the receipt.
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
/// `outcome` string (`admitted`, `refused` or `discovery`).
#[derive(Debug, Args)]
pub struct ZeroChargeArgs {
    /// JSON object with an `outcome` string: `admitted` is charged 200
    /// micros; `refused` and `discovery` are free.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn no-token-tax '<json>'`: one JSON object naming an
/// `offer` (or flat counts).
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

/// Arguments for `mn auto-review`: a changes JSON set to classify.
/// The positional argument is a `{"changes": [...]}` object or a bare
/// changes array; `--changes` carries the same JSON explicitly and wins
/// over the positional argument.
#[derive(Debug, Args, Default)]
pub struct AutoReviewArgs {
    /// Changes JSON: an object with a `changes` array of
    /// `{path, lines, touches_auth}` rows, or the bare changes array.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Changes JSON explicitly; wins over the positional argument.
    #[arg(long, value_name = "JSON")]
    pub changes: Option<String>,
}

/// Arguments for `mn leaf-parity`: clap leaves against registry rows.
/// The positional argument is a `{"leaves": [...], "rows": [...]}` object;
/// explicit `--leaves` and `--rows` JSON arrays win over its fields.
#[derive(Debug, Args, Default)]
pub struct LeafParityArgs {
    /// JSON object with `leaves` and `rows` arrays of leaf paths.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Clap leaf paths as a JSON array of strings; wins over `input.leaves`.
    #[arg(long, value_name = "JSON")]
    pub leaves: Option<String>,
    /// Registry row paths as a JSON array of strings; wins over `input.rows`.
    #[arg(long, value_name = "JSON")]
    pub rows: Option<String>,
}

/// Arguments for `mn completion-parity`: generated shells against expected
/// shells. The positional argument is a
/// `{"generated": [...], "expected": [...]}` object; explicit `--generated`
/// and `--expected` JSON arrays win over its fields.
#[derive(Debug, Args, Default)]
pub struct CompletionParityArgs {
    /// JSON object with `generated` and `expected` shell arrays.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Generated shells as a JSON array of strings; wins over `input.generated`.
    #[arg(long, value_name = "JSON")]
    pub generated: Option<String>,
    /// Expected shells as a JSON array of strings; wins over `input.expected`.
    #[arg(long, value_name = "JSON")]
    pub expected: Option<String>,
}

/// Arguments for the direct-JSON stdio config verb: one JSON object with
/// `server` and `argv`, plus optional `env_refs`. Explicit `--server`,
/// `--argv` and `--env-refs` win over the positional object.
#[derive(Debug, Args, Default)]
pub struct OmpConfigArgs {
    /// JSON object with `server`, `argv` and optional `env_refs`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Server name; wins over `input.server`.
    #[arg(long, value_name = "NAME")]
    pub server: Option<String>,
    /// Command and arguments as a JSON array of strings; wins over `input.argv`.
    #[arg(long, value_name = "JSON")]
    pub argv: Option<String>,
    /// Env references as a JSON array of strings; wins over `input.env_refs`.
    #[arg(long, value_name = "JSON")]
    pub env_refs: Option<String>,
}

/// Arguments for the direct-file merge verb: one JSON object with
/// `server` and `argv`, plus optional `existing` settings text. Explicit
/// `--server`, `--argv` and `--existing` win over the positional object.
#[derive(Debug, Args, Default)]
pub struct ClineWriterArgs {
    /// JSON object with `server`, `argv` and optional `existing` text.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Existing settings text; wins over `input.existing`.
    #[arg(long, value_name = "TEXT")]
    pub existing: Option<String>,
    /// Server name; wins over `input.server`.
    #[arg(long, value_name = "NAME")]
    pub server: Option<String>,
    /// Command and arguments as a JSON array of strings; wins over `input.argv`.
    #[arg(long, value_name = "JSON")]
    pub argv: Option<String>,
}

/// Arguments for the YAML extensions writer verb: one JSON object holding
/// an `entry` object (`name`, `transport`, `argv`, `env_refs`) and optional
/// `existing` file text, or the entry fields flat. Explicit flags win.
#[derive(Debug, Args, Default)]
pub struct GooseWriterArgs {
    /// JSON object with `entry` and optional `existing`, or flat entry fields.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Entry as a JSON object; wins over `input.entry`.
    #[arg(long, value_name = "JSON")]
    pub entry: Option<String>,
    /// Existing file text; wins over `input.existing`.
    #[arg(long, value_name = "TEXT")]
    pub existing: Option<String>,
    /// Entry name; wins over the entry name.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Entry transport; wins over the entry transport.
    #[arg(long, value_name = "TRANSPORT")]
    pub transport: Option<String>,
    /// Command and arguments as a JSON array of strings; wins over `entry.argv`.
    #[arg(long, value_name = "JSON")]
    pub argv: Option<String>,
    /// Env references as a JSON array of strings; wins over `entry.env_refs`.
    #[arg(long, value_name = "JSON")]
    pub env_refs: Option<String>,
}

/// Arguments for the standalone YAML block verb: one server JSON object,
/// flat or under `server`, with `name`, `command`, optional `cwd` and
/// `env_refs`. Explicit flags win over the positional object.
#[derive(Debug, Args, Default)]
pub struct ContinueBlockArgs {
    /// Server as a JSON object, flat or under a `server` key.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Server as a JSON object, or a plain server name; wins over `input`.
    #[arg(long, value_name = "JSON_OR_NAME")]
    pub server: Option<String>,
    /// Server name; wins over `server.name`.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Server command; wins over `server.command`.
    #[arg(long, value_name = "COMMAND")]
    pub command: Option<String>,
    /// Per-server working directory; wins over `server.cwd`.
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<String>,
    /// Env references as a JSON array of strings; wins over `server.env_refs`.
    #[arg(long, value_name = "JSON")]
    pub env_refs: Option<String>,
}

/// Arguments for `mn acp-handshake '<json>'`: one handshake offer as
/// a JSON object with `agent`, `protocol` and `policy_ok`, plus an optional
/// `policy_receipt_id`. Explicit flags win over the positional object.
/// Passed to `crate::acp_handshake::run` at dispatch.
#[derive(Debug, Args, Default)]
pub struct AcpHandshakeArgs {
    /// JSON object with `agent`, `protocol`, `policy_ok` and optional
    /// `policy_receipt_id`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// External agent name; wins over `input.agent`.
    #[arg(long, value_name = "NAME")]
    pub agent: Option<String>,
    /// Protocol offered by the agent; wins over `input.protocol`.
    #[arg(long, value_name = "PROTOCOL")]
    pub protocol: Option<String>,
    /// The policy check passed; wins over `input.policy_ok` when present.
    #[arg(long = "policy-ok")]
    pub policy_ok: bool,
    /// Policy receipt id; wins over `input.policy_receipt_id`.
    #[arg(long = "policy-receipt-id", value_name = "ID")]
    pub policy_receipt_id: Option<String>,
}

/// Arguments for `mn lsp-tools '<json>'`: one call as a JSON object
/// with `method`, an optional `term`, and `rows` and/or `symbols`. Explicit
/// flags win over the positional object. Passed to `crate::lsp_tools::run`
/// at dispatch.
#[derive(Debug, Args, Default)]
pub struct LspToolsArgs {
    /// JSON object with `method`, optional `term`, and `rows`/`symbols`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Method name (`diagnostics`, `references` or `definition`); wins over
    /// `input.method`.
    #[arg(long, value_name = "METHOD")]
    pub method: Option<String>,
    /// Term to match; wins over `input.term`.
    #[arg(long, value_name = "TERM")]
    pub term: Option<String>,
    /// Rows as a JSON array of strings; wins over `input.rows`.
    #[arg(long, value_name = "JSON")]
    pub rows: Option<String>,
    /// Symbols as a JSON array; wins over `input.symbols`.
    #[arg(long, value_name = "JSON")]
    pub symbols: Option<String>,
}

/// Arguments for `mn error-envelope '<json>'`: one JSON object with
/// a `text` or `error` parse-error string, or an already-classified error
/// object. Explicit flags win over the positional object. Passed to
/// `crate::error_envelope::run` at dispatch.
#[derive(Debug, Args, Default)]
pub struct ErrorEnvelopeArgs {
    /// JSON object with `text` or `error`, or `{code, message, exit_code}`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Parser text to classify; wins over `input.text`.
    #[arg(long, value_name = "TEXT")]
    pub text: Option<String>,
    /// Error text or JSON object to envelope; wins over `input.error`.
    #[arg(long, value_name = "TEXT_OR_JSON")]
    pub error: Option<String>,
}

/// Arguments for `mn token-budget '<json>'`: one JSON object with
/// `estimator_id`, `text` and `ceiling` (plus optional override/floor).
/// Explicit `--estimator-id`, `--text` and `--ceiling` win over the
/// positional object. Passed to `crate::token_budget::run` at dispatch.
#[derive(Debug, Args, Default)]
pub struct TokenBudgetArgs {
    /// JSON object with `estimator_id`, `text` and `ceiling`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Estimator id; wins over `input.estimator_id`.
    #[arg(long = "estimator-id", visible_alias = "estimator", value_name = "ID")]
    pub estimator_id: Option<String>,
    /// Text to estimate; wins over `input.text`.
    #[arg(long, value_name = "TEXT")]
    pub text: Option<String>,
    /// Token ceiling; wins over `input.ceiling`.
    #[arg(long, value_name = "N")]
    pub ceiling: Option<u64>,
}

/// Arguments for `mn calls-left '<json>'`: one JSON object with
/// `balance_micros`, `per_call_micros` and optional `displayed`.
/// Explicit `--balance-micros`, `--per-call-micros` and `--displayed`
/// win over the positional object. Passed to `crate::calls_left::run`.
#[derive(Debug, Args, Default)]
pub struct CallsLeftArgs {
    /// JSON object with `balance_micros`, `per_call_micros`, optional `displayed`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Ledger balance in micros; wins over `input.balance_micros`.
    #[arg(long, value_name = "N")]
    pub balance_micros: Option<u64>,
    /// Per-call charge in micros; wins over `input.per_call_micros`.
    #[arg(long, value_name = "N")]
    pub per_call_micros: Option<u64>,
    /// Displayed calls-left count to reconcile; wins over `input.displayed`.
    #[arg(long, value_name = "N")]
    pub displayed: Option<u64>,
}

/// Arguments for `mn egress-redactor '<json>'`: one JSON object with a
/// `text` string (or a bare JSON string). Explicit `--text` wins.
/// Passed to `crate::egress_redactor::run` at dispatch.
#[derive(Debug, Args, Default)]
pub struct EgressRedactorArgs {
    /// JSON object with a `text` string, or a bare JSON string.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Text to redact; wins over `input.text`.
    #[arg(long, value_name = "TEXT")]
    pub text: Option<String>,
}

/// Arguments for `mn telemetry-privacy '<json>'`: one JSON object for the
/// telemetry-privacy core. Passed to
/// `crate::telemetry_privacy::run` at dispatch.
#[derive(Debug, Args)]
pub struct TelemetryPrivacyArgs {
    /// JSON object with `action` (`check`, `redact` or `inventory`), the
    /// resolved `kill_switch` and explicit `consented` booleans (both
    /// default false), plus `path` for redact or `endpoints` for inventory.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn text-geometry '<json>'`: one JSON object for the
/// text-geometry core. Passed to `crate::text_geometry::run` at
/// dispatch.
#[derive(Debug, Args)]
pub struct TextGeometryArgs {
    /// JSON object with a string `text` and an unsigned integer `max_width`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn theme-resolver '<json>'`: one JSON object for the
/// theme-resolver core. Passed to `crate::theme_resolver::run` at
/// dispatch.
#[derive(Debug, Args)]
pub struct ThemeResolverArgs {
    /// JSON object with optional `env_theme` and `config_theme` strings and
    /// an optional `no_color` boolean (default false).
    #[arg(value_name = "JSON")]
    pub input: String,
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

/// Arguments for `mn observability`: an SLO error-budget receipt from
/// request counts. The whole call may be one JSON object (`total`,
/// `failures`, and `requests` together with `rate_limit`), or the counts
/// may be given as explicit flags, which win over the JSON object.
#[derive(Debug, Args)]
pub struct ObservabilityArgs {
    /// Counts as one JSON object: `total` (alias `denominator`), `failures`,
    /// optional `slo_target_error_rate`, and `requests` together with
    /// `rate_limit`. Omitted total is reported as unknown, never invented.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Total requests counted over; absent means unknown denominator.
    #[arg(long, value_name = "N")]
    pub total: Option<u64>,
    /// Requests that failed.
    #[arg(long, value_name = "N")]
    pub failures: Option<u64>,
    /// Requests in the rate-limit window; given with `--rate-limit` only.
    #[arg(long, value_name = "N")]
    pub requests: Option<u64>,
    /// Maximum requests allowed in the window; given with `--requests` only.
    #[arg(long = "rate-limit", value_name = "N")]
    pub rate_limit: Option<u64>,
}

/// Arguments for `mn contradictions '<json>'`: claims as JSON. Passed to
/// `crate::contradictions::run` at dispatch.
#[derive(Debug, Args)]
pub struct ContradictionsArgs {
    /// Claims JSON: a bare array of `{id, text}` objects, or an object with
    /// a `claims` array, optionally naming `keep_id` and `drop_id` for one
    /// human resolution. Explicit `--claims` wins over this argument.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Claims as JSON, as an alternative to the positional argument.
    #[arg(long, value_name = "JSON")]
    pub claims: Option<String>,
}

/// Arguments for `mn integrations`: one connector dry run. The whole call
/// may be one JSON object (`connector` plus `items`, or several under
/// `connectors`), or `--connector` and `--items` may be given explicitly.
#[derive(Debug, Args)]
pub struct IntegrationsArgs {
    /// JSON object: `{"connector": {"name": ..., "supported": ...},
    /// "items": [...]}` or `{"connectors": [...]}`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Connector as JSON: a name string or a `{"name": ..., "supported":
    /// ...}` object. A bare word is read as a name with `supported` false.
    #[arg(long, value_name = "JSON")]
    pub connector: Option<String>,
    /// Offered items as a JSON array of strings.
    #[arg(long, value_name = "JSON")]
    pub items: Option<String>,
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

/// Arguments for `mn allowlist-export '<json>'`: one tools JSON object
/// for the allowlist-export core. Passed to
/// `crate::allowlist_export::run` at dispatch.
#[derive(Debug, Args)]
pub struct AllowlistExportArgs {
    /// JSON object with a `tools` array of `{name, destructive, hint}`
    /// objects, or the bare tools array.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn custody-badges '<json>'`: one entries JSON object
/// for the custody-badges core. Passed to
/// `crate::custody_badges::run` at dispatch.
#[derive(Debug, Args)]
pub struct CustodyBadgesArgs {
    /// JSON object with an `entries` array of
    /// `{name, env_key, keyed}` objects, or one entry shape the core accepts.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn capability-receipt '<json>'`: one
/// scopes/meter/charged JSON object for the capability-receipt core.
/// Passed to `crate::capability_receipt::run` at dispatch; any
/// `token_secret` field is ignored and never echoed.
#[derive(Debug, Args)]
pub struct CapabilityReceiptArgs {
    /// JSON object with `token_scopes` (or `scopes`), `per_call_micros`,
    /// `unit` and `charged_micros`, flat or with the meter nested under
    /// `meter`. A `token_secret` field, if present, is ignored.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn sampling-gate '<json>'`: one sampling, roots or
/// elicitation request as JSON, passed to `crate::sampling_gate::run` at
/// dispatch. Absent `granted`/`elicits` read as false, so an ungranted
/// gated request is refused by name.
#[derive(Debug, Args)]
pub struct SamplingGateArgs {
    /// JSON object with `kind` (also `method`, `request` or `type`),
    /// `granted` and `elicits` booleans.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn routing-headers '<json>'`: routing header pairs plus
/// the expected method as JSON, passed to `crate::routing_headers::run` at
/// dispatch. A missing or mismatched routing header is refused by name.
#[derive(Debug, Args)]
pub struct RoutingHeadersArgs {
    /// JSON object with `headers` (pairs, `[name, value]` rows or a
    /// name-to-value map, or the routing headers given flat) and
    /// `expected_method`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn origin-validation '<json>'`: one `Origin` value plus
/// its allowlist as JSON, passed to `crate::origin_validation::run` at
/// dispatch. Matching is exact; a missing or foreign origin is refused by
/// name in the receipt.
#[derive(Debug, Args)]
pub struct OriginValidationArgs {
    /// JSON object with `origin` (a string, or null/missing for no header)
    /// and optional `allowed` array of exact origin strings.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn catalogue-probe '<json>'`: one catalogue feed outcome
/// as JSON, passed to `crate::catalogue_probe::run` at dispatch.
#[derive(Debug, Args)]
pub struct CatalogueProbeArgs {
    /// JSON object with `signed` (boolean), `reachable` (boolean) and
    /// `entries` (non-negative integer). Missing flags default to false
    /// and a missing count to 0, so an absent field is refused by name.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn catalogue-entry '<json>'`: one catalogue entry as JSON,
/// passed to `crate::catalogue_entry::run` at dispatch.
#[derive(Debug, Args)]
pub struct CatalogueEntryArgs {
    /// JSON object with `name` and `transport` strings and an optional
    /// `pinned` boolean (defaults to false).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn cliff-identity-probe '<json>'`: the probes and cliff
/// deadline as JSON, passed to `crate::cliff_identity_probe::run` at dispatch.
#[derive(Debug, Args)]
pub struct CliffIdentityProbeArgs {
    /// JSON object with `deadline_ms` (a non-negative integer) and `probes`,
    /// an array of `{repo, vault, at_ms}` objects.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn audience-kid '<json>'`: one token admission request as
/// JSON, passed to `crate::audience_kid::run` at dispatch.
#[derive(Debug, Args)]
pub struct AudienceKidArgs {
    /// JSON object with `aud`, `kid` and `revoked_seq` (flat or nested under
    /// `token`), plus `expected_aud`, optional `known_kids` and optional
    /// `revoked_seqs`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn pin-hash '<json>'`: one sync-schema definition as
/// JSON, passed to `crate::pin_hash::run` at dispatch.
#[derive(Debug, Args)]
pub struct PinHashArgs {
    /// JSON object with `name` and `schema` strings, an optional
    /// `annotations` object or array of boolean pairs, and an optional
    /// `pinned` hash to gate the freshly computed pin against.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn schema-tax '<json>'`: per-tool schema byte counts as
/// JSON, passed to `crate::schema_tax::run` at dispatch.
#[derive(Debug, Args)]
pub struct SchemaTaxArgs {
    /// JSON object with a `tools` array of `{host, schema_bytes, loaded}`
    /// objects, or the bare tools array. Loaded bytes are the tax;
    /// deferred schemas cost 0 while deferred.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn mcps-frame '<json>'`: picker rows as JSON, passed to
/// `crate::mcps_frame::run` at dispatch.
#[derive(Debug, Args)]
pub struct McpsFrameArgs {
    /// JSON object with an optional `rows` array of `{host, checked, probed}`
    /// objects. An empty or absent set names the absence instead of drawing a
    /// blank picker; only checked hosts become write targets.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn protocol-negotiation '<json>'`: a client version offer
/// as JSON, passed to `crate::protocol_negotiation::run` at dispatch.
#[derive(Debug, Args)]
pub struct ProtocolNegotiationArgs {
    /// A bare array of version strings, or an object carrying the offer under
    /// `clientVersions`, `client_versions`, `supportedVersions`,
    /// `protocolVersions`, or a single `clientVersion` / `protocolVersion`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn prompt-gating '<json>'`: surfaces and a requested
/// profile as JSON, passed to `crate::prompt_gating::run` at dispatch.
#[derive(Debug, Args)]
pub struct PromptGatingArgs {
    /// JSON object with an optional `profile` string and a `surfaces` array
    /// of `{kind, profile, body}` objects. Only surfaces whose profile exactly
    /// matches the requested one are exposed; the rest are counted and withheld.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn schema-lint '<json>'`: tool schemas across profiles as
/// JSON, passed to `crate::schema_lint::run` at dispatch.
#[derive(Debug, Args)]
pub struct SchemaLintArgs {
    /// JSON object with an optional `profiles` array of `{name, tools}`
    /// objects and an optional `destructive` array of honestly destructive
    /// tool names. Named failures are listed per tool; an empty input reports
    /// `empty` rather than a clean result.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn embed-generator '<json>'`: one embed spec as JSON.
/// Passed to `crate::embed_generator::run` at dispatch.
#[derive(Debug, Args)]
pub struct EmbedGeneratorArgs {
    /// JSON object with `transport` and `version` strings and an optional
    /// `pinned` boolean. An unpinned `stdio` spec is refused.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn staged-restore '<json>'`: one staged restore as JSON.
/// Passed to `crate::staged_restore::restore` at dispatch.
#[derive(Debug, Args)]
pub struct StagedRestoreArgs {
    /// JSON object with `store` (path-to-string map), `live` (path string),
    /// `staged` (replacement string) and `checksum` (expected FNV-1a-64 of
    /// the staged bytes; `expected_checksum` is accepted for `checksum`).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn shelf-diff '<json>'`: the shelf and wire sets as JSON.
/// Passed to `crate::shelf_diff::run` at dispatch.
#[derive(Debug, Args)]
pub struct ShelfDiffArgs {
    /// JSON object with `shelf` and `wire` sides, each an array of
    /// `[key, value]` pairs (or `{key, value}` objects) or a key-to-value
    /// map. A missing side reads as empty.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn corruption-fixture '<json>'`: a graph edge set as JSON.
/// Passed to `crate::corruption_fixture::run` at dispatch.
#[derive(Debug, Args)]
pub struct CorruptionFixtureArgs {
    /// JSON object with an `edges` array of `{from, to, kind}` objects and
    /// an optional `plant` boolean (fixture only: plants one placeholder
    /// edge before detection).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn claim-gate '<json>'`: caller-supplied lane claims.
/// Passed to `crate::claim_gate::run` at dispatch. This grades supplied
/// evidence only; it does not enforce a gate or verify a receipt.
#[derive(Debug, Args)]
pub struct ClaimGateArgs {
    /// JSON object with an optional `claims` array of
    /// `{lane, claim, gated}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn identity-denial '<json>'`: one caller-supplied principal.
/// Passed to `crate::identity_denial::run` at dispatch. No authentication is
/// performed here; the supplied facts alone decide the named verdict.
#[derive(Debug, Args)]
pub struct IdentityDenialArgs {
    /// JSON object with an optional `principal` object carrying `db_role`,
    /// `state`, `grant_present` and an optional `claimed_roles` array.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn billing-authority '<json>'`: one caller-supplied actor
/// and action. Passed to `crate::billing_authority::run` at dispatch. Nothing
/// is provisioned and no money moves; this only grades supplied evidence.
#[derive(Debug, Args)]
pub struct BillingAuthorityArgs {
    /// JSON object with an `actor` object (`role`, `key_scope`, `key_bound`)
    /// and an `action` string.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn mcp-audience '<json>'`: one caller-supplied credential
/// and target surface. Passed to `crate::mcp_audience::run` at dispatch. No
/// token is verified here; only the supplied mode and scopes are graded.
#[derive(Debug, Args)]
pub struct McpAudienceArgs {
    /// JSON object with a `credential` object (`mode`, `scopes`) and a
    /// `surface` string; the `mint` surface also needs `requested_scope`
    /// and `approver_scope`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn device-approval-receipt '<json>'`: one caller-supplied
/// approval description. Passed to `crate::device_approval_receipt::run` at
/// dispatch. Nothing is approved and no credential is minted; the receipt is
/// a checker over the supplied evidence, not proof a gate passed.
#[derive(Debug, Args)]
pub struct DeviceApprovalReceiptArgs {
    /// JSON object with an `approver` object (`guest`, `key_project`,
    /// `key_scope`, `mcp_scope`), `requested_scope`, `approver_scope` and an
    /// echoed `expires_at` string.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn credential-confinement-receipt '<json>'`: one caller-
/// supplied credential and set of lanes. Passed to
/// `crate::credential_confinement_receipt::run` at dispatch. No principal is
/// resolved and no request is served; the receipt grades supplied evidence.
#[derive(Debug, Args)]
pub struct CredentialConfinementReceiptArgs {
    /// JSON object with `key_project` and `key_scope` (each string or null)
    /// and a `lanes` array of `{id, project_id, write}` objects.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn scim-org-scope-receipt '<json>'`: caller-supplied token
/// rows and org ids. Passed to `crate::scim_org_scope_receipt::run` at
/// dispatch. No token is verified and no directory is read; the receipt
/// grades supplied evidence by named reason.
#[derive(Debug, Args)]
pub struct ScimOrgScopeReceiptArgs {
    /// JSON object with `presented_digest`, `token_rows`,
    /// `deployment_digest`, `deployment_org`, `org_ids`, `operation` and
    /// `target_org`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn session-pk-receipt '<json>'`: caller-supplied stored rows
/// and one report. Passed to `crate::session_pk_receipt::run` at dispatch.
/// Nothing is persisted and no migration runs; the receipt grades supplied
/// evidence by named outcome.
#[derive(Debug, Args)]
pub struct SessionPkReceiptArgs {
    /// JSON object with a `rows` array of `{org, id, owner}` objects and a
    /// `report` object with the same three fields.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn paid-window-receipt '<json>'`: one caller-supplied mandate
/// and action. Passed to `crate::paid_window_receipt::run` at dispatch. This
/// grades supplied evidence only; it is not cloud enforcement and not proof a
/// gate passed, and it moves no money.
#[derive(Debug, Args)]
pub struct PaidWindowReceiptArgs {
    /// JSON object with a `mandate` object (`status`, `window_open`,
    /// `date_present`) and an `action` string (`read`, `write`, `sync_bytes`
    /// or `seat`), plus `seats_claimed` and `free_seat_floor` for a `seat` action.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn audit-dual-write-receipt '<json>'`: caller-supplied
/// mutation rows. Passed to `crate::audit_dual_write_receipt::run` at dispatch.
/// No audit row is written and no sink is reached; the receipt grades supplied
/// evidence, not cloud enforcement or proof a gate passed.
#[derive(Debug, Args)]
pub struct AuditDualWriteReceiptArgs {
    /// JSON object with a `mutations` array of `{lane, db_row_written, in_tx,
    /// export_queued, actor_is_caller, rows_affected, sink_enabled,
    /// drops_counted, hand_rolled, metadata_has_secret}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn money-leak-receipt '<json>'`: caller-supplied ledger
/// events. Passed to `crate::money_leak_receipt::run` at dispatch. No balance is
/// granted and no wallet is debited; the receipt grades supplied evidence, not
/// cloud enforcement or proof a gate passed.
#[derive(Debug, Args)]
pub struct MoneyLeakReceiptArgs {
    /// JSON object with `applied_period_keys` and `applied_event_refs` string
    /// arrays and an `events` array of `{kind, key}` rows with optional
    /// `payment_id`, welcome flags, amount fields and `state`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn erasure-receipt '<json>'`: one caller-supplied purge plan.
/// Passed to `crate::erasure_receipt::run` at dispatch. Nothing is erased or
/// retained; the receipt grades supplied evidence, not cloud enforcement or
/// proof a gate passed.
#[derive(Debug, Args)]
pub struct ErasureReceiptArgs {
    /// JSON object with a `plan` object (`subject_hash`, `certificate_digest`,
    /// `backup_boundary`, `has_raw_identifier`, `has_reason_text`,
    /// `tombstone_present`) and a `lanes` array of `{lane, action,
    /// records_estimate, measured, label_claims_purged}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn host-fixture-gate '<json>'`: caller-supplied host fixtures.
/// Passed to `crate::host_fixture_gate::run` at dispatch. This is a bounded
/// admissibility check, NOT the full multi-host pilot proof; no host is run.
#[derive(Debug, Args)]
pub struct HostFixtureGateArgs {
    /// JSON object with a `fixtures` array of `{host, evidence_date, result}`
    /// rows, or a bare array of such rows or of `[host, evidence_date, result]`
    /// triples. An empty or missing date is reported as an undated refusal.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn docker-import-plan '<json>'`: one tools manifest as
/// JSON. Passed to `crate::docker_import_plan::run` at dispatch.
#[derive(Debug, Args)]
pub struct DockerImportPlanArgs {
    /// JSON object with `image` and `digest` strings and a `tools` array of
    /// strings. A digest pinned to exactly 64 hex characters (optionally
    /// `sha256:`-prefixed) plans; anything else is refused by name.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn streaming-retry '<json>'`: one reported streaming
/// attempt as JSON. Converted to `crate::streaming_retry::Value` at dispatch.
#[derive(Debug, Args)]
pub struct StreamingRetryArgs {
    /// JSON object with an `attempt` string (one of `connect_error`,
    /// `auth_error`, `pre_delta_error`, `post_delta_error`, `success`),
    /// an optional `retries_used` unsigned integer (absent means 0) and
    /// an optional `error` string.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn remembered-grants '<json>'`: remembered grants and
/// one concrete call as JSON. Passed to `crate::remembered_grants::run`
/// at dispatch.
#[derive(Debug, Args)]
pub struct RememberedGrantsArgs {
    /// JSON object with a `pattern` string, a `tier` unsigned integer,
    /// a `now_ms` unsigned integer (or its `now` alias) and a `grants`
    /// array of `{pattern, tier, expires_at_ms, revoked}` objects.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn proposals-wall '<json>'`: one memory write as JSON.
/// Passed to `crate::proposals_wall::run` at dispatch.
#[derive(Debug, Args)]
pub struct ProposalsWallArgs {
    /// JSON object with a `path` of `direct` or `proposed` and a `facts`
    /// array of `{text, expiry}` objects (or `[text, expiry]` pairs, or
    /// bare strings).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn frame-scheduling '<json>'`: dirty-region marks as JSON.
/// Converted to `crate::frame_scheduling::Value` at dispatch.
#[derive(Debug, Args)]
pub struct FrameSchedulingArgs {
    /// JSON object with a `marks` array of region name strings (`dirty` and
    /// `regions` are accepted as aliases), or the bare marks array. Marks
    /// apply in order, duplicates coalesce, then one frame is drawn.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn plain-mode '<json>'`: lines to render as JSON. Passed
/// to `crate::plain_mode::run` at dispatch.
#[derive(Debug, Args)]
pub struct PlainModeArgs {
    /// JSON object with a required `lines` array of strings and an optional
    /// `plain` boolean (default `true`). In plain mode every decorative
    /// drawing glyph becomes a space, one per glyph.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tool-discovery '<json>'`: candidate tools and a query
/// as JSON. Passed to `crate::tool_discovery::run` at dispatch.
#[derive(Debug, Args)]
pub struct ToolDiscoveryArgs {
    /// JSON object with a `tools` array of `{name, schema_bytes}` objects
    /// and an optional `query` string. Tools matching every query term load
    /// their schema; the rest stay deferred and their bytes are the saving.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn metrics-programme '<json>'`: one cohort as JSON.
/// Passed to `crate::metrics_programme::run` at dispatch.
#[derive(Debug, Args)]
pub struct MetricsProgrammeArgs {
    /// JSON object with `cac_micros`, `ltv_micros` and `customers` integers.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn pilot-programme '<json>'`: pilot rows as JSON.
/// Passed to `crate::pilot_programme::run` at dispatch.
#[derive(Debug, Args)]
pub struct PilotProgrammeArgs {
    /// JSON object with a `pilots` array of `{id, qualified, succeeded}`
    /// objects (or a bare pilots array of `[id, qualified, succeeded]` triples).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn services-delivery '<json>'`: engagements as JSON.
/// Passed to `crate::services_delivery::run` at dispatch.
#[derive(Debug, Args)]
pub struct ServicesDeliveryArgs {
    /// JSON object with an `engagements` array of `{client, hours, converted}`
    /// objects.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn governance-addon '<json>'`: pilot teams as JSON.
/// Passed to `crate::governance_addon::run` at dispatch.
#[derive(Debug, Args)]
pub struct GovernanceAddonArgs {
    /// JSON object with a `teams` array of `{id, attached}` objects (or
    /// `[id, attached]` pairs), or the bare teams array. A missing array
    /// is an empty pilot set: denominator zero, rate null.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn sponsored-packs '<json>'`: cohorts as JSON. Passed to
/// `crate::sponsored_packs::run` at dispatch.
#[derive(Debug, Args)]
pub struct SponsoredPacksArgs {
    /// JSON object with a `cohorts` array of `{pack, prepaid, settled}`
    /// objects, or the bare cohorts array. A missing array is an empty
    /// cohort set, which kills the lane.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn http-fallback '<json>'`: one entry as JSON with `kind`,
/// `transport` and `scope` strings. Passed to `crate::http_fallback::run`
/// at dispatch.
#[derive(Debug, Args)]
pub struct HttpFallbackArgs {
    /// JSON object with `kind`, `transport` (`stdio` or `http`) and `scope`
    /// (`local`, `project` or `user`) strings.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn stdio-only '<json>'`: one admission check as JSON with a
/// `transport` string and an optional `trust_flag` boolean. Passed to
/// `crate::stdio_only::run` at dispatch.
#[derive(Debug, Args)]
pub struct StdioOnlyArgs {
    /// JSON object with a `transport` string and an optional `trust_flag`
    /// boolean; the flag never grants trust.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn project-template '<json>'`: one template or shadow call
/// as JSON with `scope`, `server` and `argv`. Passed to
/// `crate::project_template::run` at dispatch.
#[derive(Debug, Args)]
pub struct ProjectTemplateArgs {
    /// JSON object with `scope` (`project` or `global`), `server` and `argv`
    /// array for a template, or `project` and `global` booleans for a shadow
    /// check.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn comparison-pages '<json>'`: comparison rows as JSON.
/// Passed to `crate::comparison_pages::run` at dispatch.
#[derive(Debug, Args)]
pub struct ComparisonPagesArgs {
    /// Rows as a JSON array of `{topic, winner, loser, evidence, dated}`
    /// objects, or an object with a `rows` array. Only dated rows render
    /// as fact; undated rows are named as gaps.
    #[arg(value_name = "JSON")]
    pub rows: String,
}

/// Arguments for `mn temporal-rectangle '<json>'`: one bi-temporal
/// rectangle operation as JSON. Passed to `crate::temporal_rectangle::run`
/// at dispatch.
#[derive(Debug, Args)]
pub struct TemporalRectangleArgs {
    /// JSON object with an `op`: `contains` with `rect`, `valid` and
    /// `known`, or `intersect` with `a` and `b` rectangle objects.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn shadow-git '<json>'`: one shadow checkpoint
/// operation as JSON. Passed to `crate::shadow_git::run` at dispatch.
#[derive(Debug, Args)]
pub struct ShadowGitArgs {
    /// JSON object with an `op`: `snapshot` with a `files` map, or
    /// `restore` with a `checkpoint` (or `files`) map and a `live` map.
    /// File bytes are strings or arrays of byte integers.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn permission-retrieval '<json>'`: retrievable docs plus
/// the allowed owners as JSON. Passed to
/// `crate::permission_retrieval::run` at dispatch.
#[derive(Debug, Args)]
pub struct PermissionRetrievalArgs {
    /// JSON object with a `docs` array of `{id, owner, embedding}` objects
    /// and an `allowed_owners` array of owner strings. An omitted
    /// allowlist allows nobody; denied docs are counted only, never named.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn zk-lane-matrix '<json>'`: one lane matrix as JSON.
/// Passed to `crate::zk_lane_matrix::run` at dispatch.
#[derive(Debug, Args)]
pub struct ZkLaneMatrixArgs {
    /// JSON object with a `lanes` array of `{name, plaintext,
    /// claimed_private}` objects, or the bare lanes array. Both booleans
    /// are required on every lane.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn price-notice '<json>'`: one announced price change as
/// JSON. Passed to `crate::price_notice::run` at dispatch.
#[derive(Debug, Args)]
pub struct PriceNoticeArgs {
    /// JSON object with `announced_at_ms`, `effective_at_ms` and
    /// `grandfathers_existing`, flat or nested under `change`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tax-breakup '<json>'`: one displayed breakup as JSON.
/// Passed to `crate::tax_breakup::run` at dispatch.
#[derive(Debug, Args)]
pub struct TaxBreakupArgs {
    /// JSON object with a `lines` array of `{base_micros, tax_micros}` rows
    /// and `displayed_total_micros`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn update-policy '<json>'`: one release-update policy as
/// JSON. Passed to `crate::update_policy::run` at dispatch.
#[derive(Debug, Args)]
pub struct UpdatePolicyArgs {
    /// JSON object with an `available` array of version strings, plus optional
    /// `auto_apply`, `pinned` (or `pin_version`) and `channel`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn team-completeness '<json>'`: surface trim records or one
/// conflict pair as JSON. Passed to `crate::team_completeness::run` at dispatch.
#[derive(Debug, Args)]
pub struct TeamCompletenessArgs {
    /// JSON object with a `surfaces` array of `{surface, shown, trimmed}`
    /// records (or a bare records array), or a conflict pair as
    /// `{"conflict": {"a": "...", "b": "..."}}` / flat `{"a": ..., "b": ...}`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn cost-autopilot '<json>'`: pilot tasks as JSON. Passed to
/// `crate::cost_autopilot::run` at dispatch.
#[derive(Debug, Args)]
pub struct CostAutopilotArgs {
    /// JSON object with a `tasks` array of `{task, baseline_micros,
    /// autopilot_micros}` entries, or the bare tasks array.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn push-approvals '<json>'`: one approval packet as JSON.
/// Passed to `crate::push_approvals::run` at dispatch.
#[derive(Debug, Args)]
pub struct PushApprovalsArgs {
    /// JSON object: `{"packet": {"text": "...", "expires_at_ms": N},
    /// "approved_hash": "...", "now_ms": N}`, or the same fields flat at the
    /// top level (`hash` is accepted for `approved_hash`).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn dual-harness '<json>'`: harness rows as JSON matching
/// the dual-harness core: a bare array of harness entries, or an object with
/// a `harnesses` array. Each entry carries `kind`, `listed` and optional `env`.
#[derive(Debug, Args)]
pub struct DualHarnessArgs {
    /// Harnesses JSON: an array of `{kind, listed, env}` entries, or an
    /// object with a `harnesses` array.
    #[arg(value_name = "JSON")]
    pub harnesses: String,
}

/// Arguments for `mn enabled-emission`: one emission request as a JSON
/// object with `kind`, `enabled`, `timeout_ms` (alias `timeout`) and
/// `direct`, or the same fields as explicit flags. Explicit flags win over
/// the positional object.
#[derive(Debug, Args)]
pub struct EnabledEmissionArgs {
    /// Whole call as one JSON object: `{"kind": "...", "enabled": true,
    /// "timeout_ms": 1500, "direct": true}`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// The kind being emitted; required unless the JSON object carries one.
    #[arg(long, value_name = "KIND")]
    pub kind: Option<String>,
    /// Whether the kind is enabled, as given (`true` or `false`).
    #[arg(long, value_name = "BOOL")]
    pub enabled: Option<String>,
    /// Timeout in milliseconds, emitted exactly as given (including 0).
    #[arg(long = "timeout-ms", alias = "timeout", value_name = "MS")]
    pub timeout_ms: Option<String>,
    /// Whether the kind registers directly; omitted reads as snippet-only.
    #[arg(long, value_name = "BOOL")]
    pub direct: Option<String>,
}

/// Arguments for `mn v2-fields '<json>'`: one fields JSON object for the
/// V2 fields core: `timeout_ms`, `protocol`, `cwd`, `disabled` strings and
/// `env_refs` entries.
#[derive(Debug, Args)]
pub struct V2FieldsArgs {
    /// Fields JSON object with `timeout_ms`, `protocol`, `cwd`, `disabled`
    /// and `env_refs`.
    #[arg(value_name = "JSON")]
    pub fields: String,
}

/// Arguments for `mn timeout-policy`: one policy request as a JSON object
/// with `startup_timeout_ms` (alias `startup`), `call_timeout_ms` (alias
/// `call`), `read_only`, `mutating` and `approval`, or the same fields as
/// explicit flags. Explicit flags win over the positional object.
#[derive(Debug, Args)]
pub struct TimeoutPolicyArgs {
    /// Whole call as one JSON object: `{"startup_timeout_ms": 30000,
    /// "call_timeout_ms": 300000, "read_only": true, "mutating": ["write"]}`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Startup timeout in milliseconds; refused when zero.
    #[arg(long = "startup-ms", alias = "startup", value_name = "MS")]
    pub startup_timeout_ms: Option<String>,
    /// Per-call timeout in milliseconds; refused when zero.
    #[arg(long = "call-ms", alias = "call", value_name = "MS")]
    pub call_timeout_ms: Option<String>,
    /// Read-only mode (`true` or `false`); omitted defaults to read-only.
    #[arg(long = "read-only", value_name = "BOOL")]
    pub read_only: Option<String>,
    /// Mutating tool names as a JSON array of strings.
    #[arg(long, value_name = "JSON")]
    pub mutating: Option<String>,
    /// Approval: `read-only` or `writes`; required for a writable policy.
    #[arg(long, value_name = "APPROVAL")]
    pub approval: Option<String>,
}

/// Arguments for `mn governed-defaults '<json>'`: one JSON object with
/// `advertised` and `callable` string arrays. Passed to
/// `crate::governed_defaults::run` at dispatch.
#[derive(Debug, Args)]
pub struct GovernedDefaultsArgs {
    /// JSON object with `advertised` and `callable` arrays of default names.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn health-tiers '<json>'`: one probe JSON object plus
/// `now_ms`. Passed to `crate::health_tiers::run` at dispatch.
#[derive(Debug, Args)]
pub struct HealthTiersArgs {
    /// JSON object with probe fields (`registered`, `server_up`, `launched`,
    /// `call_ok`, `tools`, `at_ms`) plus `now_ms`, or a nested `probe` object.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tool-browser '<json>'`: one tools JSON object. Passed
/// to `crate::tool_browser::run` at dispatch.
#[derive(Debug, Args)]
pub struct ToolBrowserArgs {
    /// JSON object with a `tools` array of
    /// `{name, title, has_output_schema, hints, advertised, spawned}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn nested-instructions '<json>'`: one docs JSON object.
/// Passed to `crate::nested_instructions::run` at dispatch.
#[derive(Debug, Args)]
pub struct NestedInstructionsArgs {
    /// JSON object with a `docs` array of `{path, body}` entries (or
    /// `[path, body]` pairs), plus optional `cap_bytes`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn trust-ops '<json>'`: one controls JSON object. Passed
/// to `crate::trust_ops::run` at dispatch.
#[derive(Debug, Args)]
pub struct TrustOpsArgs {
    /// JSON object with a `controls` array of `{id, evidence,
    /// reviewed_at_ms}` rows, or the bare controls array.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn review-bots '<json>'`: one findings JSON object.
/// Passed to `crate::review_bots::run` at dispatch.
#[derive(Debug, Args)]
pub struct ReviewBotsArgs {
    /// JSON object with a `findings` array of `{file, claim,
    /// trim_receipt}` rows, `[file, claim, trim_receipt]` triples, or
    /// `[head, trim_receipt]` pairs.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn team-routing-check`: tenant key plus teams as JSON,
/// or the same as explicit flags. Passed to
/// `crate::team_routing_check::run` at dispatch; explicit flags win over
/// the positional object.
#[derive(Debug, Args)]
pub struct TeamRoutingCheckArgs {
    /// JSON object with a `tenant_key` string and an optional `teams`
    /// array of strings.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Tenant routing key to grade for team-vs-team isolation.
    #[arg(long = "tenant-key", value_name = "KEY")]
    pub tenant_key: Option<String>,
    /// Teams as a JSON array of strings.
    #[arg(long, value_name = "JSON")]
    pub teams: Option<String>,
}

/// Arguments for `mn help-discovery`: help rows plus an optional query
/// and `all` flag as JSON, or the same as explicit flags. Passed to
/// `crate::help_discovery::run` at dispatch; explicit flags win over the
/// positional object.
#[derive(Debug, Args)]
pub struct HelpDiscoveryArgs {
    /// JSON object with a `rows` array of `{verb, group, hidden,
    /// keywords}` rows, plus optional `q` and `all`.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Help rows as a JSON array.
    #[arg(long, value_name = "JSON")]
    pub rows: Option<String>,
    /// Keyword query over the rows.
    #[arg(long, value_name = "QUERY")]
    pub q: Option<String>,
    /// Include hidden rows in the listing and search.
    #[arg(long)]
    pub all: bool,
}

/// Arguments for `mn input-editing`: line text plus op/ops as JSON, or
/// the same as explicit flags. Passed to `crate::input_editing::run` at
/// dispatch; explicit flags win over the positional object.
#[derive(Debug, Args)]
pub struct InputEditingArgs {
    /// JSON object with a `text` string, optional `cursor` and `killed`,
    /// and an `op` string or an `ops` array of strings.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Initial line text.
    #[arg(long, value_name = "TEXT")]
    pub text: Option<String>,
    /// Cursor as a byte offset into the text.
    #[arg(long, value_name = "BYTE")]
    pub cursor: Option<u64>,
    /// Initial kill buffer.
    #[arg(long, value_name = "TEXT")]
    pub killed: Option<String>,
    /// One operation: `word_left`, `word_right`, `kill_word`, `yank` or
    /// `undo`.
    #[arg(long, value_name = "OP")]
    pub op: Option<String>,
    /// Operations as a JSON array of strings, applied in order.
    #[arg(long, value_name = "JSON")]
    pub ops: Option<String>,
}

/// Arguments for `mn presence-verify`: registry listings as JSON, or the
/// same as an explicit `--listings` flag. Passed to
/// `crate::presence_verify::run` at dispatch; explicit flags win over the
/// positional object.
#[derive(Debug, Args)]
pub struct PresenceVerifyArgs {
    /// JSON object with a `listings` array of `{name, detail_live}` rows.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Listings as a JSON array of `{name, detail_live}` rows.
    #[arg(long, value_name = "JSON")]
    pub listings: Option<String>,
}

/// Arguments for `mn plan-mode`: the plan gate as JSON, or the same as
/// explicit flags. Passed to `crate::plan_mode::run` at dispatch (where
/// `op` is read as `action`); explicit flags win over the positional
/// object.
#[derive(Debug, Args)]
pub struct PlanModeArgs {
    /// JSON object with an `op`/`action` (`enter_plan`, `transition` or
    /// `may_write`), a `mode`/`current` string and an `approved` boolean.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// One operation: `enter_plan`, `transition` or `may_write`.
    #[arg(long, value_name = "OP")]
    pub op: Option<String>,
    /// Alias of `--op`, read by the core as its `action` field.
    #[arg(long, value_name = "ACTION")]
    pub action: Option<String>,
    /// Current mode: `plan` or `build`; unknown words settle in Plan.
    #[arg(long, value_name = "MODE")]
    pub mode: Option<String>,
    /// Current mode as an alias field for the core.
    #[arg(long, value_name = "MODE")]
    pub current: Option<String>,
    /// Whether the plan was approved; only `true` opens Plan -> Build.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub approved: Option<bool>,
}

/// Arguments for `mn replay-pieces`: settled piece lines as JSON, or the
/// same as an explicit `--lines` flag. Passed to
/// `crate::replay_pieces::run` at dispatch; explicit flags win over the
/// positional object.
#[derive(Debug, Args)]
pub struct ReplayPiecesArgs {
    /// JSON object with a `lines` array of `id|kind|text` strings.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Piece lines as a JSON array of `id|kind|text` strings.
    #[arg(long, value_name = "JSON")]
    pub lines: Option<String>,
}

/// Arguments for `mn policy-decide '<json>'`: one consent decision as
/// JSON. Passed to `crate::policy_decide::decide` at dispatch.
#[derive(Debug, Args)]
pub struct PolicyDecideArgs {
    /// JSON object with `tier` (`T0`..`T3`, or its wire word), `mode`
    /// (`ask`, `plan`, `build`, `debug` or `review`) and `autonomy`
    /// (`ask`, `accept-edits` or `auto`) strings. An unknown or missing
    /// tier fails closed to `T0`; an unknown mode to `ask` and an unknown
    /// autonomy to `ask`, so nothing is waived on a guess.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn context-loader '<json>'`: context files as JSON.
/// Passed to `crate::context_loader::run` at dispatch.
#[derive(Debug, Args)]
pub struct ContextLoaderArgs {
    /// JSON object with a `files` array of `{path, content}` objects (or
    /// `[path, content]` pairs). Files are ordered root first by path
    /// depth with provenance named per piece; a missing or empty `files`
    /// is an honest empty load.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn settled-evidence '<json>'`: settled ids as JSON.
/// Converted to `crate::settled_evidence::Value` at dispatch.
#[derive(Debug, Args)]
pub struct SettledEvidenceArgs {
    /// JSON object with optional `tool_ids`, `vault_ids` and `dropped`
    /// string arrays, plus an optional `known` string array. Without
    /// `known`, resolvability is reported as unknown (`null`).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn graph-query '<json>'`: graph rows as JSON.
/// Converted to `crate::graph_query::Value` at dispatch.
#[derive(Debug, Args)]
pub struct GraphQueryArgs {
    /// JSON object with a `rows` array of `{term, precision, witness}`
    /// objects, an optional `floor` (or `precision_floor`) string, an
    /// optional unsigned `cap`, and an optional `revision` string.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn remedy-table`: one error code resolved against a
/// remedy table, as JSON. Passed to `crate::remedy_table::run` at dispatch;
/// explicit `--code`/`--table` win over the positional object.
#[derive(Debug, Args)]
pub struct RemedyTableArgs {
    /// Whole call as one JSON object: `{"code": "...", "table": [{...}, ...]}`
    /// or `{"code": "...", "remedy": {...}}`. Explicit `--code` and
    /// `--table` win over this object.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Error code to resolve, e.g. `MN_VAULT_LOCKED`. An unknown code is
    /// refused by name; there is no generic fallback row.
    #[arg(long, value_name = "CODE")]
    pub code: Option<String>,
    /// Remedy table as a JSON array of `{code, cause, fix, run}` objects.
    #[arg(long, value_name = "JSON")]
    pub table: Option<String>,
}

/// Arguments for `mn sandbox-corpus`: recorded spawns audited for
/// confinement, as JSON. Passed to `crate::sandbox_corpus::run` at
/// dispatch; explicit `--spawns` wins over the positional argument.
#[derive(Debug, Args)]
pub struct SandboxCorpusArgs {
    /// Whole call as one JSON object: `{"spawns": [{...}, ...]}`, or the
    /// bare spawns array. Explicit `--spawns` wins over this argument.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Spawns as a JSON array of `{path, confined, env}` objects. `env` is
    /// an optional array of `KEY=value` strings; a missing `confined` is
    /// refused, never assumed.
    #[arg(long, value_name = "JSON")]
    pub spawns: Option<String>,
}

/// Arguments for `mn startup-trace`: measured startup segments checked
/// against fixture-named budgets, as JSON. Passed to
/// `crate::startup_trace::run` at dispatch; explicit `--segments` and
/// `--budgets` win over the positional object.
#[derive(Debug, Args)]
pub struct StartupTraceArgs {
    /// Whole call as one JSON object: `{"segments": [{"name": "...",
    /// "ms": N}], "budgets": [{"name": "...", "budget_ms": N}]}`.
    /// Explicit `--segments` and `--budgets` win over this object.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Segments as a JSON array of `{name, ms}` objects.
    #[arg(long, value_name = "JSON")]
    pub segments: Option<String>,
    /// Budgets as a JSON array of `{name, budget_ms}` objects, or a
    /// name-to-ms object. A segment with no named budget is reported
    /// unbudgeted; a budget is never invented.
    #[arg(long, value_name = "JSON")]
    pub budgets: Option<String>,
}

/// Arguments for `mn provider-plans '<json>'`: one provider plus the plans
/// obtained for every known provider, as JSON. Passed to
/// `crate::provider_plans::run` at dispatch.
#[derive(Debug, Args)]
pub struct ProviderPlansArgs {
    /// JSON object with `provider` (the exact provider id to select) and
    /// `plans`, an array of `{provider, endpoint, allowance_calls}` objects.
    /// Only plans whose `provider` matches exactly are returned; an unknown
    /// provider yields an empty list and a `null` usage endpoint.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn model-stamp '<json>'`: a stamped pair plus the model
/// and prices now in effect, as JSON. Passed to `crate::model_stamp::run`
/// at dispatch.
#[derive(Debug, Args)]
pub struct ModelStampArgs {
    /// JSON object with `stamped` and `current` stamp objects, each
    /// `{model, input_micros, output_micros}`. An exact match passes; any
    /// drifted field is named in the receipt with a restamp required.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn decision-point '<json>'`: one consent tier plus an
/// autonomy word, as JSON. Adapted to `crate::decision_point::run` at
/// dispatch.
#[derive(Debug, Args)]
pub struct DecisionPointArgs {
    /// JSON object with `tier` (a number, `0`..=`3`) and `autonomy`
    /// (`ask`, `accept-edits`/`accept` or `auto`). An unknown tier or
    /// autonomy word fails closed to `deny`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn focus-contract '<json>'`: width and footer entries
/// as JSON. Converted to `crate::focus_contract::Value` at dispatch.
#[derive(Debug, Args)]
pub struct FocusContractArgs {
    /// JSON object with an unsigned `width` and an optional `footers`
    /// array of `{key, label, works}` objects. Below 88 columns the rail
    /// is not drawn, so focus must not move into it; a footer whose label
    /// claims a key that does not work is flagged by name.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn pty-budget '<json>'`: typed waits and one cumulative
/// budget as JSON. Converted to `crate::pty_budget::Value` at dispatch.
#[derive(Debug, Args)]
pub struct PtyBudgetArgs {
    /// JSON object with a required unsigned `budget_ms` and a `waits`
    /// array of `{needle, appeared_after_ms}` objects. The cumulative
    /// elapsed time is judged against the one budget; silence is never
    /// a pass.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn logs-pipeline '<json>'`: log lines as JSON. Passed
/// to `crate::logs_pipeline::run` at dispatch.
#[derive(Debug, Args)]
pub struct LogsPipelineArgs {
    /// JSON object with a `lines` array of strings (a `line`/`text`
    /// string, a bare array, or a bare string are also accepted).
    /// Shaped secrets are replaced and absolute paths relativized.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tool-class '<json>'`: one tool-class JSON object.
/// Passed to `crate::tool_class::run` at dispatch.
#[derive(Debug, Args)]
pub struct ToolClassArgs {
    /// JSON object with a `tool` string (or a `tools` array, or a `class`
    /// string) and an optional `elevated` boolean; a destructive tool is
    /// unreachable without elevation.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn tail-checkpoint '<json>'`: one tail-checkpoint JSON
/// object. Passed to `crate::tail_checkpoint::run` at dispatch.
#[derive(Debug, Args)]
pub struct TailCheckpointArgs {
    /// JSON object with an `op` (`checkpoint` or `verify`), an `events`
    /// array of strings and a `secret` string; verify also carries the
    /// `checkpoint` object sealed earlier.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn delegation-doors '<json>'`: one delegation-door JSON
/// object. Passed to `crate::delegation_doors::run` at dispatch.
#[derive(Debug, Args)]
pub struct DelegationDoorsArgs {
    /// JSON object with a `door` string (`model`, `tui` or `headless`) and
    /// an optional `write` string; only `commit_slice` may persist.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn worktree-spawn '<json>'`: one spawn request as
/// JSON. Passed to `crate::worktree_spawn::run` at dispatch.
#[derive(Debug, Args)]
pub struct WorktreeSpawnArgs {
    /// JSON object with `worker` and `path` strings and a `create_ok`
    /// boolean. A missing or non-boolean `create_ok` fails closed to a
    /// refusal; only a really-created worktree is claimed.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn permission-class '<json>'`: one tool classification
/// or screen audit as JSON. Passed to `crate::permission_class::run`.
#[derive(Debug, Args)]
pub struct PermissionClassArgs {
    /// JSON object with a `tool` string (optionally a `label` to audit),
    /// or a `rows` array of `[tool, label]` pairs screened against the
    /// same classification table. Unknown tools classify as `write`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn hook-matcher '<json>'`: one hook decision as JSON.
/// Converted to `crate::hook_matcher::Value` at dispatch.
#[derive(Debug, Args)]
pub struct HookMatcherArgs {
    /// JSON object with `event` and `payload` strings and an optional
    /// `hooks` array of `{event, matcher, verdict}` objects. A malformed
    /// verdict denies fail-closed.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn repomap-packing '<json>'`: one packing JSON object.
/// Passed to `crate::repomap_packing::run` at dispatch.
#[derive(Debug, Args)]
pub struct RepomapPackingArgs {
    /// JSON object with a `syms` (or `symbols`) array of
    /// `{name, mentions, in_chat, common_definer, bytes}` rows, a
    /// `budget` (or `budget_bytes`) integer, and optional `map_enabled`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn session-lifecycle '<json>'`: one lifecycle JSON
/// object. Passed to `crate::session_lifecycle::run` at dispatch.
#[derive(Debug, Args)]
pub struct SessionLifecycleArgs {
    /// JSON object with an `op` (or `action`) string, plus a `session`
    /// object (`id`/`name` and `turns`) for continue/fork or a `lines`
    /// array for a lenient load; a flat `id` with `turns` is also taken.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn steering '<json>'`: one steering JSON object.
/// Passed to `crate::steering::run` at dispatch.
#[derive(Debug, Args)]
pub struct SteeringArgs {
    /// JSON object with optional `current_mode`, a `pending` array of
    /// steers to enqueue, a `staged` array of modes to stage, and a
    /// `boundary` boolean; an `ops` array of
    /// `{"op": "enqueue"|"stage"|"boundary", ...}` entries is also taken.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn mission-board '<json>'`: work items as JSON. Passed to
/// `crate::mission_board::run` at dispatch.
#[derive(Debug, Args)]
pub struct MissionBoardArgs {
    /// Items JSON: an array of `{id, state, needs_human}` objects, or an
    /// object with an `items` array. An item needing a human is always in
    /// the `needs_you` lane; counts reconcile to the total.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn pinned-packs '<json>'`: one pinned-pack JSON object.
/// Passed to `crate::pinned_packs::run` at dispatch.
#[derive(Debug, Args)]
pub struct PinnedPacksArgs {
    /// JSON object with a `pin` string, an `items` array of strings kept in
    /// the pinned output, and a `trimmed` array of strings cut from it;
    /// every trimmed entry is named in the receipt. A blank pin is refused.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn performance-leagues '<json>'`: one league bundle as
/// JSON. Converted to `crate::performance_leagues::Value` at dispatch.
#[derive(Debug, Args)]
pub struct PerformanceLeaguesArgs {
    /// JSON object with an unsigned-integer `entrants` count and a
    /// `report_hash` string, or an `entries` array whose length is the
    /// entrant count. At least three entrants and a present hash is live.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn gtm-programmes`: GTM programmes plus `now_ms` as JSON.
/// Passed to `crate::gtm_programmes::run_json` at dispatch. Explicit
/// `--programmes` / `--now-ms` win over the positional object.
#[derive(Debug, Args)]
pub struct GtmProgrammesArgs {
    /// JSON object with a `programmes` array of
    /// `{id, artefact, cadence_days, last_run_ms}` rows plus optional
    /// `now_ms`; a bare programmes array is also accepted.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Programmes as a JSON array of programme rows.
    #[arg(long, value_name = "JSON")]
    pub programmes: Option<String>,
    /// Clock reading in milliseconds to evaluate cadence against.
    #[arg(long = "now-ms", value_name = "MS")]
    pub now_ms: Option<u64>,
}

/// Arguments for `mn oss-boundary`: lines plus forbidden tokens as JSON.
/// Passed to `crate::oss_boundary::run` at dispatch. Explicit `--lines` /
/// `--forbidden` win over the positional object.
#[derive(Debug, Args)]
pub struct OssBoundaryArgs {
    /// JSON object with `lines` and `forbidden` string arrays.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Lines to scan as a JSON array of strings.
    #[arg(long, value_name = "JSON")]
    pub lines: Option<String>,
    /// Forbidden boundary tokens as a JSON array of strings.
    #[arg(long, value_name = "JSON")]
    pub forbidden: Option<String>,
}

/// Arguments for `mn procurement-kit`: questionnaire answers as JSON.
/// Passed to `crate::procurement_kit::run` at dispatch. Explicit
/// `--answers` wins over the positional object.
#[derive(Debug, Args)]
pub struct ProcurementKitArgs {
    /// JSON object with an `answers` array of
    /// `{question, evidence, dated}` rows; a bare answers array is also
    /// accepted.
    #[arg(value_name = "JSON")]
    pub input: Option<String>,
    /// Answers as a JSON array of answer rows.
    #[arg(long, value_name = "JSON")]
    pub answers: Option<String>,
}

/// Arguments for `mn shared-dreaming '<json>'`: fleet dream proposals as
/// JSON. Passed to `crate::shared_dreaming_fleet::run` at dispatch.
#[derive(Debug, Args)]
pub struct SharedDreamingArgs {
    /// JSON object with a `proposals` array of `{id, content, origin}` rows
    /// (or a bare array); identical content folds, nothing is auto-approved.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn vault-inheritance '<json>'`: one vault transfer as
/// JSON. Passed to `crate::vault_inheritance::run` at dispatch.
#[derive(Debug, Args)]
pub struct VaultInheritanceArgs {
    /// JSON object with a `transfer` (`from`, `to`, `at_ms`, optional
    /// `vetoed`) or those fields flat, plus `now_ms`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn graph-time-machine '<json>'`: an as-of graph query as
/// JSON. Passed to `crate::graph_time_machine::run` at dispatch.
#[derive(Debug, Args)]
pub struct GraphTimeMachineArgs {
    /// JSON object with `at_ms` and a `snapshots` array of
    /// `{at_ms, state}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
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

    /// Stop working after this many days (the server default is 90).
    #[arg(long, value_name = "DAYS")]
    pub expires_in_days: Option<i64>,

    /// Explicitly create a key with no deadline instead of the 90-day default.
    #[arg(long, conflicts_with = "expires_in_days")]
    pub never_expires: bool,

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
    /// Sync local MCP daily call counts to the cloud.
    Sync,
    /// Apply MCP changes queued from the web MCP page to this device.
    Apply {
        /// Output as JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Pair this computer with your account and keep it in sync in the background.
    Connect {
        /// Pairing code or `memnoth://connect?code=...` link from the web.
        code: Option<String>,
        /// Friendly name shown on the web (defaults to this computer's OS).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Project this computer reports to (defaults to this workspace's project).
        #[arg(long, value_name = "PROJECT")]
        project: Option<String>,
        /// Run the companion watcher in this process instead of in the background.
        #[arg(long)]
        foreground: bool,
        /// Seconds between polls for web-queued changes.
        #[arg(long, default_value_t = 2)]
        interval: u64,
        /// Output as JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Stop the background companion and unpair this computer.
    Disconnect {
        /// Output as JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Keep applying web-queued MCP changes as they arrive (Ctrl+C stops).
    Watch {
        /// Seconds between polls.
        #[arg(long, default_value_t = 2)]
        interval: u64,
        /// Seconds between automatic context snapshot uploads.
        #[arg(long, default_value_t = 60)]
        snapshot_every: u64,
        /// Suppress stdout and log errors to `mcp/companion.log` (background mode).
        #[arg(long)]
        quiet: bool,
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
        /// Verify the registered local config of these host clients instead of
        /// the CLI self-check: claude, cursor, codex, zed, opencode, vscode,
        /// gemini. Comma-separated, or repeat the flag. Cannot be combined with
        /// --profile or --allow-writes.
        #[arg(long, value_delimiter = ',', value_name = "CLIENT")]
        clients: Vec<String>,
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
// `mn set-theme` and `mn set-screen-reader` take the TUI's own types, so that
// the CLI and the `/theme` slash command cannot disagree about the spelling.
// clap needs the argument type to implement `Args`, and Palette is not a clap
// type, so the parse rules stay in `tui::theme` where `/theme` reads them.
impl clap::Args for crate::tui::theme::Palette {
    fn augment_args(cmd: clap::Command) -> clap::Command {
        cmd.arg(
            clap::Arg::new("theme")
                .value_name("THEME")
                .required(true)
                .help(
                    "palette id or label (check /theme); aliases: default, high-contrast, no-color",
                ),
        )
    }

    fn augment_args_for_update(cmd: clap::Command) -> clap::Command {
        Self::augment_args(cmd)
    }
}

impl clap::FromArgMatches for crate::tui::theme::Palette {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let value = matches.get_one::<String>("theme").ok_or_else(|| {
            clap::Error::raw(
                clap::error::ErrorKind::MissingRequiredArgument,
                "a theme name is required".to_string(),
            )
        })?;
        Self::parse_id(value).ok_or_else(|| {
            clap::Error::raw(
                clap::error::ErrorKind::InvalidValue,
                format!("unknown theme `{value}`; use a palette id or label from /theme"),
            )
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

/// Arguments for `mn revision-guard '<json>'`: one write-gate JSON object.
/// Passed to `crate::revision_guard::run` at dispatch.
#[derive(Debug, Args)]
pub struct RevisionGuardArgs {
    /// JSON object carrying the document's current `checksum`, the writer's
    /// `expected_checksum`, the replacement `new_content`, and optionally
    /// `read_only` (default false). A stale token is refused by name.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn session-lease '<json>'`: one fenced-claim JSON object.
/// Passed to `crate::session_lease::run` at dispatch.
#[derive(Debug, Args)]
pub struct SessionLeaseArgs {
    /// JSON object with an optional `current` lease (or null) and a `req`
    /// lease of `{session, generation, idem_key}`; `request` and a flat lease
    /// on the top level are also accepted.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn migration-provenance '<json>'`: records as JSON.
/// Passed to `crate::migration_provenance::run` at dispatch.
#[derive(Debug, Args)]
pub struct MigrationProvenanceArgs {
    /// JSON object with a `records` array of `{id, origin, at_ms}` rows.
    /// A missing or empty `id`/`origin` is named as dropped, never reminted.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn confidential-gate '<json>'`: one measured-cost
/// observation for the ship/kill gate. Passed to
/// `crate::confidential_gate::run` at dispatch.
#[derive(Debug, Args)]
pub struct ConfidentialGateArgs {
    /// JSON object with `cost_micros` (total over `n` samples),
    /// `baseline_micros` (per-sample baseline) and `n` (sample count).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn cross-host-receipts '<json>'`: per-host namespace
/// receipts to reconcile. Passed to `crate::cross_host_receipts::run` at
/// dispatch.
#[derive(Debug, Args)]
pub struct CrossHostReceiptsArgs {
    /// An array of receipts, or an object with a `receipts` array. Each
    /// receipt is `{host, vault_key, binding_hash}` or a three-string array.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn mcp-diagnostics '<json>'`: one host-launch diagnostics
/// bundle. Passed to `crate::mcp_diagnostics::run` at dispatch.
#[derive(Debug, Args)]
pub struct McpDiagnosticsArgs {
    /// JSON object with optional `steps`, `tail`/`lines` and `env_keys`/`env`.
    /// Only env key names are kept; values are never read into the receipt.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn config-layers '<json>'`: one profile-layering request.
/// Passed to `crate::config_layers::run` at dispatch.
#[derive(Debug, Args)]
pub struct ConfigLayersArgs {
    /// JSON object with optional `env`, `project`, `user`, `project_trusted`
    /// and `save_next` fields. Blank layers count as unset; a wrong type is
    /// refused rather than guessed.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn config-migration '<json>'`: one migration transaction.
/// Passed to `crate::config_migration::run` at dispatch.
#[derive(Debug, Args)]
pub struct ConfigMigrationArgs {
    /// JSON object with an `old` intent (or top-level `version`/`entries`),
    /// optional `new_version`, `edits` and `prior_snapshots`. Named edits
    /// override; every other saved entry is preserved.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn connect-flow '<json>'`: per-host connect-flow stages.
/// Passed to `crate::connect_flow::run` at dispatch.
#[derive(Debug, Args)]
pub struct ConnectFlowArgs {
    /// JSON object with an optional `steps` array of
    /// `{host, previewed, written, probed_ok}` rows. Missing flags default to
    /// false, so an underspecified host is never shown green.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn live-host-smoke '<json>'`: one smoke-gate decision.
/// Passed to `crate::live_host_smoke::run` at dispatch.
#[derive(Debug, Args)]
pub struct LiveHostSmokeArgs {
    /// JSON object with an `env` object (or `[name, value]` pairs) and
    /// optional `before_hash`/`after_hash` strings; exactly one hash is an error.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn org-brain-answers '<json>'`: one cited-answer request.
/// Passed to `crate::org_brain_answers::run` at dispatch.
#[derive(Debug, Args)]
pub struct OrgBrainAnswersArgs {
    /// JSON object with a `question` string and a `sources` array of
    /// `{id, text}` objects; a blank question is refused.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn orphan-reaper '<json>'`: one reap decision.
/// Passed to `crate::orphan_reaper::run` at dispatch.
#[derive(Debug, Args)]
pub struct OrphanReaperArgs {
    /// JSON object with a `procs` array of `{pid, owner_host, alive}` rows
    /// and a `live_hosts` array of host names.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn permissions-drill '<json>'`: one per-tool drill-down.
/// Passed to `crate::permissions_drill::run` at dispatch.
#[derive(Debug, Args)]
pub struct PermissionsDrillArgs {
    /// JSON object with a `tools` (or `rows`) array of
    /// `{tool, decision, floor}` objects, or a top-level tools array.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn failure-recovery '<json>'`: one sync attempt.
/// Passed to `crate::failure_recovery::run` at dispatch.
#[derive(Debug, Args)]
pub struct FailureRecoveryArgs {
    /// JSON object with `call_id`, `connect_ms`, `idle_ms`,
    /// `connect_limit_ms`, `idle_limit_ms` and an optional `seen` array of
    /// already-applied call ids.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn host-e2e-harness '<json>'`: per-host fixtures.
/// Passed to `crate::host_e2e_harness::run` at dispatch.
#[derive(Debug, Args)]
pub struct HostE2EHarnessArgs {
    /// JSON array of fixtures, or an object with a `fixtures` array; each
    /// fixture has a `host` and the boolean aspects `registered`, `tools_ok`
    /// and `vault_ok`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn host-upgrade-matrix '<json>'`: matrix cells.
/// Passed to `crate::host_upgrade_matrix::run` at dispatch.
#[derive(Debug, Args)]
pub struct HostUpgradeMatrixArgs {
    /// JSON array of cells, or an object with a `cells`/`entries`/`rows`/
    /// `matrix` array; each cell is `{host, version, feature, works}` or a
    /// `[host, version, feature, works]` array.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn labor-marketplace '<json>'`: one escrow listing.
/// Passed to `crate::labor_marketplace::run` at dispatch.
#[derive(Debug, Args)]
pub struct LaborMarketplaceArgs {
    /// JSON object with `id` (or `listing_id`) and `escrow_micros`, flat or
    /// under `listing`, plus boolean `delivered` and `disputed` flags.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn profile-intent '<json>'`: one precedence request.
/// Passed to `crate::profile_intent::run` at dispatch.
#[derive(Debug, Args)]
pub struct ProfileIntentArgs {
    /// JSON object with an optional `layers` array of `{scope, enabled}`
    /// rows, where `scope` is default, project, host or host-project.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn sandbox-perms '<json>'`: one kind/tier translation.
/// Passed to `crate::sandbox_perms::run` at dispatch.
#[derive(Debug, Args)]
pub struct SandboxPermsArgs {
    /// JSON object with a `kind` (or `host`) string and an unsigned `tier`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn skill-discovery '<json>'`: one discovered-files manifest.
/// Passed to `crate::skill_discovery::run` at dispatch.
#[derive(Debug, Args)]
pub struct SkillDiscoveryArgs {
    /// JSON object with a `files` array of `{path, valid, trusted}` rows,
    /// or a bare array of the same rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn support-bundle '<json>'`: one diagnostics bundle.
/// Passed to `crate::support_bundle::run` at dispatch.
#[derive(Debug, Args)]
pub struct SupportBundleArgs {
    /// JSON object with `steps`, `tail` and `env_keys` (or `env`). Values are
    /// never read into the receipt; the tail is capped and redacted.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn charter-gate '<json>'`: one data-trust gate call.
/// Passed to `crate::charter_gate::run` at dispatch.
#[derive(Debug, Args)]
pub struct CharterGateArgs {
    /// An array of `{org, signed, funded}` rows, or an object with a `charters`
    /// array. A blank org never signs; two distinct signed orgs and a funded
    /// pool are required to stay live.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn toll-refusal '<json>'`: one written-refusal policy call.
/// Passed to `crate::toll_refusal::run` at dispatch.
#[derive(Debug, Args)]
pub struct TollRefusalArgs {
    /// JSON object with a `requests` array of `{lane}` rows (local or hosted)
    /// and `toll_refused_in_writing`. A true refusal forces every lane local.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn pack-closings '<json>'`: one evidence-pack gate call.
/// Passed to `crate::pack_closings::run` at dispatch.
#[derive(Debug, Args)]
pub struct PackClosingsArgs {
    /// An array of `{id, closed_using_pack}` rows, or an object with a `pilots`
    /// array. Two distinct pilots closing using the pack are required to live.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn pilot-receipts '<json>'`: one published-pilot gate call.
/// Passed to `crate::pilot_receipts::run` at dispatch.
#[derive(Debug, Args)]
pub struct PilotReceiptsArgs {
    /// An array of `{id, kind, published_receipt}` rows, or an object with a
    /// `pilots` array. Three distinct pilots publishing are required to live.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn routing-consent '<json>'`: one consent-loop call.
/// Passed to `crate::routing_consent::run` at dispatch.
#[derive(Debug, Args)]
pub struct RoutingConsentArgs {
    /// JSON object with a `proposals` array of `{id, candidate, consent}`
    /// rows, or a bare array of the same rows. `mode` must be `route`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn lineage-timeline '<json>'`: one timeline call.
/// Passed to `crate::lineage_timeline::run` at dispatch.
#[derive(Debug, Args)]
pub struct LineageTimelineArgs {
    /// JSON object with a `decisions` array of `{id, at_ms, outcome,
    /// reopened}` rows, and an optional `reopen_id` to reopen one decision.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn decision-lineage '<json>'`: one titled-superset call.
/// Passed to `crate::decision_lineage::run` at dispatch. The credit
/// belongs to lineage-timeline; this is a distinct titled superset verb.
#[derive(Debug, Args)]
pub struct DecisionLineageArgs {
    /// JSON object with a `decisions` array of `{id, title, at_ms, outcome,
    /// reopened}` rows, and an optional `reopen_id` to reopen one decision.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn onboarding-ladder '<json>'`: one mission-ladder call.
/// Passed to `crate::onboarding_ladder::run` at dispatch.
#[derive(Debug, Args)]
pub struct OnboardingLadderArgs {
    /// JSON object with a `missions` array of `{id, done}` rows, or a bare
    /// array of the same rows. `force` is always refused.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn capsule-seal '<json>'`: one capsule seal call.
/// Passed to `crate::capsule_seal::run` at dispatch.
#[derive(Debug, Args)]
pub struct CapsuleSealArgs {
    /// JSON object with an `items` array of names, optional `canary` token,
    /// optional `scan` strings and an optional `revive` name.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn airgapped-vault '<json>'`: one vault audit call.
/// Passed to `crate::airgapped_vault::run` at dispatch.
#[derive(Debug, Args)]
pub struct AirgappedVaultArgs {
    /// JSON object with an `attempts` array of `{dest, kind}` objects (or
    /// plain destination strings), or a `pilot` array of destination strings.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn docs-mcp '<json>'`: one docs-as-MCP call.
/// Passed to `crate::docs_mcp::run` at dispatch.
#[derive(Debug, Args)]
pub struct DocsMcpArgs {
    /// JSON object with a `pages` array of `{path, public, body}` objects
    /// plus a `path` to serve, or `action: "list"` to list public paths.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn template-gallery '<json>'`: one gallery call.
/// Passed to `crate::template_gallery::run` at dispatch.
#[derive(Debug, Args)]
pub struct TemplateGalleryArgs {
    /// JSON object with `action` (`instantiate` or `forks`), a `template`
    /// object or `template_id`, a `templates` gallery, `vars` and `used`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn integration-directory '<json>'`: one directory report.
/// Passed to `crate::integration_directory::run` at dispatch.
#[derive(Debug, Args)]
pub struct IntegrationDirectoryArgs {
    /// JSON object with a `listings` array of `{name, origin, activations}`
    /// objects; a missing or null array is an empty directory.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn skills-library '<json>'`: one library export or import.
/// Passed to `crate::skills_library::run` at dispatch.
#[derive(Debug, Args)]
pub struct SkillsLibraryArgs {
    /// JSON object with a `skills` array of `{id, body, pinned?}` rows to
    /// export, or a `manifest` object to verify and import.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn team-context-api '<json>'`: one external call.
/// Passed to `crate::team_context_api::run` at dispatch.
#[derive(Debug, Args)]
pub struct TeamContextApiArgs {
    /// JSON object with a `scope` string, a `policy` object (or top-level
    /// `allowed_scopes`) and an optional `evals` array of
    /// `{id, expected, actual}` cases.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn shared-sessions '<json>'`: one review batch.
/// Passed to `crate::shared_sessions::run` at dispatch.
#[derive(Debug, Args)]
pub struct SharedSessionsArgs {
    /// JSON object with a `packets` array of `{author, approver?, claim}`
    /// rows (also accepts `packet` or one flat packet).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn community-governance '<json>'`: one readiness report.
/// Passed to `crate::community_governance::run` at dispatch.
#[derive(Debug, Args)]
pub struct CommunityGovernanceArgs {
    /// JSON object with a `policies` array of `{id, published,
    /// cadence_days, last_audit_ms}` rows and an optional `now_ms`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn memory-forensics '<json>'`: one replay audit.
/// Passed to `crate::memory_forensics::run` at dispatch.
#[derive(Debug, Args)]
pub struct MemoryForensicsArgs {
    /// JSON object with an `ops` array of `{op, key, value}` rows and an
    /// `expected` object of key/value strings (the clean fixture).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn epistemic-calibration '<json>'`: one held-out scoring.
/// Passed to `crate::epistemic_calibration::run` at dispatch.
#[derive(Debug, Args)]
pub struct EpistemicCalibrationArgs {
    /// JSON object with a `samples` array of `{asserted, calibrated,
    /// outcome}` rows; confidences are in [0, 1] and outcome is a boolean.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn meeting-to-memory '<json>'`: one fixture score.
/// Passed to `crate::meeting_to_memory::run` at dispatch.
#[derive(Debug, Args)]
pub struct MeetingToMemoryArgs {
    /// JSON object with a `records` array of `{attributed, actual,
    /// accepted}` rows; the two speakers are strings and accepted a boolean.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn customer-isolation '<json>'`: one bundle audit.
/// Passed to `crate::customer_isolation::run` at dispatch.
#[derive(Debug, Args)]
pub struct CustomerIsolationArgs {
    /// JSON object with a `bundle` (`customer` plus `records` of
    /// `{owner, content}`) and a `roster` array of customer names.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn partner-federation-core '<json>'`: one sign/revoke replay.
/// Passed to `crate::partner_federation_core::run` at dispatch.
#[derive(Debug, Args)]
pub struct PartnerFederationCoreArgs {
    /// JSON object with an `events` array of `{partner, action}` rows and
    /// a `certs` object mapping partners to disclosure certificate ids.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn approval-tiers-core '<json>'`: one governed-tier decision.
/// Passed to `crate::approval_tiers_core::run` at dispatch.
#[derive(Debug, Args)]
pub struct ApprovalTiersCoreArgs {
    /// JSON object with a `tier` in T0..T3, optional `defaults` mapping tiers
    /// to verdict words and an optional `surfaces` array to compare.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn oauth-grant-core '<json>'`: one grant custody action.
/// Passed to `crate::oauth_grant_core::run` at dispatch.
#[derive(Debug, Args)]
pub struct OauthGrantCoreArgs {
    /// JSON object with an `action` (enrol/refresh/step_up/inspect), a
    /// digest-only `id` and `hash`, plus caller-held rotation state.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn hook-scrub-core '<json>'`: one hook verification.
/// Passed to `crate::hook_scrub_core::run` at dispatch.
#[derive(Debug, Args)]
pub struct HookScrubCoreArgs {
    /// JSON object with a positive `timeout_ms`, an `env` object of names,
    /// a `payload` and the caller's expected `hash`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn profile-caps-core '<json>'`: one model profile resolution.
/// Passed to `crate::profile_caps_core::run` at dispatch.
#[derive(Debug, Args)]
pub struct ProfileCapsCoreArgs {
    /// JSON object with a `model`, a `profiles` array of capped profiles and
    /// an optional `offered` object of cap counts.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn metering-liability '<json>'`: one liability fold.
/// Passed to `crate::metering_liability::run` at dispatch.
#[derive(Debug, Args)]
pub struct MeteringLiabilityArgs {
    /// JSON object with a `granted` signed integer and an `allocations` array
    /// of `{ref_id, amount, state}` rows (`committed` or `voided`).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn palette-honesty '<json>'`: one palette check.
/// Passed to `crate::palette_honesty::run` at dispatch.
#[derive(Debug, Args)]
pub struct PaletteHonestyArgs {
    /// JSON object with `offered` and `runnable` arrays of command names;
    /// every offered name must have a runnable counterpart.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn evidence-change-expiry '<json>'`: one expiry scan.
/// Passed to `crate::evidence_change_expiry::run` at dispatch.
#[derive(Debug, Args)]
pub struct EvidenceChangeExpiryArgs {
    /// JSON object with an `evidence_hash` string and an `observed` array of
    /// hashes; the first differing observation expires the fact.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn task-context-manifest '<json>'`: one load manifest.
/// Passed to `crate::task_context_manifest::run` at dispatch.
#[derive(Debug, Args)]
pub struct TaskContextManifestArgs {
    /// JSON object with a non-empty `task` string and an `items` array of
    /// `{loaded_from, as_of, trim_reasons}` context-load records.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn annotations-hints-trust '<json>'`: one trust call.
/// Passed to `crate::annotations_hints_trust::run` at dispatch.
#[derive(Debug, Args)]
pub struct AnnotationsHintsTrustArgs {
    /// JSON object with a `tools` array of `{name, annotations}` rows; each
    /// annotations object carries the four boolean hint keys.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn resumability '<json>'`: one bounded replay call.
/// Passed to `crate::resumability::run` at dispatch.
#[derive(Debug, Args)]
pub struct ResumabilityArgs {
    /// JSON object with `events` (`{seq, kind}` rows), `after_seq`, `cap`,
    /// and the caller's `list_changed_subscribed` / `listening` state.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn jsonrpc-validate '<json>'`: one pre-dispatch gate.
/// Passed to `crate::jsonrpc_validate::run` at dispatch.
#[derive(Debug, Args)]
pub struct JsonrpcValidateArgs {
    /// JSON object with `method`, `has_id` (or an `id` field), `tool` and
    /// `known_tool`; an invalid request is refused with a JSON-RPC code.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn pagination-follower '<json>'`: one bounded walk.
/// Passed to `crate::pagination_follower::run` at dispatch.
#[derive(Debug, Args)]
pub struct PaginationFollowerArgs {
    /// JSON object with a `pages` array of `{cursor, items, next}` rows and
    /// optional `budgets` (`max_pages`, `max_items`, `max_bytes`, `max_time_ms`).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn graph-sync-roundtrip '<json>'`: one round-trip proof.
/// Passed to `crate::graph_sync_roundtrip::run` at dispatch.
#[derive(Debug, Args)]
pub struct GraphSyncRoundtripArgs {
    /// JSON object with an `operations` array of `{id, kind}` rows; a missing
    /// or null array is an honest unverified receipt.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn transcript-visibility '<json>'`: one narrowing call.
/// Passed to `crate::transcript_visibility::run` at dispatch.
#[derive(Debug, Args)]
pub struct TranscriptVisibilityArgs {
    /// JSON object with a `viewer` string and a `transcripts` array of
    /// `{id, allowed_viewers}` rows; every decision is audited.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn cost-grounding '<json>'`: one grounding check.
/// Passed to `crate::cost_grounding::run` at dispatch.
#[derive(Debug, Args)]
pub struct CostGroundingArgs {
    /// JSON object with a `figures` array of `{id, source, calls,
    /// total_units}` rows; source must be a real counter.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn claim-revision '<json>'`: one alignment call.
/// Passed to `crate::claim_revision::run` at dispatch.
#[derive(Debug, Args)]
pub struct ClaimRevisionArgs {
    /// JSON object with `claims` and `receipts` arrays of `{lane, revision,
    /// shipped}` rows; claims must match a receipt at the same revision.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn watchdog-proposals '<json>'`: one proposals fold.
/// Passed to `crate::watchdog_proposals::run` at dispatch.
#[derive(Debug, Args)]
pub struct WatchdogProposalsArgs {
    /// JSON object with `signals` and `decisions` arrays and a `policy` object
    /// carrying `min_confidence`, `min_precision` and `futility_streak`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn twin-receipt-parity '<json>'`: one parity check.
/// Passed to `crate::twin_receipt_parity::run` at dispatch.
#[derive(Debug, Args)]
pub struct TwinReceiptParityArgs {
    /// JSON object with a `receipts` array of `[editor, receipt]` pairs (or
    /// `{editor, receipt}` rows), or a bare array of the same.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn index-exit-receipt '<json>'`: one import dry run.
/// Passed to `crate::index_exit_receipt::run` at dispatch.
#[derive(Debug, Args)]
pub struct IndexExitReceiptArgs {
    /// JSON object with an `index` object (`tier`, `symbols`, `edges`) and an
    /// optional `baseline_symbols` integer for comparison.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn wiki-citation-gate '<json>'`: one citation check.
/// Passed to `crate::wiki_citation_gate::run` at dispatch.
#[derive(Debug, Args)]
pub struct WikiCitationGateArgs {
    /// JSON object with a `pages` array of `{path, citations}` rows and a
    /// `committed_files` array; citations must resolve to committed files.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn custody-grants '<json>'`: one custody drift board.
/// Passed to `crate::custody_grants::run` at dispatch.
#[derive(Debug, Args)]
pub struct CustodyGrantsArgs {
    /// JSON object with a `grants` array of `{name, secret, pinned,
    /// observed}` rows (or a single `grant`, or a bare grant). A literal
    /// secret field is refused by grant and field name only.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn scope-subscriptions '<json>'`: one scope/subscription
/// tally. Passed to `crate::scope_subscriptions::run` at dispatch.
#[derive(Debug, Args)]
pub struct ScopeSubscriptionsArgs {
    /// JSON object with an ordered `scopes` array (low to high), a `facts`
    /// array of `{id, from, to, verified, contradicted}` rows and a
    /// `subscriptions` array of `{id, watch}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn query-verb-unifier '<json>'`: one admission surface.
/// Passed to `crate::query_verb_unifier::run` at dispatch.
#[derive(Debug, Args)]
pub struct QueryVerbUnifierArgs {
    /// JSON object with a `declared_precision` string, an `aliases` array of
    /// `{name, target, precision}` rows and an optional `fixtures` array of
    /// `{alias, expected_target}` parity rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn scip-separation '<json>'`: one tier separation.
/// Passed to `crate::scip_separation::run` at dispatch.
#[derive(Debug, Args)]
pub struct ScipSeparationArgs {
    /// JSON object with an `occurrences` array of `{symbol, tier, source}`
    /// rows; tier is `scip` or `lexical` and source is `compiler` or `lexical`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn coverage-envelope '<json>'`: one coverage roll-up.
/// Passed to `crate::coverage_envelope::run` at dispatch.
#[derive(Debug, Args)]
pub struct CoverageEnvelopeArgs {
    /// JSON object with a `shards` array of `{name, repo, language, files,
    /// covered_files}` rows; covered_files must not exceed files.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn disclosure-proof '<json>'`: one claims bundle.
/// Passed to `crate::disclosure_proof::run` at dispatch.
#[derive(Debug, Args)]
pub struct DisclosureProofArgs {
    /// JSON object with a `claims` array of `{name, value, disclosure}` rows,
    /// or the bare array; `action` is `present` or `verify`. A `denied` claim
    /// is refused by name and never enters a bundle.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn poison-quarantine '<json>'`: one propagation gate.
/// Passed to `crate::poison_quarantine::run` at dispatch.
#[derive(Debug, Args)]
pub struct PoisonQuarantineArgs {
    /// JSON object with `local` and `hosted` score pairs (arrays of
    /// `[key, score]` or `key: score` maps); shipping needs a strictly
    /// positive gain over the keys present in both slices.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn evidence-pack '<json>'`: one evidence manifest.
/// Passed to `crate::evidence_pack::run` at dispatch.
#[derive(Debug, Args)]
pub struct EvidencePackArgs {
    /// JSON object with an `items` array of `{id, kind, at_ms}` rows, or
    /// `{"action":"verify","pack":{...}}` to re-check a manifest.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn deadman-switch '<json>'`: one release check or heartbeat.
/// Passed to `crate::deadman_switch::run` at dispatch.
#[derive(Debug, Args)]
pub struct DeadmanSwitchArgs {
    /// JSON object with a `switch` (`deadline_ms`, `heirs`, `heartbeats`)
    /// and `op` of `check` or `heartbeat`; `now_ms` and `released_by_heir`
    /// gate any release. The timer alone never releases a key.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn summary-proof '<json>'`: one proof-carrying summary.
/// Passed to `crate::summary_proof::run` at dispatch.
#[derive(Debug, Args)]
pub struct SummaryProofArgs {
    /// JSON object with a `claims` array of leaf `{text, span, ledger_id}`
    /// or composite `{text, children}` rows, or a bare array of the same.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn teammate-persona '<json>'`: one synthetic persona-card set.
/// Passed to `crate::teammate_persona::run` at dispatch.
#[derive(Debug, Args)]
pub struct TeammatePersonaArgs {
    /// JSON object with a `cards` array of `{label, role, synthetic}` rows,
    /// or a bare array. `synthetic` must be exactly true to be admitted.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn sandbox-red-team '<json>'`: one red-team campaign.
/// Passed to `crate::sandbox_red_team::run` at dispatch.
#[derive(Debug, Args)]
pub struct SandboxRedTeamArgs {
    /// JSON object with a `probes` array of `{id, verdict}` rows, where the
    /// verdict is `contained` or `escaped`, or a bare array of the same.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn memory-compile '<json>'`: one compile/retarget call.
/// Passed to `crate::memory_compile::run` at dispatch.
#[derive(Debug, Args)]
pub struct MemoryCompileArgs {
    /// JSON object with a `slots` array of `{name, weight, required}` rows
    /// and a `budget`, plus optional `previous` names and a `verify` flag.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn neural-symbolic-promotion '<json>'`: one bounded promotion gate call.
/// Passed to `crate::neural_symbolic_promotion::run` at dispatch.
#[derive(Debug, Args)]
pub struct NeuralSymbolicPromotionArgs {
    /// JSON object with a `claims` array of `{claim_id, score, tombstoned,
    /// verdicts}` rows; each verdict names a verifier, verdict, tier and resolution.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn twin-reconcile-gate '<json>'`: one missed-event gate call.
/// Passed to `crate::twin_reconcile_gate::run` at dispatch.
#[derive(Debug, Args)]
pub struct TwinReconcileGateArgs {
    /// JSON object with `pinned_root`, `root_match`, an `observed` path/hash
    /// map, a `swept` path/hash map and an optional `truncated` flag.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn skill-evolution-gate '<json>'`: one promote/rollback gate call.
/// Passed to `crate::skill_evolution_gate::run` at dispatch.
#[derive(Debug, Args)]
pub struct SkillEvolutionGateArgs {
    /// JSON object with a `proposals` array of promotion rows and a `rollbacks`
    /// array of recorded rollback events.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn scip-tiers '<json>'`: one precision-tier labelling call.
/// Passed to `crate::scip_tiers::run` at dispatch.
#[derive(Debug, Args)]
pub struct ScipTiersArgs {
    /// JSON object with a `sources` array of strings, a single `source`, or a
    /// bare array of source strings.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn skill-evolution '<json>'`: one precision/rollback drill.
/// Passed to `crate::skill_evolution::run` at dispatch.
#[derive(Debug, Args)]
pub struct SkillEvolutionArgs {
    /// JSON object with a `uses` array of `{skill, correct}` rows and an
    /// optional `history` array of version strings.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn synthetic-personas '<json>'`: one labelled persona call.
/// Passed to `crate::synthetic_personas::run` at dispatch.
#[derive(Debug, Args)]
pub struct SyntheticPersonasArgs {
    /// JSON object with a persona `id` and `label` (flat or nested under
    /// `persona`) plus optional `text` to render.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn console-correctness '<json>'`: one visibility check.
/// Passed to `crate::console_correctness::run` at dispatch.
#[derive(Debug, Args)]
pub struct ConsoleCorrectnessArgs {
    /// JSON object with `route_responds`, `cli_responds`, `role` and
    /// `target_private_to_role` fields.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn neural-symbolic '<json>'`: one edge promotion check.
/// Passed to `crate::neural_symbolic::run` at dispatch.
#[derive(Debug, Args)]
pub struct NeuralSymbolicArgs {
    /// JSON object with an `edges` array of `{from, to, score, verified}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn offboarding-capsule '<json>'`: one seal or revival.
/// Passed to `crate::offboarding_capsule::run` at dispatch.
#[derive(Debug, Args)]
pub struct OffboardingCapsuleArgs {
    /// JSON object with an `op` (`seal` with `owner` and `items`, or `revive`
    /// with `reviver` and a `capsule`).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn quarantine-service '<json>'`: one local/hosted gate.
/// Passed to `crate::quarantine_service::run` at dispatch.
#[derive(Debug, Args)]
pub struct QuarantineServiceArgs {
    /// JSON object with `local` and `hosted` arrays of `[key, score]` pairs
    /// and an optional `action` of `evaluate`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn reference-architecture '<json>'`: one drift check.
/// Passed to `crate::reference_architecture::run` at dispatch.
#[derive(Debug, Args)]
pub struct ReferenceArchitectureArgs {
    /// JSON object with `claims` and `lanes` matrices of name/boolean pairs.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn causal-tier-gate '<json>'`: one tier/backtest gate call.
/// Passed to `crate::causal_tier_gate::run` at dispatch.
#[derive(Debug, Args)]
pub struct CausalTierGateArgs {
    /// JSON object with a `candidates` array of evidence-flag rows and a
    /// `backtest` array of `{case, top_path, accepted_fix}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn install-gate '<json>'`: one install-gate decision.
/// Passed to `crate::install_gate::run` at dispatch.
#[derive(Debug, Args)]
pub struct InstallGateArgs {
    /// JSON object with an `artifacts` array of `{name, signed}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn help-dedupe '<json>'`: one help build/dedupe call.
/// Passed to `crate::help_dedupe::run` at dispatch.
#[derive(Debug, Args)]
pub struct HelpDedupeArgs {
    /// JSON object with a `rows` array of `{id, text}` rows; an `id` repeated
    /// with different text refuses the build by name.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn key-source '<json>'`: one key-source precedence check.
/// Passed to `crate::key_source::run` at dispatch.
#[derive(Debug, Args)]
pub struct KeySourceArgs {
    /// JSON object with a `sources` array of `{name, present, value}` rows in
    /// the caller's read order; `present` without a value is refused by name.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn semantic-diff '<json>'`: one offline diff recomputation.
/// Passed to `crate::semantic_diff::run` at dispatch.
#[derive(Debug, Args)]
pub struct SemanticDiffArgs {
    /// JSON object with `base` and `head` snapshot objects, each carrying a
    /// `symbols` array and an optional `precision` label.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn receipt-artifacts '<json>'`: one mint/verify call.
/// Passed to `crate::receipt_artifacts::run` at dispatch.
#[derive(Debug, Args)]
pub struct ReceiptArtifactsArgs {
    /// JSON object with an `action` (`mint` or `verify`), a `body` value, an
    /// optional `label`, and `packet_digest` when verifying.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn sync-v2 '<json>'`: one decision-replay call.
/// Passed to `crate::sync_v2::run` at dispatch.
#[derive(Debug, Args)]
pub struct SyncV2Args {
    /// JSON object with a `state` object (`head`, `quota_remaining`,
    /// `reservations`) and an ordered `events` array.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn blast-radius-v2 '<json>'`: one reverse-reachability answer.
/// Passed to `crate::blast_radius_v2::run` at dispatch.
#[derive(Debug, Args)]
pub struct BlastRadiusV2Args {
    /// JSON object with a `target`, an optional `depth`, and an `edges` array
    /// of `{id, source, target, kind, evidence}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn release-signature '<json>'`: one fail-closed release check.
/// Passed to `crate::release_signature::run` at dispatch.
#[derive(Debug, Args)]
pub struct ReleaseSignatureArgs {
    /// JSON object with an `artifacts` array of `{name, digest, signature_valid,
    /// digest_matches}` rows, plus optional `previous_versions` and `rollback_to`.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn memory-dividends '<json>'`: one dividend report.
/// Passed to `crate::memory_dividends::run` at dispatch.
#[derive(Debug, Args)]
pub struct MemoryDividendsArgs {
    /// JSON object with a `contributors` array of `{contributor, receipts,
    /// behaviour_changes}` rows (or a bare array of the same).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn outcome-settlements '<json>'`: one settlement gate call.
/// Passed to `crate::outcome_settlements::run` at dispatch.
#[derive(Debug, Args)]
pub struct OutcomeSettlementsArgs {
    /// JSON object with a caller-supplied `bar_permille` and a `settlements`
    /// array of `{reference, settled, disputed}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn memory-api-pilots '<json>'`: one pilot verdict.
/// Passed to `crate::memory_api_pilots::run` at dispatch.
#[derive(Debug, Args)]
pub struct MemoryApiPilotsArgs {
    /// JSON object with a `pilots` array of `{harness, calls_per_week, days}`
    /// rows (or a bare array of the same).
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn white-label '<json>'`: one bundle viability gate.
/// Passed to `crate::white_label::run` at dispatch.
#[derive(Debug, Args)]
pub struct WhiteLabelArgs {
    /// JSON object with caller-supplied `revenue_micros`, `cost_micros`,
    /// `support_hours` and `baseline_hours`; an empty object kills by name.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn cliff-concierge '<json>'`: one wave-deadline check.
/// Passed to `crate::cliff_concierge::run` at dispatch.
#[derive(Debug, Args)]
pub struct CliffConciergeArgs {
    /// JSON object with a `now_ms` non-negative integer and a `waves` array
    /// of `{id, deadline_ms, completed_at_ms}` rows.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn backup-drills '<json>'`: one restore drill.
/// Passed to `crate::backup_drills::run` at dispatch.
#[derive(Debug, Args)]
pub struct BackupDrillsArgs {
    /// JSON object with an optional `op` (`restore`, the default), a `backup`
    /// of `{id, subjects, tombstones}` and a `deleted` string array.
    #[arg(value_name = "JSON")]
    pub input: String,
}

/// Arguments for `mn eval-ops '<json>'`: one bundle publish/rerun check.
/// Passed to `crate::eval_ops::run` at dispatch.
#[derive(Debug, Args)]
pub struct EvalOpsArgs {
    /// JSON object with a `frozen` array of `[id, content]` pairs, an optional
    /// `judge_grid` of `[name, weight]` pairs, a `hash` and `expected_hash`.
    #[arg(value_name = "JSON")]
    pub input: String,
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
