/// Whether a byte offset in a field begins a word (the field start counts).
fn is_word_start(field: &str, at: usize) -> bool {
    at == 0
        || field[..at]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric())
}
