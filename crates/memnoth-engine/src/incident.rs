//! Incident packets: one investigation result, and the approval lifecycle
//! of each write-shaped action it carries.
//!
//! This module is pure data plus pure checks. It reads no files, opens no
//! store, runs no command, and talks to no network. An incident packet
//! names a sealed-resolution bundle revision by reference (the bundle
//! itself lives outside these types), lists the hypothesis refs it rests
//! on, carries evidence anchors, and holds one [`ActionPacket`] per
//! proposed action. Each action is data only: a pull-request draft (W1), a
//! command draft (W2), a comms draft (W3), or a hypothesis-accept (W4).
//! Constructing, approving, or consuming a packet here executes nothing —
//! in particular a W2 command draft is text a human may run elsewhere,
//! never something this module runs.
//!
//! The approval wall is a state machine, not a prompt promise:
//! `Draft -> Approved { approver, expires } -> Executed`, or `-> Refused`
//! when a check fails. Approval mints an [`ApprovalCapability`] bound to
//! the action's packet hash, its scope (write class + target), and an
//! expiry. Consumption is single-use: once an action is `Executed` its
//! capability is spent, and a second consume fails. Consumption is also
//! refuse-on-drift: if the packet's recomputed hash differs from the hash
//! stored at draft time or bound into the capability — because the diff,
//! evidence, rollback, or any other core field changed after approval —
//! consumption is refused and the action moves to `Refused`.
//!
//! Integrity here is SHA-256 over the canonical JSON of each action's
//! core fields (everything except the hash, lifecycle state, and
//! capability). That is tamper evidence only: anyone can recompute the
//! hash, so this slice carries **no signing keys and no secret capability
//! material**. The capability id is a deterministic derivation over the
//! binding fields, useful as an identifier; minting a secret, verifiable
//! credential (for example an HMAC over those fields under a key held
//! outside this module) belongs to the slice that wires approval to an
//! executor. Until then an `Executed` state proves "these pure checks
//! passed in order", never "a credential was presented".
//!
//! Role separation is recorded as data and checked where the spec makes
//! it mechanical: the approver is never the packet's author; a verifier
//! is never the author whose work is verified; a W1 draft is authored by
//! the fixer role, a W3 draft by the comms role, and a W4 acceptance by
//! an investigator. Roles ride on [`ActorRef`] alongside the principal
//! and session identifiers, so a later slice can render who proposed,
//! who verified, and who approved without re-deriving anything.
//!
//! Times are milliseconds since the epoch, by parameter: every check
//! takes `now_ms` rather than reading a clock, so the whole lifecycle is
//! deterministic and testable. A capability is valid strictly while
//! `now_ms < expires_at_ms`.
//!
//! Empty-state honesty lives with callers (an investigation with no
//! anchored evidence drafts no fix packet); this slice's job is narrower:
//! whatever packets exist are internally consistent, hash-bound, and
//! impossible to execute out of lifecycle order.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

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

impl ActionPacket {
    /// Draft a packet: validate the core fields and role separation,
    /// then seal it with its packet hash. The packet starts in `Draft`;
    /// no capability exists until a human approves.
    pub fn draft(draft: ActionPacketDraft) -> Result<Self, IncidentError> {
        let mut packet = ActionPacket {
            format: ACTION_PACKET_FORMAT.to_string(),
            id: draft.id,
            incident_id: draft.incident_id,
            bundle_ref: draft.bundle_ref,
            action: draft.action,
            evidence_refs: draft.evidence_refs,
            blast_radius_symbols: draft.blast_radius_symbols,
            verify: draft.verify,
            rollback: draft.rollback,
            proposed_by: draft.proposed_by,
            packet_hash: String::new(),
            state: ActionState::Draft,
        };
        packet.validate()?;
        packet.packet_hash = packet.recomputed_packet_hash();
        Ok(packet)
    }

    /// Validate format, required fields, and role separation. Called by
    /// [`ActionPacket::draft`] and by incident-packet minting, so a
    /// hand-assembled packet cannot skip the checks by avoiding `draft`.
    pub fn validate(&self) -> Result<(), IncidentError> {
        if self.format != ACTION_PACKET_FORMAT {
            return Err(IncidentError::UnsupportedFormat(self.format.clone()));
        }
        require_non_empty("action id", &self.id)?;
        require_non_empty("incident_id", &self.incident_id)?;
        self.bundle_ref.validate()?;
        self.action.validate()?;
        for anchor in &self.evidence_refs {
            anchor.validate()?;
        }
        if matches!(
            self.action.write_class(),
            WriteClass::PullRequest | WriteClass::CommandDraft
        ) {
            require_non_empty("rollback", &self.rollback)?;
        }
        require_non_empty("proposed_by principal_id", &self.proposed_by.principal_id)?;
        match &self.action {
            ProposedAction::PullRequestDraft { .. } => {
                require_role(
                    &self.proposed_by,
                    CommanderRole::Fixer,
                    "fixer for a W1 pull-request draft",
                )?;
            }
            ProposedAction::CommsDraft { .. } => {
                require_role(
                    &self.proposed_by,
                    CommanderRole::Comms,
                    "comms for a W3 comms draft",
                )?;
            }
            ProposedAction::HypothesisAccept { .. } => {
                require_role(
                    &self.proposed_by,
                    CommanderRole::Investigator,
                    "investigator for a W4 hypothesis-accept",
                )?;
            }
            ProposedAction::CommandDraft { .. } => {}
        }
        if let Some(verify) = &self.verify {
            require_non_empty("verify command", &verify.command)?;
            require_non_empty("verify output_hash", &verify.output_hash)?;
            require_non_empty("verifier principal_id", &verify.verifier.principal_id)?;
            require_role(
                &verify.verifier,
                CommanderRole::Verifier,
                "verifier for verify evidence",
            )?;
            if verify.verifier.principal_id == self.proposed_by.principal_id {
                return Err(IncidentError::VerifierIsAuthor {
                    principal: verify.verifier.principal_id.clone(),
                });
            }
        }
        Ok(())
    }

