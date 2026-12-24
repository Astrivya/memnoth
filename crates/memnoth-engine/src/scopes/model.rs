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
