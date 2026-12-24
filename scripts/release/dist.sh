#!/usr/bin/env sh
# dist.sh — assemble the directory the installer fetches.
#
# The installer (`install.sh`, next to this file) resolves
#
#   $MEMNOTH_INSTALL_BASE/$MEMNOTH_VERSION/memnoth-<target>.tar.gz
#   $MEMNOTH_INSTALL_BASE/$MEMNOTH_VERSION/memnoth-<target>.tar.gz.sha256
#   $MEMNOTH_INSTALL_BASE/install.sh                      ← `web/public/install` fetches this
#
# and nothing else. So the publishable thing is a *directory*, and this script
# is the one place that knows its shape. The release workflow calls it after
# building the five targets; a person can call it after packaging one:
#
#   # with the five packaged memnoth-<target> archives (+ .sha256) in ./packaged
#   sh scripts/release/dist.sh --from packaged --version v0.1.0-beta.1
#
# It takes packaged `memnoth-<target>.<ext>` archives, not a bare binary: the
# application of the name is what tells a published file which platform it is
# for, and the installer has no other way to know. The input must be exactly
# the five published triples (x86_64 Linux included): a partial bundle would
# publish a manifest the installers and `mn update` cannot satisfy, so it is
# refused here rather than at a user's machine.
#
# Two decisions are deliberate rather than incidental:
#
#   * `latest` is a real copy, not a symlink. It is served by a static host over
#     plain HTTP, where a symlink is either followed by the host's own rules or
#     not served at all — and the failure looks like a 404 on a release that does
#     exist.
#   * every digest is verified here, not only at upload time. The workflow hashes
#     the file it built and then moves it through two systems (artifact upload,
#     artifact download) before this runs; a truncated transfer would otherwise
#     be published with a checksum that honestly describes the wrong file.

set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

FROM="artifacts"
VERSION=""
OUT="dist"
FORCE=0

usage() {
    cat <<'USAGE'
dist.sh — build the installer's dist bundle

  dist.sh [--from DIR] [--version VERSION] [--out DIR] [--force]

  --from DIR          directory holding the packaged memnoth-<target> archives,
                      searched recursively (default: artifacts)
  --version VERSION   release the artifacts belong to; `v` is added when absent
                      (default: the version in ../Cargo.toml)
  --out DIR           where the bundle is written (default: dist)
  --force             replace a non-empty --out directory
  --help              this text

The bundle is: install.sh, install.ps1, <version>/<artifact> (+ .sha256),
latest/ (the same files), SHA256SUMS and manifest.json. Serve it at the
installer's base URL. Exactly the five published triples are accepted
(x86_64 Linux required); duplicates, extras or missing targets fail.

A minisign signature is required: set MEMNOTH_MINISIGN_SECRET_KEY (and have
minisign on PATH) or the build fails. MEMNOTH_ALLOW_UNSIGNED=1 is an explicit
local/test-only escape hatch; the resulting release installs from the scripts
but `mn update` refuses it. `checksums.sha256` in the manifest is the digest of
the x86_64 Linux archive, matching what the /download page displays.
USAGE
}

fail() {
    printf 'dist: %s\n' "$1" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    case "$1" in
        --from)
            [ $# -ge 2 ] || fail "--from needs a directory"
            FROM=$2
            shift 2
            ;;
        --version)
            [ $# -ge 2 ] || fail "--version needs a release name"
            VERSION=$2
            shift 2
            ;;
        --out)
            [ $# -ge 2 ] || fail "--out needs a directory"
            OUT=$2
            shift 2
            ;;
        --force)
            FORCE=1
            shift
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            printf 'dist: unknown argument %s\n\n' "$1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

# ---------------------------------------------------------------- preflight
[ -f "$SCRIPT_DIR/../install.sh" ] || fail "install.sh is not next to $0; the bundle would have nothing for /install to fetch"
[ -f "$SCRIPT_DIR/../install.ps1" ] || fail "install.ps1 is not next to $0; the Windows one-liner would 404"
[ -d "$FROM" ] || fail "$FROM is not a directory"

if [ -z "$VERSION" ]; then
    manifest="$SCRIPT_DIR/../../Cargo.toml"
    [ -f "$manifest" ] || fail "no version given and $manifest cannot be read"
    VERSION=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "$manifest" | head -n 1)
    [ -n "$VERSION" ] || fail "no version given and $manifest has no package version"
fi

case "$VERSION" in
    v*) ;;
    *) VERSION="v$VERSION" ;;
esac

# The version becomes a directory name that a URL is built from.
case "$VERSION" in
    *[!A-Za-z0-9._-]*) fail "refusing $VERSION as a release name: use letters, digits, dot, dash or underscore" ;;
