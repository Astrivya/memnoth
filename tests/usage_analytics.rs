//! F134 receipts for context usage analytics: the partition invariant reconciles,
//! a broken partition is named rather than silently accepted, and the report
//! ranks sources without carrying any identity field. Deterministic: three
//! counters, no model, no network, no vault, no clock.

#[path = "../src/usage_analytics.rs"]
mod usage_analytics;

use std::collections::BTreeSet;

use serde_json::Value;
use usage_analytics as ua;

fn offer(offered: usize, shown: usize, skipped: usize) -> ua::Offer {
    ua::Offer {
        offered,
        shown,
        skipped,
    }
}

/// Receipt 1 — a balanced partition passes, including the measured-empty case.
#[test]
fn balanced_offer_reconciles() {
    ua::reconcile(&offer(0, 0, 0)).expect("nothing offered reconciles");
    ua::reconcile(&offer(10, 7, 3)).expect("shown + skipped covers offered");
    ua::reconcile(&offer(4, 0, 4)).expect("all skipped is a valid partition");
    ua::reconcile(&offer(4, 4, 0)).expect("all shown is a valid partition");
}

/// Receipt 2 — a broken partition fails and the failure names every count.
#[test]
fn mismatched_offer_is_refused_with_its_counts() {
    let err = ua::reconcile(&offer(10, 7, 2)).expect_err("7 + 2 is not 10");
    let text = format!("{err:#}");
    assert!(text.contains("does not reconcile"), "{text}");
    assert!(text.contains("offered 10"), "{text}");
    assert!(text.contains("shown 7"), "{text}");
    assert!(text.contains("skipped 2"), "{text}");
    assert!(text.contains("= 9"), "{text}");

    // A counted-past-the-end partition is a failure too, not an overflow panic.
    let overflow = ua::reconcile(&offer(1, usize::MAX, 1)).expect_err("overflow is refused");
    assert!(format!("{overflow:#}").contains("overflow"));
}

/// Receipt 3 — the report ranks sources by count and never carries a person.
#[test]
fn report_ranks_sources_and_never_names_people() {
    let value: Value = ua::report(&offer(12, 5, 7));
    assert_eq!(value["schema"], ua::SCHEMA);
    assert_eq!(value["offered"], 12);
    assert_eq!(value["shown"], 5);
    assert_eq!(value["skipped"], 7);

    let rows = value["ranked_sources"].as_array().expect("a ranked list");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["source"], "skipped", "the larger count ranks first");
    assert_eq!(rows[1]["source"], "shown");
    assert!(rows[0]["count"].as_u64().unwrap() >= rows[1]["count"].as_u64().unwrap());

    // Every row is source-shaped: no identity key can hide in an extra field.
    let allowed: BTreeSet<&str> = BTreeSet::from(["source", "disposition", "count"]);
    for row in rows {
        let keys: BTreeSet<&str> = row
            .as_object()
            .expect("a row is an object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, allowed, "a report row carried an unexpected key");
    }

    let text = value.to_string().to_ascii_lowercase();
    for token in [
        "user", "author", "person", "owner", "member", "email", "jane doe",
    ] {
        assert!(
            !text.contains(token),
            "report carried identity token {token}"
        );
    }
}
