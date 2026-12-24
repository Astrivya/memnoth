/// The result block: a headline that names the change, then one bullet per
/// target with the path that was written or the reason it was not.
fn outcome_lines(outcome: &Outcome, width: usize) -> Vec<Line<'static>> {
    let t = tokens();
    let (glyph, tone) = if outcome.ok {
        ("✓", t.success)
    } else {
        ("!", t.warning)
    };
    let title_style = Style::default().fg(tone).add_modifier(Modifier::BOLD);
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{glyph} "), title_style),
        Span::styled(outcome.title.clone(), title_style),
    ])];
    for (mark, text) in &outcome.lines {
        let (mark_glyph, mark_style) = match mark {
            OutcomeMark::Wrote => ("✓", Style::default().fg(t.success)),
            OutcomeMark::Skipped => ("–", Style::default().fg(t.muted)),
            OutcomeMark::Failed => ("!", Style::default().fg(t.error)),
        };
        let indent = 4;
        for (index, chunk) in wrap_text(text, width.saturating_sub(indent))
            .into_iter()
            .enumerate()
        {
            let mut spans = Vec::new();
            if index == 0 {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(format!("{mark_glyph} "), mark_style));
            } else {
                spans.push(Span::raw("    "));
            }
            spans.push(Span::styled(chunk, Style::default().fg(t.text)));
            lines.push(Line::from(spans));
        }
    }
    lines
}
/// The receipt-chain verdict as one line: the severity word and, for a break,
/// the verifier's detail naming the first bad `origin_seq`. No repair command
/// is offered — verification says what happened, not what to run next.
fn format_receipt_chain_status(status: &ReceiptChainStatus) -> String {
    match status {
        ReceiptChainStatus::Verified { count: 1 } => "Ok · verified 1 receipt".to_string(),
        ReceiptChainStatus::Verified { count } => format!("Ok · verified {count} receipts"),
        ReceiptChainStatus::Broken { detail } => format!("Fail · {detail}"),
        ReceiptChainStatus::NoLog => "Warn · no call receipts yet".to_string(),
        ReceiptChainStatus::NoContext => "Warn · no vault context, no receipt path".to_string(),
    }
}
/// Truncate to `width` characters, marking the cut with an ellipsis.
fn truncate(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut out: String = text.chars().take(width - 1).collect();
    out.push('…');
    out
}
/// Word wrap with a hard split for a token longer than the line. Manual, so
/// the detail block can put its own labels beside the first line.
fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if line.is_empty() {
            push_word(&mut lines, &mut line, word, width);
        } else if line.chars().count() + 1 + word.chars().count() <= width {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(std::mem::take(&mut line));
            push_word(&mut lines, &mut line, word, width);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
fn push_word(lines: &mut Vec<String>, line: &mut String, word: &str, width: usize) {
    let mut chars: Vec<char> = word.chars().collect();
    while chars.len() > width {
        lines.push(chars.drain(..width).collect());
    }
    *line = chars.into_iter().collect();
}
