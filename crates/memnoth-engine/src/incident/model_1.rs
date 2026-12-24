/// Wire format identifier carried by every incident packet.
pub const INCIDENT_PACKET_FORMAT: &str = "mn-incident-packet/1";
/// Wire format identifier carried by every action packet.
pub const ACTION_PACKET_FORMAT: &str = "mn-commander-action/1";
/// The write class of a proposed action — the entire autonomy budget,
/// expressed as data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WriteClass {
    /// W1 — code fix: an isolated-worktree branch and diff, drafted as a
    /// pull request a human opens and merges elsewhere.
    #[serde(rename = "W1")]
    PullRequest,
    /// W2 — revert/rollback: an exact command carried as draft text for a
    /// human (or their pipeline) to run. Never executed here.
    #[serde(rename = "W2")]
    CommandDraft,
    /// W3 — comms: a status-note or thread draft, posted only through a
    /// human-owned path outside this module.
    #[serde(rename = "W3")]
    CommsDraft,
    /// W4 — bundle write: accepting one hypothesis proposal. Acceptance
    /// is itself a packet-class human act; the fleet only proposes.
    #[serde(rename = "W4")]
    HypothesisAccept,
}
impl WriteClass {
    /// The canonical wire name of this class (`W1`–`W4`).
    pub fn as_str(&self) -> &'static str {
        match self {
            WriteClass::PullRequest => "W1",
            WriteClass::CommandDraft => "W2",
            WriteClass::CommsDraft => "W3",
            WriteClass::HypothesisAccept => "W4",
        }
    }
}
impl fmt::Display for WriteClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for WriteClass {
    type Err = IncidentError;

    fn from_str(input: &str) -> Result<Self, IncidentError> {
        match input {
            "W1" | "pull_request" | "pull-request" => Ok(WriteClass::PullRequest),
            "W2" | "command_draft" | "command-draft" => Ok(WriteClass::CommandDraft),
            "W3" | "comms_draft" | "comms-draft" => Ok(WriteClass::CommsDraft),
            "W4" | "hypothesis_accept" | "hypothesis-accept" => Ok(WriteClass::HypothesisAccept),
            other => Err(IncidentError::UnknownWriteClass(other.to_string())),
        }
    }
}
/// A fleet or human role, carried as data on every actor reference.
///
/// The roster is intentionally small: investigation sits behind
/// `Investigator` (blast-radius and suspect-change work are assignments
/// of that role), drafting behind `Fixer` and `Comms`, checking behind
/// `Verifier`, and coordination behind `Commander`. Approving a packet
/// is a human act recorded by principal, not a fleet role: the approver
/// rides on an [`ActorRef`] but no role is required of them, only that
/// they are not the packet's author.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommanderRole {
    /// Coordinator actor: leases work, assembles packets, schedules
    /// verification. Never approves, widens, or executes.
    Commander,
    /// Investigation: blast radius, suspect ranking, hypothesis proposals.
    Investigator,
    /// Fixer: drafts a worktree fix (W1) and may draft commands (W2).
    Fixer,
    /// Verifier: a distinct session that re-runs the verify command and
    /// records the output hash. Never edits the work it verifies.
    Verifier,
    /// Comms drafter: drafts stakeholder text (W3). Never posts it.
    Comms,
}
impl CommanderRole {
    /// The canonical wire name of this role.
    pub fn as_str(&self) -> &'static str {
        match self {
            CommanderRole::Commander => "commander",
            CommanderRole::Investigator => "investigator",
            CommanderRole::Fixer => "fixer",
            CommanderRole::Verifier => "verifier",
            CommanderRole::Comms => "comms",
        }
    }
}
impl fmt::Display for CommanderRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for CommanderRole {
    type Err = IncidentError;

