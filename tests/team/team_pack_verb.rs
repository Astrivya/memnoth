//! F44 tests — receipts from the team-pack verb.
//!
//! Both modules are included by path so these tests run before `lib.rs` gains
//! its `pub mod team_pack_verb;` line. The core is the real one; the only stub
//! is `crate::vault::acting_user`, whose username is the sole thing apply
//! provenance needs from the surrounding crate.

use std::collections::BTreeMap;

use memnoth_engine::{MemoryEngine, open_in_memory};
use serde_json::json;

#[path = "../../src/team/team_pack.rs"]
mod team_pack;
#[path = "../../src/team/team_pack_verb.rs"]
mod team_pack_verb;

mod vault {
    pub(crate) fn acting_user(_explicit: Option<&str>) -> String {
        "test-user".to_string()
    }
}

use team_pack::ContextPack;
use team_pack_verb::{
    ApplyArgs, BodiesInput, BuildArgs, PackInput, PreviewArgs, SectionInput, TeamPackAction,
    TeamPackArgs, ViewerInput, run, run_with_engine,
};

fn section(kind: team_pack::SectionKind, id: &str, content: &str) -> SectionInput {
    SectionInput {
        kind,
        id: id.to_string(),
        content: content.to_string(),
        team_id: None,
        project_id: None,
        expires_at_ms: None,
    }
}

fn build_args() -> BuildArgs {
    let mut skill = section(team_pack::SectionKind::Skill, "skill-triage", "skill body");
    skill.project_id = Some("proj-payments".to_string());
    let mut decision = section(
        team_pack::SectionKind::Decision,
        "decision-118",
        "ship weekly",
    );
    decision.team_id = Some("team-payments".to_string());
    decision.project_id = Some("proj-payments".to_string());
    let mut connection = section(
        team_pack::SectionKind::Connection,
        "repo-api",
        "repo pointer",
    );
    connection.project_id = Some("proj-other".to_string());
    BuildArgs {
        name: "backend cohort".to_string(),
        version: 3,
        team_id: Some("team-payments".to_string()),
        project_id: Some("proj-payments".to_string()),
        owner: "owner-1".to_string(),
        expires_at_ms: None,
        sections: vec![
            section(
                team_pack::SectionKind::Rule,
                "rule-base",
                "always run tests",
            ),
            skill,
            decision,
            connection,
        ],
    }
}

fn sample_pack() -> ContextPack {
    let receipt = run(&TeamPackArgs {
        action: TeamPackAction::Build(build_args()),
    })
    .expect("build receipt");
    serde_json::from_value(receipt["pack"].clone()).expect("manifest parses back")
}

fn viewer(pack: ContextPack, teams: &[&str], projects: &[&str], denied: &[&str]) -> ViewerInput {
    ViewerInput {
        pack: PackInput(pack),
        team_ids: teams.iter().map(|id| id.to_string()).collect(),
        project_ids: projects.iter().map(|id| id.to_string()).collect(),
        denied_ids: denied.iter().map(|id| id.to_string()).collect(),
        now_ms: None,
    }
}

fn apply_args(apply: bool) -> ApplyArgs {
    let bodies = BTreeMap::from([
        ("rule-base".to_string(), "always run tests".to_string()),
        ("skill-triage".to_string(), "WRONG BODY".to_string()),
        ("decision-118".to_string(), "ship weekly".to_string()),
    ]);
    ApplyArgs {
        viewer: viewer(sample_pack(), &["team-payments"], &["proj-payments"], &[]),
        bodies: BodiesInput(bodies),
        apply,
        vault: None,
    }
}

fn proposal_count(engine: &MemoryEngine) -> usize {
    engine
        .connection()
        .query_row("SELECT COUNT(*) FROM proposals", [], |row| {
            row.get::<_, i64>(0)
        })
        .expect("proposal count") as usize
}

fn proposal_contents(engine: &MemoryEngine) -> Vec<String> {
    let conn = engine.connection();
    let mut statement = conn
        .prepare("SELECT content FROM proposals ORDER BY id")
        .expect("proposal statement");
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("proposal rows");
    rows.map(|row| row.expect("proposal row")).collect()
}