    /// The canonical value the packet hash seals: every core field, and
    /// none of `format`, `packet_hash`, `state`, or the capability.
    fn core_value(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "incident_id": self.incident_id,
            "bundle_ref": self.bundle_ref,
            "action": self.action,
            "evidence_refs": self.evidence_refs,
            "blast_radius_symbols": self.blast_radius_symbols,
            "verify": self.verify,
            "rollback": self.rollback,
            "proposed_by": self.proposed_by,
        })
    }

    /// The packet hash this packet's core fields produce right now.
    pub fn recomputed_packet_hash(&self) -> String {
        sha256_hex(&canonical_json(&self.core_value()))
    }

    /// Whether the stored packet hash matches the core fields.
    pub fn packet_hash_matches(&self) -> bool {
        self.recomputed_packet_hash() == self.packet_hash
    }

    /// The refuse-on-drift check, pure and non-mutating: the stored
    /// packet hash must still seal the current core fields. Approval
    /// and consumption both run it; a mismatch names both hashes.
    pub fn check_drift(&self) -> Result<(), IncidentError> {
        let recomputed = self.recomputed_packet_hash();
        if recomputed == self.packet_hash {
            Ok(())
        } else {
            Err(IncidentError::hash_mismatch(
                self.packet_hash.clone(),
                recomputed,
            ))
        }
    }

    /// Approve this draft as a named human: mint the single-use
    /// capability bound to the packet hash, scope, and expiry, and move
    /// to `Approved`.
    ///
    /// Refusals: approving a packet that has drifted since drafting
    /// moves it to `Refused` ([`RefusalReason::HashMismatch`]) — the
    /// bytes under review are no longer the bytes that were drafted.
    /// Approving as the packet's own author, or with an expiry not in
    /// the future, fails without a transition: a different approver, or
    /// a corrected expiry, can still approve the same draft.
    pub fn approve(
        &mut self,
        approver: ActorRef,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<&ApprovalCapability, IncidentError> {
        if self.state != ActionState::Draft {
            return Err(self.invalid_transition("approved"));
        }
        require_non_empty("approver principal_id", &approver.principal_id)?;
        if approver.principal_id == self.proposed_by.principal_id {
            return Err(IncidentError::AuthorIsApprover {
                principal: approver.principal_id,
            });
        }
        if expires_at_ms <= now_ms {
            return Err(IncidentError::InvalidExpiry {
                expires_at_ms,
                now_ms,
            });
        }
        if let Err(err) = self.check_drift() {
            let detail = err.to_string();
            self.set_refused(RefusalReason::HashMismatch, detail, now_ms);
            return Err(err);
        }
        let scope = self.action.scope();
        let capability = ApprovalCapability {
            capability_id: derive_capability_id(
                &self.id,
                &self.packet_hash,
                &scope,
                &approver.principal_id,
                expires_at_ms,
            ),
            packet_hash: self.packet_hash.clone(),
            scope,
            expires_at_ms,
        };
        self.state = ActionState::Approved {
            approver,
            approved_at_ms: now_ms,
            expires_at_ms,
            capability,
        };
        match &self.state {
            ActionState::Approved { capability, .. } => Ok(capability),
            _ => unreachable!("state was just set to Approved"),
        }
    }

    /// Refuse this packet with a reason: a human rejection from `Draft`
    /// or `Approved`. Terminal states refuse the refusal.
    pub fn refuse(
        &mut self,
        reason: RefusalReason,
        detail: impl Into<String>,
        now_ms: i64,
    ) -> Result<(), IncidentError> {
        match self.state {
            ActionState::Draft | ActionState::Approved { .. } => {
                self.set_refused(reason, detail.into(), now_ms);
                Ok(())
            }
            _ => Err(self.invalid_transition("refused")),
        }
    }

    /// Consume the approval capability exactly once: the presented hash
    /// and scope must match the capability's binding, the packet must
    /// not have drifted, and `now_ms` must be before expiry. Success
    /// moves the packet to `Executed`; every later consume is an invalid
    /// transition, which is the single-use property.
    ///
    /// A consume attempted on an approved packet that fails drift,
    /// expiry, or scope moves it to `Refused` with the matching reason:
    /// the capability is spent by the attempt either way, so a mismatched
    /// presentation cannot be retried into a match.
    pub fn consume_capability(
        &mut self,
        presented_packet_hash: &str,
        presented_scope: &CapabilityScope,
        now_ms: i64,
    ) -> Result<(), IncidentError> {
        let capability = match &self.state {
            ActionState::Approved { capability, .. } => capability.clone(),
            _ => return Err(self.invalid_transition("executed")),
        };
        if now_ms >= capability.expires_at_ms {
            let err = IncidentError::ExpiredCapability {
                expires_at_ms: capability.expires_at_ms,
                now_ms,
            };
            let detail = err.to_string();
            self.set_refused(RefusalReason::ExpiredCapability, detail, now_ms);
            return Err(err);
        }
        if let Err(err) = self.check_drift() {
            let detail = err.to_string();
            self.set_refused(RefusalReason::HashMismatch, detail, now_ms);
            return Err(err);
        }
        if presented_packet_hash != capability.packet_hash {
            let err = IncidentError::hash_mismatch(
                capability.packet_hash.clone(),
                presented_packet_hash.to_string(),
            );
            let detail = err.to_string();
            self.set_refused(RefusalReason::HashMismatch, detail, now_ms);
            return Err(err);
        }
        if *presented_scope != capability.scope {
            let err = IncidentError::ScopeMismatch {
                expected: capability.scope.clone(),
                found: presented_scope.clone(),
            };
            let detail = err.to_string();
            self.set_refused(RefusalReason::ScopeMismatch, detail, now_ms);
            return Err(err);
        }
        self.state = ActionState::Executed {
            executed_at_ms: now_ms,
        };
        Ok(())
    }

    fn set_refused(&mut self, reason: RefusalReason, detail: String, now_ms: i64) {
        self.state = ActionState::Refused {
            reason,
            detail,
            refused_at_ms: now_ms,
        };
    }

    fn invalid_transition(&self, to: &'static str) -> IncidentError {
        IncidentError::InvalidTransition {
            action_id: self.id.clone(),
            from: self.state.as_str(),
            to,
        }
    }
}

fn require_role(
    actor: &ActorRef,
    required: CommanderRole,
    context: &'static str,
) -> Result<(), IncidentError> {
    if actor.role == required {
        Ok(())
    } else {
        Err(IncidentError::RoleMismatch {
            required: context,
            principal: actor.principal_id.clone(),
            found: actor.role,
        })
    }
}

/// Deterministic capability identifier over the binding fields. Not a
/// secret: see the module docs. A later slice swaps this derivation for
/// a keyed one without changing the fields it binds.
fn derive_capability_id(
    action_id: &str,
    packet_hash: &str,
    scope: &CapabilityScope,
    approver_principal: &str,
    expires_at_ms: i64,
) -> String {
    sha256_hex(&format!(
        "mn-incident-capability/1\u{1f}{action_id}\u{1f}{packet_hash}\u{1f}{}\u{1f}{}\u{1f}{approver_principal}\u{1f}{expires_at_ms}",
        scope.write_class, scope.target,
    ))
}

/// One incident investigation result: a bundle-revision reference, the
/// hypothesis refs it rests on, and one [`ActionPacket`] per proposed
/// action, sealed under a content hash over the whole packet.
///
/// The content hash covers the actions' lifecycle states too, so it is a
/// snapshot seal: after an action is approved, executed, or refused,
/// call [`IncidentPacket::reseal_content_hash`] to re-seal the new
/// snapshot before [`IncidentPacket::verify`] will pass. Drift inside an
/// action is caught either way, by the action's own packet hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentPacket {
    /// Always [`INCIDENT_PACKET_FORMAT`] in a minted packet.
    pub format: String,
    /// Incident packet identifier.
    pub id: String,
    /// Bundle revision the whole investigation is pinned to.
    pub bundle_ref: BundleRef,
    /// Hypotheses this packet rests on (proposed, not yet accepted
    /// unless a W4 action below is approved and consumed).
    pub hypothesis_refs: Vec<HypothesisRef>,
    /// Proposed actions, each with its own approval lifecycle.
    pub actions: Vec<ActionPacket>,
    /// SHA-256 (hex) of the canonical form of every other field.
    pub content_hash: String,
}

impl IncidentPacket {
    /// Mint an incident packet: validate the refs, check every action
    /// belongs to this incident and bundle revision and is undrifted,
    /// then seal the packet with its content hash.
    pub fn mint(
        id: impl Into<String>,
        bundle_ref: BundleRef,
        hypothesis_refs: Vec<HypothesisRef>,
        actions: Vec<ActionPacket>,
    ) -> Result<Self, IncidentError> {
        let mut packet = IncidentPacket {
            format: INCIDENT_PACKET_FORMAT.to_string(),
            id: id.into(),
            bundle_ref,
            hypothesis_refs,
            actions,
            content_hash: String::new(),
        };
        packet.validate_contents()?;
        packet.content_hash = packet.recomputed_content_hash();
        Ok(packet)
    }

    /// Check this packet end to end: format, non-empty ids, hypothesis
    /// refs, every action's own validity, incident and bundle
    /// cross-references, every action's packet hash, and finally the
    /// content hash recomputed from the remaining fields.
    pub fn verify(&self) -> Result<(), IncidentError> {
        if self.format != INCIDENT_PACKET_FORMAT {
            return Err(IncidentError::UnsupportedFormat(self.format.clone()));
        }
        self.validate_contents()?;
        let recomputed = self.recomputed_content_hash();
        if recomputed != self.content_hash {
            return Err(IncidentError::hash_mismatch(
                self.content_hash.clone(),
                recomputed,
            ));
        }
        Ok(())
    }

    fn validate_contents(&self) -> Result<(), IncidentError> {
        require_non_empty("incident packet id", &self.id)?;
        self.bundle_ref.validate()?;
        for hypothesis in &self.hypothesis_refs {
            hypothesis.validate()?;
        }
        for action in &self.actions {
            action.validate()?;
            if action.incident_id != self.id {
                return Err(IncidentError::IncidentMismatch {
                    expected: self.id.clone(),
                    found: action.incident_id.clone(),
                });
            }
            if action.bundle_ref != self.bundle_ref {
                return Err(IncidentError::BundleMismatch {
                    expected: self.bundle_ref.clone(),
                    found: action.bundle_ref.clone(),
                });
            }
            action.check_drift()?;
        }
        Ok(())
    }

