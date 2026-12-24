<#
.SYNOPSIS
    Stop stale memnoth dev processes that lock the debug binaries.

.DESCRIPTION
    On Windows, `cargo build`/`cargo run` fails with

        error: failed to remove file `...\debug\memnoth.exe`
        Caused by: Access is denied. (os error 5)

    whenever a memnoth binary built into the shared target directory is
    still running — a test-spawned `mcp serve`/`mcp add` that outlived its
    test, an orphaned MCP server, or a forgotten TUI session. Cargo cannot
    replace a mapped executable, so the link step dies before your code is
    even considered.

    This script lists every running `memnoth`/`memnoth-mcp`/`mn` process
    whose image lives under a Cargo target directory's `debug` folder and
    stops exactly those. Processes from any other install path (a packaged
    install, the sandbox bin dir, npm vendor dirs) are never touched.

    Run it, then re-run your cargo command. With `-WhatIf` it only lists.

.EXAMPLE
    .\scripts\stop-dev.ps1
    .\scripts\stop-dev.ps1 -WhatIf
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param()

$candidates = Get-Process -Name memnoth, memnoth-mcp, mn -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and $_.Path -match 'target\\debug\\[^\\]+\.exe$' }

if (-not $candidates) {
    Write-Host "stop-dev: no memnoth processes are running from a debug target dir. Nothing to do."
    return
}

foreach ($proc in $candidates) {
    Write-Host ("stop-dev: {0} (PID {1}) {2}" -f $proc.ProcessName, $proc.Id, $proc.Path)
    if ($PSCmdlet.ShouldProcess("$($proc.ProcessName) PID $($proc.Id)", "Stop")) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        Write-Host "stop-dev: stopped PID $($proc.Id)"
    }
}
Write-Host "stop-dev: done. Re-run your cargo command."
