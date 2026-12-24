/// Clip a row to `width` without cutting a word when a boundary exists.
/// The ellipsis occupies the last cell; the cut backs up to whitespace first.
fn truncate_row(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.chars().count() <= width {
        return text.to_string();
    }
    let keep = width.saturating_sub(1);
    let byte_limit = text
        .char_indices()
        .nth(keep)
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    let prefix = &text[..byte_limit];
    let boundary = prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map(|(index, _)| index)
        .filter(|index| *index > 0);
    let value = match boundary {
        Some(index) => &text[..index],
        None => prefix,
    };
    format!("{}…", value.trim_end())
}
fn is_inspector_heading(line: &str) -> bool {
    INSPECTOR_HEADINGS.contains(&line)
}
fn is_detail_heading(line: &str) -> bool {
    DETAIL_HEADINGS.contains(&line)
}