esac

# One digest tool for the whole run. Refusing beats publishing an unverified
# binary because the machine that assembled the bundle had no `sha256sum`.
digest_of() {
    if command -v sha256sum > /dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum > /dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    elif command -v openssl > /dev/null 2>&1; then
        openssl dgst -sha256 "$1" | awk '{print $NF}'
    else
        return 1
    fi
}

digest_of "$SCRIPT_DIR/../install.sh" > /dev/null || fail "no sha256 tool found (sha256sum, shasum or openssl); refusing to publish unverified artifacts"

WORK=$(mktemp -d 2> /dev/null || mktemp -d -t memnoth-dist)
# 0/1/2/3/15: POSIX sh has no portable EXIT trap name.
trap 'rm -rf "$WORK"' 0 1 2 3 15

LIST="$WORK/artifacts"
SUMS="$WORK/SHA256SUMS"
REPORT="$WORK/report"
DIGESTS="$WORK/digests"

# Nested directories are the shape `actions/download-artifact` produces (one
# directory per target); a flat directory is what a person building one target
# has. Both are accepted, and the search is recursive so neither is a special
# case.
find "$FROM" -type f -name 'memnoth-*' ! -name '*.sha256' -print | sort > "$LIST"
[ -s "$LIST" ] || fail "no memnoth-* artifacts under $FROM"

# Exactly the five published triples, nothing twice, nothing else. A bundle
# missing a target publishes a manifest naming a file the host does not serve,
# and a duplicated target would put two different binaries behind one name in
# SHA256SUMS. Both are refused before anything is copied.
EXPECTED_ARTIFACTS="memnoth-x86_64-unknown-linux-gnu.tar.gz memnoth-aarch64-unknown-linux-gnu.tar.gz memnoth-x86_64-apple-darwin.tar.gz memnoth-aarch64-apple-darwin.tar.gz memnoth-x86_64-pc-windows-msvc.zip"
artifact_count=$(wc -l < "$LIST" | tr -d ' ')
[ "$artifact_count" -eq 5 ] || fail "expected exactly five release artifacts under $FROM, found $artifact_count; refusing to publish a partial or duplicated bundle"
grep -q 'memnoth-x86_64-unknown-linux-gnu\.tar\.gz$' "$LIST" \
    || fail "the x86_64 Linux artifact (memnoth-x86_64-unknown-linux-gnu.tar.gz) is required but missing under $FROM"
seen_names=""
while IFS= read -r artifact; do
    name=$(basename "$artifact")
    expected_found=0
    for expected_name in $EXPECTED_ARTIFACTS; do
        [ "$name" = "$expected_name" ] && expected_found=1
    done
    [ "$expected_found" -eq 1 ] || fail "unexpected artifact $name under $FROM; expected exactly the five published triples"
    case " $seen_names " in
        *" $name "*) fail "duplicate artifact $name under $FROM; refusing to publish two binaries behind one name" ;;
    esac
    seen_names="$seen_names $name"
done < "$LIST"

# Snapshot the predecessor releases BEFORE --out is emptied below. The
# manifest's `previous_versions` is read from this snapshot, not from $OUT at
# manifest time: with --force the old tree is deleted first, and reading it
# afterwards always produced an empty list. Entries are "<version> <dirname>"
# lines, sorted by version (numeric dotted sort, so 0.2.0 precedes 0.10.0)
# and de-duplicated by version.
PREV_SNAPSHOT="$WORK/previous_versions"
PREV_UNSORTED="$WORK/previous_versions.unsorted"
: > "$PREV_UNSORTED"
if [ -d "$OUT" ]; then
    for prev_dir in "$OUT"/*/; do
        [ -f "$prev_dir/manifest.json" ] || continue
        prev_name=$(basename "$prev_dir")
        [ "$prev_name" = "$VERSION" ] && continue
        [ "$prev_name" = "latest" ] && continue
        # The snapshot format is space-separated; a directory name with a
        # space cannot be a version directory this script published.
        case "$prev_name" in
            *' '*) continue ;;
        esac
        prev_version=$(sed -n 's/^[[:space:]]*"version":[[:space:]]*"\([^"]*\)".*/\1/p' \
            "$prev_dir/manifest.json" | head -n 1)
        [ -n "$prev_version" ] || continue
        printf '%s %s\n' "$prev_version" "$prev_name" >> "$PREV_UNSORTED"
    done
fi
sort -t. -k1,1n -k2,2n -k3,3n "$PREV_UNSORTED" | awk '!seen[$1]++' > "$PREV_SNAPSHOT"

