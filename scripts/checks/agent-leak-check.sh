#!/usr/bin/env bash
# Fail when a machine-wide agent config registers the Memnoth MCP server.
#
# The rule this enforces: inside the dev workspace the wiring is project-scoped,
# and outside it the machine has no Memnoth at all until a real install writes
# one. A user-level entry is therefore always a leak — it follows every folder.
#
#   scripts/checks/agent-leak-check.sh            # exit 1 on any leak
#   scripts/checks/agent-leak-check.sh --warn     # report, exit 0
#
# Only reads. Never edits an agent config.

set -uo pipefail

warn_only=0
[ "${1:-}" = "--warn" ] && warn_only=1

home_dir="${USERPROFILE:-${HOME:-}}"
if [ -z "$home_dir" ]; then
  echo "agent-leak-check: no home directory (set HOME or USERPROFILE)" >&2
  exit 2
fi

# Machine-wide configs, with the exact shape of a registration in each format.
# A path list alone is not enough: `.claude.json` and `config.toml` also carry
# project trust and history entries that mention "memnoth" without ever
# registering a server, and flagging those would train you to ignore this check.
check_file() {
  file=$1
  pattern=$2
  [ -f "$file" ] || return 0
  grep -Eq "$pattern" "$file" 2>/dev/null || return 0
  echo "LEAK  $file registers the memnoth MCP server" >&2
  grep -En "$pattern" "$file" | head -3 >&2
  leaks=$((leaks + 1))
  if grep -Eqi 'memnoth-builds-cache|/sandbox/|\\\\sandbox\\\\' "$file" 2>/dev/null; then
    echo "DEV   $file points at a sandbox or build-cache binary" >&2
    dev_path=$((dev_path + 1))
  fi
}

leaks=0
dev_path=0

check_file "$home_dir/.claude.json"                    '"memnoth"[[:space:]]*:'
check_file "$home_dir/.cursor/mcp.json"                '"memnoth"[[:space:]]*:'
check_file "$home_dir/.config/zed/settings.json"       '"memnoth"[[:space:]]*:'
check_file "$home_dir/AppData/Roaming/Zed/settings.json" '"memnoth"[[:space:]]*:'
check_file "$home_dir/.config/opencode/opencode.json"  '"memnoth"[[:space:]]*:'
check_file "$home_dir/AppData/Roaming/opencode/opencode.json" '"memnoth"[[:space:]]*:'
check_file "$home_dir/.codex/config.toml"              '^\[mcp_servers\.memnoth\]'

if [ "$dev_path" -gt 0 ]; then
  echo "agent-leak-check: $dev_path machine-wide config(s) run a dev binary — remove them with" >&2
  echo "  mn mcp remove --clients <host>   (or edit the file listed above)" >&2
  exit 1
fi
if [ "$leaks" -gt 0 ]; then
  echo "agent-leak-check: $leaks machine-wide config(s) register memnoth." >&2
  echo "Project scope is the supported wiring; remove the global entry so folders you" >&2
  echo "are not developing in stay clean." >&2
  [ "$warn_only" -eq 1 ] && exit 0
  exit 1
fi

echo "agent-leak-check: clean — no machine-wide memnoth registration" >&2
exit 0
