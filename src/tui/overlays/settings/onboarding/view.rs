/// The two-column answer, from the story `mn demo` renders: the same fields, in
/// the order a person reads them, and never a re-print of its text layout.
fn answer_rows(story: &crate::demo::Story) -> Vec<(String, String)> {
    let date = |stamp: &str| stamp.chars().take(10).collect::<String>();
    let mut rows = vec![
        (
            "decision".to_string(),
            format!("{} — {}", story.decision.entity, story.decision.belief),
        ),
        (
            "believed".to_string(),
            date(&story.decision.believed_at.rfc3339),
        ),
        ("".to_string(), "".to_string()),
        (
            "superseded".to_string(),
            format!(
                "{} — {}",
                story.superseded_by.belief, story.superseded_by.reason
            ),
        ),
        ("changed".to_string(), date(&story.superseded_by.at.rfc3339)),
        ("".to_string(), "".to_string()),
        (
            "commit".to_string(),
            crate::output::ellipsize(&story.source_commit.message, 56),
        ),
        ("relation".to_string(), story.source_commit.relation.clone()),
    ];
    if let Some(side) = story.contradiction.sides.first() {
        rows.push((
            "contradicting".to_string(),
            crate::output::ellipsize(&side.belief, 56),
        ));
    } else {
        rows.push(("contradicting".to_string(), "nothing on record".to_string()));
    }
    rows
}
/// How many rows these lines take at this width, wrapped at words the way the
/// renderer wraps them. Used only to keep the block clear of a body that grew.
fn wrapped_rows(lines: &[String], width: usize) -> usize {
    let width = width.max(1);
    let mut total = 0;
    for line in lines {
        let mut rows = 1;
        let mut used = 0usize;
        for word in line.split_whitespace() {
            let len = word.chars().count();
            if used == 0 {
                used = len;
            } else if used + 1 + len <= width {
                used += 1 + len;
            } else {
                rows += 1;
                used = len;
            }
            while used > width {
                rows += 1;
                used -= width;
            }
        }
        total += rows;
    }
    total
}
fn host_display(kind: crate::mcp::clients::ClientKind) -> &'static str {
    use crate::mcp::clients::ClientKind;
    match kind {
        ClientKind::Claude => "Claude Code",
        ClientKind::Cursor => "Cursor",
        ClientKind::Codex => "Codex",
        ClientKind::Zed => "Zed",
        ClientKind::OpenCode => "OpenCode",
        ClientKind::VSCode => "VS Code",
        ClientKind::Gemini => "Gemini",
    }
}