if [ -d "$OUT" ] && [ -n "$(ls -A "$OUT" 2> /dev/null || true)" ]; then
    if [ "$FORCE" -ne 1 ]; then
        fail "$OUT is not empty; pass --force to replace it"
    fi
    rm -rf "$OUT"
fi
mkdir -p "$OUT/$VERSION" "$OUT/latest"

cp "$SCRIPT_DIR/../install.sh" "$OUT/install.sh"
chmod 755 "$OUT/install.sh"
cp "$SCRIPT_DIR/../install.ps1" "$OUT/install.ps1"

: > "$SUMS"
: > "$REPORT"
: > "$DIGESTS"
COUNT=0

while IFS= read -r artifact; do
    name=$(basename "$artifact")
    sidecar="$artifact.sha256"

    [ -f "$sidecar" ] || fail "$artifact has no $name.sha256 next to it; refusing to publish an unverified binary"

    expected=$(awk 'NR == 1 {print $1}' "$sidecar" | tr 'A-Z' 'a-z')
    [ -n "$expected" ] || fail "$sidecar does not contain a digest"

    actual=$(digest_of "$artifact" | tr 'A-Z' 'a-z') || fail "could not hash $artifact"

    if [ "$expected" != "$actual" ]; then
        fail "checksum mismatch for $name
  expected  $expected
  actual    $actual
Nothing was published."
    fi

    cp "$artifact" "$OUT/$VERSION/$name"
    cp "$sidecar" "$OUT/$VERSION/$name.sha256"
    cp "$artifact" "$OUT/latest/$name"
    cp "$sidecar" "$OUT/latest/$name.sha256"

    printf '%s  %s\n' "$actual" "$VERSION/$name" >> "$SUMS"
    bytes=$(wc -c < "$OUT/$VERSION/$name" | tr -d ' ')
    # Space-separated rather than tab-separated: the summary below reads this
    # with the default IFS, and a literal `\t` in an IFS assignment is the two
    # characters backslash and `t` in POSIX sh, not a tab.
    printf '%s %s\n' "$name" "$bytes" >> "$REPORT"
    printf '%s %s\n' "$name" "$actual" >> "$DIGESTS"
    COUNT=$((COUNT + 1))
done < "$LIST"

[ "$COUNT" -gt 0 ] || fail "no artifacts were copied"

cp "$SUMS" "$OUT/SHA256SUMS"

