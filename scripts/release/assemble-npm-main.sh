#!/usr/bin/env bash
# Assemble the full-product npm tarball: the CLI, the short name, and the
# matching MCP server, all from the exact binaries in a release run.
set -euo pipefail

VERSION="${1:?usage: assemble-npm-main.sh VERSION ARTIFACTS_DIR OUTPUT_DIR}"
ARTIFACTS="${2:?usage: assemble-npm-main.sh VERSION ARTIFACTS_DIR OUTPUT_DIR}"
OUTPUT="${3:?usage: assemble-npm-main.sh VERSION ARTIFACTS_DIR OUTPUT_DIR}"
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.+-][A-Za-z0-9.-]+)?$ ]]; then
  echo "invalid npm version: $VERSION" >&2
  exit 2
fi

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cp -R "$REPO/npm/." "$STAGE/"
cp "$REPO/LICENSE" "$STAGE/LICENSE"
mkdir -p "$STAGE/vendor/linux-x64" "$STAGE/vendor/linux-arm64" \
  "$STAGE/vendor/darwin-x64" "$STAGE/vendor/darwin-arm64" \
  "$STAGE/vendor/win32-x64" "$OUTPUT"

# Both binaries per platform: `memnoth mcp serve` execs `memnoth-mcp` from
# beside the CLI, so shipping only the CLI would send the resolver to PATH and
# a server from an older install could answer with an old tool surface.
extract_tar() {
  local target="$1"
  local platform="$2"
  local archive="$ARTIFACTS/$target/memnoth-$target.tar.gz"
  local unpack="$STAGE/unpack-$target"
  mkdir -p "$unpack"
  tar -xzf "$archive" -C "$unpack" -- memnoth memnoth-mcp
  install -m 0755 "$unpack/memnoth" "$STAGE/vendor/$platform/memnoth"
  install -m 0755 "$unpack/memnoth-mcp" "$STAGE/vendor/$platform/memnoth-mcp"
}

extract_tar x86_64-unknown-linux-gnu linux-x64
extract_tar aarch64-unknown-linux-gnu linux-arm64
extract_tar x86_64-apple-darwin darwin-x64
extract_tar aarch64-apple-darwin darwin-arm64

windows_archive="$ARTIFACTS/x86_64-pc-windows-msvc/memnoth-x86_64-pc-windows-msvc.zip"
unzip -p "$windows_archive" memnoth.exe \
  > "$STAGE/vendor/win32-x64/memnoth.exe"
unzip -p "$windows_archive" memnoth-mcp.exe \
  > "$STAGE/vendor/win32-x64/memnoth-mcp.exe"

# Run the binaries users of this release receive, not the PATH fallback. This
# catches a missing or mismatched vendor file before npm is allowed to publish.
reported="$("$STAGE/vendor/linux-x64/memnoth" --version)"
printf '%s\n' "$reported"
"$STAGE/vendor/linux-x64/memnoth-mcp" --version
# A real binary reports `memnoth <semver>`; a fixture reports a name. Refuse to
# publish a package that claims one version while carrying another build — the
# npm version is the only version a package install can see after release.
VERSION_NUM="${VERSION#v}"
if printf '%s\n' "$reported" | grep -Eq '^memnoth [0-9]+\.[0-9]+\.[0-9]+'; then
  case "$reported" in
    *"$VERSION_NUM"*) ;;
    *)
      printf 'assembled CLI reports %s but npm package version is %s; refusing to publish\n' \
        "$reported" "$VERSION" >&2
      exit 2
      ;;
  esac
fi
# A fixture vendor file is a shell script, which Node cannot spawn on Windows;
# the launcher smoke runs on the Unix release runner that publishes this file.
if [ "$(node -p 'process.platform')" != "win32" ]; then
  node "$STAGE/bin/memnoth.js" --version
  node "$STAGE/bin/mn.js" --version
fi
(
  cd "$STAGE"
  npm pkg set "version=$VERSION" >/dev/null
  npm pack --dry-run >/dev/null
  artifact="$(npm pack --pack-destination "$OUTPUT")"
  printf 'assembled %s/%s\n' "$OUTPUT" "$artifact"
)
