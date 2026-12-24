//! Build-time guard for the Windows executable lock.
//!
//! On Windows a running `memnoth.exe` / `mn.exe` / `memnoth-mcp.exe` from the
//! Cargo profile directory cannot be replaced by the linker, so `cargo run`
//! fails with `failed to remove file ...\debug\memnoth.exe: Access is denied
//! (os error 5)` before any code is considered. The usual source is an MCP
//! server that a host (Zed, Cursor, Codex, Claude Code) launched from a dev
//! registration, or a test-spawned server that outlived its test.
//!
//! Before the package links, stop only processes whose image lives under this
//! build's own profile directory (the same rule as `scripts/dev/stop-dev.ps1`).
//! Packaged installs, sandbox bins and other target dirs are never touched.
//! Set `MEMNOTH_KEEP_DEV_PROCS=1` to opt out.

#[cfg(windows)]
fn stop_debug_binaries() {
    use std::path::Path;
    use std::process::Command;

    if std::env::var_os("MEMNOTH_KEEP_DEV_PROCS").is_some() {
        return;
    }
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    // OUT_DIR is `<target>/<profile>/build/<pkg>-<hash>/out`; the profile
    // directory (`.../debug` or `.../release`) is three ancestors up.
    let Some(profile_dir) = Path::new(&out_dir).ancestors().nth(3) else {
        return;
    };
    let script = r#"
$root = [IO.Path]::GetFullPath($env:MEMNOTH_DEV_PROFILE_DIR).TrimEnd('\') + '\'
Get-CimInstance Win32_Process -Filter "Name='memnoth.exe' OR Name='mn.exe' OR Name='memnoth-mcp.exe'" |
  Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($root, [StringComparison]::OrdinalIgnoreCase) } |
  ForEach-Object {
    Write-Output ("stop-dev: stopping " + $_.Name + " (PID " + $_.ProcessId + ") to unlock " + $_.ExecutablePath)
    Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
  }
"#;
    let _ = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("MEMNOTH_DEV_PROFILE_DIR", profile_dir)
        .status();
}

fn main() {
    #[cfg(windows)]
    stop_debug_binaries();
}
