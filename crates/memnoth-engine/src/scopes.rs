//! Fact scopes, scope transitions, and context subscriptions: pure rules.
//!
//! A belief has exactly one home scope, captured narrowly and widened only
//! by an accepted copy into a wider scope. Scope kinds form a lattice, not
//! a total order: personal sits inside project and inside team, project and
//! team are siblings under org, and neither sibling contains the other.
//!
//! [`ScopeTransition`] validates a move before any caller writes it:
//! promotions move to a reachable wider kind and require an approver other
//! than the author; demotions move to a reachable narrower kind and need an
//! actor and a reason. Sibling moves and same-kind moves to a different id
//! are neither, so both are refused.
//!
//! [`Subscription`] is a durable claim on change notifications. Its topic
//! matcher is a list of literal prefix strings, matched case-sensitively
//! against a topic. An empty prefix list, or a blank prefix entry, matches
//! nothing: matching fails closed rather than widening to every topic.
//!
//! [`dispatch`] fans events out to subscriptions by topic alone: it walks
//! events in slice order, then subscriptions in slice order, and emits one
//! [`Delivery`] for each [`subscription_matches`] hit. A repeated
//! (subscription, fact) pair is emitted once, at its first match.
//!
//! [`SubscriptionRegistry`] holds subscriptions in memory. Registering
//! validates through [`Subscription::validate`] and replaces any prior
//! subscription with the same id in place; its dispatch delegates to
//! [`dispatch`] over the registered subscriptions in list order.
//!
//! [`render_deliveries_text`] renders deliveries as
//! `<subscription_id> -> <fact_id>` lines in stored order, joined by
//! newlines with no trailing newline; an empty slice renders empty.
//!
//! [`render_registry_text`] renders a registry's subscriptions as
//! `<id> owner=<owner> topics=<prefixes>` lines in list order, with the
//! prefixes joined by commas; an empty registry renders `no subscriptions`.
//!
//! Everything here is pure: no I/O, no clocks, no storage. Callers supply
//! ids, actors, and reasons, and this module only decides transitions, topic
//! matches, and dispatch deliveries.

use std::collections::HashSet;
use std::fmt;

/// The kind of a [`FactScope`], without its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FactScopeKind {
    /// One person's own scope; the narrowest capture default.
    Personal,
    /// A single project's scope.
    Project,
    /// A single team's scope.
    Team,
    /// The whole organisation's scope.
    Org,
}

impl FactScopeKind {
    /// Lowercase name used in the `kind:id` text form.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Project => "project",
            Self::Team => "team",
            Self::Org => "org",
        }
    }

    /// Parse a kind name. Surrounding whitespace and letter case are ignored.
    pub fn parse(text: &str) -> Result<Self, ScopeError> {
        match text.trim().to_ascii_lowercase().as_str() {
            "personal" => Ok(Self::Personal),
            "project" => Ok(Self::Project),
            "team" => Ok(Self::Team),
            "org" => Ok(Self::Org),
            _ => Err(ScopeError::UnknownScopeKind(text.to_string())),
        }
    }

    /// Width on the lattice: personal 0, project and team 1, org 2.
    ///
    /// Width orders personal below the siblings below org; it does not
    /// order project against team, because neither contains the other.
    pub fn width(&self) -> u8 {
        match self {
            Self::Personal => 0,
            Self::Project | Self::Team => 1,
            Self::Org => 2,
        }
    }
}

impl fmt::Display for FactScopeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a scope text form or id was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeError {
    /// The id after the kind is empty or all whitespace.
    EmptyScopeId,
    /// The id has surrounding whitespace, whitespace or control characters
    /// inside it, or a `:` that would break the `kind:id` form.
    InvalidScopeId,
    /// The text has no `:` separating kind from id.
    MissingScopeSeparator,
    /// The kind part names no known scope kind.
    UnknownScopeKind(String),
}

impl fmt::Display for ScopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyScopeId => f.write_str("scope id is empty"),
            Self::InvalidScopeId => {
                f.write_str("scope id has whitespace, control characters, or a ':'")
            }
            Self::MissingScopeSeparator => f.write_str("scope text has no ':' separator"),
            Self::UnknownScopeKind(kind) => write!(f, "unknown scope kind {kind:?}"),
        }
    }
}

impl std::error::Error for ScopeError {}

fn validate_scope_id(id: &str) -> Result<(), ScopeError> {
    if id.trim().is_empty() {
        return Err(ScopeError::EmptyScopeId);
    }
    if id.trim() != id
        || id
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == ':')
    {
        return Err(ScopeError::InvalidScopeId);
    }
    Ok(())
}

/// The home scope of one belief version: a kind plus the id it belongs to.
///
/// The id is the user, project, team, or organisation identifier for the
/// kind. Constructors store the id as given; call [`FactScope::validate`]
/// to refuse an empty or malformed id before writing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FactScope {
    /// `personal:<user>`
    Personal(String),
    /// `project:<id>`
    Project(String),
    /// `team:<id>`
    Team(String),
    /// `org:<id>`
    Org(String),
}

impl FactScope {
    /// A personal scope for user `id`.
    pub fn personal(id: impl Into<String>) -> Self {
        Self::Personal(id.into())
    }

    /// A project scope for project `id`.
    pub fn project(id: impl Into<String>) -> Self {
        Self::Project(id.into())
    }

    /// A team scope for team `id`.
    pub fn team(id: impl Into<String>) -> Self {
        Self::Team(id.into())
    }

    /// An organisation scope for organisation `id`.
    pub fn org(id: impl Into<String>) -> Self {
        Self::Org(id.into())
    }

