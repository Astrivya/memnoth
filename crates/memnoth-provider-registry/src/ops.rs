/// Resolve a preset by its canonical name or one of its aliases.
///
/// `zen` and `opencode-zen` are the old spellings of `opencode-console`. They
/// are accepted at config and CLI boundaries, but the canonical name is always
/// written back so a receipt has one identity per preset.
pub fn resolve_alias(name: &str) -> Option<&'static Provider> {
    let name = name.trim();
    if let Some(provider) = provider_by_name(name) {
        return Some(provider);
    }
    PRESET_EXTRAS
        .iter()
        .find(|extra| {
            extra
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(name))
        })
        .and_then(|extra| provider_by_name(extra.name))
}
