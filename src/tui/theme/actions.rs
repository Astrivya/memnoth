/// [`theme_for`] against this process's environment.
pub fn theme_from_env() -> Option<Theme> {
    theme_for(
        std::env::var_os("NO_COLOR")
            .map(|value| value.to_string_lossy().into_owned())
            .as_deref(),
        std::env::var("TERM").ok().as_deref(),
    )
}
/// Resolve the startup palette from a stored `[ui] theme` value.
///
/// This is the one precedence order shared by the session TUI and the
/// standalone `mn connect` screens: a terminal accessibility request
/// (`NO_COLOR`/`TERM=dumb`) wins; otherwise a stored palette id (or legacy
/// theme name) wins; otherwise `MEMNOTH_PALETTE`, then the default palette.
pub fn startup_palette(stored_theme: Option<&str>) -> Palette {
    if theme_from_env().is_some() {
        return Palette::NoColor;
    }
    stored_theme
        .and_then(Palette::parse_id)
        .unwrap_or_else(|| Palette::from_env(Theme::Default))
}
#[cfg(test)]
pub(crate) fn palette_test_guard() -> std::sync::MutexGuard<'static, ()> {
    PALETTE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
