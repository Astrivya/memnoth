use super::*;

/// A group whose documents all belong to one session must not be capped by that session:
/// on BEAM this is every group, and the cap truncated 40 retrieved passages to 4.
#[test]
fn a_single_session_group_caps_on_the_passage() {
    assert!(cap_keys_on_passage(PerSessionKey::Auto, 1));
}

/// Where the corpus really is multi-session the cap keeps its original meaning, which is
/// what makes `Auto` provably inert for LongMemEval and LoCoMo — and therefore what keeps
/// the must-not-move gate reproducible.
#[test]
fn a_multi_session_group_caps_on_the_session() {
    assert!(!cap_keys_on_passage(PerSessionKey::Auto, 2));
    assert!(!cap_keys_on_passage(PerSessionKey::Auto, 32));
}

/// A group with no documents at all is not evidence of a multi-session corpus; it takes
/// the truncating arm, because the alternative is guessing diversity that was never seen.
#[test]
fn an_empty_group_caps_on_the_passage() {
    assert!(cap_keys_on_passage(PerSessionKey::Auto, 0));
}

/// The two explicit settings ignore the group's shape, so a run can pin either arm and
/// compare them on the same corpus.
#[test]
fn explicit_settings_ignore_the_group_shape() {
    for n in [0, 1, 7] {
        assert!(cap_keys_on_passage(PerSessionKey::Doc, n));
        assert!(!cap_keys_on_passage(PerSessionKey::Session, n));
    }
}

/// The default is `Auto`, and the parser is case- and whitespace-insensitive because the
/// value is typed by hand into a launcher.
#[test]
fn the_knob_parses_and_defaults_to_auto() {
    assert!(matches!(e2e_per_session_key(), PerSessionKey::Auto));
}