    /// Parse the `kind:id` text form, for example `team:platform`.
    pub fn parse(text: &str) -> Result<Self, ScopeError> {
        let (kind, id) = text
            .split_once(':')
            .ok_or(ScopeError::MissingScopeSeparator)?;
        let kind = FactScopeKind::parse(kind)?;
        validate_scope_id(id)?;
        Ok(match kind {
            FactScopeKind::Personal => Self::Personal(id.to_string()),
            FactScopeKind::Project => Self::Project(id.to_string()),
            FactScopeKind::Team => Self::Team(id.to_string()),
            FactScopeKind::Org => Self::Org(id.to_string()),
        })
    }

    /// The kind of this scope, without its id.
    pub fn kind(&self) -> FactScopeKind {
        match self {
            Self::Personal(_) => FactScopeKind::Personal,
            Self::Project(_) => FactScopeKind::Project,
            Self::Team(_) => FactScopeKind::Team,
            Self::Org(_) => FactScopeKind::Org,
        }
    }

    /// Lowercase kind name: `personal`, `project`, `team`, or `org`.
    pub fn kind_name(&self) -> &'static str {
        self.kind().as_str()
    }

    /// The id this scope belongs to.
    pub fn id(&self) -> &str {
        match self {
            Self::Personal(id) | Self::Project(id) | Self::Team(id) | Self::Org(id) => id,
        }
    }

    /// Refuse an empty or malformed id. Pure.
    pub fn validate(&self) -> Result<(), ScopeError> {
        validate_scope_id(self.id())
    }

    /// True when [`FactScope::validate`] passes.
    pub fn is_valid(&self) -> bool {
        self.validate().is_ok()
    }

    /// Lattice width of this scope's kind; see [`FactScopeKind::width`].
    pub fn width(&self) -> u8 {
        self.kind().width()
    }

    /// Specificity rank for belief resolution: higher wins.
    ///
    /// Personal (2) beats project and team (1), which beat org (0). Project
    /// and team tie, because neither is more specific than the other.
    pub fn specificity_rank(&self) -> u8 {
        match self.kind() {
            FactScopeKind::Personal => 2,
            FactScopeKind::Project | FactScopeKind::Team => 1,
            FactScopeKind::Org => 0,
        }
    }

    /// Whether this scope's kind contains `other`'s kind on the lattice.
    ///
    /// Org contains every kind; project and team each contain personal and
    /// themselves; personal contains only personal. Project does not
    /// contain team, and team does not contain project. Kinds only: ids are
    /// not compared, so `project:a` contains the kind of `project:b`.
    pub fn contains_kind(&self, other: FactScopeKind) -> bool {
        kind_contains(self.kind(), other)
    }

    /// Whether this scope is a reachable wider target than `other`.
    ///
    /// Reachable promotions: personal to project, team, or org; project to
    /// org; team to org. Sibling moves are not promotions.
    pub fn is_wider_than(&self, other: &Self) -> bool {
        is_promotion_kind(other.kind(), self.kind())
    }

    /// Whether this scope is a reachable narrower target than `other`.
    ///
    /// Reachable demotions: project, team, or org to personal; org to
    /// project or team. Sibling moves are not demotions.
    pub fn is_narrower_than(&self, other: &Self) -> bool {
        is_demotion_kind(other.kind(), self.kind())
    }
}

impl fmt::Display for FactScope {
    /// The `kind:id` text form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kind_name(), self.id())
    }
}

fn kind_contains(container: FactScopeKind, contained: FactScopeKind) -> bool {
    use FactScopeKind::{Org, Personal, Project, Team};
    matches!(
        (container, contained),
        (Org, Personal | Project | Team | Org)
            | (Project, Personal | Project)
            | (Team, Personal | Team)
            | (Personal, Personal)
    )
}

fn is_promotion_kind(from: FactScopeKind, to: FactScopeKind) -> bool {
    use FactScopeKind::{Org, Personal, Project, Team};
    matches!(
        (from, to),
        (Personal, Project | Team | Org) | (Project, Org) | (Team, Org)
    )
}

fn is_demotion_kind(from: FactScopeKind, to: FactScopeKind) -> bool {
    use FactScopeKind::{Org, Personal, Project, Team};
    matches!(
        (from, to),
        (Project | Team | Org, Personal) | (Org, Project | Team)
    )
}

/// True when moving from `from` to `to` widens the scope along the lattice.
pub fn is_promotion(from: &FactScope, to: &FactScope) -> bool {
    is_promotion_kind(from.kind(), to.kind())
}

/// True when moving from `from` to `to` narrows the scope along the lattice.
pub fn is_demotion(from: &FactScope, to: &FactScope) -> bool {
    is_demotion_kind(from.kind(), to.kind())
}

/// Which way a scope transition moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransitionKind {
    /// Copy into a reachable wider scope.
    Promotion,
    /// Retire the wider copy in favour of a reachable narrower scope.
    Demotion,
}

impl TransitionKind {
    /// Lowercase name: `promotion` or `demotion`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Promotion => "promotion",
            Self::Demotion => "demotion",
        }
    }
}

impl fmt::Display for TransitionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The direction of a move between two scopes, if either is lawful.
pub fn transition_kind(from: &FactScope, to: &FactScope) -> Option<TransitionKind> {
    if is_promotion_kind(from.kind(), to.kind()) {
        Some(TransitionKind::Promotion)
    } else if is_demotion_kind(from.kind(), to.kind()) {
        Some(TransitionKind::Demotion)
    } else {
        None
    }
}

