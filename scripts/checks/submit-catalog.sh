#!/usr/bin/env bash
# submit_catalog.sh — prepare a catalog submission locally; submit nothing.
#
# Runs the local catalog checker and, when available, publisher validation,
# then prints the manual checklist for the registry submission. It makes no
# network calls, opens no pull request, and changes no files.
#
# Usage: bash scripts/checks/submit-catalog.sh

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/../.." && pwd)"

CHECKER="scripts/checks/check-catalog-submission.py"
SERVER_JSON="crates/memnoth-mcp/server.json"

printf 'submit-catalog: preparation only (no network mutation, no PR creation)\n'
printf 'submit-catalog: repo=%s\n' "$ROOT"

# ---------------------------------------------------------- 1. local checker
# Non-strict on purpose: the UNVERIFIED items and the <rev> placeholder in
# server.yaml are submission-time work (see the checklist below), not prep
# failures. Strict mode is available from the checker itself for gating.
printf '\n==> [1/3] Local checker (non-strict): %s\n' "$CHECKER"

PYTHON_BIN=""
if command -v python3 >/dev/null 2>&1; then
  PYTHON_BIN="python3"
elif command -v python >/dev/null 2>&1; then
  PYTHON_BIN="python"
fi
if [ -z "$PYTHON_BIN" ]; then
  printf 'submit-catalog: FAIL: python3 (or python) not found on PATH\n' >&2
  exit 1
fi

# Run from the repo root with a repo-relative path so the checker resolves
# its sibling files the same way on every platform.
(cd -- "$ROOT" && "$PYTHON_BIN" "$CHECKER")

# ------------------------------------------------------- 2. publisher check
printf '\n==> [2/3] Publisher validate (mcp-publisher, if available)\n'
PUBLISHER_RESULT="skipped (mcp-publisher not found)"
if command -v mcp-publisher >/dev/null 2>&1; then
  printf 'submit-catalog: found mcp-publisher at %s\n' "$(command -v mcp-publisher)"
  # The publisher validates the JSON descriptor; the YAML catalog
  # definition is covered by the local checker above. Validate only.
  (cd -- "$ROOT" && mcp-publisher validate "$SERVER_JSON")
  PUBLISHER_RESULT="passed"
else
  printf 'submit-catalog: SKIP: mcp-publisher not found on PATH (which mcp-publisher); publisher validate skipped\n'
fi

# ---------------------------------------------------------- 3. the checklist
printf '\n==> [3/3] Submission checklist (manual steps)\n'
cat <<'EOF'
submit-catalog: complete these steps by hand before submitting:
  [ ] 1. Rename name to the short slug directory
      In server.yaml, replace the slash-form `name` value with the short
      slug (lowercase letters, numbers, and hyphens) that is also the
      submission directory name. The slash form is kept locally because
      the local checker requires it; rename it in the submission copy.
  [ ] 2. Substitute the sha- tag and 40-hex commit in server.yaml/source
      - image: replace the `sha-<rev>` placeholder with `sha-` followed
        by the full 40-character lowercase hex commit SHA the image was
        built from. Publish under that immutable sha- tag; never submit
        `latest`. Confirm the tag was built from the stdio Dockerfile
        (mcp-stdio.Dockerfile), not the HTTP variant.
      - source.commit: replace `<rev>` with the same 40-hex commit SHA
        (no sha- prefix).
  [ ] 3. Remove local-checker-only fields (per server.yaml UNVERIFIED notes)
      - Remove the top-level `tools: tools.json` field. The registry
        discovers the sibling tools.json by filename and defines no
        top-level string field for it; the field is kept locally only
        because the local checker requires a tools reference.
      - Settle the remaining UNVERIFIED notes in the server.yaml header
        against the live registry schema/wizard, including whether the
        workspace mount is skipped when the optional workspace parameter
        is empty.
  [ ] 4. Open a PR against the registry repo (manually; this script does not)
      Place the copied folder contents under the short-slug directory:
          <slug>/server.yaml
          <slug>/tools.json
      Copy server.yaml and tools.json together; tools.json sits beside
      server.yaml and is discovered by filename.
EOF

printf '\nsubmit-catalog: prep complete: checker passed (non-strict; warnings expected until the submission edits above), publisher validate: %s\n' "$PUBLISHER_RESULT"
printf 'submit-catalog: nothing was submitted: no network mutation, no PR created, no files changed\n'
