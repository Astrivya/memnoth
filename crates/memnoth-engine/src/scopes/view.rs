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