    /// The content hash this packet's fields produce right now.
    pub fn recomputed_content_hash(&self) -> String {
        compute_content_hash(self)
    }

    /// Whether the stored content hash matches the recomputed hash.
    pub fn content_hash_matches(&self) -> bool {
        self.recomputed_content_hash() == self.content_hash
    }

    /// Re-seal the content hash over the current fields. Call after a
    /// lifecycle transition on a contained action when the packet is
    /// meant to snapshot the new state.
    pub fn reseal_content_hash(&mut self) {
        self.content_hash = self.recomputed_content_hash();
    }

    /// The action with this id, if the packet carries one.
    pub fn find_action(&self, action_id: &str) -> Option<&ActionPacket> {
        self.actions.iter().find(|action| action.id == action_id)
    }

    /// The action with this id, mutably, if the packet carries one.
    pub fn find_action_mut(&mut self, action_id: &str) -> Option<&mut ActionPacket> {
        self.actions
            .iter_mut()
            .find(|action| action.id == action_id)
    }

    /// Approve the contained action with `action_id` by delegating to
    /// [`ActionPacket::approve`], then re-seal the packet.
    ///
    /// Every approval rule is the contained action's own: only a `Draft`
    /// can be approved, the approver must not be the action's author,
    /// `expires_at_ms` must be after `now_ms`, and a drifted action is
    /// moved to `Refused`. The content hash is re-sealed afterwards —
    /// including when drift moved the action to `Refused` — so the
    /// packet still verifies as a snapshot of the new state; the error
    /// is returned either way. An unknown `action_id` is refused with
    /// [`IncidentError::ActionNotFound`] and changes nothing.
    pub fn approve_action(
        &mut self,
        action_id: &str,
        approver: ActorRef,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<(), IncidentError> {
        let result = {
            let action =
                self.find_action_mut(action_id)
                    .ok_or_else(|| IncidentError::ActionNotFound {
                        action_id: action_id.to_string(),
                    })?;
            action.approve(approver, now_ms, expires_at_ms).map(|_| ())
        };
        self.reseal_content_hash();
        result
    }

    /// Refuse the contained action with `action_id` by delegating to
    /// [`ActionPacket::refuse`], then re-seal the packet.
    ///
    /// Only a `Draft` or `Approved` action can be refused; terminal
    /// states refuse the refusal with
    /// [`IncidentError::InvalidTransition`]. An unknown `action_id` is
    /// refused with [`IncidentError::ActionNotFound`] and changes
    /// nothing.
    pub fn refuse_action(
        &mut self,
        action_id: &str,
        reason: RefusalReason,
        detail: impl Into<String>,
        now_ms: i64,
    ) -> Result<(), IncidentError> {
        let result = {
            let action =
                self.find_action_mut(action_id)
                    .ok_or_else(|| IncidentError::ActionNotFound {
                        action_id: action_id.to_string(),
                    })?;
            action.refuse(reason, detail, now_ms)
        };
        self.reseal_content_hash();
        result
    }

    /// Execute the contained action with `action_id` by consuming its
    /// approval capability through [`ActionPacket::consume_capability`],
    /// then re-seal the packet.
    ///
    /// The hash and scope presented are the capability's own binding —
    /// the packet presents exactly what approval minted — so the checks
    /// that decide the outcome are the action's drift, expiry
    /// (`now_ms` strictly before `expires_at_ms`), and scope rules. For
    /// an action that is not `Approved` there is no capability to
    /// present; the presented values are then unreachable, because
    /// consumption refuses a non-approved state before checking them.
    /// A failed consumption from `Approved` moves the action to
    /// `Refused` (the capability is spent by the attempt) and the
    /// packet is re-sealed onto that state before the error is
    /// returned. An unknown `action_id` is refused with
    /// [`IncidentError::ActionNotFound`] and changes nothing.
    pub fn execute_action(&mut self, action_id: &str, now_ms: i64) -> Result<(), IncidentError> {
        let result = {
            let action =
                self.find_action_mut(action_id)
                    .ok_or_else(|| IncidentError::ActionNotFound {
                        action_id: action_id.to_string(),
                    })?;
            let (presented_hash, presented_scope) = match action.state.capability() {
                Some(capability) => (capability.packet_hash.clone(), capability.scope.clone()),
                None => (action.packet_hash.clone(), action.action.scope()),
            };
            action.consume_capability(&presented_hash, &presented_scope, now_ms)
        };
        self.reseal_content_hash();
        result
    }

    /// The canonical JSON form of the whole packet, hash included.
    pub fn to_canonical_json(&self) -> String {
        canonical_json(&serde_json::to_value(self).unwrap_or_default())
    }

    /// Parse a packet from JSON and verify it. A tampered document is
    /// rejected here, naming the failing check; use plain deserialisation
    /// plus [`IncidentPacket::verify`] to inspect an unverified packet.
    pub fn parse(input: &str) -> Result<Self, IncidentError> {
        let packet: IncidentPacket = serde_json::from_str(input)
            .map_err(|err| IncidentError::InvalidJson(err.to_string()))?;
        packet.verify()?;
        Ok(packet)
    }
}

impl FromStr for IncidentPacket {
    type Err = IncidentError;

    fn from_str(input: &str) -> Result<Self, IncidentError> {
        IncidentPacket::parse(input)
    }
}

/// SHA-256 (hex) of the canonical JSON of `packet` with `content_hash`
/// removed — the hash a minted packet seals itself with.
pub fn compute_content_hash(packet: &IncidentPacket) -> String {
    let mut preimage = serde_json::to_value(packet).unwrap_or_default();
    if let Value::Object(fields) = &mut preimage {
        fields.remove("content_hash");
    }
    sha256_hex(&canonical_json(&preimage))
}

/// Counts over one incident packet: actions by lifecycle state, actions
/// by write class, and the earliest live approval expiry. Produced by
/// [`packet_summary`]; rendering layers read this instead of recounting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketSummary {
    /// Incident packet identifier the counts were taken from.
    pub incident_id: String,
    /// Hypothesis refs carried by the packet.
    pub hypothesis_count: usize,
    /// Proposed actions carried by the packet.
    pub action_count: usize,
    /// Actions still in `Draft`, awaiting approval.
    pub draft_count: usize,
    /// Actions in `Approved`, holding a live capability.
    pub approved_count: usize,
    /// Actions in `Executed`; their capabilities are spent.
    pub executed_count: usize,
    /// Actions in `Refused`, a terminal state.
    pub refused_count: usize,
    /// W1 pull-request drafts.
    pub w1_count: usize,
    /// W2 command drafts.
    pub w2_count: usize,
    /// W3 comms drafts.
    pub w3_count: usize,
    /// W4 hypothesis-accepts.
    pub w4_count: usize,
    /// Earliest approval expiry among approved actions, in milliseconds
    /// since the epoch; `None` when no action is approved.
    pub oldest_expiry_ms: Option<i64>,
}