/// Why a [`ScopeTransition`] was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeTransitionError {
    /// Either endpoint scope has an empty or malformed id.
    InvalidScope(ScopeError),
    /// The actor who performed the transition is blank.
    EmptyActor,
    /// The reason for the transition is blank.
    EmptyReason,
    /// Source and target are the same scope, id included.
    SameScope,
    /// The move is neither a reachable promotion nor a reachable demotion,
    /// for example project to team, or one project id to another.
    InvalidTransition,
    /// A promotion was required but the transition narrows.
    NotPromotion,
    /// A demotion was required but the transition widens.
    NotDemotion,
    /// A promotion names no author.
    MissingAuthor,
    /// A promotion names no approver.
    MissingApprover,
    /// The approver is the author; widening needs a second person.
    ApproverEqualsAuthor,
}

impl fmt::Display for ScopeTransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidScope(source) => write!(f, "invalid scope: {source}"),
            Self::EmptyActor => f.write_str("transition actor is empty"),
            Self::EmptyReason => f.write_str("transition reason is empty"),
            Self::SameScope => f.write_str("transition source and target are the same scope"),
            Self::InvalidTransition => {
                f.write_str("transition is neither a reachable promotion nor a demotion")
            }
            Self::NotPromotion => f.write_str("transition is not a promotion"),
            Self::NotDemotion => f.write_str("transition is not a demotion"),
            Self::MissingAuthor => f.write_str("promotion author is empty"),
            Self::MissingApprover => f.write_str("promotion approver is empty"),
            Self::ApproverEqualsAuthor => {
                f.write_str("promotion approver must differ from the author")
            }
        }
    }
}

impl std::error::Error for ScopeTransitionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidScope(source) => Some(source),
            _ => None,
        }
    }
}

/// One proposed move of a belief between scopes.
///
/// `actor` is who performed the move and `reason` says why; both must be
/// non-blank. For a promotion, [`ScopeTransition::validate`] also takes the
/// author and approver as separate inputs and refuses when they are the
/// same person, so an author cannot widen their own belief alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeTransition {
    /// Scope the belief moves from.
    pub from: FactScope,
    /// Scope the belief moves to.
    pub to: FactScope,
    /// Who performed the move.
    pub actor: String,
    /// Why the move happened.
    pub reason: String,
}

impl ScopeTransition {
    /// Build a transition without validating it. Call `validate*` first.
    pub fn new(
        from: FactScope,
        to: FactScope,
        actor: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            from,
            to,
            actor: actor.into(),
            reason: reason.into(),
        }
    }

    /// Build and validate a promotion. The approver must differ from the
    /// author, compared after trimming surrounding whitespace.
    pub fn promote(
        from: FactScope,
        to: FactScope,
        actor: impl Into<String>,
        reason: impl Into<String>,
        author: &str,
        approver: &str,
    ) -> Result<Self, ScopeTransitionError> {
        let transition = Self::new(from, to, actor, reason);
        transition.validate_promotion(author, approver)?;
        Ok(transition)
    }

    /// Build and validate a demotion.
    pub fn demote(
        from: FactScope,
        to: FactScope,
        actor: impl Into<String>,
        reason: impl Into<String>,
    ) -> Result<Self, ScopeTransitionError> {
        let transition = Self::new(from, to, actor, reason);
        transition.validate_demotion()?;
        Ok(transition)
    }

    /// The direction of this move, or `None` when it is neither a reachable
    /// promotion nor a reachable demotion.
    pub fn kind(&self) -> Option<TransitionKind> {
        transition_kind(&self.from, &self.to)
    }

    /// True when this move widens the scope along the lattice.
    pub fn is_promotion(&self) -> bool {
        self.kind() == Some(TransitionKind::Promotion)
    }

    /// True when this move narrows the scope along the lattice.
    pub fn is_demotion(&self) -> bool {
        self.kind() == Some(TransitionKind::Demotion)
    }

    fn validate_common(&self) -> Result<TransitionKind, ScopeTransitionError> {
        self.from
            .validate()
            .map_err(ScopeTransitionError::InvalidScope)?;
        self.to
            .validate()
            .map_err(ScopeTransitionError::InvalidScope)?;
        if self.actor.trim().is_empty() {
            return Err(ScopeTransitionError::EmptyActor);
        }
        if self.reason.trim().is_empty() {
            return Err(ScopeTransitionError::EmptyReason);
        }
        if self.from == self.to {
            return Err(ScopeTransitionError::SameScope);
        }
        self.kind().ok_or(ScopeTransitionError::InvalidTransition)
    }

    fn validate_promotion_inputs(author: &str, approver: &str) -> Result<(), ScopeTransitionError> {
        if author.trim().is_empty() {
            return Err(ScopeTransitionError::MissingAuthor);
        }
        if approver.trim().is_empty() {
            return Err(ScopeTransitionError::MissingApprover);
        }
        if author.trim() == approver.trim() {
            return Err(ScopeTransitionError::ApproverEqualsAuthor);
        }
        Ok(())
    }

    /// Validate a promotion: reachable widening, non-blank actor and
    /// reason, and an approver other than the author.
    pub fn validate_promotion(
        &self,
        author: &str,
        approver: &str,
    ) -> Result<(), ScopeTransitionError> {
        if self.validate_common()? != TransitionKind::Promotion {
            return Err(ScopeTransitionError::NotPromotion);
        }
        Self::validate_promotion_inputs(author, approver)
    }

    /// Validate a demotion: reachable narrowing with a non-blank actor and
    /// reason. No approver input is required.
    pub fn validate_demotion(&self) -> Result<(), ScopeTransitionError> {
        if self.validate_common()? != TransitionKind::Demotion {
            return Err(ScopeTransitionError::NotDemotion);
        }
        Ok(())
    }

    /// Validate either direction. Promotions additionally require the
    /// approver to differ from the author; demotions ignore both inputs.
    pub fn validate(&self, author: &str, approver: &str) -> Result<(), ScopeTransitionError> {
        match self.validate_common()? {
            TransitionKind::Promotion => Self::validate_promotion_inputs(author, approver),
            TransitionKind::Demotion => Ok(()),
        }
    }
}

