/// Parse the spec. Separators are commas, spaces and newlines, because the list is written by hand
/// and then either pasted into the environment or read from a file; `#` comments are stripped
/// anywhere in the line. An empty spec is [`SweepClasses::All`], **not** "match nothing": a filter
/// that silently expanded nowhere would leave the window tight and report that as "the sweep did
/// not help".
fn parse_class_list(text: &str) -> SweepClasses {
    // `#` starts a comment that runs to the **end of its line**, stripped before the text is split
    // into tokens. Stripping per *token* instead — which is what this did — reads the comment's own
    // words as class names: `"# sweep everything"` became `Only({"sweep", "everything"})`, a filter
    // matching no class at all. That is the worst possible reading of a comment, because a filter that
    // matches nothing leaves the window tight and reports it as "the sweep did not help" — the exact
    // silent-no-op shape the rest of this module goes out of its way to avoid. Whole-line comments
    // matter because the spec is written by hand and either pasted into the environment or read from a
    // file, and in the file case annotating the list on its own line is the natural thing to do.
    let stripped: String = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ");
    let mut t = stripped.trim();
    // Negation is read *after* comments are gone, so `# note\n-preference_following` still denies.
    let mut negated = false;
    if let Some(rest) = t.strip_prefix('-').or_else(|| t.strip_prefix('!')) {
        negated = true;
        t = rest.trim_start();
    }
    let set: std::collections::HashSet<String> = t
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if set.is_empty() {
        return SweepClasses::All;
    }
    if negated {
        SweepClasses::Except(set)
    } else {
        SweepClasses::Only(set)
    }
}
/// What text the retrieval is asked with (`MEMNOTH_E2E_QUERY`), default `full`.
///
/// **Why this is a knob and not an opinion.** A multiple-choice question's loader text is the
/// question *plus all four options* (`Question…\nOptions:\nA) …\nB) …`), and that is what every
/// recorded arm searched with. Three of those options are distractors by construction, so the
/// query's content words are mostly about things the memory does **not** contain — the one
/// message that does answer it is matched against a query diluted 3:1 by its own wrong answers.
/// `question` searches with the question line only. The reader still gets the full text either
/// way, so this changes what is *looked up*, never what is *asked*.
fn e2e_query_mode() -> String {
    std::env::var("MEMNOTH_E2E_QUERY")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}
/// The search query for one question, per [`e2e_query_mode`].
fn search_query_for(text: &str) -> String {
    match e2e_query_mode().as_str() {
        "question" | "stem" => text
            .split("\nOptions:")
            .next()
            .unwrap_or(text)
            .trim()
            .to_string(),
        _ => text.to_string(),
    }
}
