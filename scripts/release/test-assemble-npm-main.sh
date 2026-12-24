#!/usr/bin/env bash
# Exercise the full-product npm assembler with tiny fixture archives. This
# catches shell/runtime regressions without a Rust build or real release
# artifacts, and proves both the long and short launchers reach the vendor
# binary inside the packed tarball.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ROOT="$(mktemp -d)"
trap 'rm -rf "$ROOT"' EXIT

ARTIFACTS="$ROOT/artifacts"
OUTPUT="$ROOT/output"
mkdir -p "$ARTIFACTS" "$OUTPUT"

mkdir -p "$ROOT/fake-bin"
for name in memnoth memnoth-mcp; do
  cat > "$ROOT/fake-bin/$name" <<BIN
#!/bin/sh
case "\${1:-}" in
  --version) echo '$name fixture' ;;
  *) echo "unexpected fixture invocation: \${1:-}" >&2; exit 2 ;;
esac
BIN
  chmod +x "$ROOT/fake-bin/$name"
done

for target in \
  x86_64-unknown-linux-gnu \
  aarch64-unknown-linux-gnu \
  x86_64-apple-darwin \
  aarch64-apple-darwin; do
  mkdir -p "$ARTIFACTS/$target"
  tar -czf "$ARTIFACTS/$target/memnoth-$target.tar.gz" \
    -C "$ROOT/fake-bin" memnoth memnoth-mcp
done

mkdir -p "$ARTIFACTS/x86_64-pc-windows-msvc"
PYTHON="$(command -v python3 || command -v python)"
"$PYTHON" - "$ARTIFACTS/x86_64-pc-windows-msvc/memnoth-x86_64-pc-windows-msvc.zip" <<'PY'
import sys
import zipfile

with zipfile.ZipFile(sys.argv[1], "w", compression=zipfile.ZIP_DEFLATED) as archive:
    archive.writestr("memnoth.exe", b"fixture executable")
    archive.writestr("memnoth-mcp.exe", b"fixture executable")
PY

bash "$REPO/scripts/release/assemble-npm-main.sh" 0.1.0-beta.fixture "$ARTIFACTS" "$OUTPUT"

package="$(find "$OUTPUT" -maxdepth 1 -name '*.tgz' -print -quit)"
test -n "$package"
for path in \
  package/LICENSE \
  package/bin/mn.js \
  package/vendor/linux-x64/memnoth \
  package/vendor/linux-x64/memnoth-mcp \
  package/vendor/linux-arm64/memnoth \
  package/vendor/darwin-x64/memnoth \
  package/vendor/darwin-arm64/memnoth \
  package/vendor/win32-x64/memnoth.exe \
  package/vendor/win32-x64/memnoth-mcp.exe; do
  tar -tzf "$package" | grep -Fx "$path" >/dev/null
done

UNPACK="$ROOT/unpack"
mkdir -p "$UNPACK"
tar -xzf "$package" -C "$UNPACK"
if [ "$(node -p 'process.platform')" != "win32" ]; then
  test "$(node "$UNPACK/package/bin/mn.js" --version)" = "memnoth fixture"
  test "$(node "$UNPACK/package/bin/memnoth.js" --version)" = "memnoth fixture"
fi
name="$(node -e 'const p=require(process.argv[1]); process.stdout.write(p.name)' "$UNPACK/package/package.json")"
test "$name" = "@astrivya/memnoth"
echo 'full-product npm assembler fixture smoke passed'