/// Why a [`Subscription`] was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubscriptionError {
    /// The subscription id is blank.
    EmptyId,
    /// The owner is blank.
    EmptyOwner,
    /// The topic matcher has no prefixes.
    EmptyTopicPrefixes,
    /// One topic prefix is blank, which would otherwise match everything.
    EmptyTopicPrefix,
}

impl fmt::Display for SubscriptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyId => f.write_str("subscription id is empty"),
            Self::EmptyOwner => f.write_str("subscription owner is empty"),
            Self::EmptyTopicPrefixes => f.write_str("subscription has no topic prefixes"),
            Self::EmptyTopicPrefix => f.write_str("subscription topic prefix is empty"),
        }
    }
}

impl std::error::Error for SubscriptionError {}

/// A claim on change notifications for topics under literal prefixes.
///
/// Matching is `topic.starts_with(prefix)` for any stored prefix, compared
/// exactly and case-sensitively. There are no wildcards: the prefix
/// `vault.fact.` matches `vault.fact.superseded`, and nothing else shapes
/// the match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    /// Stable identifier of this subscription.
    pub id: String,
    /// Principal that owns the subscription.
    pub owner: String,
    /// Literal topic prefixes; a topic matches when it starts with any one.
    pub topic_prefixes: Vec<String>,
}

impl Subscription {
    /// Build and validate a subscription from its id, owner, and prefixes.
    pub fn new<I, S>(
        id: impl Into<String>,
        owner: impl Into<String>,
        topic_prefixes: I,
    ) -> Result<Self, SubscriptionError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let subscription = Self {
            id: id.into(),
            owner: owner.into(),
            topic_prefixes: topic_prefixes.into_iter().map(Into::into).collect(),
        };
        subscription.validate()?;
        Ok(subscription)
    }

    /// Refuse a blank id or owner, an empty prefix list, or a blank prefix.
    pub fn validate(&self) -> Result<(), SubscriptionError> {
        if self.id.trim().is_empty() {
            return Err(SubscriptionError::EmptyId);
        }
        if self.owner.trim().is_empty() {
            return Err(SubscriptionError::EmptyOwner);
        }
        if self.topic_prefixes.is_empty() {
            return Err(SubscriptionError::EmptyTopicPrefixes);
        }
        if self
            .topic_prefixes
            .iter()
            .any(|prefix| prefix.trim().is_empty())
        {
            return Err(SubscriptionError::EmptyTopicPrefix);
        }
        Ok(())
    }

    /// The topic prefixes, as stored.
    pub fn topics(&self) -> &[String] {
        &self.topic_prefixes
    }

    /// True when `topic` starts with any stored prefix. Pure.
    ///
    /// An empty topic never matches. A blank stored prefix is ignored
    /// rather than matching every topic, so a hand-built subscription with
    /// an empty prefix fails closed instead of widening.
    pub fn matches(&self, topic: &str) -> bool {
        if topic.is_empty() {
            return false;
        }
        self.topic_prefixes
            .iter()
            .any(|prefix| !prefix.trim().is_empty() && topic.starts_with(prefix.as_str()))
    }

    /// Alias for [`Subscription::matches`].
    pub fn matches_topic(&self, topic: &str) -> bool {
        self.matches(topic)
    }
}

/// True when `topic` matches `subscription`; see [`Subscription::matches`].
pub fn subscription_matches(subscription: &Subscription, topic: &str) -> bool {
    subscription.matches(topic)
}

/// One fact change offered to [`dispatch`].
///
/// `topic` is the literal topic tested against each subscription's prefixes
/// (see [`Subscription::matches`]); `scope` is the fact's home scope at the
/// time of the event. Matching is by topic only — a subscription carries no
/// scope predicate — so `scope` never widens, narrows, or vetoes a delivery
/// here; it is carried for callers that route or audit by home scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ScopeEvent {
    /// Identifier of the fact that changed.
    pub fact_id: String,
    /// Home scope of the fact at the time of the event.
    pub scope: FactScope,
    /// Literal topic tested against subscription topic prefixes.
    pub topic: String,
}

impl ScopeEvent {
    /// Build an event without validating ids, scope, or topic.
    pub fn new(fact_id: impl Into<String>, scope: FactScope, topic: impl Into<String>) -> Self {
        Self {
            fact_id: fact_id.into(),
            scope,
            topic: topic.into(),
        }
    }
}

/// One matched pairing of a subscription with a fact, produced by [`dispatch`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Delivery {
    /// Id of the subscription that matched.
    pub subscription_id: String,
    /// Id of the fact delivered to that subscription.
    pub fact_id: String,
}

/// Fan `events` out to `subscriptions` by topic.
///
/// Ordering is deterministic: events in slice order, and within each event
/// subscriptions in slice order. A matching pair is identified by
/// (`subscription_id`, `fact_id`): the first match for a pair emits a
/// [`Delivery`] and later matches for the same pair — a repeated event for
/// the same fact, or a repeated subscription under the same id — emit
/// nothing. Matching is exactly [`subscription_matches`]; an event's scope
/// does not affect the result. Empty `subscriptions` (or empty `events`)
/// therefore yields no deliveries.
pub fn dispatch(events: &[ScopeEvent], subscriptions: &[Subscription]) -> Vec<Delivery> {
    if events.is_empty() || subscriptions.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut deliveries = Vec::new();
    for event in events {
        for subscription in subscriptions {
            if !subscription_matches(subscription, &event.topic) {
                continue;
            }
            if !seen.insert((subscription.id.as_str(), event.fact_id.as_str())) {
                continue;
            }
            deliveries.push(Delivery {
                subscription_id: subscription.id.clone(),
                fact_id: event.fact_id.clone(),
            });
        }
    }
    deliveries
}