# ---------------------------------------------------------------- manifest
# `mn update` reads a manifest rather than a directory listing: it needs the
# version, the artifact name for this platform, and that artifact's digest.
# Writing it here, from the digests just verified, is what stops the client's
# description of a release from drifting from the installer's.
CHANNEL=${MEMNOTH_CHANNEL:-stable}
PUBLISHED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
VERSION_NUM=${VERSION#v}

json_string() {
    if [ -z "$1" ]; then
        printf 'null'
        return 0
    fi
    # A minisign signature is multi-line and its trusted comment contains real
    # TABs. Escape every C0 control byte, and write one JSON `\n` per line
    # break: the old sed+awk pipeline left TABs raw (invalid JSON) and emitted
    # `\\n`, which decodes to a literal backslash-and-n instead of a newline
    # and makes `mn update` reject the signature.
    escaped=$(printf '%s' "$1" | awk '
        BEGIN { for (i = 1; i < 32; i++) ctrl = ctrl sprintf("%c", i) }
        function esc(s,    i, c, out, p) {
            out = ""
            for (i = 1; i <= length(s); i++) {
                c = substr(s, i, 1)
                if (c == "\\") out = out "\\\\"
                else if (c == "\"") out = out "\\\""
                else {
                    p = index(ctrl, c)
                    if (p == 8) out = out "\\b"
                    else if (p == 9) out = out "\\t"
                    else if (p == 10) out = out "\\n"
                    else if (p == 12) out = out "\\f"
                    else if (p == 13) out = out "\\r"
                    else if (p > 0) out = out sprintf("\\u%04x", p)
                    else out = out c
                }
            }
            return out
        }
        { if (NR > 1) printf "\\n"; printf "%s", esc($0) }
    ')
    printf '"%s"' "$escaped"
}

# The manifest's `notes` is the one-line release note installers/updater surfaces
# show. Resolution order:
#   1. MEMNOTH_RELEASE_NOTES, when set and non-empty — an explicit override.
#   2. Otherwise the first non-empty Markdown bullet under this release's
#      `## [<version>]` section in the changelog (MEMNOTH_CHANGELOG, defaulting
#      to CHANGELOG.md at the repo root). The site's changelog page is generated
#      from a copy of that same file (web/contract/changelog.md), so the note and
#      the published changelog always describe the same release.
#   3. Otherwise nothing: json_string turns the empty result into JSON null, so
#      a note is never fabricated when neither source is present.
release_notes() {
    if [ -n "${MEMNOTH_RELEASE_NOTES:-}" ]; then
        printf '%s' "$MEMNOTH_RELEASE_NOTES"
        return 0
    fi

    changelog=${MEMNOTH_CHANGELOG:-$SCRIPT_DIR/../../CHANGELOG.md}
    [ -f "$changelog" ] || changelog="$SCRIPT_DIR/../../$changelog"
    [ -f "$changelog" ] || return 0

    awk -v want="$VERSION_NUM" '
        function trim(s) {
            sub(/^[[:space:]]+/, "", s)
            sub(/[[:space:]]+$/, "", s)
            return s
        }
        /^## \[/ {
            # Any level-2 header closes the section we were reading.
            if (inside) exit
            if (match($0, /^## \[[^]]*\]/)) {
                # `## [x.y.z]` is 5 characters including the opening bracket;
                # RLENGTH - 5 is exactly the bracketed version label.
                label = substr($0, 5, RLENGTH - 5)
                if (label == want) inside = 1
            }
            next
        }
        /^## / {
            if (inside) exit
            next
        }
        inside {
            # A bullet is optional indent, one of - * +, then whitespace. The
            # match drops the marker; gsub drops Markdown code backticks.
            if (match($0, /^[[:space:]]*[-*+][[:space:]]+/)) {
                item = substr($0, RSTART + RLENGTH)
                gsub(/`/, "", item)
                item = trim(item)
                if (item != "") {
                    print substr(item, 1, 200)  # cap at 200 chars
                    exit
                }
            }
        }
    ' "$changelog"
}
NOTES_JSON=$(json_string "$(release_notes)")

# Fail closed, like the client: a release whose signature nobody can check is a
# release `mn update` refuses, so publishing one silently would be publishing
# something no installed binary can use. A release job that has no signing key
# must say so explicitly; an accidental omission is now a build failure rather
# than a bundle that looks publishable and quietly breaks every self-update.
SIGNATURE_JSON=null
if [ -n "${MEMNOTH_MINISIGN_SECRET_KEY:-}" ]; then
    command -v minisign > /dev/null 2>&1 || fail "MEMNOTH_MINISIGN_SECRET_KEY is set but minisign is not installed"
    minisign -S -s "$MEMNOTH_MINISIGN_SECRET_KEY" -m "$OUT/SHA256SUMS" \
        -x "$WORK/SHA256SUMS.minisig" -c "memnoth $VERSION" > /dev/null 2>&1 \
        || fail "cannot sign SHA256SUMS with MEMNOTH_MINISIGN_SECRET_KEY"
    SIGNATURE_JSON=$(json_string "$(cat "$WORK/SHA256SUMS.minisig")")
elif [ "${MEMNOTH_ALLOW_UNSIGNED:-0}" != "1" ]; then
    fail "no MEMNOTH_MINISIGN_SECRET_KEY: refusing to publish an unsigned bundle that \`mn update\` would reject. Configure the signing key in the release job, or set MEMNOTH_ALLOW_UNSIGNED=1 for a local/test-only bundle."
else
    printf 'dist: WARNING: publishing an UNSIGNED bundle (MEMNOTH_ALLOW_UNSIGNED=1); script installs still work but `mn update` will refuse this release\n' >&2
fi

# `checksums.sha256` is a documented alias, not an aggregate: it is the digest
# of the x86_64 Linux archive, which is exactly what web/src/routes/download.tsx
# labels "SHA-256 of the x86_64 Linux archive" and what the updater falls back
# to when a target carries no per-artifact digest. It must describe a real file
# in this bundle, never the digest of SHA256SUMS and never an empty placeholder.
CHECKSUM_ALIAS=$(awk '$1 == "memnoth-x86_64-unknown-linux-gnu.tar.gz" {print $2; exit}' "$DIGESTS")
if [ -z "$CHECKSUM_ALIAS" ]; then
    # The five-triple assertion above makes this unreachable in practice; fail
    # closed anyway rather than publishing a manifest with an empty alias.
    fail "this bundle has no x86_64 Linux archive; refusing to publish a manifest whose checksums.sha256 alias (the /download digest) would be empty"
fi

MANIFEST="$WORK/manifest.json"
{
    printf '{\n'
    printf '  "version": "%s",\n' "$VERSION_NUM"
    printf '  "channel": "%s",\n' "$CHANNEL"
# `previous_versions` is what makes a downgrade deliberate rather than a guess
# (`mn update --version <v>` names one). It is read from the snapshot taken
# before --out was emptied (see the preflight above), sorted by version, so
# the manifest never advertises a version the previous tree did not serve and
# a --force rebuild does not silently empty the rollback allowlist.
# `MEMNOTH_DIST_URL` turns each directory into an absolute URL; without it the
# entry keeps the relative directory a same-host reader can resolve.
PREV_JSON=""
if [ -f "$PREV_SNAPSHOT" ]; then
    while read -r prev_version prev_name; do
        [ -n "$prev_version" ] && [ -n "$prev_name" ] || continue
        if [ -n "${MEMNOTH_DIST_URL:-}" ]; then
            prev_url="${MEMNOTH_DIST_URL%/}/$prev_name/"
        else
            prev_url="$prev_name/"
        fi
        PREV_JSON="$PREV_JSON${PREV_JSON:+,}{\"version\": \"$prev_version\", \"url\": \"$prev_url\"}"
    done < "$PREV_SNAPSHOT"
fi
    printf '  "previous_versions": [%s],\n' "$PREV_JSON"
    printf '  "targets": [\n'
    FIRST=1
    while read -r name digest; do
        [ -n "$name" ] || continue
        triple=${name#memnoth-}
        triple=${triple%.zip}
        triple=${triple%.tar.gz}
        if [ "$FIRST" -eq 1 ]; then
            FIRST=0
        else
            printf ',\n'
        fi
        printf '    {"triple": "%s", "filename": "%s", "sha256": "%s"}' \
            "$triple" "$name" "$digest"
    done < "$DIGESTS"
    printf '\n  ],\n'
    printf '  "checksums": {"sha256": "%s"},\n' "$CHECKSUM_ALIAS"
    printf '  "signatures": {"minisign": %s, "cosign": null},\n' "$SIGNATURE_JSON"
    printf '  "published_at": "%s",\n' "$PUBLISHED_AT"
    printf '  "notes": %s\n' "$NOTES_JSON"
    printf '}\n'
} > "$MANIFEST"
cp "$MANIFEST" "$OUT/$VERSION/manifest.json"
cp "$MANIFEST" "$OUT/latest/manifest.json"

# Fail closed on a bundle that would tell `mn update` the wrong version. A
# stale `latest/` copied in from a previous run, or a manifest whose version
# drifted from the requested tag, is exactly how a release can leave clients
# reading 0.2.0 while npm has already published 0.2.4.
grep -q "\"version\": \"$VERSION_NUM\"" "$OUT/$VERSION/manifest.json" \
    || fail "manifest version does not match $VERSION_NUM; nothing was published"
cmp -s "$OUT/$VERSION/manifest.json" "$OUT/latest/manifest.json" \
    || fail "latest/manifest.json differs from $VERSION/manifest.json; nothing was published"
while read -r name digest; do
    [ -n "$name" ] || continue
    [ -f "$OUT/$VERSION/$name" ] \
        || fail "manifest target $name is missing from $OUT/$VERSION; nothing was published"
done < "$DIGESTS"

# ---------------------------------------------------------------- summary
printf 'memnoth dist %s — %s artifact(s)\n\n' "$VERSION" "$COUNT"
printf '  %s/install.sh\n' "$OUT"
printf '  %s/%s/\n' "$OUT" "$VERSION"
printf '  %s/latest/        (copy, for MEMNOTH_VERSION=latest)\n' "$OUT"
printf '  %s/SHA256SUMS\n' "$OUT"
if [ "$SIGNATURE_JSON" = "null" ]; then
    printf '\n  WARNING: SHA256SUMS is unsigned. `mn update` refuses an unsigned\n'
    printf '  release, so this bundle installs from the script but cannot be\n'
    printf '  updated. It reached this point only through MEMNOTH_ALLOW_UNSIGNED=1;\n'
    printf '  set MEMNOTH_MINISIGN_SECRET_KEY to make it updatable.\n\n'
else
    printf '  %s/SHA256SUMS.minisig (published inside manifest.json)\n\n' "$OUT"
fi

while read -r name bytes; do
    printf '  %-48s %10s bytes\n' "$name" "$bytes"
done < "$REPORT"

cat <<EOF

Serve $OUT/ as the installer base, then:

  curl -fsSL https://memnoth.astrivya.ai/install | sh

On any other host, the same bundle works with:

  MEMNOTH_INSTALL_BASE=https://<host>/dist

and MEMNOTH_VERSION=$VERSION pins this release instead of latest.
EOF
