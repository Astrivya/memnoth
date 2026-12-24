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
#[cfg(test)]
mod tests;

include!("scopes/core.rs");
include!("scopes/model.rs");
include!("scopes/view.rs");
