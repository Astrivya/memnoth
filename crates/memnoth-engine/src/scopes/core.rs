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
/// True when `topic` matches `subscription`; see [`Subscription::matches`].
pub fn subscription_matches(subscription: &Subscription, topic: &str) -> bool {
    subscription.matches(topic)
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