/// Subscriptions held in memory, in registration order.
///
/// Registering a subscription whose id is already present replaces the
/// prior entry in place, keeping its position, so the list never holds
/// two subscriptions under one id. No persistence: the registry lives
/// only as long as the value does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubscriptionRegistry {
    subscriptions: Vec<Subscription>,
}

impl SubscriptionRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self {
            subscriptions: Vec::new(),
        }
    }

    /// Validate and store `subscription`, returning its id.
    ///
    /// Validation is [`Subscription::validate`], so a blank id, a blank
    /// owner, an empty prefix list, or a blank prefix entry is refused
    /// with [`SubscriptionError`] and the registry is left unchanged. A
    /// subscription whose id is already registered replaces the prior
    /// entry in place.
    pub fn register(&mut self, subscription: Subscription) -> Result<String, SubscriptionError> {
        subscription.validate()?;
        let id = subscription.id.clone();
        match self
            .subscriptions
            .iter_mut()
            .find(|existing| existing.id == subscription.id)
        {
            Some(existing) => *existing = subscription,
            None => self.subscriptions.push(subscription),
        }
        Ok(id)
    }

    /// Drop the subscription with `id`. Returns false when none is stored.
    pub fn remove(&mut self, id: &str) -> bool {
        match self.subscriptions.iter().position(|s| s.id == id) {
            Some(index) => {
                self.subscriptions.remove(index);
                true
            }
            None => false,
        }
    }

    /// The registered subscriptions, in registration order.
    pub fn list(&self) -> &[Subscription] {
        &self.subscriptions
    }

    /// Fan `events` out to the registered subscriptions by topic, by
    /// delegating to [`dispatch`].
    pub fn dispatch_events(&self, events: &[ScopeEvent]) -> Vec<Delivery> {
        dispatch(events, &self.subscriptions)
    }
}

