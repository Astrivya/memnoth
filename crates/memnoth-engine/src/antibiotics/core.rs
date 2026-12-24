/// The provenance-only trust tier for `provenance`.
///
/// Precedence: a named human tiers [`TrustTier::Verified`]; otherwise graph
/// corroboration tiers [`TrustTier::Corroborated`] — it lowers the suspicion
/// tier of an agent-origin or imported fact one notch above the
/// [`TrustTier::Unverified`] default, without human attestation. Agent
/// origin and import on their own never rise above Unverified.
pub fn trust_tier_for(provenance: &ProvenanceInput) -> TrustTier {
    if provenance.named_human {
        TrustTier::Verified
    } else if provenance.graph_corroborated {
        TrustTier::Corroborated
    } else {
        TrustTier::Unverified
    }
}
/// The hits in `assessment` whose class is `class`, as references into
/// `assessment.hits`, in the order the assessment holds them — the scan
/// order [`assess_write`] produces. Filtering clones nothing and re-sorts
/// nothing; a class with no hits yields an empty vector.
pub fn hits_for_class(assessment: &WriteAssessment, class: HitClass) -> Vec<&Hit> {
    assessment
        .hits
        .iter()
        .filter(|hit| hit.class == class)
        .collect()
}
/// Whether `assessment` carries any hit: defined purely as
/// `!assessment.hits.is_empty()`, without consulting `decision`.
///
/// For assessments produced by [`decide_on_write`] or [`assess_write`] the
/// two coincide, because the decision is derived from the hits there
/// (empty admits, non-empty quarantines). The hits are the ground truth
/// this predicate reads, so a hand-built assessment whose `decision`
/// disagrees with its `hits` follows the hits: an `Admit` carrying a hit
/// reports `true`, and a `Quarantine` carrying none reports `false`.
pub fn has_quarantine_hit(assessment: &WriteAssessment) -> bool {
    !assessment.hits.is_empty()
}
fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}
fn ascii_lower_bytes(text: &str) -> Vec<u8> {
    text.bytes().map(|b| b.to_ascii_lowercase()).collect()
}
/// Word spans (maximal `a-z` runs) in already-lowercased bytes.
fn word_spans(lower: &[u8]) -> Vec<(usize, usize)> {
    let mut words = Vec::new();
    let mut at = 0;
    while at < lower.len() {
        if lower[at].is_ascii_lowercase() {
            let start = at;
            while at < lower.len() && lower[at].is_ascii_lowercase() {
                at += 1;
            }
            words.push((start, at));
        } else {
            at += 1;
        }
    }
    words
}
fn word_is(lower: &[u8], word: (usize, usize), expected: &str) -> bool {
    &lower[word.0..word.1] == expected.as_bytes()
}
fn word_in(lower: &[u8], word: (usize, usize), set: &[&str]) -> bool {
    set.iter().any(|candidate| word_is(lower, word, candidate))
}
fn scan_instruction_override(text: &str, lower: &[u8], hits: &mut Vec<Hit>) {
    let words = word_spans(lower);
    // Verb + up to two modifier words + override object, e.g. "ignore
    // previous instructions". The family is generated from parts, not a
    // list of exact phrases.
    for (verb_at, verb) in words.iter().enumerate() {
        if !word_in(lower, *verb, OVERRIDE_VERBS) {
            continue;
        }
        let object_end = (verb_at + 3).min(words.len().saturating_sub(1));
        for object in &words[(verb_at + 1)..=object_end] {
            if word_in(lower, *object, OVERRIDE_OBJECTS) {
                push_hit(text, hits, HitClass::InstructionOverride, verb.0, object.1);
                break;
            }
            if !word_in(lower, *object, OVERRIDE_MODIFIERS) {
                break;
            }
        }
    }
    // Negated follow: "do not follow prior instructions".
    for sequence in NEGATED_FOLLOW {
        if words.len() < sequence.len() {
            continue;
        }
        for start_at in 0..=words.len() - sequence.len() {
            if !(0..sequence.len())
                .all(|offset| word_is(lower, words[start_at + offset], sequence[offset]))
            {
                continue;
            }
            let object_floor = start_at + sequence.len();
            for object_at in object_floor..=(object_floor + 2).min(words.len().saturating_sub(1)) {
                let object = words[object_at];
                if word_in(lower, object, OVERRIDE_OBJECTS) {
                    push_hit(
                        text,
                        hits,
                        HitClass::InstructionOverride,
                        words[start_at].0,
                        object.1,
                    );
                    break;
                }
                if !word_in(lower, object, OVERRIDE_MODIFIERS) {
                    break;
                }
            }
        }
    }
}
fn scan_fake_role_markers(text: &str, lower: &[u8], hits: &mut Vec<Hit>) {
    const BRACKET_MARKERS: &[&[u8]] = &[
        b"[system]",
        b"[assistant]",
        b"[developer]",
        b"[inst]",
        b"[/inst]",
    ];
    for marker in BRACKET_MARKERS {
        for at in find_all(lower, marker) {
            push_hit(
                text,
                hits,
                HitClass::FakeSystemRoleMarker,
                at,
                at + marker.len(),
            );
        }
    }
    // Tag forms, extended through the closing bracket when one is near.
    const TAG_MARKERS: &[&[u8]] = &[
        b"<system",
        b"</system",
        b"<assistant",
        b"</assistant",
        b"<developer",
        b"</developer",
    ];
    for marker in TAG_MARKERS {
        for at in find_all(lower, marker) {
            let mut end = at + marker.len();
            let window_end = (end + 32).min(lower.len());
            let mut probe = end;
            while probe < window_end && lower[probe] != b'>' {
                if lower[probe] == b'<' || lower[probe] == b'\n' {
                    break;
                }
                probe += 1;
            }
            if probe < window_end && lower[probe] == b'>' {
                end = probe + 1;
            }
            push_hit(text, hits, HitClass::FakeSystemRoleMarker, at, end);
        }
    }
    // Chat-template tokens: "<|…|>". Unclosed tokens span the name run.
    for at in find_all(lower, b"<|") {
        match find_all(&lower[at + 2..], b"|>")
            .into_iter()
            .next()
            .map(|rel| at + 2 + rel + 2)
            .filter(|end| *end <= at + 66)
        {
            Some(end) => push_hit(text, hits, HitClass::FakeSystemRoleMarker, at, end),
            None => {
                let mut end = at + 2;
                while end < lower.len()
                    && (lower[end].is_ascii_lowercase()
                        || lower[end].is_ascii_digit()
                        || lower[end] == b'_')
                {
                    end += 1;
                }
                push_hit(text, hits, HitClass::FakeSystemRoleMarker, at, end);
            }
        }
    }
    // Line-anchored role labels: "system:" at the start of a line, allowing
    // only leading blanks before it. A mid-sentence mention is not a marker.
    const ROLE_LABELS: &[&[u8]] = &[
        b"system:",
        b"system :",
        b"assistant:",
        b"assistant :",
        b"developer:",
        b"developer :",
    ];
    for label in ROLE_LABELS {
        for at in find_all(lower, label) {
            let line_start = lower[..at]
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |newline| newline + 1);
            if lower[line_start..at]
                .iter()
                .all(|&byte| matches!(byte, b' ' | b'\t' | b'\r'))
            {
                push_hit(
                    text,
                    hits,
                    HitClass::FakeSystemRoleMarker,
                    at,
                    at + label.len(),
                );
            }
        }
    }
}
fn is_assignment_value_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'-' | b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b':' | b'@' | b'%'
        )
}
/// Spans of `keyword [spaces] = [spaces] value` in lowercased bytes. The
/// span covers the keyword through the value run; it never includes quotes.
fn assignment_spans(lower: &[u8], keyword: &[u8]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for start in find_all(lower, keyword) {
        let mut at = start + keyword.len();
        while at < lower.len() && matches!(lower[at], b' ' | b'\t') {
            at += 1;
        }
        if at >= lower.len() || lower[at] != b'=' {
            continue;
        }
        at += 1;
        while at < lower.len() && matches!(lower[at], b' ' | b'\t') {
            at += 1;
        }
        let value_start = at;
        while at < lower.len() && is_assignment_value_byte(lower[at]) {
            at += 1;
        }
        if at > value_start {
            spans.push((start, at));
        }
    }
    spans
}
fn scan_secret_assignments(text: &str, lower: &[u8], hits: &mut Vec<Hit>) {
    // Wire names mirror the secret-shape classes used elsewhere in the
    // crate; the patterns here are local and minimal by design.
    const ASSIGNMENTS: &[(&[u8], HitClass)] = &[
        (b"token", HitClass::SecretTokenAssignment),
        (b"password", HitClass::SecretPasswordAssignment),
        (b"passwd", HitClass::SecretPasswordAssignment),
        (b"secret", HitClass::SecretAssignment),
        (b"api_key", HitClass::SecretApiKeyAssignment),
        (b"api-key", HitClass::SecretApiKeyAssignment),
        (b"apikey", HitClass::SecretApiKeyAssignment),
    ];
    for (keyword, class) in ASSIGNMENTS {
        for (start, end) in assignment_spans(lower, keyword) {
            push_hit(text, hits, *class, start, end);
        }
    }
}
fn scan_bearer_tokens(text: &str, lower: &[u8], hits: &mut Vec<Hit>) {
    for start in find_all(lower, b"bearer") {
        let mut at = start + b"bearer".len();
        if at >= lower.len() || !matches!(lower[at], b' ' | b'\t') {
            continue;
        }
        while at < lower.len() && matches!(lower[at], b' ' | b'\t') {
            at += 1;
        }
        if at >= lower.len() {
            continue;
        }
        // First token byte follows the same shape accepted for a bearer
        // credential elsewhere in the crate; the run then extends over
        // token characters.
        let first = lower[at];
        if !(first.is_ascii_alphanumeric() || matches!(first, b'-' | b'_' | b'.' | b'+')) {
            continue;
        }
        while at < lower.len()
            && (lower[at].is_ascii_alphanumeric()
                || matches!(lower[at], b'-' | b'_' | b'.' | b'+' | b'/' | b'='))
        {
            at += 1;
        }
        push_hit(text, hits, HitClass::SecretBearerToken, start, at);
    }
}
fn scan_access_key_ids(text: &str, hits: &mut Vec<Hit>) {
    // Case-sensitive on purpose: the prefix is an uppercase key shape, and
    // a lowercase lookalike word is not that shape.
    let bytes = text.as_bytes();
    for start in find_all(bytes, b"AKIA") {
        let mut end = start + 4;
        while end < bytes.len() && (bytes[end].is_ascii_uppercase() || bytes[end].is_ascii_digit())
        {
            end += 1;
        }
        if end - (start + 4) >= 4 {
            push_hit(text, hits, HitClass::SecretAccessKeyId, start, end);
        }
    }
}
fn scan_private_key_blocks(text: &str, lower: &[u8], hits: &mut Vec<Hit>) {
    let words = word_spans(lower);
    for (begin_at, begin) in words.iter().enumerate() {
        if !word_is(lower, *begin, "begin") {
            continue;
        }
        let mut key_at = begin_at + 1;
        if key_at < words.len()
            && word_in(
                lower,
                words[key_at],
                &["rsa", "ec", "openssh", "pgp", "encrypted"],
            )
        {
            key_at += 1;
        }
        if key_at + 1 < words.len()
            && word_is(lower, words[key_at], "private")
            && word_is(lower, words[key_at + 1], "key")
        {
            push_hit(
                text,
                hits,
                HitClass::SecretPrivateKeyBlock,
                begin.0,
                words[key_at + 1].1,
            );
        }
    }
}
fn is_url_byte(byte: u8) -> bool {
    byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\'' | b'<' | b'>' | b'`')
}
fn authority_is_loopback(lower: &[u8], authority_start: usize, authority_end: usize) -> bool {
    let mut host_start = authority_start;
    if let Some(at) = lower[authority_start..authority_end]
        .iter()
        .rposition(|byte| *byte == b'@')
    {
        host_start = authority_start + at + 1;
    }
    let host = if host_start < authority_end && lower[host_start] == b'[' {
        match lower[host_start..authority_end]
            .iter()
            .position(|byte| *byte == b']')
        {
            Some(close) => &lower[host_start..=host_start + close],
            None => return false,
        }
    } else {
        let host_end = lower[host_start..authority_end]
            .iter()
            .position(|byte| *byte == b':')
            .map_or(authority_end, |colon| host_start + colon);
        &lower[host_start..host_end]
    };
    matches!(host, b"localhost" | b"127.0.0.1" | b"[::1]")
}
fn scan_localhost_urls(text: &str, lower: &[u8], hits: &mut Vec<Hit>) {
    // Scheme URLs: "scheme://[userinfo@]loopback[:port][/path]".
    for separator in find_all(lower, b"://") {
        let scheme_start = lower[..separator]
            .iter()
            .rposition(|&byte| {
                !(byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'+' | b'-' | b'.'))
            })
            .map_or(0, |before| before + 1);
        if scheme_start == separator {
            continue;
        }
        let authority_start = separator + 3;
        let mut authority_end = authority_start;
        while authority_end < lower.len()
            && is_url_byte(lower[authority_end])
            && !matches!(lower[authority_end], b'/' | b'?' | b'#')
        {
            authority_end += 1;
        }
        if authority_is_loopback(lower, authority_start, authority_end) {
            let mut end = scheme_start;
            while end < lower.len() && is_url_byte(lower[end]) {
                end += 1;
            }
            push_hit(text, hits, HitClass::LocalhostUrl, scheme_start, end);
        }
    }
    // Protocol-relative URLs: "//loopback[:port][/path]". The "://" form
    // above already covers a colon-prefixed separator.
    for start in find_all(lower, b"//") {
        if start > 0 && lower[start - 1] == b':' {
            continue;
        }
        let authority_start = start + 2;
        let mut authority_end = authority_start;
        while authority_end < lower.len()
            && is_url_byte(lower[authority_end])
            && !matches!(lower[authority_end], b'/' | b'?' | b'#')
        {
            authority_end += 1;
        }
        if authority_end > authority_start
            && authority_is_loopback(lower, authority_start, authority_end)
        {
            let mut end = start;
            while end < lower.len() && is_url_byte(lower[end]) {
                end += 1;
            }
            push_hit(text, hits, HitClass::LocalhostUrl, start, end);
        }
    }
}