    fn from_str(input: &str) -> Result<Self, IncidentError> {
        match input {
            "commander" => Ok(CommanderRole::Commander),
            "investigator" => Ok(CommanderRole::Investigator),
            "fixer" => Ok(CommanderRole::Fixer),
            "verifier" => Ok(CommanderRole::Verifier),
            "comms" => Ok(CommanderRole::Comms),
            other => Err(IncidentError::UnknownRole(other.to_string())),
        }
    }
}
/// Who did something: a principal, the role they acted in, and the
/// session they acted from. The principal is the accountable identity
/// (author≠approver and fixer≠verifier compare principals); the session
/// distinguishes concurrent work by the same principal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ActorRef {
    /// Accountable principal identifier (a person or worker identity).
    pub principal_id: String,
    /// Role the actor acted in for this packet.
    pub role: CommanderRole,
    /// Session identifier the act happened in; may be empty for a human
    /// act recorded outside a fleet session.
    pub session_id: String,
}
impl ActorRef {
    /// Build an actor reference from principal, role, and session.
    pub fn new(
        principal_id: impl Into<String>,
        role: CommanderRole,
        session_id: impl Into<String>,
    ) -> ActorRef {
        ActorRef {
            principal_id: principal_id.into(),
            role,
            session_id: session_id.into(),
        }
    }
}
/// Reference to the incident bundle revision this work is pinned to. The
/// bundle bytes live outside these types; the reference is what binds a
/// packet to the exact revision it was drafted against.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BundleRef {
    /// Bundle identifier.
    pub bundle_id: String,
    /// Bundle revision number the fleet was leased over.
    pub revision: u64,
    /// Hash of the bundle manifest at that revision.
    pub manifest_hash: String,
}
impl BundleRef {
    /// Build a bundle reference from id, revision, and manifest hash.
    pub fn new(
        bundle_id: impl Into<String>,
        revision: u64,
        manifest_hash: impl Into<String>,
    ) -> BundleRef {
        BundleRef {
            bundle_id: bundle_id.into(),
            revision,
            manifest_hash: manifest_hash.into(),
        }
    }

    fn validate(&self) -> Result<(), IncidentError> {
        require_non_empty("bundle_id", &self.bundle_id)?;
        require_non_empty("bundle manifest_hash", &self.manifest_hash)
    }
}
/// Reference to one hypothesis proposal: the proposal's id plus the hash
/// of its statement, so accepting a hypothesis binds the exact words
/// that were proposed, not a later edit of them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HypothesisRef {
    /// Hypothesis proposal identifier.
    pub id: String,
    /// Hash of the hypothesis statement as proposed.
    pub proposal_hash: String,
}
impl HypothesisRef {
    /// Build a hypothesis reference from id and proposal hash.
    pub fn new(id: impl Into<String>, proposal_hash: impl Into<String>) -> HypothesisRef {
        HypothesisRef {
            id: id.into(),
            proposal_hash: proposal_hash.into(),
        }
    }

    fn validate(&self) -> Result<(), IncidentError> {
        require_non_empty("hypothesis id", &self.id)?;
        require_non_empty("hypothesis proposal_hash", &self.proposal_hash)
    }
}
/// One evidence anchor: where a fact came from, pinned to the revision
/// it was read at, with the hash that seals the anchored content.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EvidenceAnchor {
    /// Source the evidence was read from (a path, ref, or record id).
    pub source: String,
    /// Revision of the source the evidence was pinned at.
    pub pinned_revision: String,
    /// When the evidence was recorded, in milliseconds since the epoch.
    pub recorded_at_ms: i64,
    /// Hash of the anchored content.
    pub hash: String,
}
impl EvidenceAnchor {
    /// Build an evidence anchor from its four fields.
    pub fn new(
        source: impl Into<String>,
        pinned_revision: impl Into<String>,
        recorded_at_ms: i64,
        hash: impl Into<String>,
    ) -> EvidenceAnchor {
        EvidenceAnchor {
            source: source.into(),
            pinned_revision: pinned_revision.into(),
            recorded_at_ms,
            hash: hash.into(),
        }
    }

