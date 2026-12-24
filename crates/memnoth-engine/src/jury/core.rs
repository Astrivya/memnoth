const fn strength_of(kind: EvidenceKind) -> f64 {
    match kind {
        EvidenceKind::FileLine => 0.4,
        EvidenceKind::GraphHop => 0.7,
        EvidenceKind::VaultFact => 0.85,
        EvidenceKind::TestReceipt | EvidenceKind::Linter => 1.0,
    }
}
/// Evidence-strength factor for a set of refs: the strongest ref kind
/// present wins. No refs means strength `0.0` (inadmissible).
pub fn evidence_strength_for_refs(refs: &[EvidenceRef]) -> f64 {
    refs.iter().map(|r| strength_of(r.kind)).fold(0.0, f64::max)
}
/// First policy in `policies` whose globs match `path`, if any.
/// Callers list stricter (more specific) policies first.
pub fn policy_for_path<'a>(policies: &'a [QuorumPolicy], path: &str) -> Option<&'a QuorumPolicy> {
    policies.iter().find(|p| p.matches_path(path))
}
fn compare_votes(a: &JurorVote, b: &JurorVote) -> Ordering {
    a.juror
        .cmp(&b.juror)
        .then_with(|| a.verdict.rank().cmp(&b.verdict.rank()))
        .then_with(|| a.severity.rank().cmp(&b.severity.rank()))
}
/// Compute the quorum outcome for one cluster from sealed votes.
///
/// Only votes whose `cluster_id` equals `cluster_id` are considered.
/// Admitted votes are summed in a fixed sorted order, so the weighted
/// totals are bit-for-bit reproducible from the same vote multiset
/// regardless of input order. Fails closed: no matching policy, too
/// few admitted jurors, a weighted tie, or a plurality total below
/// the threshold all yield [`QuorumOutcome::NoQuorum`], with every
/// vote still accounted for in `admitted`, `withheld`, and `dissent`.
/// `now_ms` stamps the generated dissent records' `valid_from`.
pub fn compute_quorum(
    votes: &[JurorVote],
    cluster_id: &str,
    path: &str,
    policies: &[QuorumPolicy],
    now_ms: i64,
) -> QuorumResult {
    let policy = policy_for_path(policies, path);

    let mut admitted_raw: Vec<JurorVote> = Vec::new();
    let mut withheld: Vec<JurorVote> = Vec::new();
    let mut total = 0usize;
    for vote in votes.iter().filter(|v| v.cluster_id == cluster_id) {
        total += 1;
        if vote.is_admitted() {
            admitted_raw.push(vote.clone());
        } else {
            withheld.push(vote.clone());
        }
    }
    admitted_raw
        .sort_by(|a, b| compare_votes(a, b).then_with(|| a.weight().total_cmp(&b.weight())));
    withheld.sort_by(compare_votes);

    let (mut weighted_merge, mut weighted_block, mut weighted_investigate) = (0.0, 0.0, 0.0);
    let mut admitted: Vec<WeightedVote> = Vec::with_capacity(admitted_raw.len());
    for vote in &admitted_raw {
        let weight = vote.weight();
        match vote.verdict {
            VoteVerdict::Merge => weighted_merge += weight,
            VoteVerdict::Block => weighted_block += weight,
            VoteVerdict::Investigate => weighted_investigate += weight,
        }
        admitted.push(WeightedVote {
            juror: vote.juror.clone(),
            verdict: vote.verdict,
            severity: vote.severity,
            weight,
        });
    }

    let totals = [
        (VoteVerdict::Merge, weighted_merge),
        (VoteVerdict::Block, weighted_block),
        (VoteVerdict::Investigate, weighted_investigate),
    ];
    let plurality = plurality_verdict(&totals);

    let valid_threshold = policy.is_some_and(|p| p.threshold.is_finite() && p.threshold >= 0.0);
    let threshold = match policy {
        Some(p) if p.threshold.is_finite() && p.threshold >= 0.0 => p.threshold,
        _ => 0.0,
    };

    let outcome = match (policy, plurality) {
        (Some(p), Some((winner, winner_weight))) => {
            let floor_tripped = winner == VoteVerdict::Merge
                && p.dissent_floor.is_some_and(|floor| {
                    admitted_raw
                        .iter()
                        .any(|v| v.verdict != VoteVerdict::Merge && v.severity.at_or_above(floor))
                });
            if admitted_raw.len() < p.min_admitted_jurors
                || !valid_threshold
                || winner_weight < threshold
                || floor_tripped
            {
                QuorumOutcome::NoQuorum
            } else {
                match winner {
                    VoteVerdict::Merge => QuorumOutcome::Merge,
                    VoteVerdict::Block => QuorumOutcome::Block,
                    VoteVerdict::Investigate => QuorumOutcome::Investigate,
                }
            }
        }
        _ => QuorumOutcome::NoQuorum,
    };

    let dissenting: Vec<&JurorVote> = match plurality {
        Some((winner, _)) => admitted_raw
            .iter()
            .filter(|v| v.verdict != winner)
            .collect(),
        None => admitted_raw.iter().collect(),
    };
    let dissent = dissenting
        .iter()
        .enumerate()
        .map(|(i, vote)| {
            DissentRecord::from_vote(
                format!("dissent-{}-{}-{}", cluster_id, vote.juror, i),
                vote,
                format!(
                    "{} vote at severity {} preserved as dissent",
                    vote.verdict.as_str(),
                    vote.severity.as_str()
                ),
                now_ms,
            )
        })
        .collect();

    QuorumResult {
        cluster_id: cluster_id.to_string(),
        outcome,
        policy_id: policy.map(|p| p.id.clone()),
        threshold,
        weighted_merge,
        weighted_block,
        weighted_investigate,
        admitted,
        withheld,
        dissent,
        offered: admitted_raw.len(),
        total,
    }
}
/// The unique weighted plurality verdict, or `None` on a tie (or when
/// every total is zero). Exact `f64` equality decides ties; totals are
/// built from the same clamped products the result prints, so the
/// comparison is reproducible from the artefact.
fn plurality_verdict(totals: &[(VoteVerdict, f64); 3]) -> Option<(VoteVerdict, f64)> {
    let mut best: Option<(VoteVerdict, f64)> = None;
    let mut tied = false;
    for &(verdict, weight) in totals {
        match best {
            None if weight > 0.0 => best = Some((verdict, weight)),
            Some((_, best_weight)) if weight > best_weight => {
                best = Some((verdict, weight));
                tied = false;
            }
            Some((_, best_weight)) if weight == best_weight && weight > 0.0 => tied = true,
            _ => {}
        }
    }
    if tied { None } else { best }
}
const fn evidence_kind_rank(kind: EvidenceKind) -> u8 {
    match kind {
        EvidenceKind::FileLine => 0,
        EvidenceKind::GraphHop => 1,
        EvidenceKind::VaultFact => 2,
        EvidenceKind::TestReceipt => 3,
        EvidenceKind::Linter => 4,
    }
}
fn compare_evidence_refs(a: &[EvidenceRef], b: &[EvidenceRef]) -> Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        match x.pointer.cmp(&y.pointer) {
            Ordering::Equal => {}
            non_equal => return non_equal,
        }
        match evidence_kind_rank(x.kind).cmp(&evidence_kind_rank(y.kind)) {
            Ordering::Equal => {}
            non_equal => return non_equal,
        }
    }
    a.len().cmp(&b.len())
}
/// Full deterministic ballot order: the [`compare_votes`] key first
/// (juror, verdict, severity), then weight and the individual weight
/// factors, then the evidence pointers. Sorting the panel by this key
/// before [`compute_quorum`] runs makes its stable sorts reproduce
/// the same admitted, withheld, and dissent order from any input
/// permutation of the same ballot multiset.
fn compare_ballots(a: &JurorVote, b: &JurorVote) -> Ordering {
    a.cluster_id
        .cmp(&b.cluster_id)
        .then_with(|| compare_votes(a, b))
        .then_with(|| a.weight().total_cmp(&b.weight()))
        .then_with(|| a.evidence.total_cmp(&b.evidence))
        .then_with(|| a.calibration.total_cmp(&b.calibration))
        .then_with(|| a.independence.total_cmp(&b.independence))
        .then_with(|| compare_evidence_refs(&a.evidence_refs, &b.evidence_refs))
}
fn path_matches(pattern: &str, path: &str) -> bool {
    let pat = pattern.replace('\\', "/");
    let pth = path.replace('\\', "/");
    let pat_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
    let path_segs: Vec<&str> = pth.split('/').filter(|s| !s.is_empty()).collect();
    segments_match(&pat_segs, &path_segs)
}
fn segments_match(pattern: &[&str], path: &[&str]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    if pattern[0] == "**" {
        return (0..=path.len()).any(|skip| segments_match(&pattern[1..], &path[skip..]));
    }
    !path.is_empty()
        && segment_matches(pattern[0], path[0])
        && segments_match(&pattern[1..], &path[1..])
}
/// Wildcard match within one path segment: `*` matches any run of
/// characters (never `/`, since segments contain none), `?` exactly one.
fn segment_matches(pattern: &str, segment: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let s: Vec<char> = segment.chars().collect();
    let (mut pi, mut si) = (0usize, 0usize);
    let (mut star, mut retry) = (usize::MAX, 0usize);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = pi;
            retry = si;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            retry += 1;
            si = retry;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}
