/// The `speaker: text` turns of an ingested session, in order.
///
/// A document with no speaker prefixes is a **single turn**, not zero turns: the loaders write
/// `speaker: text` lines, but any document that reaches here without them still carries content and
/// discarding it would make the pre-pass silently thinner than the corpus.
fn message_turns(text: &str) -> Vec<String> {
    let mut turns: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if let Some((speaker, rest)) = split_speaker_line(line) {
            if let Some(t) = current.take() {
                turns.push(t);
            }
            current = Some(format!("{speaker}: {}", rest.trim()));
        } else if let Some(t) = current.as_mut() {
            t.push('\n');
            t.push_str(line);
        }
        // Lines before the first speaker are the session's own date header, which is re-attached to
        // every fact below — so dropping it here loses nothing.
    }
    if let Some(t) = current {
        turns.push(t);
    }
    if turns.is_empty() {
        let body = text.trim();
        if !body.is_empty() {
            turns.push(body.to_string());
        }
    }
    turns
}
/// Normalised form used for duplicate detection: case, punctuation, the date header, and spacing all
/// removed — see [`fact_body`] for why the header cannot participate.
fn fact_fingerprint(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = true;
    for c in fact_core(text).to_ascii_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}
/// Whether a line is the harness's own row label — `[3] source: some-doc.md` — as opposed to a
/// claim that happens to begin with a bracket.
///
/// Shape-matched rather than prefix-matched on purpose; see the skip in
/// [`evidence_contains_a_conflict`] for the measured cost of the broad version.
fn is_evidence_row_label(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix('[') else {
        return false;
    };
    let Some((num, tail)) = rest.split_once(']') else {
        return false;
    };
    !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
        && tail.trim_start().starts_with("source:")
}
fn parse_model_json(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }
    let bytes: Vec<char> = trimmed.chars().collect();
    for (i, c) in bytes.iter().enumerate() {
        if *c != '{' {
            continue;
        }
        let mut depth = 0usize;
        let mut in_str = false;
        let mut escape = false;
        for (j, d) in bytes[i..].iter().enumerate() {
            if escape {
                escape = false;
                continue;
            }
            match d {
                '\\' if in_str => escape = true,
                '"' => in_str = !in_str,
                '{' if !in_str => depth += 1,
                '}' if !in_str => {
                    // A `}` with nothing open is a **stray**: a model that leads with one, a
                    // truncated object, or an example inside its own reasoning. Decrementing on it
                    // underflowed an unsigned counter and panicked the worker — measured on an AMA
                    // shard that had already answered all 48 of its questions, whose report was
                    // then never written (`Error: e2e worker panicked`, exit 101) and whose answers
                    // were lost with it. One stray character, 25% of an arm's sample.
                    if depth == 0 {
                        continue;
                    }
                    depth -= 1;
                    if depth == 0 {
                        let candidate: String = bytes[i..=i + j].iter().collect();
                        if let Ok(v) = serde_json::from_str::<Value>(&candidate)
                            && v.is_object()
                        {
                            return Some(v);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    None
}
fn e2e_context_budget() -> usize {
    std::env::var("MEMNOTH_E2E_BUDGET")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(E2E_BUDGET_DEFAULT)
}
/// The predicate, on a *label* rather than a category number, so it can be tested without knowing
/// any benchmark's numbering.
fn sweep_applies_to_label(sel: &SweepClasses, label: &str) -> bool {
    let l = label.to_ascii_lowercase();
    match sel {
        SweepClasses::All => true,
        SweepClasses::Only(s) => s.contains(&l),
        SweepClasses::Except(s) => !s.contains(&l),
    }
}
/// One-line evaluation summary, rendered as a single machine-readable line.
///
/// Pure on purpose: no environment reads, no I/O, no clock. The exact wire shape
/// is therefore asserted by a unit test rather than read off a printed run, and a
/// caller can log it without the summary depending on how the run was invoked.
fn render_eval_summary(passed: usize, failed: usize) -> String {
    format!("eval passed={passed} failed={failed}")
}
