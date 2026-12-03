#!/usr/bin/env bash
# Fail when a machine-wide agent config carries a Memnoth entry, or when any
# Memnoth entry anywhere points at a sandbox or build-cache binary.
#
# The rule this enforces: inside the dev workspace the wiring is project-scoped,
# and outside it the machine has no Memnoth at all until a real install writes
# one. A user-level entry is therefore always a leak — it follows every folder.
#
#   scripts/agent-leak-check.sh            # exit 1 on any leak
#   scripts/agent-leak-check.sh --warn     # report, exit 0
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

# Machine-wide configs. Project files are deliberately absent: those are the
# supported way to wire a workspace.
USER_FILES="
$home_dir/.claude.json
$home_dir/.cursor/mcp.json
$home_dir/.codex/config.toml
$home_dir/.config/zed/settings.json
$home_dir/AppData/Roaming/Zed/settings.json
$home_dir/.config/opencode/opencode.json
$home_dir/.config/opencode/opencode.jsonc
"

# A Memnoth entry is a leak; one naming a sandbox or build cache is worse,
# because it means an agent is running a binary you are still editing.
leaks=0
dev_path=0
# A path may contain spaces (`C:\Users\First Last\...`), so the list is read as
# whole lines, never word-split.
while IFS= read -r file; do
  [ -n "$file" ] || continue
  [ -f "$file" ] || continue
  if grep -qi 'memnoth' "$file" 2>/dev/null; then
    echo "LEAK  $file names memnoth" >&2
    grep -in 'memnoth' "$file" | head -5 >&2
    leaks=$((leaks + 1))
    if grep -Eqi 'memnoth-builds-cache|/sandbox/|\\\\sandbox\\\\' "$file" 2>/dev/null; then
      echo "DEV   $file points at a sandbox or build-cache binary" >&2
      dev_path=$((dev_path + 1))
    fi
  fi
done <<EOF
$USER_FILES
EOF

# `mn mcp list` is the same read the screen uses; if a project entry is healthy
# it still shows up here, so this half only reports, never fails.
if command -v mn >/dev/null 2>&1; then
  echo "--- mn mcp list (project scope is expected here) ---" >&2
  mn mcp list 2>&1 | sed -n '1,20p' >&2
fi

if [ "$dev_path" -gt 0 ]; then
  echo "agent-leak-check: $dev_path machine-wide config(s) run a dev binary — remove them with" >&2
  echo "  mn mcp remove --clients <host>   (or edit the file listed above)" >&2
  exit 1
fi
if [ "$leaks" -gt 0 ]; then
  echo "agent-leak-check: $leaks machine-wide config(s) carry a memnoth entry." >&2
  echo "Project scope is the supported wiring; remove the global entry so folders you" >&2
  echo "are not developing in stay clean." >&2
  [ "$warn_only" -eq 1 ] && exit 0
  exit 1
fi

echo "agent-leak-check: clean — no machine-wide memnoth entry" >&2
exit 0
