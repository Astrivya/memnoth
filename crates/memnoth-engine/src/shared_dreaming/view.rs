/// Withheld (blocking) and rejected fact identifiers for one proposal,
/// mirroring the apply gate's lists.
///
/// Returns `(blocking, rejected)`, where `blocking` is the gate's
/// withheld list — consolidated diff entries with no approval, a
/// `Pending` or `Edited` state, or a blank identifier — and `rejected`
/// is the gate's rejected list. Both lists follow the gate's computation
/// over the consolidated diff references, so they match
/// [`evaluate_apply_gate`] exactly; slice-level gate failures are not
/// part of this summary.
pub fn withheld_summary(proposal: &FleetDreamProposal) -> (Vec<String>, Vec<String>) {
    let decision = evaluate_apply_gate(proposal, &[] as &[&str]);
    (decision.withheld_fact_ids, decision.rejected_fact_ids)
}
