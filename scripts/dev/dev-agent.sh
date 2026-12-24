#!/usr/bin/env bash
# Start an agent against the dev Memnoth, in this workspace only.
#
#   scripts/dev/dev-agent.sh opencode
#   scripts/dev/dev-agent.sh claude
#
# Everything the agent sees is decided here for the length of one command:
# the dev home, the dev vault, and the project configs written just before the
# agent starts. Nothing global is touched, so closing the agent ends the dev
# session — no state to undo later.

set -euo pipefail

repo=$(cd "$(dirname "$0")/../.." && pwd)
workspace=$(dirname "$repo")
sandbox="${MEMNOTH_SANDBOX:-$workspace/sandbox}"

agent="${1:-opencode}"
shift || true

export MEMNOTH_HOME="${MEMNOTH_HOME:-$sandbox/dev/home}"
export MEMNOTH_VAULT="${MEMNOTH_VAULT:-$sandbox/dev/home/vault.db}"

if ! command -v "$agent" >/dev/null 2>&1; then
  echo "dev-agent: '$agent' is not on PATH" >&2
  exit 2
fi

# Regenerate the project wiring first: a stale file is how an agent silently
# ends up on an older build.
"$repo/scripts/dev/mcp-sync.sh" || echo "dev-agent: wiring is incomplete (see above); starting anyway" >&2

echo "memnoth: DEV  home=$MEMNOTH_HOME  vault=$MEMNOTH_VAULT" >&2
cd "$repo"
exec "$agent" "$@"
