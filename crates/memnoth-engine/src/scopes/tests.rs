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
