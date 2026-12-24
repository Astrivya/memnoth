#!/usr/bin/env bash
# A self-contained Memnoth prefix: a fake customer machine in one folder.
#
#   scripts/dev/sandbox.sh new            # create prod/, dev/, testapp/
#   scripts/dev/sandbox.sh env prod       # print the exports that select it
#   scripts/dev/sandbox.sh install        # put the current build in prod/bin
#   scripts/dev/sandbox.sh reset prod     # delete prod/home — a brand-new customer
#   scripts/dev/sandbox.sh stop dev       # stop agents' servers that hold the binary
#   scripts/dev/sandbox.sh run prod -- --version
#
# Isolation is MEMNOTH_HOME: config, vault, sessions and the file credential
# store all live under it. The binary in prod/bin is only ever a release build,
# so "what a user runs" and "what you are editing" are different files.

set -euo pipefail

repo=$(cd "$(dirname "$0")/../.." && pwd)
workspace=$(dirname "$repo")
sandbox="${MEMNOTH_SANDBOX:-$workspace/sandbox}"
cache="${CARGO_TARGET_DIR:-/d/memnoth-builds-cache/memnoth-target}"

usage() {
  sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
}

profile_dir() {
  case "${1:-prod}" in
    prod) echo "$sandbox/prod" ;;
    dev)  echo "$sandbox/dev" ;;
    *)    echo "sandbox: unknown profile '$1' (prod|dev)" >&2; exit 2 ;;
  esac
}

# Replace a binary even while an agent is running it.
#
# Windows refuses to overwrite a running image but allows renaming one, so the
# new build lands under a temporary name and is moved into place. A source that
# was never built is skipped rather than copied as an empty file.
install_binary() {
  src=$1
  dst=$2
  [ -f "$src" ] || return 0
  if cp "$src" "$dst.new" 2>/dev/null && mv -f "$dst.new" "$dst" 2>/dev/null; then
    return 0
  fi
  rm -f "$dst.new"
  echo "sandbox: cannot replace $dst — an agent is still running it." >&2
  echo "  close the agent (or run: scripts/dev/sandbox.sh stop) and run install again" >&2
  return 1
}

# Stop every process running out of a profile's bin directory.
stop_profile() {
  dir=$1
  # Win32_Process reports Windows paths; `$dir` is an MSYS path, so compare in
  # the form the process table uses. `-like` is case-insensitive, as the FS is.
  bin=$(cygpath -w "$dir/bin" 2>/dev/null || printf '%s' "$dir/bin")
  powershell -NoProfile -Command "Get-CimInstance Win32_Process -Filter \"Name='mn.exe' or Name='memnoth.exe' or Name='memnoth-mcp.exe'\" | Where-Object { \$_.ExecutablePath -like '$bin\\*' } | ForEach-Object { Stop-Process -Id \$_.ProcessId -Force }" >/dev/null 2>&1 || true
  echo "sandbox: stopped processes running from $dir/bin"
}

case "${1:-}" in
  new)
    mkdir -p "$sandbox/prod/bin" "$sandbox/dev/bin" "$sandbox/prod/home" \
             "$sandbox/dev/home" "$sandbox/testapp" "$sandbox/dist"
    echo "sandbox: $sandbox"
    echo "  prod/    release build + its own home"
    echo "  dev/     dev build + its own home"
    echo "  testapp/ a throwaway project to wire"
    echo "  dist/    where a local release tree would be served from"
    ;;

  env)
    dir=$(profile_dir "${2:-prod}")
    echo "export MEMNOTH_HOME=$dir/home"
    echo "export MEMNOTH_VAULT=$dir/home/vault.db"
    echo "export MEMNOTH_INSTALL_DIR=$dir/bin"
    echo "export MEMNOTH_UPDATE_BASE=$sandbox/dist"
    ;;

  install)
    dir=$(profile_dir "${2:-prod}")
    if [ ! -x "$cache/release/mn.exe" ]; then
      echo "sandbox: no release build at $cache/release/mn.exe" >&2
      echo "  CARGO_TARGET_DIR=$cache cargo build --release --locked --bin mn --bin memnoth" >&2
      exit 2
    fi
    install_binary "$cache/release/mn.exe" "$dir/bin/mn.exe"
    install_binary "$cache/release/memnoth.exe" "$dir/bin/memnoth.exe"
    # `mcp serve` spawns this one; without it the server initialises and fails.
    install_binary "$cache/release/memnoth-mcp.exe" "$dir/bin/memnoth-mcp.exe"
    MEMNOTH_HOME="$dir/home" "$dir/bin/mn.exe" --version
    echo "sandbox: installed into $dir/bin (home: $dir/home)"
    ;;

  stop)
    stop_profile "$(profile_dir "${2:-dev}")"
    ;;

  reset)
    dir=$(profile_dir "${2:-prod}")
    rm -rf "$dir/home"
    mkdir -p "$dir/home"
    echo "sandbox: $dir/home is empty — next run is a first-run experience"
    ;;

  run)
    profile="${2:-prod}"
    shift 2 || true
    if [ "${1:-}" = "--" ]; then shift; fi
    dir=$(profile_dir "$profile")
    exec env MEMNOTH_HOME="$dir/home" MEMNOTH_VAULT="$dir/home/vault.db" "$dir/bin/mn.exe" "$@"
    ;;

  *)
    usage
    ;;
esac
