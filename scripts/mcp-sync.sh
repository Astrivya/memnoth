#!/usr/bin/env bash
# Wire this workspace's agents to the dev build, project-scoped.
#
# Inside the workspace the agents should talk to the dev Memnoth; anywhere else
# they should see nothing. That is decided by *where the config lives*, so this
# script only ever runs the binary's own writer from the workspace root and then
# checks the project files — it never calls `mcp add` from your home directory.
#
#   scripts/mcp-sync.sh              # (re)wire and report
#   scripts/mcp-sync.sh --check      # exit 1 if a project file is missing/stale
#
# Environment:
#   MEMNOTH_DEV_BIN    dev binary to wire      (default: <workspace>/sandbox/dev/bin/mn.exe)
#   MEMNOTH_DEV_VAULT  dev vault the server uses (default: <workspace>/sandbox/dev/home/vault.db)
#   MEMNOTH_AGENTS     comma-separated hosts   (default: opencode,cursor,vscode,claude)

set -uo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
workspace=$(dirname "$repo")
sandbox="${MEMNOTH_SANDBOX:-$workspace/sandbox}"
bin="${MEMNOTH_DEV_BIN:-$sandbox/dev/bin/mn.exe}"
vault="${MEMNOTH_DEV_VAULT:-$sandbox/dev/home/vault.db}"
hosts="${MEMNOTH_AGENTS:-opencode,cursor,vscode,claude}"

check=0
[ "${1:-}" = "--check" ] && check=1

# The files each host reads for *this folder*. A host missing from this list has
# no project-scoped config, and this script will say so instead of pretending.
project_file() {
  case "$1" in
    opencode) echo "$repo/opencode.json" ;;
    vscode)   echo "$repo/.vscode/mcp.json" ;;
    cursor)   echo "$repo/.cursor/mcp.json" ;;
    claude)   echo "$repo/.mcp.json" ;;
    *)        echo "" ;;
  esac
}

if [ ! -x "$bin" ]; then
  echo "mcp-sync: no dev binary at $bin" >&2
  echo "  build one with:" >&2
  echo "  CARGO_TARGET_DIR=/d/memnoth-builds-cache/memnoth-target cargo build --release --locked --bin mn" >&2
  exit 2
fi

status=0
IFS=','
for host in $hosts; do
  unset IFS
  file=$(project_file "$host")
  if [ -z "$file" ]; then
    echo "skip  $host — no project-scoped config; it can only be wired machine-wide"
    status=1
    IFS=','
    continue
  fi

  if [ "$check" -eq 1 ]; then
    if [ ! -f "$file" ]; then
      echo "STALE $host — $file is missing (run scripts/mcp-sync.sh)"
      status=1
    elif ! grep -Fq "$bin" "$file"; then
      echo "STALE $host — $file does not name $bin"
      status=1
    else
      echo "ok    $host — $file names the dev binary"
    fi
    IFS=','
    continue
  fi

  # The host's own writer decides the file format; we only choose the binary,
  # the vault, and the folder we run it from.
  if "$bin" mcp add --local --db "$vault" --clients "$host" >/dev/null 2>&1; then
    if [ -f "$file" ] && grep -Fq "$bin" "$file"; then
      echo "ok    $host — wired in $file"
    else
      echo "WARN  $host — wrote something, but $file does not name the dev binary."
      echo "      Check ~/.claude.json and friends with scripts/agent-leak-check.sh"
      status=1
    fi
  else
    echo "FAIL  $host — 'mcp add --local --clients $host' refused"
    status=1
  fi
  IFS=','
done
unset IFS

if [ "$status" -ne 0 ] && [ "$check" -eq 1 ]; then
  echo "mcp-sync: wiring is stale; run scripts/mcp-sync.sh" >&2
fi
exit "$status"
