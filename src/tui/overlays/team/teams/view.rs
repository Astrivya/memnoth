/// A horizontal rule across the detail body, capped so a wide terminal does not
/// stretch it into a table border.
fn rule(width: u16) -> Line<'static> {
    Line::from(Span::styled(
        "─".repeat(width.min(88) as usize),
        Style::default().fg(tokens().border),
    ))
}
/// A `label  value` fact with the label in a fixed gutter.
///
/// The gutter is what makes a stack of facts read as a column instead of as
/// sentences: every value starts at the same character, so the eye scans down
/// rather than reading across.
fn fact(label: &str, value: impl Into<String>) -> Line<'static> {
    let t = tokens();
    Line::from(vec![
        Span::styled(format!("{label:<12}"), Style::default().fg(t.muted)),
        Span::styled(value.into(), Style::default().fg(t.text)),
    ])
}
/// A section heading: the name in the accent and its count beside it. The count
/// is the server's number, not the length of what was drawn.
fn section(title: &str, count: impl std::fmt::Display) -> Line<'static> {
    let t = tokens();
    Line::from(vec![
        Span::styled(
            title.to_string(),
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  {count}"), Style::default().fg(t.muted)),
    ])
}