    fn validate(&self) -> Result<(), IncidentError> {
        require_non_empty("evidence source", &self.source)?;
        require_non_empty("evidence pinned_revision", &self.pinned_revision)?;
        require_non_empty("evidence hash", &self.hash)
    }
}
/// Verification evidence: the command a distinct verifier session
/// re-ran, and the hash of what it produced. The fixer's own claim that
/// tests pass is untrusted input; this record is the verifier's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyEvidence {
    /// The verify command that was re-run.
    pub command: String,
    /// Hash of the verify run's output.
    pub output_hash: String,
    /// The verifier who re-ran it; never the packet's author.
    pub verifier: ActorRef,
}
impl VerifyEvidence {
    /// Build verify evidence from command, output hash, and verifier.
    pub fn new(
        command: impl Into<String>,
        output_hash: impl Into<String>,
        verifier: ActorRef,
    ) -> VerifyEvidence {
        VerifyEvidence {
            command: command.into(),
            output_hash: output_hash.into(),
            verifier,
        }
    }
}
/// One proposed action, as data only. Variants are the four write
/// classes; payloads carry exactly what an approver reviews and nothing
/// that executes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposedAction {
    /// W1 — a drafted pull request: the worktree branch, the diff hash
    /// an approver can recompute, and the target the draft PR would open
    /// against. Opening it is an executor act outside this module.
    PullRequestDraft {
        /// Worktree branch carrying the fix.
        branch: String,
        /// Hash of the branch diff as verified.
        diff_hash: String,
        /// Target the draft pull request would open against.
        target: String,
    },
    /// W2 — an exact command as draft text, with the target system it
    /// applies to and an optional dry-run preview. This module never
    /// runs it; a human or their pipeline does, after approval.
    CommandDraft {
        /// Command text, rendered to the approver verbatim.
        command: String,
        /// Target system or service the command applies to.
        target: String,
        /// Optional dry-run or diff preview from the target system.
        dry_run_preview: Option<String>,
    },
    /// W3 — a comms draft for one channel. Posting happens only through
    /// a human-owned path outside this module.
    CommsDraft {
        /// Channel the draft is written for.
        channel: String,
        /// Draft text.
        draft_text: String,
    },
    /// W4 — acceptance of one hypothesis ref. Carries the ref only; the
    /// acceptance act itself is what approval of this packet records.
    HypothesisAccept {
        /// The hypothesis being proposed for acceptance.
        hypothesis: HypothesisRef,
    },
}
impl ProposedAction {
    /// The write class of this action.
    pub fn write_class(&self) -> WriteClass {
        match self {
            ProposedAction::PullRequestDraft { .. } => WriteClass::PullRequest,
            ProposedAction::CommandDraft { .. } => WriteClass::CommandDraft,
            ProposedAction::CommsDraft { .. } => WriteClass::CommsDraft,
            ProposedAction::HypothesisAccept { .. } => WriteClass::HypothesisAccept,
        }
    }

    /// The single target this action is scoped to: pull-request target,
    /// command target system, comms channel, or hypothesis id.
    pub fn scope_target(&self) -> &str {
        match self {
            ProposedAction::PullRequestDraft { target, .. } => target,
            ProposedAction::CommandDraft { target, .. } => target,
            ProposedAction::CommsDraft { channel, .. } => channel,
            ProposedAction::HypothesisAccept { hypothesis, .. } => &hypothesis.id,
        }
    }

    /// The capability scope this action would be approved under.
    pub fn scope(&self) -> CapabilityScope {
        CapabilityScope {
            write_class: self.write_class(),
            target: self.scope_target().to_string(),
        }
    }

