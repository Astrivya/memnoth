use super::*;
use crate::Fusion;

#[test]
fn arm_label_drops_the_report_token() {
    assert_eq!(arm_label("B bm25"), "bm25");
    assert_eq!(arm_label("H rrf_idf_no_graph"), "rrf_idf_no_graph");
    assert_eq!(arm_label("R prf + llm (assisted)"), "prf + llm (assisted)");
    assert_eq!(arm_label("0 exact AND"), "exact AND");
    // A name that was never given a token keeps its whole text rather than losing a word.
    assert_eq!(arm_label("best + mmr"), "best + mmr");
}

/// The four `rrf_idf*` arms are one substring apart, which is the whole reason the exact form
/// exists. Five arms contain the substring; exactly one is the label.
#[test]
fn an_exact_needle_selects_one_arm_and_a_substring_selects_the_family() {
    let exact: Vec<&str> = ARMS
        .iter()
        .filter(|a| arm_matches(a.name, &[], &["rrf_idf"], &[]))
        .map(|a| a.name)
        .collect();
    assert_eq!(exact, vec!["C rrf_idf"]);

    let family: Vec<&str> = ARMS
        .iter()
        .filter(|a| arm_matches(a.name, &["rrf_idf"], &[], &[]))
        .map(|a| a.name)
        .collect();
    for member in [
        "C rrf_idf",
        "D rrf_idf_norm",
        "E rrf_idf_temporal",
        "H rrf_idf_no_graph",
        "M rrf_idf_norm_bounded",
    ] {
        assert!(
            family.contains(&member),
            "`{member}` missing from {family:?}"
        );
    }
    assert!(
        family.len() > exact.len(),
        "the family must be strictly larger"
    );
}

/// `!llm` is the exclusion that lets a sweep finish: those two arms make a model call per
/// query, and sixteen shards contending for them stalled a full run at group 3 of 31.
#[test]
fn an_exclusion_beats_an_inclusion() {
    let sel: Vec<&str> = ARMS
        .iter()
        .filter(|a| arm_matches(a.name, &["prf"], &[], &["llm"]))
        .map(|a| a.name)
        .collect();
    assert!(sel.contains(&"P prf"), "{sel:?}");
    assert!(sel.contains(&"Q prf + cross_encoder"), "{sel:?}");
    assert!(!sel.contains(&"R prf + llm (assisted)"), "{sel:?}");
}

/// Every arm's `fusion` string must name a real `Fusion`. A typo here is a sweep that silently
/// measures lexical order while carrying a variant's name.
#[test]
fn every_arm_names_a_real_fusion() {
    for arm in ARMS {
        let Some(name) = arm.fusion else { continue };
        assert!(
            Fusion::parse(name).is_some(),
            "`{}` names unknown fusion `{name}`",
            arm.name
        );
    }
}

/// The converse, and the invariant that matters most: a `Fusion` with no arm is a **capability
/// that cannot be measured**. Both variants added this session were in that state.
#[test]
fn every_fusion_variant_has_an_arm() {
    let covered: Vec<Fusion> = ARMS
        .iter()
        .filter_map(|a| a.fusion.and_then(Fusion::parse))
        .collect();
    for fusion in Fusion::ALL {
        assert!(
            covered.contains(fusion),
            "`{}` has no arm in ARMS, so it can never be measured",
            fusion.label()
        );
    }
}

#[test]
fn arm_names_are_unique() {
    let mut seen = std::collections::HashSet::new();
    for arm in ARMS {
        assert!(seen.insert(arm.name), "duplicate arm name `{}`", arm.name);
    }
}