#[test]
fn build_produces_a_valid_canonical_manifest() {
    let receipt = run(&TeamPackArgs {
        action: TeamPackAction::Build(build_args()),
    })
    .expect("build receipt");

    assert_eq!(receipt["action"], "build");
    assert_eq!(receipt["pack"]["schema"], "mn-pack/1");
    assert_eq!(receipt["pack"]["name"], "backend cohort");
    assert_eq!(receipt["section_count"], 4);
    let hash = receipt["manifest_hash"].as_str().expect("manifest hash");
    assert_eq!(hash.len(), 64);
    assert!(
        hash.bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    );

    let kinds: Vec<&str> = receipt["pack"]["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .map(|entry| entry["kind"].as_str().expect("section kind"))
        .collect();
    assert_eq!(kinds, vec!["rule", "skill", "decision", "connection"]);

    let pack: ContextPack = serde_json::from_value(receipt["pack"].clone()).expect("manifest");
    pack.validate().expect("built manifest validates");
    assert_eq!(pack.manifest_hash(), hash);
}

#[test]
fn preview_reports_trim_counts_without_section_ids() {
    let args = TeamPackArgs {
        action: TeamPackAction::Preview(PreviewArgs {
            viewer: viewer(
                sample_pack(),
                &["team-payments"],
                &["proj-payments"],
                &["rule-base"],
            ),
        }),
    };
    let receipt = run(&args).expect("preview receipt");

    assert_eq!(receipt["action"], "preview");
    assert_eq!(receipt["offered"], 4);
    assert_eq!(receipt["disclosed"], 2);
    assert_eq!(receipt["skipped"], 2);
    assert_eq!(receipt["skipped_by_reason"]["denied"], 1);
    assert_eq!(receipt["skipped_by_reason"]["not_granted"], 1);

    let rendered = receipt.to_string();
    assert!(
        !rendered.contains("rule-base"),
        "denied id must not surface"
    );
    assert!(
        !rendered.contains("repo-api"),
        "withheld id must not surface"
    );
}

#[test]
fn apply_dry_run_is_safe_and_refuses_a_hash_conflict() {
    let engine = open_in_memory().expect("in-memory vault");
    let args = TeamPackArgs {
        action: TeamPackAction::Apply(apply_args(false)),
    };

    // No `--vault` and no engine: the dry-run path opens nothing at all.
    run(&args).expect("dry run needs no vault");
    let receipt = run_with_engine(&args, Some(&engine)).expect("dry-run receipt");

    assert_eq!(receipt["dry_run"], true);
    assert_eq!(receipt["offered"], 3);
    assert_eq!(receipt["planned"], 2);
    assert_eq!(receipt["skipped"], 1);
    assert_eq!(receipt["skipped_by_reason"]["hash_mismatch"], 1);
    assert_eq!(receipt["trim_skipped"], 1);
    assert_eq!(receipt["proposals_created"], 0);
    assert_eq!(proposal_count(&engine), 0, "dry run wrote no proposals");
}

#[test]
fn apply_creates_only_bodies_that_match_their_pins() {
    let engine = open_in_memory().expect("in-memory vault");
    let args = TeamPackArgs {
        action: TeamPackAction::Apply(apply_args(true)),
    };
    let receipt = run_with_engine(&args, Some(&engine)).expect("apply receipt");

    assert_eq!(receipt["dry_run"], false);
    assert_eq!(receipt["proposals_created"], 2);
    assert_eq!(proposal_count(&engine), 2);
    let contents = proposal_contents(&engine);
    assert!(contents.iter().any(|body| body == "always run tests"));
    assert!(contents.iter().any(|body| body == "ship weekly"));
    assert!(
        !contents.iter().any(|body| body == "WRONG BODY"),
        "conflicting body must never be proposed"
    );
}

#[test]
fn real_apply_requires_a_vault_path() {
    let args = TeamPackArgs {
        action: TeamPackAction::Apply(apply_args(true)),
    };
    let error = run(&args).expect_err("--apply without --vault is refused");
    assert!(error.to_string().contains("--vault"), "{error}");
}

#[test]
fn json_round_trip_of_verb_args() {
    let args = TeamPackArgs {
        action: TeamPackAction::Preview(PreviewArgs {
            viewer: viewer(sample_pack(), &[], &[], &[]),
        }),
    };
    let encoded = serde_json::to_string(&args).expect("args serialize");
    let decoded: TeamPackArgs = serde_json::from_str(&encoded).expect("args parse");
    assert_eq!(
        serde_json::to_value(&decoded).expect("re-encoded"),
        json!({ "action": { "preview": { "viewer": {
            "pack": serde_json::to_value(sample_pack()).expect("pack value"),
            "team_ids": [],
            "project_ids": [],
            "denied_ids": [],
            "now_ms": null,
        }}}})
    );
}