/// Build an incident packet from its bundle pin, hypothesis refs, and
/// proposed actions, authored by `author`, and seal it.
///
/// Role rules follow [`ActionPacket::validate`]: a W1 pull-request draft
/// must be proposed by the fixer role, a W3 comms draft by the comms
/// role, and a W4 hypothesis-accept by an investigator; a W2 command
/// draft may be proposed by any role, provided the author principal is
/// named. Every action is checked against the same single author, so a
/// mixed-class packet needs an author whose role satisfies each class it
/// carries. All actions start in `Draft` with `proposed_by` set to
/// `author`, and the packet is sealed through
/// [`IncidentPacket::mint`]'s content hash ([`compute_content_hash`]).
///
/// [`ProposedAction`] carries no ids, evidence, or rollback, so the
/// builder derives them deterministically: the packet id is the bundle
/// id, action ids are `<bundle_id>-act-<n>-<class>` in input order,
/// evidence and blast-radius lists start empty, verification starts
/// absent, and the rollback for W1/W2 (where slice 1 requires one) is
/// stamped from the action's own identifiers — reverting the W1 diff,
/// reversing the W2 command on its target. Callers with concrete
/// evidence anchors or an explicit rollback plan should draft each
/// action with [`ActionPacket::draft`] and mint with
/// [`IncidentPacket::mint`] instead of using this shorthand.
pub fn build_packet(
    bundle_ref: BundleRef,
    hypotheses: Vec<HypothesisRef>,
    actions: Vec<ProposedAction>,
    author: ActorRef,
) -> Result<IncidentPacket, IncidentError> {
    bundle_ref.validate()?;
    require_non_empty("author principal_id", &author.principal_id)?;
    for hypothesis in &hypotheses {
        hypothesis.validate()?;
    }
    let incident_id = bundle_ref.bundle_id.clone();
    let mut packets = Vec::with_capacity(actions.len());
    for (index, action) in actions.into_iter().enumerate() {
        action.validate()?;
        match action.write_class() {
            WriteClass::PullRequest => require_role(
                &author,
                CommanderRole::Fixer,
                "fixer for a W1 pull-request draft",
            )?,
            WriteClass::CommandDraft => {}
            WriteClass::CommsDraft => {
                require_role(&author, CommanderRole::Comms, "comms for a W3 comms draft")?
            }
            WriteClass::HypothesisAccept => require_role(
                &author,
                CommanderRole::Investigator,
                "investigator for a W4 hypothesis-accept",
            )?,
        }
        let rollback = match &action {
            ProposedAction::PullRequestDraft {
                branch, diff_hash, ..
            } => format!("revert {diff_hash} (branch {branch})"),
            ProposedAction::CommandDraft {
                command, target, ..
            } => {
                format!("reverse `{command}` on {target}")
            }
            ProposedAction::CommsDraft { .. } | ProposedAction::HypothesisAccept { .. } => {
                String::new()
            }
        };
        packets.push(ActionPacket::draft(ActionPacketDraft {
            id: format!(
                "{incident_id}-act-{}-{}",
                index + 1,
                action.write_class().as_str().to_ascii_lowercase()
            ),
            incident_id: incident_id.clone(),
            bundle_ref: bundle_ref.clone(),
            action,
            evidence_refs: Vec::new(),
            blast_radius_symbols: Vec::new(),
            verify: None,
            rollback,
            proposed_by: author.clone(),
        })?);
    }
    IncidentPacket::mint(incident_id, bundle_ref, hypotheses, packets)
}

/// Count an incident packet by lifecycle state and write class, and
/// find the earliest live approval expiry. Pure counting over the
/// packet as-is: it does not verify hashes, so verify first when
/// integrity matters.
pub fn packet_summary(packet: &IncidentPacket) -> PacketSummary {
    let mut summary = PacketSummary {
        incident_id: packet.id.clone(),
        hypothesis_count: packet.hypothesis_refs.len(),
        action_count: packet.actions.len(),
        draft_count: 0,
        approved_count: 0,
        executed_count: 0,
        refused_count: 0,
        w1_count: 0,
        w2_count: 0,
        w3_count: 0,
        w4_count: 0,
        oldest_expiry_ms: None,
    };
    for action in &packet.actions {
        match &action.state {
            ActionState::Draft => summary.draft_count += 1,
            ActionState::Approved { expires_at_ms, .. } => {
                summary.approved_count += 1;
                summary.oldest_expiry_ms = Some(match summary.oldest_expiry_ms {
                    Some(oldest) => oldest.min(*expires_at_ms),
                    None => *expires_at_ms,
                });
            }
            ActionState::Executed { .. } => summary.executed_count += 1,
            ActionState::Refused { .. } => summary.refused_count += 1,
        }
        match action.action.write_class() {
            WriteClass::PullRequest => summary.w1_count += 1,
            WriteClass::CommandDraft => summary.w2_count += 1,
            WriteClass::CommsDraft => summary.w3_count += 1,
            WriteClass::HypothesisAccept => summary.w4_count += 1,
        }
    }
    summary
}

/// Render a [`PacketSummary`] as deterministic plain text: one header line
/// with the action and hypothesis totals, then one line with the four
/// lifecycle-state counts. Pure formatting over the summary's fields — it
/// counts nothing, reads no clock, and touches no packet. Rendering layers
/// can use this instead of reformatting the counts themselves.
pub fn render_packet_summary_text(summary: &PacketSummary) -> String {
    format!(
        "packet actions={} hypotheses={}\ndraft={} approved={} executed={} refused={}",
        summary.action_count,
        summary.hypothesis_count,
        summary.draft_count,
        summary.approved_count,
        summary.executed_count,
        summary.refused_count,
    )
}

/// One lifecycle transition on a contained action, for
/// [`transition_action`]: the pure counterpart of the mutating helpers
/// [`approve_action`], [`refuse_action`], and [`execute_action`]. Each
/// variant carries exactly the parameters the corresponding
/// [`ActionPacket`] transition takes — no rule lives here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionTransition {
    /// Approve a `Draft` action: the approver, the approval time, and
    /// the capability expiry, in milliseconds since the epoch.
    Approve {
        /// Who approves: a named principal, never the action's author.
        approver: ActorRef,
        /// When approval happens, in milliseconds since the epoch.
        now_ms: i64,
        /// Capability expiry, in milliseconds since the epoch.
        expires_at_ms: i64,
    },
    /// Refuse a `Draft` or `Approved` action, with its reason, detail,
    /// and the refusal time in milliseconds since the epoch.
    Refuse {
        /// Why the action was refused.
        reason: RefusalReason,
        /// Human-readable detail recorded at refusal time.
        detail: String,
        /// When refusal happens, in milliseconds since the epoch.
        now_ms: i64,
    },
    /// Execute an `Approved` action by consuming its capability.
    Execute {
        /// When consumption happens, in milliseconds since the epoch;
        /// must be strictly before the capability expiry.
        now_ms: i64,
    },
}

/// Approve the action with `action_id` inside `packet`. Free-function
/// form of [`IncidentPacket::approve_action`]; see it for the rules.
pub fn approve_action(
    packet: &mut IncidentPacket,
    action_id: &str,
    approver: ActorRef,
    now_ms: i64,
    expires_at_ms: i64,
) -> Result<(), IncidentError> {
    packet.approve_action(action_id, approver, now_ms, expires_at_ms)
}

/// Refuse the action with `action_id` inside `packet`. Free-function
/// form of [`IncidentPacket::refuse_action`]; see it for the rules.
pub fn refuse_action(
    packet: &mut IncidentPacket,
    action_id: &str,
    reason: RefusalReason,
    detail: impl Into<String>,
    now_ms: i64,
) -> Result<(), IncidentError> {
    packet.refuse_action(action_id, reason, detail, now_ms)
}

/// Execute the action with `action_id` inside `packet`. Free-function
/// form of [`IncidentPacket::execute_action`]; see it for the rules.
pub fn execute_action(
    packet: &mut IncidentPacket,
    action_id: &str,
    now_ms: i64,
) -> Result<(), IncidentError> {
    packet.execute_action(action_id, now_ms)
}

/// Apply one [`ActionTransition`] to the action with `action_id`,
/// purely: clone `packet`, run the same transition the mutating
/// helpers run on the clone, and return the clone.
///
/// The input packet is never changed — on success the returned packet
/// carries the transitioned action and a re-sealed content hash, so it
/// verifies; on refusal (illegal transition, unknown id, drift,
/// expiry, or scope) the error is returned and the input stands. The
/// transition rules are exactly [`ActionPacket::approve`],
/// [`ActionPacket::refuse`], and [`ActionPacket::consume_capability`]
/// as reached through [`IncidentPacket::approve_action`] and its
/// siblings; nothing is re-derived here.
pub fn transition_action(
    packet: &IncidentPacket,
    action_id: &str,
    transition: ActionTransition,
) -> Result<IncidentPacket, IncidentError> {
    let mut cloned = packet.clone();
    match transition {
        ActionTransition::Approve {
            approver,
            now_ms,
            expires_at_ms,
        } => cloned.approve_action(action_id, approver, now_ms, expires_at_ms)?,
        ActionTransition::Refuse {
            reason,
            detail,
            now_ms,
        } => cloned.refuse_action(action_id, reason, detail, now_ms)?,
        ActionTransition::Execute { now_ms } => cloned.execute_action(action_id, now_ms)?,
    }
    Ok(cloned)
}

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex::encode(hasher.finalize())
}