/// Render `deliveries` as text, one delivery per line.
///
/// Each line is `<subscription_id> -> <fact_id>`, lines follow the slice
/// order, and they are joined by `\n` with no trailing newline. An empty
/// slice renders as an empty string. Pure.
pub fn render_deliveries_text(deliveries: &[Delivery]) -> String {
    deliveries
        .iter()
        .map(|delivery| format!("{} -> {}", delivery.subscription_id, delivery.fact_id))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render `registry` as text, one subscription per line.
///
/// Each line is `<id> owner=<owner> topics=<prefixes>`, where `<prefixes>`
/// is the subscription's topic prefixes joined by `,` in stored order.
/// Lines follow the registry's list order and are joined by `\n` with no
/// trailing newline. An empty registry renders as `no subscriptions`. Pure.
pub fn render_registry_text(registry: &SubscriptionRegistry) -> String {
    if registry.list().is_empty() {
        return "no subscriptions".to_string();
    }
    registry
        .list()
        .iter()
        .map(|subscription| {
            format!(
                "{} owner={} topics={}",
                subscription.id,
                subscription.owner,
                subscription.topics().join(",")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub() -> Subscription {
        Subscription {
            id: "sub-1".to_string(),
            owner: "ana@example.test".to_string(),
            topic_prefixes: vec!["graph.".to_string(), "vault.fact.".to_string()],
        }
    }

    #[test]
    fn scope_text_form_round_trips() {
        for scope in [
            FactScope::personal("ana"),
            FactScope::project("payments"),
            FactScope::team("platform"),
            FactScope::org("acme"),
        ] {
            assert_eq!(FactScope::parse(&scope.to_string()), Ok(scope));
        }
        assert_eq!(
            FactScope::parse("team:platform").unwrap(),
            FactScope::team("platform")
        );
        assert_eq!(FactScopeKind::parse(" Org ").unwrap(), FactScopeKind::Org);
        assert_eq!(FactScopeKind::Org.to_string(), "org");
    }

    #[test]
    fn scope_parse_refuses_malformed_text() {
        assert_eq!(
            FactScope::parse("team"),
            Err(ScopeError::MissingScopeSeparator)
        );
        assert_eq!(
            FactScope::parse("squad:platform"),
            Err(ScopeError::UnknownScopeKind("squad".to_string()))
        );
        assert_eq!(FactScope::parse("team:"), Err(ScopeError::EmptyScopeId));
        assert_eq!(FactScope::parse("team:  "), Err(ScopeError::EmptyScopeId));
        assert_eq!(
            FactScope::parse("team:plat form"),
            Err(ScopeError::InvalidScopeId)
        );
        assert_eq!(
            FactScope::parse("team:a:b"),
            Err(ScopeError::InvalidScopeId)
        );
        assert_eq!(
            FactScope::personal("").validate(),
            Err(ScopeError::EmptyScopeId)
        );
        assert!(!FactScope::team(" platform").is_valid());
    }

    #[test]
    fn lattice_width_specificity_and_containment() {
        use FactScopeKind::{Org, Personal, Project, Team};
        assert_eq!(FactScope::personal("ana").width(), 0);
        assert_eq!(FactScope::project("p").width(), 1);
        assert_eq!(FactScope::team("t").width(), 1);
        assert_eq!(FactScope::org("o").width(), 2);
        assert_eq!(FactScope::personal("ana").specificity_rank(), 2);
        assert_eq!(FactScope::org("o").specificity_rank(), 0);

        assert!(FactScope::org("o").contains_kind(Personal));
        assert!(FactScope::org("o").contains_kind(Project));
        assert!(FactScope::org("o").contains_kind(Team));
        assert!(FactScope::project("p").contains_kind(Personal));
        assert!(FactScope::team("t").contains_kind(Personal));
        assert!(FactScope::personal("ana").contains_kind(Personal));
        assert!(!FactScope::project("p").contains_kind(Team));
        assert!(!FactScope::team("t").contains_kind(Project));
        assert!(!FactScope::personal("ana").contains_kind(Project));
        assert!(!FactScope::project("p").contains_kind(Org));
    }

    #[test]
    fn promotion_and_demotion_reachability() {
        let personal = FactScope::personal("ana");
        let project = FactScope::project("payments");
        let team = FactScope::team("platform");
        let org = FactScope::org("acme");

        for to in [&project, &team, &org] {
            assert!(is_promotion(&personal, to), "personal -> {to}");
            assert!(is_demotion(to, &personal), "{to} -> personal");
        }
        assert!(is_promotion(&project, &org));
        assert!(is_promotion(&team, &org));
        assert!(is_demotion(&org, &project));
        assert!(is_demotion(&org, &team));

        assert!(!is_promotion(&project, &team));
        assert!(!is_promotion(&team, &project));
        assert!(!is_demotion(&project, &team));
        assert!(!is_promotion(&org, &personal));
        assert!(!is_demotion(&personal, &org));
        assert_eq!(transition_kind(&project, &team), None);
        assert!(org.is_wider_than(&personal));
        assert!(personal.is_narrower_than(&org));
        assert!(!team.is_wider_than(&project));
    }

    #[test]
    fn promotion_requires_a_second_person() {
        let transition = ScopeTransition::new(
            FactScope::personal("ana"),
            FactScope::org("acme"),
            "ana",
            "verified in review",
        );
        assert_eq!(transition.validate("ana", "bo"), Ok(()));
        assert_eq!(transition.validate_promotion("ana", "bo"), Ok(()));
        assert_eq!(
            transition.validate("ana", "ana"),
            Err(ScopeTransitionError::ApproverEqualsAuthor)
        );
        assert_eq!(
            transition.validate(" ana ", "ana"),
            Err(ScopeTransitionError::ApproverEqualsAuthor)
        );
        assert_eq!(
            transition.validate("", "bo"),
            Err(ScopeTransitionError::MissingAuthor)
        );
        assert_eq!(
            transition.validate("ana", "  "),
            Err(ScopeTransitionError::MissingApprover)
        );
        assert_eq!(
            transition.validate_demotion(),
            Err(ScopeTransitionError::NotDemotion)
        );
        let built = ScopeTransition::promote(
            FactScope::project("payments"),
            FactScope::team("platform"),
            "ana",
            "reason",
            "ana",
            "bo",
        );
        assert_eq!(built, Err(ScopeTransitionError::InvalidTransition));
    }

    #[test]
    fn demotion_needs_actor_and_reason_only() {
        let transition = ScopeTransition::demote(
            FactScope::org("acme"),
            FactScope::project("payments"),
            "bo",
            "rule superseded",
        )
        .unwrap();
        assert!(transition.is_demotion());
        assert_eq!(transition.validate_demotion(), Ok(()));
        assert_eq!(transition.validate("", ""), Ok(()));
        assert_eq!(
            transition.validate_promotion("ana", "bo"),
            Err(ScopeTransitionError::NotPromotion)
        );

        let blank_actor = ScopeTransition::new(
            FactScope::org("acme"),
            FactScope::personal("ana"),
            " ",
            "reason",
        );
        assert_eq!(
            blank_actor.validate_demotion(),
            Err(ScopeTransitionError::EmptyActor)
        );
        let blank_reason =
            ScopeTransition::new(FactScope::org("acme"), FactScope::personal("ana"), "bo", "");
        assert_eq!(
            blank_reason.validate_demotion(),
            Err(ScopeTransitionError::EmptyReason)
        );
    }

    #[test]
    fn transition_refuses_same_scope_lateral_and_bad_ids() {
        let same = ScopeTransition::new(
            FactScope::team("platform"),
            FactScope::team("platform"),
            "ana",
            "reason",
        );
        assert_eq!(
            same.validate("ana", "bo"),
            Err(ScopeTransitionError::SameScope)
        );

        let lateral = ScopeTransition::new(
            FactScope::project("payments"),
            FactScope::team("platform"),
            "ana",
            "reason",
        );
        assert_eq!(
            lateral.validate("ana", "bo"),
            Err(ScopeTransitionError::InvalidTransition)
        );

        let other_project = ScopeTransition::new(
            FactScope::project("payments"),
            FactScope::project("search"),
            "ana",
            "reason",
        );
        assert_eq!(
            other_project.validate("ana", "bo"),
            Err(ScopeTransitionError::InvalidTransition)
        );

        let bad_id = ScopeTransition::new(
            FactScope::personal(""),
            FactScope::org("acme"),
            "ana",
            "reason",
        );
        assert_eq!(
            bad_id.validate("ana", "bo"),
            Err(ScopeTransitionError::InvalidScope(ScopeError::EmptyScopeId))
        );
    }

    #[test]
    fn subscription_matches_literal_prefixes_only() {
        let subscription = sub();
        assert!(subscription.matches("graph.snapshot.published"));
        assert!(subscription.matches("vault.fact.superseded"));
        assert!(subscription.matches_topic("vault.fact.revoked"));
        assert!(subscription_matches(&subscription, "graph.purged"));
        assert!(!subscription.matches("vault.manifest.published"));
        assert!(!subscription.matches("graph"));
        assert!(!subscription.matches("Graph.snapshot.published"));
        assert!(!subscription.matches("vault.fact"));
        assert!(!subscription.matches(""));
        assert_eq!(
            subscription.topics(),
            subscription.topic_prefixes.as_slice()
        );
    }

    #[test]
    fn subscription_matching_fails_closed() {
        let no_prefixes = Subscription {
            id: "sub-2".to_string(),
            owner: "ana@example.test".to_string(),
            topic_prefixes: Vec::new(),
        };
        assert!(!no_prefixes.matches("graph.snapshot.published"));

        let blank_prefix = Subscription {
            id: "sub-3".to_string(),
            owner: "ana@example.test".to_string(),
            topic_prefixes: vec!["".to_string(), "  ".to_string()],
        };
        assert!(!blank_prefix.matches("graph.snapshot.published"));

        let built = Subscription::new("sub-4", "ana@example.test", ["graph.", "vault."]).unwrap();
        assert!(built.matches("vault.fact.published"));
        assert_eq!(built.owner, "ana@example.test");
    }

    #[test]
    fn subscription_validation_refuses_blank_parts() {
        assert_eq!(
            Subscription::new("", "ana@example.test", ["graph."]),
            Err(SubscriptionError::EmptyId)
        );
        assert_eq!(
            Subscription::new("sub-1", " ", ["graph."]),
            Err(SubscriptionError::EmptyOwner)
        );
        assert_eq!(
            Subscription::new("sub-1", "ana@example.test", Vec::<String>::new()),
            Err(SubscriptionError::EmptyTopicPrefixes)
        );
        assert_eq!(
            Subscription::new("sub-1", "ana@example.test", ["graph.", ""]),
            Err(SubscriptionError::EmptyTopicPrefix)
        );
        assert_eq!(sub().validate(), Ok(()));
        assert_eq!(
            Subscription {
                id: "sub-1".to_string(),
                owner: "ana@example.test".to_string(),
                topic_prefixes: vec![" ".to_string()],
            }
            .validate(),
            Err(SubscriptionError::EmptyTopicPrefix)
        );
    }

    #[test]
    fn dispatch_matches_topics_in_event_then_subscription_order() {
        let wide = Subscription {
            id: "sub-2".to_string(),
            owner: "bo@example.test".to_string(),
            topic_prefixes: vec!["vault.".to_string()],
        };
        let events = vec![
            ScopeEvent::new(
                "fact-1",
                FactScope::project("payments"),
                "vault.fact.superseded",
            ),
            ScopeEvent::new(
                "fact-2",
                FactScope::team("platform"),
                "vault.manifest.published",
            ),
            ScopeEvent::new("fact-3", FactScope::org("acme"), "other.published"),
        ];
        assert_eq!(
            dispatch(&events, &[sub(), wide]),
            vec![
                Delivery {
                    subscription_id: "sub-1".to_string(),
                    fact_id: "fact-1".to_string(),
                },
                Delivery {
                    subscription_id: "sub-2".to_string(),
                    fact_id: "fact-1".to_string(),
                },
                Delivery {
                    subscription_id: "sub-2".to_string(),
                    fact_id: "fact-2".to_string(),
                },
            ]
        );
    }

    #[test]
    fn dispatch_dedupes_same_subscription_and_fact() {
        let events = vec![
            ScopeEvent::new(
                "fact-1",
                FactScope::project("payments"),
                "vault.fact.superseded",
            ),
            ScopeEvent::new("fact-1", FactScope::team("platform"), "vault.fact.revoked"),
            ScopeEvent::new("fact-1", FactScope::org("acme"), "graph.snapshot.published"),
            ScopeEvent::new("fact-2", FactScope::personal("ana"), "vault.fact.published"),
        ];
        assert_eq!(
            dispatch(&events, &[sub(), sub()]),
            vec![
                Delivery {
                    subscription_id: "sub-1".to_string(),
                    fact_id: "fact-1".to_string(),
                },
                Delivery {
                    subscription_id: "sub-1".to_string(),
                    fact_id: "fact-2".to_string(),
                },
            ]
        );
    }

    #[test]
    fn dispatch_with_no_subscriptions_delivers_nothing() {
        let events = vec![ScopeEvent::new(
            "fact-1",
            FactScope::project("payments"),
            "vault.fact.superseded",
        )];
        assert_eq!(dispatch(&events, &[]), Vec::<Delivery>::new());
        assert_eq!(dispatch(&[], &[sub()]), Vec::<Delivery>::new());
    }

    #[test]
    fn registry_register_replaces_prior_with_same_id() {
        let mut registry = SubscriptionRegistry::new();
        assert_eq!(registry.register(sub()), Ok("sub-1".to_string()));
        assert_eq!(registry.list(), &[sub()]);

        let replacement = Subscription {
            id: "sub-1".to_string(),
            owner: "bo@example.test".to_string(),
            topic_prefixes: vec!["other.".to_string()],
        };
        assert_eq!(
            registry.register(replacement.clone()),
            Ok("sub-1".to_string())
        );
        assert_eq!(registry.list(), &[replacement]);

        let second = Subscription {
            id: "sub-2".to_string(),
            owner: "ana@example.test".to_string(),
            topic_prefixes: vec!["vault.".to_string()],
        };
        assert_eq!(registry.register(second.clone()), Ok("sub-2".to_string()));
        assert_eq!(
            registry.list(),
            &[
                Subscription {
                    id: "sub-1".to_string(),
                    owner: "bo@example.test".to_string(),
                    topic_prefixes: vec!["other.".to_string()],
                },
                second,
            ]
        );
    }

    #[test]
    fn registry_remove_stops_delivery() {
        let mut registry = SubscriptionRegistry::new();
        registry.register(sub()).unwrap();
        let events = vec![ScopeEvent::new(
            "fact-1",
            FactScope::project("payments"),
            "vault.fact.superseded",
        )];
        assert_eq!(
            registry.dispatch_events(&events),
            vec![Delivery {
                subscription_id: "sub-1".to_string(),
                fact_id: "fact-1".to_string(),
            }]
        );

        assert!(registry.remove("sub-1"));
        assert!(registry.list().is_empty());
        assert_eq!(registry.dispatch_events(&events), Vec::<Delivery>::new());
        assert!(!registry.remove("sub-1"));
        assert!(!registry.remove("sub-unknown"));
    }

    #[test]
    fn registry_register_refuses_blank_id_or_prefix() {
        let mut registry = SubscriptionRegistry::new();
        assert_eq!(
            registry.register(Subscription {
                id: "  ".to_string(),
                owner: "ana@example.test".to_string(),
                topic_prefixes: vec!["graph.".to_string()],
            }),
            Err(SubscriptionError::EmptyId)
        );
        assert_eq!(
            registry.register(Subscription {
                id: "sub-1".to_string(),
                owner: "ana@example.test".to_string(),
                topic_prefixes: vec!["".to_string()],
            }),
            Err(SubscriptionError::EmptyTopicPrefix)
        );
        assert_eq!(
            registry.register(Subscription {
                id: "sub-1".to_string(),
                owner: "ana@example.test".to_string(),
                topic_prefixes: vec!["graph.".to_string(), " ".to_string()],
            }),
            Err(SubscriptionError::EmptyTopicPrefix)
        );
        assert!(registry.list().is_empty());

        registry.register(sub()).unwrap();
        assert_eq!(
            registry.register(Subscription {
                id: "sub-1".to_string(),
                owner: "ana@example.test".to_string(),
                topic_prefixes: vec!["".to_string()],
            }),
            Err(SubscriptionError::EmptyTopicPrefix)
        );
        assert_eq!(registry.list(), &[sub()]);
    }

    #[test]
    fn registry_dispatch_matches_free_dispatch() {
        let wide = Subscription {
            id: "sub-2".to_string(),
            owner: "bo@example.test".to_string(),
            topic_prefixes: vec!["vault.".to_string()],
        };
        let subscriptions = vec![sub(), wide];
        let mut registry = SubscriptionRegistry::new();
        for subscription in &subscriptions {
            registry.register(subscription.clone()).unwrap();
        }

        let events = vec![
            ScopeEvent::new(
                "fact-1",
                FactScope::project("payments"),
                "vault.fact.superseded",
            ),
            ScopeEvent::new(
                "fact-2",
                FactScope::team("platform"),
                "vault.manifest.published",
            ),
            ScopeEvent::new("fact-3", FactScope::org("acme"), "other.published"),
        ];
        assert_eq!(
            registry.dispatch_events(&events),
            dispatch(&events, &subscriptions)
        );
        assert_eq!(
            registry.dispatch_events(&events),
            dispatch(&events, registry.list())
        );
        assert_eq!(
            SubscriptionRegistry::new().dispatch_events(&events),
            Vec::<Delivery>::new()
        );
    }

    #[test]
    fn render_deliveries_text_populated_exact() {
        let deliveries = vec![
            Delivery {
                subscription_id: "sub-1".to_string(),
                fact_id: "fact-1".to_string(),
            },
            Delivery {
                subscription_id: "sub-2".to_string(),
                fact_id: "fact-1".to_string(),
            },
            Delivery {
                subscription_id: "sub-2".to_string(),
                fact_id: "fact-2".to_string(),
            },
        ];
        assert_eq!(
            render_deliveries_text(&deliveries),
            "sub-1 -> fact-1\nsub-2 -> fact-1\nsub-2 -> fact-2"
        );
        assert_eq!(render_deliveries_text(&deliveries[..1]), "sub-1 -> fact-1");
    }

    #[test]
    fn render_deliveries_text_empty_is_empty() {
        assert_eq!(render_deliveries_text(&[]), "");
    }

    #[test]
    fn render_registry_text_populated_exact() {
        let wide = Subscription {
            id: "sub-2".to_string(),
            owner: "bo@example.test".to_string(),
            topic_prefixes: vec!["vault.".to_string()],
        };
        let mut registry = SubscriptionRegistry::new();
        registry.register(sub()).unwrap();
        registry.register(wide).unwrap();
        assert_eq!(
            render_registry_text(&registry),
            "sub-1 owner=ana@example.test topics=graph.,vault.fact.\n\
             sub-2 owner=bo@example.test topics=vault."
        );

        let mut single = SubscriptionRegistry::new();
        single.register(sub()).unwrap();
        assert_eq!(
            render_registry_text(&single),
            "sub-1 owner=ana@example.test topics=graph.,vault.fact."
        );
    }

    #[test]
    fn render_registry_text_empty_is_placeholder() {
        assert_eq!(
            render_registry_text(&SubscriptionRegistry::new()),
            "no subscriptions"
        );
    }

    #[test]
    fn render_registry_dispatch_output() {
        let wide = Subscription {
            id: "sub-2".to_string(),
            owner: "bo@example.test".to_string(),
            topic_prefixes: vec!["vault.".to_string()],
        };
        let mut registry = SubscriptionRegistry::new();
        registry.register(sub()).unwrap();
        registry.register(wide).unwrap();

        let events = vec![
            ScopeEvent::new(
                "fact-1",
                FactScope::project("payments"),
                "vault.fact.superseded",
            ),
            ScopeEvent::new(
                "fact-2",
                FactScope::team("platform"),
                "vault.manifest.published",
            ),
            ScopeEvent::new("fact-3", FactScope::org("acme"), "other.published"),
        ];
        assert_eq!(
            render_deliveries_text(&registry.dispatch_events(&events)),
            "sub-1 -> fact-1\nsub-2 -> fact-1\nsub-2 -> fact-2"
        );
        assert_eq!(
            render_deliveries_text(&SubscriptionRegistry::new().dispatch_events(&events)),
            ""
        );
    }
}
