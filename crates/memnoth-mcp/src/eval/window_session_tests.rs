use super::*;

/// Passages of one session arrive many times a question; the counted unit is the session.
#[test]
fn repeated_passages_of_one_session_count_once() {
    let mut w = Vec::new();
    for _ in 0..5 {
        push_window_session(&mut w, "answer_babbaccb_2");
    }
    push_window_session(&mut w, "c03fc56c_1");
    assert_eq!(w, vec!["answer_babbaccb_2", "c03fc56c_1"]);
}

/// Emission order, because that is the order the reader reads them in — a later diagnostic
/// ("was the needed session past the point the reader gave up?") needs it preserved.
#[test]
fn order_is_emission_order() {
    let mut w = Vec::new();
    for key in ["b", "a", "b", "c"] {
        push_window_session(&mut w, key);
    }
    assert_eq!(w, vec!["b", "a", "c"]);
}

/// An empty key is not a session: the artifact parses this list, and a blank entry would
/// read as a session with no id rather than as a bug upstream.
#[test]
fn empty_keys_are_not_sessions() {
    let mut w = Vec::new();
    push_window_session(&mut w, "");
    assert!(w.is_empty());
}

/// The cap stops growth at the documented bound and does not drop what it already has —
/// a truncated list must still be a true prefix, since every figure read from it is a share
/// of the sessions that *were* seen.
#[test]
fn the_cap_keeps_a_true_prefix() {
    let mut w = Vec::new();
    for i in 0..(WINDOW_SESSIONS_CAP + 10) {
        push_window_session(&mut w, &format!("s{i}"));
    }
    assert_eq!(w.len(), WINDOW_SESSIONS_CAP);
    assert_eq!(w[0], "s0");
    assert_eq!(
        w[WINDOW_SESSIONS_CAP - 1],
        format!("s{}", WINDOW_SESSIONS_CAP - 1)
    );
    // A duplicate of something already recorded is still recorded as one, even at the cap.
    push_window_session(&mut w, "s0");
    assert_eq!(w.len(), WINDOW_SESSIONS_CAP);
}
