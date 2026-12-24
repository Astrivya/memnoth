/// Whether `content` contains at least one well-formed digest line. A sums
/// file with none is not a sums file (the offline signature test vector signs
/// the bytes `test`); `apply_update_to` treats that case specially.
fn sha256sums_has_digest_lines(content: &str) -> bool {
    content.lines().any(|line| {
        let mut fields = line.split_whitespace();
        matches!((fields.next(), fields.next()), (Some(d), Some(_))
            if d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}
/// Whether `--version` output reports exactly `expected` as a whole token.
///
/// Substring matching accepted `1.2.30` as `1.2.3` (and `v1.2.3` buried in a
/// longer string), which is the difference between "the new binary is the
/// release" and "the new binary mentions the release somewhere". Tokens are
/// whitespace-split, stripped of surrounding punctuation and one leading
/// `v`, and compared whole: `memnoth 1.2.3` matches `v1.2.3`, `memnoth
/// 1.2.30` does not match `1.2.3`.
pub fn reported_version_matches(reported: &str, expected_version: &str) -> bool {
    let expected = expected_version.trim().trim_start_matches('v');
    if expected.is_empty() {
        return false;
    }
    reported.split_whitespace().any(|token| {
        let token = token
            .trim_matches(|c: char| c == '(' || c == ')' || c == ',' || c == ';')
            .trim_start_matches('v');
        token == expected
    })
}
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
fn draw_download(done: u64, total: u64, stderr: &mut std::io::Stderr) {
    use std::io::Write;
    let percent = (done.min(total) * 100).checked_div(total).unwrap_or(0) as usize;
    let filled = percent * 20 / 100;
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(20 - filled));
    let _ = write!(
        stderr,
        "\r  ▕{bar}▏ {percent:>3}%  {} / {}",
        human_size(done),
        human_size(total)
    );
    let _ = stderr.flush();
}
/// Give an unpacked artifact the execute bit before anyone runs it.
///
/// A zip carries no POSIX mode unless the writer set one, so the unpacked
/// binary arrived `0644` and the `--version` check refused it with
/// `Permission denied` on Linux and macOS — every real update, not just the
/// test. The archive's own mode is honoured above when it has one; this is the
/// floor.
#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)?;
    Ok(())
}
#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}
/// Format update notification message.
pub fn format_notification(result: &UpdateCheckResult) -> String {
    format!(
        "Update available: {} → {} (channel: {})\nRun `memnoth update` to install.",
        result.current_version,
        result.latest_version,
        result.manifest.channel.dist_subdir()
    )
}
