#!/usr/bin/env bash
# Local mirror of the push CI that actually gates a merge.
#
# It runs the same commands as .github/workflows/ci.yml, but directly against
# this checkout: no artifact upload, no runner queue, no per-job cache restore.
# Cargo and nextest are given every logical CPU so the full suite finishes in
# one pass. Use this before pushing to main or cutting a release.
#
#   bash scripts/dev/ci-local.sh          correctness gate (fmt, clippy, generated, tests, doctests)
#   bash scripts/dev/ci-local.sh --full   also cargo-deny licences and the aarch64 tree-sitter cross check
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

FULL=0
if [[ "${1:-}" == "--full" ]]; then
  FULL=1
fi

if [[ -n "${CI_LOCAL_TARGET_DIR:-}" ]]; then
  export CARGO_TARGET_DIR="$CI_LOCAL_TARGET_DIR"
fi

# Keep five cores free for the editor/browser while still parallelising Cargo
# and nextest. Override with CI_LOCAL_JOBS=N when the machine is dedicated.
CPUS="${CI_LOCAL_JOBS:-10}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$CPUS}"
# A running `memnoth.exe` or `cargo run` locks the normal debug binary on
# Windows. Keep local CI in its own target so it can run beside the TUI. This
# deliberately overrides a shell/global CARGO_TARGET_DIR; use
# CI_LOCAL_TARGET_DIR to opt into sharing the dev target instead.
if [[ -d /d/memnoth-builds-cache ]]; then
  export CARGO_TARGET_DIR=D:/memnoth-builds-cache/memnoth-ci-target
fi
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_TERM_COLOR=always

if command -v python3 >/dev/null 2>&1; then
  PYTHON=python3
else
  PYTHON=python
fi

step() {
  printf '\n==> %s\n' "$*"
}

step "environment"
printf 'workspace: %s\n' "$ROOT"
printf 'jobs:      %s (CI_LOCAL_JOBS; CARGO_BUILD_JOBS)\n' "$CARGO_BUILD_JOBS"
printf 'target:    %s\n' "${CARGO_TARGET_DIR:-<cargo default>}"
printf 'note:      set CI_LOCAL_TARGET_DIR before the script to choose another target.\n'
cargo --version
cargo nextest --version

step "cargo fmt --all --check"
cargo fmt --all -- --check

step "cargo clippy --workspace --all-targets --all-features -D warnings"
cargo clippy --workspace --all-targets --all-features -- -D warnings

step "generated command surfaces"
cargo run --quiet -- docs --output contract/command-surface.md --check
cargo run --quiet -- docs --man --output contract/memnoth.1 --check
cargo run --quiet -- schema --output contract/commands.json --check
cargo run --quiet -- completion show --shell bash --output completions/memnoth.bash --check
"$PYTHON" scripts/checks/check-surface.py
MN_BIN="${CARGO_TARGET_DIR:-target}/debug/memnoth"
if [[ -f "$MN_BIN.exe" ]]; then MN_BIN="$MN_BIN.exe"; fi
bash scripts/checks/smoke-surfaces.sh "$MN_BIN"
node scripts/release/npm-dist-tag.mjs --self-test

step "CI matrix coverage + self-test"
"$PYTHON" scripts/checks/check-ci-coverage.py --self-test
"$PYTHON" scripts/checks/check-ci-coverage.py

step "release-note policy (CI checkout has no sibling web repo)"
TMP_WEB="$(mktemp -d)/missing-web"
"$PYTHON" scripts/release/check-release-notes.py --root .. --web-root "$TMP_WEB"

step "command crate surfaces"
cargo run --quiet -p memnoth-command -- docs --check
cargo run --quiet -p memnoth-command -- schema --check

step "whole workspace tests (one pass, ${CPUS} test threads)"
cargo nextest run --workspace --tests --no-fail-fast -j "$CPUS"

step "workspace doctests"
cargo test --workspace --doc --locked

if [[ "$FULL" == "1" ]]; then
  step "cargo deny licences (hard gate)"
  cargo deny --all-features --workspace check licenses

  step "tree-sitter aarch64-unknown-linux-gnu"
  if command -v cross >/dev/null 2>&1; then
    TS_USE_CROSS=1 bash scripts/checks/check-tree-sitter-targets.sh aarch64-unknown-linux-gnu
  else
    printf 'SKIP: `cross` is not installed; CI still runs this in the tree-sitter job.\n' >&2
  fi
fi

printf '\nLocal CI passed.\n'
