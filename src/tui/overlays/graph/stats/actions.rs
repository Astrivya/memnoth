/// Keep the end of a path, where the file name is, rather than the drive root.
fn shorten_start(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let skip = text.chars().count().saturating_sub(max.saturating_sub(1));
    let mut out = String::from("…");
    out.extend(text.chars().skip(skip));
    out
}
