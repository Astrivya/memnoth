fn serialize_capabilities<S>(caps: &&'static [Capability], ser: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let slice: &[Capability] = caps;
    slice.serialize(ser)
}
fn serialize_default_models<S>(models: &&'static [&'static str], ser: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let slice: &[&str] = models;
    slice.serialize(ser)
}
/// Returns a provider by its internal name (case-insensitive).
pub fn provider_by_name(name: &str) -> Option<&'static Provider> {
    KNOWN_PROVIDERS
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}
/// The extra facts a preset carries, when it carries any.
///
/// Aliases resolve to their canonical preset, so `extras_for("ZEN")` is the
/// Console row, not `None`.
pub fn extras_for(name: &str) -> Option<&'static PresetExtras> {
    let canonical = resolve_alias(name).map(|provider| provider.name);
    PRESET_EXTRAS
        .iter()
        .find(|extra| extra.name.eq_ignore_ascii_case(name.trim()) || canonical == Some(extra.name))
}
/// The keyring account a preset's credential is stored under.
///
/// The two OpenCode lanes share one slot on purpose: two slots would let a
/// person store different keys and have them swap lanes silently.
pub fn credential_slot(name: &str) -> &str {
    extras_for(name)
        .map(|extra| extra.credential_slot)
        .unwrap_or_else(|| {
            resolve_alias(name)
                .map(|provider| provider.name)
                .unwrap_or(name)
        })
}
/// How this preset bills. Unknown names are pay-as-you-go by default: that is
/// the ordinary shape of a first-party API key.
pub fn billing_for(name: &str) -> Billing {
    extras_for(name)
        .map(|extra| extra.billing)
        .unwrap_or(Billing::Payg)
}
/// Plans and their allowances for a preset, empty when it has no plan ladder.
pub fn plans_for(name: &str) -> &'static [PlanMetadata] {
    extras_for(name).map(|extra| extra.plans).unwrap_or(&[])
}
/// Headers a preset needs beyond the credential.
pub fn required_headers(name: &str) -> &'static [RequiredHeader] {
    extras_for(name).map(|extra| extra.headers).unwrap_or(&[])
}
/// A usage-check endpoint for an included-allowance plan, when one exists.
pub fn usage_endpoint(name: &str) -> Option<&'static str> {
    extras_for(name).and_then(|extra| extra.usage_endpoint)
}
/// Whether a model id is a deprecated spelling that must not be offered.
pub fn is_deprecated_model(id: &str) -> bool {
    let id = id.trim().to_ascii_lowercase();
    let tail = id.rsplit('/').next().unwrap_or(&id);
    DEPRECATED_MODELS.iter().any(|deprecated| {
        id == *deprecated || tail == *deprecated || tail.starts_with(&format!("{deprecated}:"))
    })
}
/// Returns all providers that support a given capability.
pub fn providers_with_capability(cap: Capability) -> Vec<&'static Provider> {
    KNOWN_PROVIDERS
        .iter()
        .filter(|p| p.has_capability(cap))
        .collect()
}
/// Returns all provider names as a slice of strings.
pub fn provider_names() -> Vec<&'static str> {
    KNOWN_PROVIDERS.iter().map(|p| p.name).collect()
}
