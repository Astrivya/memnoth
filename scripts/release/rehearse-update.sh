#!/usr/bin/env bash
# Rehearse an update end to end without touching the installed binary.
#
#   scripts/release/rehearse-update.sh [path-to-memnoth]
#
# Stages a release tree under a temp directory, points MEMNOTH_UPDATE_BASE at
# it, and runs `update --no-verify` on a *copy* of the binary. The checksum is
# still verified (a corrupt download is a different failure from an unsigned
# one); the signature is skipped because a rehearsal has no release key.
#
# This is the offline half of `docs/research/updater-install-audit-2026-12-03.md`
# §5: it proves the manifest → download → checksum → extract → swap path with
# no network, no tag, and no install to lose.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
source_bin=${1:-}
if [ -z "$source_bin" ]; then
    for candidate in "$here/../../target/release/memnoth.exe" \
        "$here/../../target/release/memnoth" \
        "/d/memnoth-builds-cache/memnoth-target/release/memnoth.exe" \
        "/d/memnoth-builds-cache/memnoth-target/release/memnoth"; do
        if [ -f "$candidate" ]; then
            source_bin=$candidate
            break
        fi
    done
fi
if [ -z "$source_bin" ] || [ ! -f "$source_bin" ]; then
    printf 'rehearse-update: pass the path to a built memnoth binary\n' >&2
    exit 2
fi

triple=${MEMNOTH_REHEARSAL_TRIPLE:-$(rustc -vV 2>/dev/null | sed -n 's/^host: //p')}
if [ -z "$triple" ]; then
    printf 'rehearse-update: set MEMNOTH_REHEARSAL_TRIPLE (rustc not found)\n' >&2
    exit 2
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/memnoth-update-rehearsal.XXXXXX")
trap 'rm -rf "$work"' EXIT
dist="$work/dist"
payload="$work/payload"
current="$work/current"
mkdir -p "$dist/latest" "$payload" "$current"

# A release is two binaries: the CLI and the `memnoth-mcp` server it execs from
# beside itself. Rehearsing only the CLI proved the old updater; it hid the bug
# where a new CLI was installed next to the previous release's server.
if [[ "$source_bin" == *.exe ]]; then suffix='.exe'; else suffix=''; fi
cli_name="memnoth$suffix"
server_name="memnoth-mcp$suffix"
server="${source_bin%/*}/$server_name"
if [ ! -f "$server" ]; then
    printf 'rehearse-update: no %s beside %s\n' "$server_name" "$source_bin" >&2
    exit 2
fi
# The updater refuses a build whose `--version` does not match the manifest,
# so the rehearsal's manifest names the binary it has rather than inventing a
# number the binary cannot report.
version=$("$source_bin" --version 2>/dev/null | awk '{print $2}')
if [ -z "$version" ]; then
    printf 'rehearse-update: %s does not answer --version\n' "$source_bin" >&2
    exit 2
fi
cp "$source_bin" "$payload/$cli_name"
cp "$server" "$payload/$server_name"
archive="memnoth-$triple.tar.gz"
tar -czf "$dist/latest/$archive" -C "$payload" "$cli_name" "$server_name"

digest=$(sha256sum "$dist/latest/$archive" | awk '{print $1}')
published=$(date -u +%Y-%m-%dT%H:%M:%SZ)
mkdir -p "$dist/$version"
cp "$dist/latest/$archive" "$dist/$version/$archive"
cat > "$dist/latest/manifest.json" <<JSON
{
  "version": "$version",
  "channel": "stable",
  "targets": [
    { "triple": "$triple", "filename": "$archive", "sha256": "$digest" }
  ],
  "checksums": { "sha256": "$digest" },
  "signatures": { "minisign": null, "cosign": null },
  "published_at": "$published",
  "notes": "local rehearsal"
}
JSON

cp "$dist/latest/manifest.json" "$dist/$version/manifest.json"
cp "$source_bin" "$current/$cli_name"
cp "$server" "$current/$server_name"
cli_before=$(sha256sum "$source_bin" | awk '{print $1}')
server_before=$(sha256sum "$server" | awk '{print $1}')
printf 'rehearsing %s → %s from %s\n' "$triple" "$version" "$dist"

# The update replaces the running file, which is why this copy exists.
MEMNOTH_UPDATE_BASE="$dist" "$current/$cli_name" update --no-verify --version "$version"

installed=$("$current/$cli_name" --version 2>&1 | head -n 1)
printf 'rehearsal ok: %s\n' "$installed"
# The old slots are the proof that both halves were swapped: only the bytes
# an update replaced are kept there.
for name in "$cli_name" "$server_name"; do
    if [ ! -f "$current/$name.old" ]; then
        printf 'update missed %s: no .old slot was left\n' "$name" >&2
        exit 1
    fi
done
(
    cd "$current"
    printf '%s  %s.old\n' "$cli_before" "$cli_name" | sha256sum -c - > /dev/null
    printf '%s  %s.old\n' "$server_before" "$server_name" | sha256sum -c - > /dev/null
)
printf 'components: %s\n' "$("$current/$cli_name" version --components | tr '\n' '|')"

# Rollback in the same sandbox: both `.old` slots must be restored.
MEMNOTH_UPDATE_BASE="$dist" "$current/$cli_name" update --rollback
# Windows schedules the swap after this process exits; give the move its sleep.
sleep 3
for name in "$cli_name" "$server_name"; do
    if [ -e "$current/$name.old" ]; then
        printf 'rollback did not land: %s.old still holds the previous bytes\n' "$name" >&2
        exit 1
    fi
done
printf 'rollback ok: %s\n' "$("$current/$cli_name" --version 2>&1 | head -n 1)"