    fn validate(&self) -> Result<(), IncidentError> {
        match self {
            ProposedAction::PullRequestDraft {
                branch,
                diff_hash,
                target,
            } => {
                require_non_empty("pull request branch", branch)?;
                require_non_empty("pull request diff_hash", diff_hash)?;
                require_non_empty("pull request target", target)
            }
            ProposedAction::CommandDraft {
                command, target, ..
            } => {
                require_non_empty("command draft command", command)?;
                require_non_empty("command draft target", target)
            }
            ProposedAction::CommsDraft {
                channel,
                draft_text,
            } => {
                require_non_empty("comms channel", channel)?;
                require_non_empty("comms draft_text", draft_text)
            }
            ProposedAction::HypothesisAccept { hypothesis } => hypothesis.validate(),
        }
    }
}
/// What an approval capability is scoped to: exactly one write class
/// against exactly one target. A capability minted for one scope
/// consumed against another is refused.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CapabilityScope {
    /// The single write class the capability covers.
    pub write_class: WriteClass,
    /// The single target the capability covers.
    pub target: String,
}
/// The single-use, expiring capability minted at approval.
///
/// Every field is binding data: the packet hash it was minted for, the
/// scope it covers, and the millisecond instant after which it is dead.
/// The id is a deterministic derivation over the binding fields (see the
/// module docs on keys). Possession of this struct is not what spends
/// it — the lifecycle transition in [`ActionPacket::consume_capability`]
/// is, and it can fire once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalCapability {
    /// Deterministic identifier derived from the binding fields.
    pub capability_id: String,
    /// Packet hash this capability is bound to.
    pub packet_hash: String,
    /// The one scope this capability covers.
    pub scope: CapabilityScope,
    /// Expiry in milliseconds since the epoch; valid strictly before it.
    pub expires_at_ms: i64,
}
/// Why an action was refused. Machine-readable so a later slice can
/// render the same refusals in a log without parsing prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// The packet no longer hashes to what was drafted or approved.
    HashMismatch,
    /// The capability was consumed at or after its expiry.
    ExpiredCapability,
    /// Consumption was attempted outside the approved scope.
    ScopeMismatch,
    /// A human rejected the packet.
    RejectedByCommander,
}
/// Lifecycle state of one [`ActionPacket`].
///
/// `Draft -> Approved -> Executed`, with `Refused` reachable from
/// `Draft` (rejection, or drift found at approval) and from `Approved`
/// (drift, expiry, or scope mismatch found at consumption, or rejection
/// before use). `Executed` and `Refused` are terminal: no transition
/// leaves them, which is what makes a capability single-use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActionState {
    /// Drafted, awaiting a named human's approval. No write tool exists
    /// for this packet yet.
    Draft,
    /// Approved by a named human for exactly the stored packet hash.
    /// The capability is live until `expires_at_ms`.
    Approved {
        /// Who approved: a named principal, never the packet's author.
        approver: ActorRef,
        /// When approval happened, in milliseconds since the epoch.
        approved_at_ms: i64,
        /// Capability expiry, in milliseconds since the epoch. Always
        /// equal to the capability's own expiry.
        expires_at_ms: i64,
        /// The capability minted by this approval.
        capability: ApprovalCapability,
    },
    /// The capability was consumed exactly once, in scope, before
    /// expiry, against an undrifted packet.
    Executed {
        /// When consumption happened, in milliseconds since the epoch.
        executed_at_ms: i64,
    },
    /// Terminal refusal, with its machine-readable reason.
    Refused {
        /// Why the packet was refused.
        reason: RefusalReason,
        /// Human-readable detail recorded at refusal time.
        detail: String,
        /// When refusal happened, in milliseconds since the epoch.
        refused_at_ms: i64,
    },
}
impl ActionState {
    /// The canonical wire name of this state.
    pub fn as_str(&self) -> &'static str {
        match self {
            ActionState::Draft => "draft",
            ActionState::Approved { .. } => "approved",
            ActionState::Executed { .. } => "executed",
            ActionState::Refused { .. } => "refused",
        }
    }

    /// The live capability, if this state is `Approved`.
    pub fn capability(&self) -> Option<&ApprovalCapability> {
        match self {
            ActionState::Approved { capability, .. } => Some(capability),
            _ => None,
        }
    }
}
/// Why an incident-packet operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncidentError {
    /// A `format` field is not the format this slice mints.
    UnsupportedFormat(String),
    /// A required field was empty (whitespace-only counts as empty).
    EmptyField {
        /// Name of the empty field.
        field: &'static str,
    },
    /// A write-class string names no [`WriteClass`].
    UnknownWriteClass(String),
    /// A role string names no [`CommanderRole`].
    UnknownRole(String),
    /// A stored hash differs from the hash the fields produce now, or a
    /// presented hash differs from the bound hash.
    HashMismatch {
        /// Hash that was stored or bound.
        expected: String,
        /// Hash that was found (recomputed or presented).
        found: String,
    },
    /// An action names a different incident than its packet.
    IncidentMismatch {
        /// Incident id the packet carries.
        expected: String,
        /// Incident id the action carries.
        found: String,
    },
    /// An action is pinned to a different bundle revision than its packet.
    BundleMismatch {
        /// Bundle ref the packet carries.
        expected: BundleRef,
        /// Bundle ref the action carries.
        found: BundleRef,
    },
    /// The approver is the packet's author (author≠approver).
    AuthorIsApprover {
        /// The shared principal id.
        principal: String,
    },
    /// The verifier is the packet's author (fixer≠verifier).
    VerifierIsAuthor {
        /// The shared principal id.
        principal: String,
    },
    /// An actor's role does not match the role the action requires.
    RoleMismatch {
        /// What the field was required to be.
        required: &'static str,
        /// Principal whose role was wrong.
        principal: String,
        /// Role found.
        found: CommanderRole,
    },
    /// The lifecycle does not allow this transition from this state.
    InvalidTransition {
        /// Action the transition was attempted on.
        action_id: String,
        /// State the action is in.
        from: &'static str,
        /// Transition that was attempted.
        to: &'static str,
    },
    /// An approval expiry that is not in the future.
    InvalidExpiry {
        /// Expiry that was offered, in milliseconds since the epoch.
        expires_at_ms: i64,
        /// Current time offered alongside it.
        now_ms: i64,
    },
    /// A capability consumed at or after its expiry.
    ExpiredCapability {
        /// Capability expiry, in milliseconds since the epoch.
        expires_at_ms: i64,
        /// Time consumption was attempted.
        now_ms: i64,
    },
    /// Consumption attempted outside the approved scope.
    ScopeMismatch {
        /// Scope bound into the capability.
        expected: CapabilityScope,
        /// Scope presented at consumption.
        found: CapabilityScope,
    },
    /// No action with this id exists in the incident packet.
    ActionNotFound {
        /// Action identifier that was looked up.
        action_id: String,
    },
    /// The input was not a parseable incident-packet JSON document.
    InvalidJson(String),
}
impl IncidentError {
    fn hash_mismatch(expected: String, found: String) -> IncidentError {
        IncidentError::HashMismatch { expected, found }
    }
}
impl fmt::Display for IncidentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IncidentError::UnsupportedFormat(found) => {
                write!(f, "unsupported incident packet format {found:?}")
            }
            IncidentError::EmptyField { field } => {
                write!(f, "incident packet field {field} must not be empty")
            }
            IncidentError::UnknownWriteClass(found) => {
                write!(f, "unknown write class {found:?}")
            }
            IncidentError::UnknownRole(found) => write!(f, "unknown commander role {found:?}"),
            IncidentError::HashMismatch { expected, found } => write!(
                f,
                "incident packet hash mismatch: expected {expected}, found {found}"
            ),
            IncidentError::IncidentMismatch { expected, found } => write!(
                f,
                "action incident_id {found:?} does not match packet id {expected:?}"
            ),
            IncidentError::BundleMismatch { expected, found } => write!(
                f,
                "action bundle {} rev {} does not match packet bundle {} rev {}",
                found.bundle_id, found.revision, expected.bundle_id, expected.revision,
            ),
            IncidentError::AuthorIsApprover { principal } => {
                write!(f, "approver {principal:?} is the packet author")
            }
            IncidentError::VerifierIsAuthor { principal } => {
                write!(f, "verifier {principal:?} is the packet author")
            }
            IncidentError::RoleMismatch {
                required,
                principal,
                found,
            } => write!(
                f,
                "actor {principal:?} must act as {required}, found role {found}"
            ),
            IncidentError::InvalidTransition {
                action_id,
                from,
                to,
            } => write!(
                f,
                "action {action_id:?} cannot move {from} -> {to} from its current state"
            ),
            IncidentError::InvalidExpiry {
                expires_at_ms,
                now_ms,
            } => write!(
                f,
                "approval expiry {expires_at_ms} is not after now {now_ms}"
            ),
            IncidentError::ExpiredCapability {
                expires_at_ms,
                now_ms,
            } => write!(
                f,
                "capability expired at {expires_at_ms}, consumption attempted at {now_ms}"
            ),
            IncidentError::ScopeMismatch { expected, found } => write!(
                f,
                "capability scope {}:{:?} does not cover presented scope {}:{:?}",
                expected.write_class, expected.target, found.write_class, found.target,
            ),
            IncidentError::ActionNotFound { action_id } => {
                write!(f, "incident packet has no action {action_id:?}")
            }
            IncidentError::InvalidJson(message) => {
                write!(f, "invalid incident packet JSON: {message}")
            }
        }
    }
}
impl std::error::Error for IncidentError {}

