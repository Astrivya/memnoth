/// Control characters (ANSI escapes included) have no place on a button row.
fn clean_followup_text(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control())
        .take(160)
        .collect::<String>()
        .trim()
        .to_string()
}
fn add_followup(
    out: &mut Vec<FollowUp>,
    seen: &mut std::collections::BTreeSet<String>,
    label: String,
    prompt: String,
) {
    let label = clean_followup_text(&label);
    let prompt = clean_followup_text(&prompt);
    if label.is_empty() || prompt.is_empty() || !seen.insert(label.clone()) {
        return;
    }
    out.push(FollowUp {
        label,
        prompt,
        submit: false,
    });
}
/// The options a clarification question offers, if it offers any.
///
/// The agent is asked to put each option of a multiple-choice question on its
/// own line, ending with `Other`. Models label those lines either as `A) ...`
/// or as `1) ...`; both are read, because the person wants to choose, not to
/// police which list style the model picked. Those lines are the only thing
/// that becomes a selectable answer: an ordinary answer is not a menu, so
/// nothing is offered unless a contiguous run of markers starts at `A` or `1`
/// and there are at least two of them. A closing line after the menu is
/// allowed, because holding the options to the very last line is not worth
/// losing the choice for; a mid-sentence "A) ..." is still not a line and
/// never matches. A question that buried its examples inside a trailing
/// `(e.g., ...)` aside is the one fallback, so an option the answer already
/// printed never has to be retyped.
pub fn clarification_choices(answer: &str) -> Vec<FollowUp> {
    let options = line_choices(answer);
    if options.len() >= 2 {
        return menu(options);
    }
    inline_choices(answer)
}
/// The longest contiguous run of markers that opens a menu.
///
/// A blank row or a closing sentence ends a run but does not erase it: the
/// last complete menu in the message is the one offered.
fn line_choices(answer: &str) -> Vec<(Marker, String)> {
    let mut best: Vec<(Marker, String)> = Vec::new();
    let mut run: Vec<(Marker, String)> = Vec::new();
    for line in answer.lines() {
        let Some((marker, text)) = option_line(line) else {
            if run.len() > best.len() {
                best = std::mem::take(&mut run);
            }
            run.clear();
            continue;
        };
        // A run continues only in order and only in one style: `A) ... 2) ...`
        // is two half-lists, not a menu.
        let continues = match run.last() {
            Some((last, _)) => last.next() == marker,
            None => marker.opens(),
        };
        if !continues {
            if run.len() > best.len() {
                best = std::mem::take(&mut run);
            }
            run.clear();
        }
        if continues || marker.opens() {
            run.push((marker, text));
        }
    }
    if run.len() > best.len() {
        best = run;
    }
    best
}
/// Turn parsed options into rows, and only if there is a plausible menu.
fn menu(options: Vec<(Marker, String)>) -> Vec<FollowUp> {
    if options.len() < 2 || options.len() > 9 {
        return Vec::new();
    }
    options
        .into_iter()
        .map(|(marker, text)| {
            let label = clean_followup_text(&format!("{} {text}", marker.label()));
            if is_custom_answer(&text) {
                // "Other" is the escape hatch: the label stays a choice, but
                // picking it opens an empty draft instead of sending the word.
                FollowUp {
                    label,
                    prompt: "Other: ".to_string(),
                    submit: false,
                }
            } else {
                FollowUp {
                    prompt: format!("{} {text}", marker.label()),
                    label,
                    submit: true,
                }
            }
        })
        .collect()
}
/// The choices an answer prints in prose rather than on their own lines.
///
/// A parenthetical example list is the more explicit shape, so it wins; a
/// comma list inside the question itself is the more common one, so it is
/// read second. Both exist because the person should never have to retype an
/// option the answer already printed.
fn inline_choices(answer: &str) -> Vec<FollowUp> {
    let choices = parenthetical_choices(answer);
    if choices.is_empty() {
        comma_list_choices(answer)
    } else {
        choices
    }
}
/// The options a question listed inside a trailing `(e.g., ...)` aside.
///
/// Not every model puts its menu on separate lines; some ask the question
/// once and print the likely answers in parentheses. When that aside sits in
/// the final line, ends the question, and names at least two items, offering
/// them is strictly better than making the person retype what the answer
/// already says. A single example (`(e.g., under 100ms)`) is just prose and
/// is left alone.
fn parenthetical_choices(answer: &str) -> Vec<FollowUp> {
    let Some(last) = answer.lines().map(str::trim).rfind(|line| !line.is_empty()) else {
        return Vec::new();
    };
    if !last.ends_with('?') {
        return Vec::new();
    }
    let Some(open) = last.rfind('(') else {
        return Vec::new();
    };
    let Some(close) = last[open..].find(')').map(|offset| offset + open) else {
        return Vec::new();
    };
    let aside = last[open + 1..close].trim();
    let lower = aside.to_ascii_lowercase();
    let mut list = None;
    for prefix in [
        "e.g.,",
        "e.g.",
        "for example,",
        "for example",
        "such as",
        "i.e.,",
        "i.e.",
    ] {
        if lower.starts_with(prefix) {
            list = Some(
                aside[prefix.len()..]
                    .trim_start_matches([':', ',', ' '])
                    .trim(),
            );
            break;
        }
    }
    let Some(list) = list else {
        return Vec::new();
    };
    let mut items: Vec<String> = Vec::new();
    for part in list.split([',', ';']) {
        let item = part.trim().trim_end_matches(['.', '…']);
        let item = item
            .strip_prefix("or ")
            .or_else(|| item.strip_prefix("and "))
            .unwrap_or(item)
            .trim();
        if item.is_empty() || item.chars().count() > 80 {
            return Vec::new();
        }
        items.push(item.to_string());
    }
    if items.len() < 2 || items.len() > 9 {
        return Vec::new();
    }
    numbered(items)
}
/// The options a question printed as a comma list in its own sentence.
///
/// Models often ask "Is it for A, B, or C?" — the alternatives are inside the
/// question, not under it. The last question in the answer is the one the
/// person has to answer now, so its closing comma run is read as a menu when
/// it has the `..., or X?` shape and its first item follows a lead-in the
/// question itself names (`for`, `about`, `handle`, `such as`, a colon, …).
/// Without a lead-in the comma run is ordinary prose — "Why does the build
/// fail because of A, B, and C?" is a question with a reason list, not a
/// menu — and nothing is offered.
fn comma_list_choices(answer: &str) -> Vec<FollowUp> {
    let Some(end) = answer.rfind('?') else {
        return Vec::new();
    };
    let before = &answer[..end];
    let start = before
        .rfind(['.', '!', '?'])
        .map(|index| index + 1)
        .unwrap_or(0);
    // The question may be wrapped across several lines; an option list is one
    // sentence, so the line breaks are only wrapping and are collapsed.
    let question = before[start..]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let parts: Vec<&str> = question.split(',').map(str::trim).collect();
    if parts.len() < 2 {
        return Vec::new();
    }
    let last = parts[parts.len() - 1].to_ascii_lowercase();
    if !(last.starts_with("or ") || last.starts_with("and ")) {
        return Vec::new();
    }
    let Some(first) = strip_lead_in(parts[0]) else {
        return Vec::new();
    };
    let mut items = vec![first.to_string()];
    for part in &parts[1..] {
        let item = strip_conjunction(part)
            .trim()
            .trim_end_matches(['.', ',', '…'])
            .trim();
        if item.is_empty() || item.chars().count() > 80 {
            return Vec::new();
        }
        items.push(item.to_string());
    }
    numbered(items)
}
/// The framing words a question uses before its first option.
///
/// "Is it for managing room assignments" has to yield "room assignments", or
/// the first button repeats the question. Only a known lead-in is cut: a
/// question that names none is not a list, so it is left as prose.
fn strip_lead_in(chunk: &str) -> Option<&str> {
    const LEAD_INS: [&str; 26] = [
        "for managing ",
        "for handling ",
        "for tracking ",
        "for supporting ",
        "focus on ",
        "focused on ",
        "for ",
        "about ",
        "among ",
        "between ",
        "such as ",
        "including ",
        "like ",
        "handle ",
        "handles ",
        "support ",
        "supports ",
        "include ",
        "includes ",
        "cover ",
        "covers ",
        "want ",
        "prefer ",
        "choose ",
        "use ",
        "using ",
    ];
    let lower = chunk.to_ascii_lowercase();
    let mut cut = 0;
    for marker in LEAD_INS {
        if let Some(position) = last_word(&lower, marker) {
            cut = cut.max(position + marker.len());
        }
    }
    // "The choices are: A, B, or C" names the list with a colon.
    if let Some(colon) = lower.rfind(':') {
        cut = cut.max(colon + 1);
    }
    if cut == 0 {
        // Nothing framed the first item, so this is a sentence with commas in
        // it, not a list of answers.
        return None;
    }
    let item = chunk[cut..].trim().trim_end_matches(['.', ',', '…']).trim();
    if item.is_empty() || item.chars().count() > 80 {
        return None;
    }
    Some(item)
}
/// Drop the conjunction a list item may carry (`or all of the above`).
fn strip_conjunction(text: &str) -> &str {
    let lower = text.to_ascii_lowercase();
    for prefix in ["or ", "and "] {
        if lower.starts_with(prefix) {
            return text[prefix.len()..].trim();
        }
    }
    text.trim()
}
/// Number a list of option texts from one.
fn numbered(items: Vec<String>) -> Vec<FollowUp> {
    menu(
        items
            .into_iter()
            .enumerate()
            .map(|(index, text)| (Marker::Number(index as u32 + 1), text))
            .collect(),
    )
}
/// Parse one `A) text` or `1) text` line, tolerating the list markers a model
/// puts in front of it (`- `, `* `, `**`, `(1)`) without accepting a sentence
/// that begins with a letter or a number and a bracket.
fn option_line(raw: &str) -> Option<(Marker, String)> {
    let mut line = raw.trim();
    for marker in ["- ", "* ", "• ", "> "] {
        if let Some(rest) = line.strip_prefix(marker) {
            line = rest.trim_start();
            break;
        }
    }
    let line = line.trim_start_matches('*').trim_start();
    let line = line.strip_prefix('(').map(str::trim_start).unwrap_or(line);
    let mut chars = line.chars();
    let first = chars.next()?;
    let (marker, after) = if first.is_ascii_digit() {
        let end = line
            .find(|ch: char| !ch.is_ascii_digit())
            .unwrap_or(line.len());
        let number: u32 = line[..end].parse().ok()?;
        if number == 0 {
            return None;
        }
        (Marker::Number(number), &line[end..])
    } else {
        let letter = first.to_ascii_uppercase();
        if !letter.is_ascii_uppercase() {
            return None;
        }
        (Marker::Letter(letter), chars.as_str())
    };
    let rest = after
        .strip_prefix(')')
        .or_else(|| after.strip_prefix('.'))
        .or_else(|| after.strip_prefix(':'))?
        .trim_start_matches('*');
    // `A)` needs a space after the bracket; `A.` and `A:` are accepted the same
    // way so the parser does not depend on one exact style.
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let text = rest
        .trim()
        .trim_end_matches('*')
        .trim()
        .trim_end_matches(['.', ','])
        .trim()
        .to_string();
    if text.is_empty() || text.chars().count() > 160 {
        return None;
    }
    Some((marker, text))
}
/// At most four follow-ups, derived deterministically from one finished turn.
///
/// A suggestion is an offer, not a promise: every label names a verb or path
/// the turn actually touched and asks the person to decide. What is absent
/// matters as much as what is present — no "tell me more", no re-offering a
/// test that just passed, and no action the turn already completed.
pub fn derive_followups(facts: &TurnFacts) -> Vec<FollowUp> {
    let mut out: Vec<FollowUp> = Vec::new();
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    // A failed test is the one verification worth offering. Re-running a suite
    // that just passed would invent work the turn already did.
    for (tool, failed) in &facts.tools {
        let tool = clean_followup_text(tool);
        if tool.is_empty() || !*failed || !is_test_tool(&tool) {
            continue;
        }
        add_followup(
            &mut out,
            &mut seen,
            format!("verify: rerun {tool}"),
            format!("Rerun {tool} and report the failing cases."),
        );
        break;
    }

    let mut paths: Vec<String> = Vec::new();
    for raw in &facts.writes {
        let path = clean_followup_text(raw);
        if path.is_empty() || paths.contains(&path) {
            continue;
        }
        paths.push(path);
    }
    for path in paths.iter().take(2) {
        add_followup(
            &mut out,
            &mut seen,
            format!("explain: why {} changed", short_path(path)),
            format!("Explain what changed in {path} and why."),
        );
    }

    if let Some(source) = paths.iter().find(|path| {
        let lower = path.to_ascii_lowercase();
        !lower.contains("test") && !lower.ends_with(".md")
    }) {
        add_followup(
            &mut out,
            &mut seen,
            format!("extend: test {}", short_path(source)),
            format!("Add a test covering the change in {source}."),
        );
    }

    // Land is only an offer when there is something real to stage and the turn
    // did not already commit it.
    let committed = facts
        .tools
        .iter()
        .any(|(name, _)| name.to_ascii_lowercase().contains("commit"));
    if !committed && let Some(path) = paths.first() {
        add_followup(
            &mut out,
            &mut seen,
            format!("commit: stage {}", short_path(path)),
            format!("Stage {path} for commit."),
        );
    }

    out.truncate(4);
    out
}
/// One matching pair of surrounding quotes, removed.
fn strip_one_quote_layer(text: &str) -> &str {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 {
        let (first, last) = (bytes[0], bytes[bytes.len() - 1]);
        if (first == b'\'' || first == b'"') && first == last {
            return &text[1..text.len() - 1];
        }
    }
    text
}
/// A miss that names the command closest to what was typed.
///
/// The palette is the list of things that exist, so suggestions come from it
/// rather than from a second hand-written list that can drift.
fn unknown_command(typed: &str) -> String {
    let mut heads: Vec<String> = crate::tui::overlays::command_rows::palette_items()
        .into_iter()
        .filter_map(|item| item.command.strip_prefix('/').map(str::to_string))
        .filter_map(|command| command.split_whitespace().next().map(str::to_string))
        .collect();
    heads.sort();
    heads.dedup();

    let closest = heads
        .into_iter()
        .map(|head| {
            let distance = edit_distance(typed, &head);
            (distance, head)
        })
        .filter(|(distance, _)| *distance <= 2)
        .min();

    match closest {
        Some((_, head)) => format!("unknown command /{typed} — did you mean /{head}? type /help"),
        None => format!("unknown command /{typed} — type /help or press ctrl-k for the palette"),
    }
}
/// Every command in the registry must resolve through the session parser
/// when typed without arguments. A row that the session cannot run is a
/// defect: `mn docs`, completions, and the palette all describe a command
/// the user cannot reach.
#[test]
fn every_registry_command_without_arguments_resolves() {
    let registry = memnoth_command::build_p0_registry().build();
    for spec in registry.all() {
        // `/sessions` is the session picker now. The CLI verb `mn session`
        // still exists, but the TUI no longer offers a second, older surface.
        if spec.cli_path.first().map(String::as_str) == Some("session") {
            continue;
        }
        let command = format!("/{}", spec.cli_path.join(" "));
        assert!(
            !matches!(parse_line(&command), Parsed::Unknown(_)),
            "registry command {:?} (cli_path {:?}) is not reachable from the session",
            spec.id,
            spec.cli_path
        );
    }
}