/// Canonical JSON: object keys sorted, no insignificant whitespace,
/// arrays in order, scalars exactly as `serde_json` renders them.
fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => out.push_str(&serde_json::to_string(text).unwrap_or_default()),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_canonical(&fields[*key], out);
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000;
    const EXPIRY: i64 = 2_000_000;

    fn bundle() -> BundleRef {
        BundleRef::new("payments-incident", 9, "bundlehash9")
    }

    fn hypothesis() -> HypothesisRef {
        HypothesisRef::new("hyp-1", "hypstatementhash")
    }

    fn fixer() -> ActorRef {
        ActorRef::new("fixer-1", CommanderRole::Fixer, "sess-fixer")
    }

    fn investigator() -> ActorRef {
        ActorRef::new("inv-1", CommanderRole::Investigator, "sess-inv")
    }

    fn comms() -> ActorRef {
        ActorRef::new("comms-1", CommanderRole::Comms, "sess-comms")
    }

    fn verifier() -> ActorRef {
        ActorRef::new("ver-1", CommanderRole::Verifier, "sess-ver")
    }

    fn commander() -> ActorRef {
        ActorRef::new("cmdr-1", CommanderRole::Commander, "sess-cmdr")
    }

    fn evidence() -> Vec<EvidenceAnchor> {
        vec![EvidenceAnchor::new(
            "alerts/payments",
            "rev-42",
            NOW - 60_000,
            "evidencehash",
        )]
    }

    fn w1_draft() -> ActionPacketDraft {
        ActionPacketDraft {
            id: "act-w1".to_string(),
            incident_id: "inc-1".to_string(),
            bundle_ref: bundle(),
            action: ProposedAction::PullRequestDraft {
                branch: "fix/charge-retry".to_string(),
                diff_hash: "diffhash".to_string(),
                target: "payments/main".to_string(),
            },
            evidence_refs: evidence(),
            blast_radius_symbols: vec!["charge".to_string(), "retry".to_string()],
            verify: Some(VerifyEvidence::new("cargo test", "outhash", verifier())),
            rollback: "revert diffhash".to_string(),
            proposed_by: fixer(),
        }
    }

    fn approved_w1() -> ActionPacket {
        let mut packet = ActionPacket::draft(w1_draft()).unwrap();
        packet.approve(commander(), NOW, EXPIRY).unwrap();
        packet
    }

    fn w1_proposed() -> ProposedAction {
        ProposedAction::PullRequestDraft {
            branch: "fix/charge-retry".to_string(),
            diff_hash: "diffhash".to_string(),
            target: "payments/main".to_string(),
        }
    }

    fn w2_proposed() -> ProposedAction {
        ProposedAction::CommandDraft {
            command: "deploy revert payments@a1b2c3".to_string(),
            target: "payments-service".to_string(),
            dry_run_preview: Some("would roll back 1 release".to_string()),
        }
    }

    #[test]
    fn draft_seals_hash_and_round_trips() {
        let packet = ActionPacket::draft(w1_draft()).unwrap();
        assert_eq!(packet.format, ACTION_PACKET_FORMAT);
        assert_eq!(packet.state, ActionState::Draft);
        assert_eq!(packet.packet_hash.len(), 64);
        assert!(packet.packet_hash_matches());
        packet.validate().unwrap();
        packet.check_drift().unwrap();

        // Deterministic: drafting the same core twice seals identically.
        let again = ActionPacket::draft(w1_draft()).unwrap();
        assert_eq!(again.packet_hash, packet.packet_hash);

        let json = serde_json::to_string(&packet).unwrap();
        let parsed: ActionPacket = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, packet);
    }

    #[test]
    fn approval_binds_hash_scope_and_expiry() {
        let mut packet = ActionPacket::draft(w1_draft()).unwrap();
        let bound_hash = packet.packet_hash.clone();
        let capability = packet.approve(commander(), NOW, EXPIRY).unwrap().clone();
        assert_eq!(capability.packet_hash, bound_hash);
        assert_eq!(
            capability.scope,
            CapabilityScope {
                write_class: WriteClass::PullRequest,
                target: "payments/main".to_string(),
            }
        );
        assert_eq!(capability.expires_at_ms, EXPIRY);
        assert_eq!(capability.capability_id.len(), 64);
        assert!(matches!(packet.state, ActionState::Approved { .. }));
        assert_eq!(
            packet.state.capability(),
            Some(&capability),
            "approved state expiry and capability expiry agree"
        );
        // Approval must not change the sealed hash.
        assert_eq!(packet.packet_hash, bound_hash);
        assert!(packet.packet_hash_matches());
    }

    #[test]
    fn author_cannot_approve_own_packet() {
        let mut packet = ActionPacket::draft(w1_draft()).unwrap();
        let self_approval = ActorRef::new("fixer-1", CommanderRole::Commander, "sess-other");
        let err = packet.approve(self_approval, NOW, EXPIRY).unwrap_err();
        assert!(
            matches!(err, IncidentError::AuthorIsApprover { .. }),
            "{err:?}"
        );
        // No transition: a different human can still approve this draft.
        assert_eq!(packet.state, ActionState::Draft);
        packet.approve(commander(), NOW, EXPIRY).unwrap();
    }

    #[test]
    fn drift_at_approval_refuses_the_packet() {
        let mut packet = ActionPacket::draft(w1_draft()).unwrap();
        packet.rollback = "revert something else".to_string();
        assert!(!packet.packet_hash_matches());
        assert!(matches!(
            packet.check_drift(),
            Err(IncidentError::HashMismatch { .. })
        ));
        let err = packet.approve(commander(), NOW, EXPIRY).unwrap_err();
        assert!(matches!(err, IncidentError::HashMismatch { .. }), "{err:?}");
        assert!(matches!(
            packet.state,
            ActionState::Refused {
                reason: RefusalReason::HashMismatch,
                ..
            }
        ));
    }

    #[test]
    fn consume_executes_exactly_once() {
        let mut packet = approved_w1();
        let capability = packet.state.capability().unwrap().clone();
        packet
            .consume_capability(&capability.packet_hash, &capability.scope, NOW + 1)
            .unwrap();
        assert_eq!(
            packet.state,
            ActionState::Executed {
                executed_at_ms: NOW + 1
            }
        );
        // Single-use: the same capability presented again is spent.
        let err = packet
            .consume_capability(&capability.packet_hash, &capability.scope, NOW + 2)
            .unwrap_err();
        assert!(
            matches!(err, IncidentError::InvalidTransition { .. }),
            "{err:?}"
        );
        assert!(matches!(packet.state, ActionState::Executed { .. }));
    }

    #[test]
    fn consume_from_draft_has_no_capability_to_spend() {
        let mut packet = ActionPacket::draft(w1_draft()).unwrap();
        let hash = packet.packet_hash.clone();
        let scope = packet.action.scope();
        let err = packet
            .consume_capability(&hash, &scope, NOW + 1)
            .unwrap_err();
        assert!(
            matches!(err, IncidentError::InvalidTransition { .. }),
            "{err:?}"
        );
        assert_eq!(packet.state, ActionState::Draft);
    }

    #[test]
    fn expired_capability_is_refused_at_and_after_expiry() {
        let mut packet = approved_w1();
        let capability = packet.state.capability().unwrap().clone();
        let err = packet
            .consume_capability(&capability.packet_hash, &capability.scope, EXPIRY)
            .unwrap_err();
        assert!(
            matches!(err, IncidentError::ExpiredCapability { .. }),
            "{err:?}"
        );
        assert!(matches!(
            packet.state,
            ActionState::Refused {
                reason: RefusalReason::ExpiredCapability,
                ..
            }
        ));
        // One millisecond before expiry the same shape succeeds.
        let mut packet = approved_w1();
        let capability = packet.state.capability().unwrap().clone();
        packet
            .consume_capability(&capability.packet_hash, &capability.scope, EXPIRY - 1)
            .unwrap();
        assert!(matches!(packet.state, ActionState::Executed { .. }));
    }

    #[test]
    fn drifted_packet_is_refused_at_consumption() {
        // Presented hash is not the bound hash.
        let mut packet = approved_w1();
        let capability = packet.state.capability().unwrap().clone();
        let err = packet
            .consume_capability("otherhash", &capability.scope, NOW + 1)
            .unwrap_err();
        assert!(matches!(err, IncidentError::HashMismatch { .. }), "{err:?}");
        assert!(matches!(
            packet.state,
            ActionState::Refused {
                reason: RefusalReason::HashMismatch,
                ..
            }
        ));

        // Core fields edited after approval drift against the bound hash.
        let mut packet = approved_w1();
        let capability = packet.state.capability().unwrap().clone();
        packet.rollback = "quietly edited rollback".to_string();
        let err = packet
            .consume_capability(&capability.packet_hash, &capability.scope, NOW + 1)
            .unwrap_err();
        assert!(matches!(err, IncidentError::HashMismatch { .. }), "{err:?}");
        assert!(matches!(
            packet.state,
            ActionState::Refused {
                reason: RefusalReason::HashMismatch,
                ..
            }
        ));
    }

    #[test]
    fn out_of_scope_consumption_is_refused() {
        let mut packet = approved_w1();
        let capability = packet.state.capability().unwrap().clone();
        let wrong_scope = CapabilityScope {
            write_class: WriteClass::CommandDraft,
            target: "payments/main".to_string(),
        };
        let err = packet
            .consume_capability(&capability.packet_hash, &wrong_scope, NOW + 1)
            .unwrap_err();
        assert!(
            matches!(err, IncidentError::ScopeMismatch { .. }),
            "{err:?}"
        );
        assert!(matches!(
            packet.state,
            ActionState::Refused {
                reason: RefusalReason::ScopeMismatch,
                ..
            }
        ));
    }

    #[test]
    fn role_separation_is_checked_at_draft() {
        // A W1 draft must be authored by the fixer role.
        let mut draft = w1_draft();
        draft.proposed_by = investigator();
        assert!(matches!(
            ActionPacket::draft(draft),
            Err(IncidentError::RoleMismatch { .. })
        ));

        // A W3 draft must be authored by the comms role.
        let comms_by_fixer = ActionPacketDraft {
            action: ProposedAction::CommsDraft {
                channel: "status-page".to_string(),
                draft_text: "Investigating elevated charge failures.".to_string(),
            },
            proposed_by: fixer(),
            verify: None,
            rollback: String::new(),
            ..w1_draft()
        };
        assert!(matches!(
            ActionPacket::draft(comms_by_fixer),
            Err(IncidentError::RoleMismatch { .. })
        ));

        // The verifier is never the author (fixer≠verifier).
        let mut draft = w1_draft();
        draft.verify = Some(VerifyEvidence::new(
            "cargo test",
            "outhash",
            ActorRef::new("fixer-1", CommanderRole::Verifier, "sess-other"),
        ));
        assert!(matches!(
            ActionPacket::draft(draft),
            Err(IncidentError::VerifierIsAuthor { .. })
        ));

        // Verify evidence must come from the verifier role.
        let mut draft = w1_draft();
        draft.verify = Some(VerifyEvidence::new(
            "cargo test",
            "outhash",
            ActorRef::new("ver-1", CommanderRole::Investigator, "sess-ver"),
        ));
        assert!(matches!(
            ActionPacket::draft(draft),
            Err(IncidentError::RoleMismatch { .. })
        ));
    }

    #[test]
    fn human_refusal_and_terminal_states() {
        let mut packet = ActionPacket::draft(w1_draft()).unwrap();
        packet
            .refuse(RefusalReason::RejectedByCommander, "blast too wide", NOW)
            .unwrap();
        assert!(matches!(
            packet.state,
            ActionState::Refused {
                reason: RefusalReason::RejectedByCommander,
                ..
            }
        ));
        // Refused is terminal: no approve, no re-refuse.
        assert!(packet.approve(commander(), NOW, EXPIRY).is_err());
        assert!(
            packet
                .refuse(RefusalReason::RejectedByCommander, "again", NOW)
                .is_err()
        );
    }

    #[test]
    fn expiry_must_be_in_the_future_to_approve() {
        let mut packet = ActionPacket::draft(w1_draft()).unwrap();
        let err = packet.approve(commander(), NOW, NOW).unwrap_err();
        assert!(
            matches!(err, IncidentError::InvalidExpiry { .. }),
            "{err:?}"
        );
        assert_eq!(packet.state, ActionState::Draft);
    }

    fn all_class_actions() -> Vec<ActionPacket> {
        let command = ActionPacketDraft {
            id: "act-w2".to_string(),
            action: ProposedAction::CommandDraft {
                command: "deploy revert payments@a1b2c3".to_string(),
                target: "payments-service".to_string(),
                dry_run_preview: Some("would roll back 1 release".to_string()),
            },
            verify: None,
            rollback: "re-deploy payments@a1b2c3".to_string(),
            proposed_by: investigator(),
            ..w1_draft()
        };
        let comms_draft = ActionPacketDraft {
            id: "act-w3".to_string(),
            action: ProposedAction::CommsDraft {
                channel: "status-page".to_string(),
                draft_text: "Investigating elevated charge failures.".to_string(),
            },
            verify: None,
            rollback: String::new(),
            proposed_by: comms(),
            ..w1_draft()
        };
        let accept = ActionPacketDraft {
            id: "act-w4".to_string(),
            action: ProposedAction::HypothesisAccept {
                hypothesis: hypothesis(),
            },
            verify: None,
            rollback: String::new(),
            proposed_by: investigator(),
            ..w1_draft()
        };
        vec![
            ActionPacket::draft(w1_draft()).unwrap(),
            ActionPacket::draft(command).unwrap(),
            ActionPacket::draft(comms_draft).unwrap(),
            ActionPacket::draft(accept).unwrap(),
        ]
    }

    #[test]
    fn write_classes_map_to_scopes_as_data() {
        let actions = all_class_actions();
        let classes: Vec<WriteClass> = actions.iter().map(|a| a.action.write_class()).collect();
        assert_eq!(
            classes,
            vec![
                WriteClass::PullRequest,
                WriteClass::CommandDraft,
                WriteClass::CommsDraft,
                WriteClass::HypothesisAccept,
            ]
        );
        assert_eq!(actions[1].action.scope().target, "payments-service");
        assert_eq!(actions[2].action.scope().target, "status-page");
        assert_eq!(actions[3].action.scope().target, "hyp-1");
        for action in &actions {
            assert!(action.packet_hash_matches());
            assert_eq!(action.state, ActionState::Draft);
        }
    }

    #[test]
    fn incident_packet_mints_verifies_and_detects_tamper() {
        let packet =
            IncidentPacket::mint("inc-1", bundle(), vec![hypothesis()], all_class_actions())
                .unwrap();
        assert_eq!(packet.format, INCIDENT_PACKET_FORMAT);
        assert_eq!(packet.content_hash.len(), 64);
        packet.verify().unwrap();
        assert!(packet.content_hash_matches());
        assert_eq!(
            packet.find_action("act-w2").unwrap().action.write_class(),
            WriteClass::CommandDraft
        );
        assert!(packet.find_action("missing").is_none());

        let parsed = IncidentPacket::parse(&packet.to_canonical_json()).unwrap();
        assert_eq!(parsed, packet);

        // Tampering with a contained action breaks verification even
        // before the incident content hash is consulted.
        let mut tampered = packet.clone();
        tampered.actions[0].rollback = "edited after mint".to_string();
        assert!(matches!(
            tampered.verify(),
            Err(IncidentError::HashMismatch { .. })
        ));
        assert!(IncidentPacket::parse(&tampered.to_canonical_json()).is_err());

        // Unknown format is refused even with a self-consistent hash.
        let mut wrong_format = packet;
        wrong_format.format = "mn-incident-packet/0".to_string();
        wrong_format.reseal_content_hash();
        assert!(matches!(
            wrong_format.verify(),
            Err(IncidentError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn incident_packet_cross_checks_actions() {
        // An action drafted for another incident cannot join this packet.
        let mut foreign = w1_draft();
        foreign.incident_id = "inc-other".to_string();
        let foreign = ActionPacket::draft(foreign).unwrap();
        assert!(matches!(
            IncidentPacket::mint("inc-1", bundle(), vec![], vec![foreign]),
            Err(IncidentError::IncidentMismatch { .. })
        ));

        // Nor can one pinned to another bundle revision.
        let mut foreign = w1_draft();
        foreign.bundle_ref = BundleRef::new("payments-incident", 8, "bundlehash8");
        let foreign = ActionPacket::draft(foreign).unwrap();
        assert!(matches!(
            IncidentPacket::mint("inc-1", bundle(), vec![], vec![foreign]),
            Err(IncidentError::BundleMismatch { .. })
        ));

        // Nor one whose hash no longer seals its fields.
        let mut drifted = ActionPacket::draft(w1_draft()).unwrap();
        drifted.id = "act-w1-edited".to_string();
        assert!(matches!(
            IncidentPacket::mint("inc-1", bundle(), vec![], vec![drifted]),
            Err(IncidentError::HashMismatch { .. })
        ));
    }

    #[test]
    fn wire_names_round_trip() {
        for (class, name) in [
            (WriteClass::PullRequest, "W1"),
            (WriteClass::CommandDraft, "W2"),
            (WriteClass::CommsDraft, "W3"),
            (WriteClass::HypothesisAccept, "W4"),
        ] {
            assert_eq!(class.to_string(), name);
            assert_eq!(name.parse::<WriteClass>().unwrap(), class);
        }
        assert_eq!(
            "verifier".parse::<CommanderRole>().unwrap(),
            CommanderRole::Verifier
        );
        assert_eq!(CommanderRole::Comms.to_string(), "comms");
        assert!("nope".parse::<WriteClass>().is_err());
        assert!("nope".parse::<CommanderRole>().is_err());
    }

    #[test]
    fn build_packet_seals_hash_and_starts_every_action_draft() {
        let packet = build_packet(
            bundle(),
            vec![hypothesis()],
            vec![w1_proposed(), w2_proposed()],
            fixer(),
        )
        .unwrap();
        assert_eq!(packet.format, INCIDENT_PACKET_FORMAT);
        assert_eq!(packet.id, "payments-incident");
        assert_eq!(packet.bundle_ref, bundle());
        assert_eq!(packet.hypothesis_refs, vec![hypothesis()]);
        // Sealed with the existing content-hash function, and verifiable.
        assert_eq!(packet.content_hash.len(), 64);
        assert_eq!(packet.content_hash, compute_content_hash(&packet));
        assert!(packet.content_hash_matches());
        packet.verify().unwrap();
        assert_eq!(packet.actions.len(), 2);
        assert_eq!(packet.actions[0].id, "payments-incident-act-1-w1");
        assert_eq!(packet.actions[1].id, "payments-incident-act-2-w2");
        for action in &packet.actions {
            assert_eq!(action.state, ActionState::Draft);
            assert_eq!(action.incident_id, packet.id);
            assert_eq!(action.proposed_by, fixer());
            assert!(action.packet_hash_matches());
        }
        // Rollback is stamped from each action's own identifiers (W1/W2).
        assert_eq!(
            packet.actions[0].rollback,
            "revert diffhash (branch fix/charge-retry)"
        );
        assert_eq!(
            packet.actions[1].rollback,
            "reverse `deploy revert payments@a1b2c3` on payments-service"
        );
        // Deterministic: rebuilding the same inputs seals identically.
        let again = build_packet(
            bundle(),
            vec![hypothesis()],
            vec![w1_proposed(), w2_proposed()],
            fixer(),
        )
        .unwrap();
        assert_eq!(again, packet);
    }

    #[test]
    fn build_packet_refuses_wrong_role_author() {
        // W1 must be proposed by the fixer role.
        let err = build_packet(bundle(), vec![], vec![w1_proposed()], investigator()).unwrap_err();
        assert!(
            matches!(
                err,
                IncidentError::RoleMismatch {
                    found: CommanderRole::Investigator,
                    ..
                }
            ),
            "{err:?}"
        );

        // W3 must be proposed by the comms role.
        let w3 = ProposedAction::CommsDraft {
            channel: "status-page".to_string(),
            draft_text: "Investigating elevated charge failures.".to_string(),
        };
        assert!(matches!(
            build_packet(bundle(), vec![], vec![w3.clone()], fixer()),
            Err(IncidentError::RoleMismatch {
                found: CommanderRole::Fixer,
                ..
            })
        ));

        // W4 must be proposed by an investigator.
        let w4 = ProposedAction::HypothesisAccept {
            hypothesis: hypothesis(),
        };
        assert!(matches!(
            build_packet(bundle(), vec![hypothesis()], vec![w4], fixer()),
            Err(IncidentError::RoleMismatch {
                found: CommanderRole::Fixer,
                ..
            })
        ));

        // W2 may be proposed by any role, comms included...
        let packet = build_packet(bundle(), vec![], vec![w2_proposed()], comms()).unwrap();
        assert_eq!(packet.actions.len(), 1);
        assert_eq!(packet.actions[0].state, ActionState::Draft);
        packet.verify().unwrap();

        // ...but "any role" still requires a named principal.
        let anonymous = ActorRef::new("", CommanderRole::Fixer, "sess-anon");
        assert!(matches!(
            build_packet(bundle(), vec![], vec![w3], anonymous),
            Err(IncidentError::EmptyField { .. })
        ));
    }

    #[test]
    fn packet_summary_counts_by_state_and_class_and_finds_oldest_expiry() {
        let mut packet =
            IncidentPacket::mint("inc-1", bundle(), vec![hypothesis()], all_class_actions())
                .unwrap();
        packet.actions[0].approve(commander(), NOW, EXPIRY).unwrap();
        packet.actions[1]
            .approve(commander(), NOW, EXPIRY + 500_000)
            .unwrap();
        let capability = packet.actions[1].state.capability().unwrap().clone();
        packet.actions[1]
            .consume_capability(&capability.packet_hash, &capability.scope, NOW + 1)
            .unwrap();
        packet.actions[2]
            .refuse(RefusalReason::RejectedByCommander, "wording", NOW)
            .unwrap();
        // act-w4 stays Draft.

        let summary = packet_summary(&packet);
        assert_eq!(summary.incident_id, "inc-1");
        assert_eq!(summary.hypothesis_count, 1);
        assert_eq!(summary.action_count, 4);
        assert_eq!(summary.draft_count, 1);
        assert_eq!(summary.approved_count, 1);
        assert_eq!(summary.executed_count, 1);
        assert_eq!(summary.refused_count, 1);
        assert_eq!(summary.w1_count, 1);
        assert_eq!(summary.w2_count, 1);
        assert_eq!(summary.w3_count, 1);
        assert_eq!(summary.w4_count, 1);
        assert_eq!(summary.oldest_expiry_ms, Some(EXPIRY));

        // A fresh build is all Draft with no live expiry; an empty
        // packet counts zero everywhere.
        let built = build_packet(bundle(), vec![], vec![w1_proposed()], fixer()).unwrap();
        let summary = packet_summary(&built);
        assert_eq!(summary.draft_count, 1);
        assert_eq!(summary.w1_count, 1);
        assert_eq!(summary.oldest_expiry_ms, None);

        let empty = IncidentPacket::mint("inc-empty", bundle(), vec![], vec![]).unwrap();
        let summary = packet_summary(&empty);
        assert_eq!(summary.action_count, 0);
        assert_eq!(summary.draft_count + summary.approved_count, 0);
        assert_eq!(summary.executed_count + summary.refused_count, 0);
        assert_eq!(summary.oldest_expiry_ms, None);
    }

    #[test]
    fn render_packet_summary_text_is_exact_for_an_all_draft_packet() {
        let packet = build_packet(
            bundle(),
            vec![hypothesis()],
            vec![w1_proposed(), w2_proposed()],
            fixer(),
        )
        .unwrap();
        let text = render_packet_summary_text(&packet_summary(&packet));
        assert_eq!(
            text,
            "packet actions=2 hypotheses=1\ndraft=2 approved=0 executed=0 refused=0"
        );
    }

    #[test]
    fn render_packet_summary_text_is_exact_across_every_state() {
        let mut packet = build_packet(
            bundle(),
            vec![hypothesis()],
            vec![w1_proposed(), w2_proposed(), w2_proposed(), w2_proposed()],
            fixer(),
        )
        .unwrap();
        // act-1 (W1) stays Draft; the three W2 actions take the other states.
        approve_action(
            &mut packet,
            "payments-incident-act-2-w2",
            commander(),
            NOW,
            EXPIRY,
        )
        .unwrap();
        execute_action(&mut packet, "payments-incident-act-2-w2", NOW + 1).unwrap();
        refuse_action(
            &mut packet,
            "payments-incident-act-3-w2",
            RefusalReason::RejectedByCommander,
            "blast too wide",
            NOW,
        )
        .unwrap();
        approve_action(
            &mut packet,
            "payments-incident-act-4-w2",
            commander(),
            NOW,
            EXPIRY,
        )
        .unwrap();

        let text = render_packet_summary_text(&packet_summary(&packet));
        assert_eq!(
            text,
            "packet actions=4 hypotheses=1\ndraft=1 approved=1 executed=1 refused=1"
        );
    }

    fn packet_for_transitions() -> IncidentPacket {
        IncidentPacket::mint("inc-1", bundle(), vec![hypothesis()], all_class_actions()).unwrap()
    }

    #[test]
    fn approve_action_helper_approves_and_reseals() {
        let mut packet = packet_for_transitions();
        assert_eq!(packet_summary(&packet).draft_count, 4);

        approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap();
        let action = packet.find_action("act-w1").unwrap();
        assert!(matches!(action.state, ActionState::Approved { .. }));
        let capability = action.state.capability().unwrap();
        assert_eq!(capability.packet_hash, action.packet_hash);
        assert_eq!(capability.expires_at_ms, EXPIRY);

        // Re-sealed onto the new state: the packet still verifies.
        packet.verify().unwrap();
        let summary = packet_summary(&packet);
        assert_eq!(summary.draft_count, 3);
        assert_eq!(summary.approved_count, 1);
        assert_eq!(summary.oldest_expiry_ms, Some(EXPIRY));

        // The method form drives the same transition on another action.
        packet
            .approve_action("act-w2", commander(), NOW, EXPIRY + 1)
            .unwrap();
        packet.verify().unwrap();
        let summary = packet_summary(&packet);
        assert_eq!(summary.approved_count, 2);
        assert_eq!(summary.oldest_expiry_ms, Some(EXPIRY));
    }

    #[test]
    fn execute_and_refuse_helpers_drive_the_lifecycle() {
        let mut packet = packet_for_transitions();
        approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap();
        execute_action(&mut packet, "act-w1", NOW + 1).unwrap();
        assert!(matches!(
            packet.find_action("act-w1").unwrap().state,
            ActionState::Executed {
                executed_at_ms
            } if executed_at_ms == NOW + 1
        ));
        packet.verify().unwrap();

        refuse_action(
            &mut packet,
            "act-w2",
            RefusalReason::RejectedByCommander,
            "blast too wide",
            NOW,
        )
        .unwrap();
        assert!(matches!(
            packet.find_action("act-w2").unwrap().state,
            ActionState::Refused {
                reason: RefusalReason::RejectedByCommander,
                ..
            }
        ));
        packet.verify().unwrap();

        let summary = packet_summary(&packet);
        assert_eq!(summary.executed_count, 1);
        assert_eq!(summary.refused_count, 1);
        assert_eq!(summary.draft_count, 2);
        assert_eq!(summary.approved_count, 0);
        assert_eq!(summary.oldest_expiry_ms, None);
    }

    #[test]
    fn transition_action_clones_and_leaves_the_original_draft() {
        let packet = packet_for_transitions();
        let transitioned = transition_action(
            &packet,
            "act-w3",
            ActionTransition::Approve {
                approver: commander(),
                now_ms: NOW,
                expires_at_ms: EXPIRY,
            },
        )
        .unwrap();

        // The input packet is untouched and still verifies as minted.
        assert_eq!(
            packet.find_action("act-w3").unwrap().state,
            ActionState::Draft
        );
        assert_eq!(packet_summary(&packet).draft_count, 4);
        packet.verify().unwrap();

        // The returned packet carries the transition and verifies.
        assert!(matches!(
            transitioned.find_action("act-w3").unwrap().state,
            ActionState::Approved { .. }
        ));
        let summary = packet_summary(&transitioned);
        assert_eq!(summary.approved_count, 1);
        assert_eq!(summary.draft_count, 3);
        assert_eq!(summary.oldest_expiry_ms, Some(EXPIRY));
        transitioned.verify().unwrap();
    }

    #[test]
    fn helpers_refuse_illegal_transitions_per_action_rules() {
        let mut packet = packet_for_transitions();

        // The author-as-approver rule is the action's own, via the helper.
        let self_approval = ActorRef::new("fixer-1", CommanderRole::Commander, "sess-other");
        let err = approve_action(&mut packet, "act-w1", self_approval, NOW, EXPIRY).unwrap_err();
        assert!(
            matches!(err, IncidentError::AuthorIsApprover { .. }),
            "{err:?}"
        );
        assert_eq!(
            packet.find_action("act-w1").unwrap().state,
            ActionState::Draft
        );

        // Executing a draft has no capability to spend.
        let err = execute_action(&mut packet, "act-w1", NOW + 1).unwrap_err();
        assert!(
            matches!(err, IncidentError::InvalidTransition { .. }),
            "{err:?}"
        );
        assert_eq!(
            packet.find_action("act-w1").unwrap().state,
            ActionState::Draft
        );

        // Approving an already-approved action is illegal.
        approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap();
        let err = approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap_err();
        assert!(
            matches!(err, IncidentError::InvalidTransition { .. }),
            "{err:?}"
        );

        // Terminal states refuse every further transition.
        execute_action(&mut packet, "act-w1", NOW + 1).unwrap();
        let err = refuse_action(
            &mut packet,
            "act-w1",
            RefusalReason::RejectedByCommander,
            "too late",
            NOW,
        )
        .unwrap_err();
        assert!(
            matches!(err, IncidentError::InvalidTransition { .. }),
            "{err:?}"
        );
        let err = execute_action(&mut packet, "act-w1", NOW + 2).unwrap_err();
        assert!(
            matches!(err, IncidentError::InvalidTransition { .. }),
            "{err:?}"
        );
        packet.verify().unwrap();

        // The pure form refuses the same illegal transition and
        // leaves its input untouched.
        let packet = packet_for_transitions();
        let err = transition_action(
            &packet,
            "act-w1",
            ActionTransition::Execute { now_ms: NOW + 1 },
        )
        .unwrap_err();
        assert!(
            matches!(err, IncidentError::InvalidTransition { .. }),
            "{err:?}"
        );
        assert_eq!(packet_summary(&packet).draft_count, 4);
    }

    #[test]
    fn execute_at_expiry_is_refused_and_counts_as_refused() {
        let mut packet = packet_for_transitions();
        approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap();
        let err = execute_action(&mut packet, "act-w1", EXPIRY).unwrap_err();
        assert!(
            matches!(err, IncidentError::ExpiredCapability { .. }),
            "{err:?}"
        );
        assert!(matches!(
            packet.find_action("act-w1").unwrap().state,
            ActionState::Refused {
                reason: RefusalReason::ExpiredCapability,
                ..
            }
        ));
        // The failed attempt spent the capability, and the packet was
        // re-sealed onto that refusal.
        let summary = packet_summary(&packet);
        assert_eq!(summary.refused_count, 1);
        assert_eq!(summary.approved_count, 0);
        assert_eq!(summary.oldest_expiry_ms, None);
        packet.verify().unwrap();
    }

    #[test]
    fn helpers_refuse_unknown_action_ids() {
        let mut packet = packet_for_transitions();
        let errors = [
            approve_action(&mut packet, "missing", commander(), NOW, EXPIRY).unwrap_err(),
            refuse_action(
                &mut packet,
                "missing",
                RefusalReason::RejectedByCommander,
                "gone",
                NOW,
            )
            .unwrap_err(),
            execute_action(&mut packet, "missing", NOW).unwrap_err(),
        ];
        for err in errors {
            assert!(
                matches!(err, IncidentError::ActionNotFound { ref action_id } if action_id == "missing"),
                "{err:?}"
            );
        }
        let err = transition_action(
            &packet,
            "missing",
            ActionTransition::Refuse {
                reason: RefusalReason::RejectedByCommander,
                detail: "gone".to_string(),
                now_ms: NOW,
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, IncidentError::ActionNotFound { .. }),
            "{err:?}"
        );
        // Nothing changed and the packet still verifies as minted.
        assert_eq!(packet_summary(&packet).draft_count, 4);
        packet.verify().unwrap();
    }
}
