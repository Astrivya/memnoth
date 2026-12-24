fn find_secret_shape(token: &str, from: usize) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    let mut consider = |span: (usize, usize)| {
        if best.is_none_or(|current| span.0 < current.0) {
            best = Some(span);
        }
    };
    for (prefix, min_secret) in [("sk-", 8usize), ("sk_live_", 8), ("mn_live_", 4)] {
        let mut search = from;
        while let Some(rel) = token[search..].find(prefix) {
            let start = search + rel;
            if !shape_boundary(token, start) {
                search = start + prefix.len();
                continue;
            }
            let secret_start = start + prefix.len();
            let end = token[secret_start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .map(|i| secret_start + i)
                .unwrap_or(token.len());
            if end - secret_start >= min_secret {
                consider((start, end));
            }
            search = start + prefix.len();
        }
    }
    // JWT: eyJ<header>.<payload>.<signature> in base64url.
    let mut search = from;
    while let Some(rel) = token[search..].find("eyJ") {
        let start = search + rel;
        if !shape_boundary(token, start) {
            search = start + 3;
            continue;
        }
        let end = token[start..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'))
            .map(|i| start + i)
            .unwrap_or(token.len());
        let run = &token[start..end];
        if run.len() >= 20 && run.matches('.').count() >= 2 {
            consider((start, end));
        }
        search = start + 3;
    }
    best
}
/// Read a JSONL audit log and return its chain head.
///
/// Fails on a malformed line rather than skipping it: a hole in the middle of a
/// chain is exactly the signal this file exists to preserve.
pub fn read_chain(path: &Path) -> Result<ChainState> {
    let mut state = ChainState {
        events: 0,
        last_hash: String::new(),
    };
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(state),
        Err(e) => return Err(e).with_context(|| format!("open audit log {}", path.display())),
    };
    for (n, line) in BufReader::new(file).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let event: AuditEvent = serde_json::from_str(&line)
            .with_context(|| format!("parse audit line {} of {}", n + 1, path.display()))?;
        state.events = event.seq;
        state.last_hash = event.hash;
    }
    Ok(state)
}
/// Recompute the whole chain and report the first fault.
///
/// Detects the three edits that matter: a changed field (hash no longer
/// matches), a removed event (a gap in `seq`), and a reordered or spliced event
/// (`prev` no longer points at its predecessor).
///
/// Limitation, recorded rather than papered over: deleting a *suffix* of the
/// log (truncating the tail) yields a shorter chain that still verifies —
/// nothing in the remaining lines records that more were written. Detecting
/// that needs a tail marker or checkpoint sealed outside the file (a signed
/// head published elsewhere); a sentinel line written on close cannot do it,
/// because `JsonlFileSink` has no close and a truncated writer never writes
/// one. Treat a verifying log as "these lines are intact", not "this is
/// every line that was ever emitted".
pub fn verify_log(path: &Path) -> Result<AuditVerification> {
    let file = File::open(path).with_context(|| format!("open audit log {}", path.display()))?;
    let mut expected_prev = String::new();
    let mut expected_seq = 1u64;
    let mut events = 0u64;
    for (n, line) in BufReader::new(file).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let line_no = (n + 1) as u64;
        let event: AuditEvent = match serde_json::from_str(&line) {
            Ok(e) => e,
            Err(e) => {
                return Ok(AuditVerification {
                    events,
                    ok: false,
                    first_bad_seq: Some(expected_seq),
                    reason: Some(format!("line {line_no}: unparsable ({e})")),
                });
            }
        };
        if event.seq != expected_seq {
            return Ok(AuditVerification {
                events,
                ok: false,
                // `expected_seq`, not `event.seq`: the question this answers is
                // "which sequence number is missing or wrong", and the first one
                // that is wrong is the expected one. Reporting the found value
                // also contradicted the unparsable branch above, which reports
                // `expected_seq` for the same reason — one field answering the
                // same question two different ways.
                first_bad_seq: Some(expected_seq),
                reason: Some(format!(
                    "line {line_no}: expected seq {expected_seq}, found {}",
                    event.seq
                )),
            });
        }
        // Lines written before actors were sealed carry no `actor` key and
        // were sealed with the seven-field seal. They verify against that
        // seal (every other field is still bound); a tampered legacy line
        // fails both seals exactly as a modern one fails its own. Without
        // this, one pre-actor line made the whole vault refuse to open.
        let legacy_sealed = serde_json::from_str::<Value>(&line)
            .ok()
            .is_some_and(|raw| raw.get("actor").is_none());
        let sealed_ok = if legacy_sealed {
            let detail = serde_json::to_string(&event.detail).unwrap_or_default();
            seal_hash(
                event.seq,
                event.at,
                &event.action,
                &event.target,
                &event.outcome,
                &detail,
                &event.prev,
            ) == event.hash
        } else {
            event.hash_matches()
        };
        if !sealed_ok {
            return Ok(AuditVerification {
                events,
                ok: false,
                first_bad_seq: Some(event.seq),
                reason: Some(format!("line {line_no}: contents do not match hash")),
            });
        }
        if event.prev != expected_prev {
            return Ok(AuditVerification {
                events,
                ok: false,
                first_bad_seq: Some(event.seq),
                reason: Some(format!("line {line_no}: chain link broken")),
            });
        }
        expected_prev = event.hash.clone();
        expected_seq += 1;
        events += 1;
    }
    Ok(AuditVerification {
        events,
        ok: true,
        first_bad_seq: None,
        reason: None,
    })
}
