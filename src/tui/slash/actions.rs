/// Read the usage file, or an empty history when it is missing or unreadable.
///
/// A broken stats file must never stop a session from starting: the worst it
/// costs is one unpromoted dropdown, and a person can still type the command.
pub fn load_usage(path: &Path) -> Usage {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}
/// Write the usage file, creating its directory.
pub fn save_usage(path: &Path, usage: &Usage) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(usage)?;
    std::fs::write(path, text)
}