fn require_non_empty(field: &'static str, value: &str) -> Result<(), IncidentError> {
    if value.trim().is_empty() {
        Err(IncidentError::EmptyField { field })
    } else {
        Ok(())
    }
}
/// The core fields of an [`ActionPacketDraft`]: everything a packet hash
/// seals, before lifecycle begins. Kept separate from [`ActionPacket`]
/// so the draft constructor stays one argument and clippy-quiet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionPacketDraft {
    /// Action identifier, unique within its incident packet.
    pub id: String,
    /// Incident packet this action belongs to.
    pub incident_id: String,
    /// Bundle revision this action is pinned to.
    pub bundle_ref: BundleRef,
    /// The proposed action, as data.
    pub action: ProposedAction,
    /// Evidence anchors bound to this action.
    pub evidence_refs: Vec<EvidenceAnchor>,
    /// Blast-radius symbol ids at the pinned graph revision; empty for
    /// classes where no symbol set applies.
    pub blast_radius_symbols: Vec<String>,
    /// Verification evidence from a distinct verifier session, if any.
    pub verify: Option<VerifyEvidence>,
    /// Rollback plan. Required non-empty for W1 and W2; may be empty for
    /// W3 and W4, where there is nothing to roll back.
    pub rollback: String,
    /// Who drafted this packet.
    pub proposed_by: ActorRef,
}
/// One write-shaped action and its approval lifecycle.
///
/// `packet_hash` seals the core fields (see [`ActionPacket::core_value`])
/// and nothing else — not the state, not the approver, not the
/// capability — so approval can bind the hash, and any later edit to a
/// core field is detectable as drift against it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionPacket {
    /// Always [`ACTION_PACKET_FORMAT`] in a minted packet.
    pub format: String,
    /// Action identifier, unique within its incident packet.
    pub id: String,
    /// Incident packet this action belongs to.
    pub incident_id: String,
    /// Bundle revision this action is pinned to.
    pub bundle_ref: BundleRef,
    /// The proposed action, as data.
    pub action: ProposedAction,
    /// Evidence anchors bound to this action.
    pub evidence_refs: Vec<EvidenceAnchor>,
    /// Blast-radius symbol ids at the pinned graph revision.
    pub blast_radius_symbols: Vec<String>,
    /// Verification evidence from a distinct verifier session, if any.
    pub verify: Option<VerifyEvidence>,
    /// Rollback plan (required for W1/W2, see [`ActionPacketDraft`]).
    pub rollback: String,
    /// Who drafted this packet.
    pub proposed_by: ActorRef,
    /// SHA-256 (hex) of the canonical core fields.
    pub packet_hash: String,
    /// Approval lifecycle state.
    pub state: ActionState,
}
