/// Every preset that takes a credential can be the target of a pasted key.
/// Keyless local presets are selected directly from the ladder instead.
fn providers_for_paste() -> Vec<ProviderInfo> {
    known_providers()
        .into_iter()
        .filter(|info| !info.env_var.is_empty())
        .collect()
}
