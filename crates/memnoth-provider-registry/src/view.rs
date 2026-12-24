/// Returns the default context window for a model, if it is listed in any
/// provider's default model list.
pub fn context_window_for(model: &str) -> Option<u32> {
    KNOWN_PROVIDERS
        .iter()
        .find(|p| p.default_models.contains(&model))
        .map(|p| p.context_window)
}
/// Returns all provider display names as a slice of strings.
pub fn provider_display_names() -> Vec<&'static str> {
    KNOWN_PROVIDERS.iter().map(|p| p.display_name).collect()
}
