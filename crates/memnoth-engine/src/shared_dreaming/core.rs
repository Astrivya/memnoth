/// SHA-256 (hex) of the proposal's content: sealed slices, consolidated
/// diff references and per-fact approval states, each in canonical
/// (sorted) order. The proposal identifier is excluded on purpose — the
/// hash is the proposal's identity for replay, so re-running on the same
/// sealed manifest reproduces the same hash and must not compound twice.
pub fn proposal_hash(proposal: &FleetDreamProposal) -> String {
    let mut preimage = String::new();
    preimage.push_str(FLEET_DREAM_PROPOSAL_FORMAT);
    preimage.push('\n');

    let mut slices: Vec<&DreamSlice> = proposal.slices.iter().collect();
    slices.sort_by(|left, right| {
        left.slice_id
            .cmp(&right.slice_id)
            .then_with(|| sorted_dedup(&left.session_refs).cmp(&sorted_dedup(&right.session_refs)))
            .then_with(|| {
                sorted_dedup(&left.sealed_evidence_hashes)
                    .cmp(&sorted_dedup(&right.sealed_evidence_hashes))
            })
    });
    for slice in slices {
        push_field(&mut preimage, "slice", &slice.slice_id);
        for session in sorted_dedup(&slice.session_refs) {
            push_field(&mut preimage, "session", session);
        }
        for hash in sorted_dedup(&slice.sealed_evidence_hashes) {
            push_field(&mut preimage, "evidence", hash);
        }
    }

    let mut diff_refs: Vec<&str> = proposal
        .consolidated_diff_refs
        .iter()
        .map(String::as_str)
        .collect();
    diff_refs.sort_unstable();
    for diff_ref in diff_refs {
        push_field(&mut preimage, "diff", diff_ref);
    }

    let mut approvals: Vec<&FactApproval> = proposal.fact_approvals.iter().collect();
    approvals.sort_by(|left, right| {
        left.fact_id
            .cmp(&right.fact_id)
            .then_with(|| left.state.as_str().cmp(right.state.as_str()))
    });
    for approval in approvals {
        push_field(
            &mut preimage,
            "approval",
            &format!("{}={}", approval.fact_id, approval.state.as_str()),
        );
    }

    sha256_hex(&preimage)
}
/// De-duplicate proposals by content hash, keeping the first occurrence
/// of each distinct proposal and preserving order. Replays of the same
/// sealed proposal collapse to one entry, so a batch containing a
/// re-delivery compounds each distinct proposal exactly once.
pub fn dedupe_proposals_by_hash(proposals: &[FleetDreamProposal]) -> Vec<FleetDreamProposal> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for proposal in proposals {
        if seen.insert(proposal_hash(proposal)) {
            out.push(proposal.clone());
        }
    }
    out
}
fn sha256_hex(preimage: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(preimage.as_bytes());
    hex::encode(hasher.finalize())
}
fn sorted_dedup(values: &[String]) -> Vec<&str> {
    let mut sorted: Vec<&str> = values.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
}
fn dedup_preserve_order<I: IntoIterator<Item = String>>(values: I) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}
