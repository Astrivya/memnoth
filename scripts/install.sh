#!/usr/bin/env sh
# memnoth installer.
#
# This is the single source of truth for platform detection, version resolution
# and artifact verification. `web/public/install` is only a bootstrap that
# fetches this file; it deliberately carries no copy of this logic, because a
# forked installer is how a user ends up running a binary the releases never
# built.
#
# Resolution order (all overridable, which is what makes a staging host possible):
#
#   MEMNOTH_INSTALL_BASE  where the release tree is served  (default: GitHub releases)
#   MEMNOTH_VERSION       which release to install          (default: latest)
#   MEMNOTH_INSTALL_DIR   where the binary lands            (default: ~/.local/bin)
#   MEMNOTH_TEMP_DIR      where downloads are staged        (default: writable system temp)
#   MEMNOTH_TARGET        force one of the five built triples (tests / staging only)
#
# Flags:
#   --setup (aliases --with-setup, -setup)  after installing, run `mn setup --yes` once.
#                                 Off by default. A failed setup is reported as
#                                 a warning with its last lines; the binaries
#                                 stay installed and `mn setup` can be rerun.
#
# If a release asset cannot be fetched from MEMNOTH_INSTALL_BASE, the same
# release path is retried once against the canonical GitHub release base
# (https://github.com/astrivya/memnoth/releases/download). The retry is always
# announced, and the archive is still checksum-verified after the fallback.
#
# A local dist tree is a valid base: pass either a POSIX path under Git Bash
# (`/d/path/to/dist`) or a `file://` URL. No HTTP server is needed to test a
# release locally, and no curl/wget is used for that path.
#
# Nothing here falls back to a package manager, a `cargo install`, or a
# "latest from the default branch" build. Those install something that is not
# this product, and the failure would be silent.
set -eu

# Two shapes are published and this script reads both, because different
# things publish them:
#
#   * a GitHub release — `<base>/<tag>/<artifact>`, where the newest release is
#     spelled `releases/latest/download` because GitHub has no `latest` tag to
#     name;
#   * the `dist/` tree `scripts/dist.sh` assembles — `<base>/<version>/…`, where
#     `latest` is a real directory kept in step with the newest tag.
#
# The default is the GitHub release, because that is the host a tag actually
# publishes to. A mirror of the dist tree is
# `MEMNOTH_INSTALL_BASE=https://<host>/dist`.
BASE="${MEMNOTH_INSTALL_BASE:-https://github.com/astrivya/memnoth/releases/download}"
# The canonical release host is the last-resort source. Kept separate from BASE
# so a staging/site mirror can be tried first and GitHub only as a fallback.
CANONICAL_BASE="https://github.com/astrivya/memnoth/releases/download"
VERSION="${MEMNOTH_VERSION:-latest}"
if [ -n "${MEMNOTH_INSTALL_DIR:-}" ]; then
    INSTALL_DIR="$MEMNOTH_INSTALL_DIR"
elif [ -n "${HOME:-}" ]; then
    INSTALL_DIR="$HOME/.local/bin"
else
    printf 'memnoth: HOME is not set; set MEMNOTH_INSTALL_DIR to choose a destination\n' >&2
    exit 1
fi
usage() {
    cat <<'USAGE'
memnoth installer

  curl -fsSL https://memnoth.astrivya.ai/install | bash

Installs two names for one binary: memnoth, and mn beside it.

Environment:
  MEMNOTH_INSTALL_BASE  directory holding <version>/<artifact> (default: the
                        GitHub release for this repository). A local path or a
                        file:// URL works too; no HTTP server is required.
  MEMNOTH_VERSION       release to install (default: latest). A bare semver is
                        mapped to the v-prefixed release directory.
  MEMNOTH_INSTALL_DIR   destination directory (default: ~/.local/bin)
  MEMNOTH_TEMP_DIR      download staging directory (default: system temp)
  MEMNOTH_TARGET        one of the five published triples; overrides uname for
                        cross-platform testing. Not needed for normal installs.

Flags:
  --setup, --with-setup, -setup  after installing, run `mn setup --yes` once.
                         Off by default. A failed setup is a warning, not a
                         failed install; rerun it any time with `mn setup`.

Source fallback:
  If an asset cannot be fetched from MEMNOTH_INSTALL_BASE, the same release path
  is retried once against https://github.com/astrivya/memnoth/releases/download.
  The switch is announced and the archive is still checksum-verified.
USAGE
}

fail() {
    printf 'memnoth: %s\n' "$1" >&2
    exit 1
}

# --------------------------------------------------------------- interface
# Colour and motion only when a person is watching. A pipe, a CI log or
# `NO_COLOR` gets the same flat lines the tests assert on, because a progress
# bar written into a file is noise and an escape code in a log is a defect.
INTERACTIVE=0
# `MEMNOTH_PROGRESS=1` is the test and screenshot hook: it selects the same
# animated path a terminal gets, without inventing a second renderer to keep in
# sync. Explicit opt-outs still win over it.
if [ -z "${NO_COLOR:-}" ] && [ -z "${MEMNOTH_NO_PROGRESS:-}" ]; then
    if [ "${MEMNOTH_PROGRESS:-}" = "1" ]; then
        INTERACTIVE=1
    elif [ -t 1 ] && [ "${TERM:-}" != "dumb" ]; then
        INTERACTIVE=1
    fi
fi
if [ "$INTERACTIVE" -eq 1 ]; then
    C_RESET=$(printf '\033[0m')
    C_DIM=$(printf '\033[38;5;244m')
    C_ACCENT=$(printf '\033[38;5;209m')
    C_GREEN=$(printf '\033[38;5;114m')
    C_BOLD=$(printf '\033[1m')
else
    C_RESET=''
    C_DIM=''
    C_ACCENT=''
    C_GREEN=''
    C_BOLD=''
fi

human_size() {
    awk -v bytes="$1" 'BEGIN {
        split("B KB MB GB", unit, " ")
        index_ = 1
        while (bytes >= 1024 && index_ < 4) { bytes /= 1024; index_++ }
        if (index_ == 1) printf "%d %s", bytes, unit[index_]
        else printf "%.1f %s", bytes, unit[index_]
    }'
}

draw_progress() {
    dp_so_far=$1
    dp_total=$2
    if [ "$dp_total" -gt 0 ]; then
        dp_percent=$((dp_so_far * 100 / dp_total))
        [ "$dp_percent" -gt 100 ] && dp_percent=100
        dp_filled=$((dp_percent * 24 / 100))
        dp_empty=$((24 - dp_filled))
        dp_bar=$(printf '%*s' "$dp_filled" '' | tr ' ' '\342\226\210')$(printf '%*s' "$dp_empty" '' | tr ' ' '\342\226\221')
        printf '\r  %s▕%s%s%s▏ %3d%%  %s / %s' "$C_DIM" "$dp_bar" "$C_RESET" "$C_DIM" "$dp_percent" "$(human_size "$dp_so_far")" "$(human_size "$dp_total")"
    else
        printf '\r  %s▕%s▏ %s received' "$C_DIM" "$C_RESET" "$(human_size "$dp_so_far")"
    fi
}

ui_header() {
    printf '\n  %s%smemnoth%s %sinstaller%s\n' "$C_BOLD" "$C_ACCENT" "$C_RESET" "$C_DIM" "$C_RESET"
    printf '  %s%s%s\n  %s%s · %s%s\n' "$C_DIM" "────────────────────────────────────────" "$C_RESET" "$C_DIM" "$TARGET" "$VERSION" "$C_RESET"
}

ui_ok() {
    printf '  %s✓%s %-10s %s\n' "$C_GREEN" "$C_RESET" "$1" "$2"
}

ui_end_progress() {
    if [ "$INTERACTIVE" -eq 1 ]; then printf '\r\033[K'; fi
}

# Curl writes the file while this polls its size, so the bar moves with the
# bytes on disk rather than with curl's own progress format. Content-Length is
# read from a HEAD request; when a mirror does not send one the bar degrades to
# a byte counter instead of guessing a total.
download_http_progress() {
    dh_url=$1
    dh_dest=$2
    dh_total=$(curl -sIL "$dh_url" 2>/dev/null | awk 'tolower($1) == "content-length:" { gsub("\r", "", $2); total = $2 } END { print total }')
    case "$dh_total" in
        '' | *[!0-9]*) dh_total=0 ;;
    esac
    curl -fsSL -o "$dh_dest" --write-out '%{http_code}' "$dh_url" > "$dh_dest.code" 2>/dev/null &
    dh_pid=$!
    while kill -0 "$dh_pid" 2>/dev/null; do
        dh_bytes=$(wc -c < "$dh_dest" 2>/dev/null | tr -d ' ')
        case "$dh_bytes" in
            '' | *[!0-9]*) dh_bytes=0 ;;
        esac
        draw_progress "$dh_bytes" "$dh_total"
        sleep 0.1 2>/dev/null || sleep 1
    done
    wait "$dh_pid"
    dh_status=$?
    dh_code=$(cat "$dh_dest.code" 2>/dev/null || true)
    if [ "$dh_status" -eq 0 ]; then
        dh_bytes=$(wc -c < "$dh_dest" | tr -d ' ')
        draw_progress "$dh_bytes" "$dh_bytes"
        printf '\n'
        return 0
    fi
    ui_end_progress
    case "$dh_code" in
        404) return 2 ;;
        *) return 1 ;;
    esac
}

# The animated path is the same two-source policy as `fetch_with_fallback`:
# primary, then the canonical release host, once, with the switch announced.
fetch_with_fallback_progress() {
    fh_url=$1
    fh_dest=$2
    fh_fallback=$3
    # A directory is not a URL: curl would read it as a bad scheme and the
    # fallback would point at the same path. Staged local releases still get the
    # header and the summary, just no byte bar.
    case "$fh_url" in
        *://*) ;;
        *)
            fetch_with_fallback "$fh_url" "$fh_dest" "$fh_fallback"
            return $?
            ;;
    esac
    if ! command -v curl >/dev/null 2>&1; then
        fetch_with_fallback "$fh_url" "$fh_dest" "$fh_fallback"
        return $?
    fi
    download_http_progress "$fh_url" "$fh_dest"
    fh_status=$?
    if [ "$fh_status" -eq 0 ]; then
        return 0
    fi
    if [ "$fh_fallback" = "$fh_url" ]; then
        return "$fh_status"
    fi
    printf '  %snotice%s source %s failed; retrying from %s\n' "$C_DIM" "$C_RESET" "$fh_url" "$fh_fallback" >&2
    download_http_progress "$fh_fallback" "$fh_dest"
    return $?
}

# --setup is opt-in: without it the installer behaves exactly as before.
SETUP=0
SETUP_OK=0
for arg do
    case "$arg" in
        -h | --help)
            usage
            exit 0
            ;;
        --setup | --with-setup | -setup)
            SETUP=1
            ;;
    esac
done

# ---------------------------------------------------------------- platform
# There are exactly five triples this product builds. Deriving the archive
# extension, the unpacker and the binary name from the triple — instead of from
# three separate `case` arms — is what keeps a new target from being half
# wired: one string decides all four, and an unknown string is a hard error.
if [ -n "${MEMNOTH_TARGET:-}" ]; then
    case "$MEMNOTH_TARGET" in
        x86_64-unknown-linux-gnu | aarch64-unknown-linux-gnu \
        | x86_64-apple-darwin | aarch64-apple-darwin | x86_64-pc-windows-msvc)
            TARGET=$MEMNOTH_TARGET
            ;;
        *)
            fail "unsupported MEMNOTH_TARGET=$MEMNOTH_TARGET. Supported: x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, x86_64-apple-darwin, aarch64-apple-darwin, x86_64-pc-windows-msvc."
            ;;
    esac
else
    KERNEL=$(uname -s 2>/dev/null || echo unknown)
    MACHINE=$(uname -m 2>/dev/null || echo unknown)

    case "$KERNEL" in
        Linux)
            case "$MACHINE" in
                x86_64 | amd64) TARGET="x86_64-unknown-linux-gnu" ;;
                aarch64 | arm64) TARGET="aarch64-unknown-linux-gnu" ;;
                *) fail "no build for Linux on $MACHINE. Supported: x86_64, aarch64." ;;
            esac
            ;;
        Darwin)
            case "$MACHINE" in
                x86_64) TARGET="x86_64-apple-darwin" ;;
                arm64 | aarch64) TARGET="aarch64-apple-darwin" ;;
                *) fail "no build for macOS on $MACHINE. Supported: x86_64, arm64." ;;
            esac
            ;;
        MINGW* | MSYS* | CYGWIN*)
            case "$MACHINE" in
                x86_64 | amd64) TARGET="x86_64-pc-windows-msvc" ;;
                *) fail "no build for Windows on $MACHINE. Supported: x86_64." ;;
            esac
            ;;
        *)
            fail "no build for this platform ($KERNEL $MACHINE). Supported: Linux (x86_64, aarch64), macOS (x86_64, arm64), Windows (x86_64)."
            ;;
    esac
fi

case "$TARGET" in
    x86_64-pc-windows-msvc)
        EXT="zip"
        UNPACK_CMD="unzip -q"
        BINARY_NAME="memnoth.exe"
        SUFFIX=".exe"
        ;;
    *)
        EXT="tar.gz"
        UNPACK_CMD="tar -xzf"
        BINARY_NAME="memnoth"
        SUFFIX=""
        ;;
esac

ARTIFACT="memnoth-$TARGET.$EXT"

# dist.sh names release directories with a leading `v`; `mn version` and the
# manifest's `version` field print the bare semver. Both spellings must reach
# the same directory, or `MEMNOTH_VERSION=0.1.1` is a 404 against a tree that
# plainly holds v0.1.1.
RELEASE_DIR=$VERSION
if [ "$VERSION" != "latest" ]; then
    case "$VERSION" in
        v*) ;;
        *) RELEASE_DIR="v$VERSION" ;;
    esac
fi

# The version segment is the one part of the path that is not simply "$VERSION":
# on GitHub, `latest` is the `releases/latest/download` redirect, not a tag.
# Reusing this derivation for the canonical base keeps the fallback on the same
# logical release path (including the `latest` redirect) as the primary source.
artifact_base_for() {
    ab_base=$1
    case "$ab_base" in
        */releases/download)
            if [ "$VERSION" = "latest" ]; then
                printf '%s' "${ab_base%/download}/latest/download"
            else
                printf '%s' "$ab_base/$RELEASE_DIR"
            fi
            ;;
        *) printf '%s' "$ab_base/$RELEASE_DIR" ;;
    esac
}

ARTIFACT_BASE=$(artifact_base_for "$BASE")
FALLBACK_ARTIFACT_BASE=$(artifact_base_for "$CANONICAL_BASE")

ARCHIVE_URL="$ARTIFACT_BASE/$ARTIFACT"
CHECKSUM_URL="$ARCHIVE_URL.sha256"
MANIFEST_URL="$ARTIFACT_BASE/manifest.json"
FALLBACK_ARCHIVE_URL="$FALLBACK_ARTIFACT_BASE/$ARTIFACT"
FALLBACK_CHECKSUM_URL="$FALLBACK_ARCHIVE_URL.sha256"
FALLBACK_MANIFEST_URL="$FALLBACK_ARTIFACT_BASE/manifest.json"

# Select a writable volume before downloading. Require 128 MiB where df
# reports capacity so a small probe cannot succeed on an almost-full volume.
try_work_dir() {
    candidate=$1
    [ -n "$candidate" ] || return 1
    mkdir -p "$candidate" 2>/dev/null || return 1
    available_kb=$(df -Pk "$candidate" 2>/dev/null | awk 'NR == 2 { print $4 }')
    case "$available_kb" in
        ''|*[!0-9]*) ;;
        *) [ "$available_kb" -ge 131072 ] || return 1 ;;
    esac
    mktemp -d "$candidate/memnoth-install.XXXXXX" 2>/dev/null
}

WORK=""
if [ -n "${MEMNOTH_TEMP_DIR:-}" ]; then WORK=$(try_work_dir "$MEMNOTH_TEMP_DIR") || WORK=""; fi
if [ -z "$WORK" ] && [ -n "${TMPDIR:-}" ]; then WORK=$(try_work_dir "$TMPDIR") || WORK=""; fi
if [ -z "$WORK" ] && [ -n "${LOCALAPPDATA:-}" ] && command -v cygpath >/dev/null 2>&1; then
    LOCAL_TEMP=$(cygpath -u "$LOCALAPPDATA" 2>/dev/null || true)
    [ -z "$LOCAL_TEMP" ] || WORK=$(try_work_dir "$LOCAL_TEMP/Temp") || WORK=""
fi
if [ -z "$WORK" ]; then WORK=$(try_work_dir /tmp) || WORK=""; fi
if [ -z "$WORK" ] && [ -n "${HOME:-}" ]; then WORK=$(try_work_dir "$HOME/.cache/memnoth/tmp") || WORK=""; fi
[ -n "$WORK" ] || fail "no writable temporary directory with at least 128 MiB free; set MEMNOTH_TEMP_DIR to a directory on a volume with enough space"
trap 'rm -rf "$WORK"' 0 1 2 3 15

# 0 = downloaded, 2 = the source says the path does not exist, 1 = anything else.
fetch() {
    url_source=$1
    url_dest=$2

    # A dist tree is a directory, not necessarily an HTTP host. Copy from disk
    # when the base is a local path or file:// URL: curl has no useful HTTP
    # status code for file:// (it returns 000), so mixing the two would make a
    # perfectly good local release look like a server error.
    case "$url_source" in
        file://*) local_source=${url_source#file://} ;;
        *://*) local_source="" ;;
        *) local_source=$url_source ;;
    esac
    if [ -n "$local_source" ]; then
        [ -f "$local_source" ] || return 2
        cp "$local_source" "$url_dest" 2> /dev/null || return 1
        return 0
    fi

    if command -v curl >/dev/null 2>&1; then
        http_code=$(curl -sSL --output "$url_dest" --write-out '%{http_code}' "$url_source") || return 1
        case "$http_code" in
            200) return 0 ;;
            404) return 2 ;;
            *) return 1 ;;
        esac
    fi
    if command -v wget >/dev/null 2>&1; then
        # wget collapses 404 and other server errors into exit 8; the caller
        # prints the honest message for both rather than guessing which it was.
        wget -q -O "$url_dest" "$url_source" && return 0
        return 1
    fi
    fail "needs curl or wget to download the release"
}

# Try the configured source first; only on failure retry the same release path
# against the canonical GitHub release base. The switch is never silent: the
# fallback URL is printed to stderr. Checksums are computed over whatever bytes
# end up in $2, so a fallback download is verified exactly like a primary one.
fetch_with_fallback() {
    ff_url=$1
    ff_dest=$2
    ff_fallback=$3

    fetch "$ff_url" "$ff_dest"
    ff_status=$?
    if [ "$ff_status" -eq 0 ]; then
        return 0
    fi
    # The default BASE is already the canonical host: no second source exists.
    if [ "$ff_fallback" = "$ff_url" ]; then
        return "$ff_status"
    fi
    printf 'memnoth: notice: source %s failed; retrying from %s\n' "$ff_url" "$ff_fallback" >&2
    fetch "$ff_fallback" "$ff_dest"
    return $?
}

missing_release() {
    cat >&2 <<EOF
memnoth: no release is published at
  $ARCHIVE_URL

This endpoint exists, but there are no artifacts behind it yet. Re-running will
not help: the download is a 404, not a transient failure.

If you operate this site, publish a release (tag push) which builds and attaches
the install.sh plus platform artifacts to the release assets.

If you are a user, check that a release exists at
  https://github.com/astrivya/memnoth/releases
or set MEMNOTH_INSTALL_BASE to a staging host and MEMNOTH_VERSION=<tag>.
EOF
    exit 1
}

# The manifest is the release's own description of its targets. Prefer it over
# the filename this script guessed: the two must agree, and when they do the
# digest comes from the same document `mn update` reads.
MANIFEST_ARTIFACT=""
MANIFEST_SHA=""
set +e
fetch_with_fallback "$MANIFEST_URL" "$WORK/manifest.json" "$FALLBACK_MANIFEST_URL"
MANIFEST_STATUS=$?
set -e
if [ "$MANIFEST_STATUS" -eq 0 ] && [ -s "$WORK/manifest.json" ]; then
    MANIFEST_LINE=$(grep -F "\"triple\": \"$TARGET\"" "$WORK/manifest.json" | head -n 1 || true)
    if [ -n "$MANIFEST_LINE" ]; then
        MANIFEST_ARTIFACT=$(printf '%s\n' "$MANIFEST_LINE" | sed -n 's/.*"filename": "\([^"]*\)".*/\1/p')
        MANIFEST_SHA=$(printf '%s\n' "$MANIFEST_LINE" | sed -n 's/.*"sha256": "\([^"]*\)".*/\1/p')
        if [ -n "$MANIFEST_ARTIFACT" ]; then
            ARTIFACT="$MANIFEST_ARTIFACT"
            ARCHIVE_URL="$ARTIFACT_BASE/$ARTIFACT"
            CHECKSUM_URL="$ARCHIVE_URL.sha256"
            FALLBACK_ARCHIVE_URL="$FALLBACK_ARTIFACT_BASE/$ARTIFACT"
            FALLBACK_CHECKSUM_URL="$FALLBACK_ARCHIVE_URL.sha256"
            printf 'memnoth: using manifest target %s\n' "$TARGET"
        fi
    fi
    # Be honest about the trust boundary. A script install checks the digest
    # served with this release; it does not check a signature, and an unsigned
    # release is one `mn update` deliberately refuses.
    if grep -F '"minisign": null' "$WORK/manifest.json" > /dev/null 2>&1; then
        printf 'memnoth: notice: this release is unsigned; this script verifies the archive digest, but `mn update` will refuse it until a signature is published\n' >&2
    fi
fi

if [ "$INTERACTIVE" -eq 1 ]; then
    ui_header
    printf '  %s↓%s %s\n' "$C_ACCENT" "$C_RESET" "$ARTIFACT"
    set +e
    fetch_with_fallback_progress "$ARCHIVE_URL" "$WORK/$ARTIFACT" "$FALLBACK_ARCHIVE_URL"
    FETCH_STATUS=$?
    set -e
else
    printf 'memnoth: downloading %s\n' "$ARCHIVE_URL"
    set +e
    fetch_with_fallback "$ARCHIVE_URL" "$WORK/$ARTIFACT" "$FALLBACK_ARCHIVE_URL"
    FETCH_STATUS=$?
    set -e
fi

case "$FETCH_STATUS" in
    0) ;;
    2) missing_release ;;
    *)
        printf 'memnoth: could not download %s\n' "$ARCHIVE_URL" >&2
        printf 'Check network access to %s, or set MEMNOTH_INSTALL_BASE.\n' "$BASE" >&2
        exit 1
        ;;
esac

# ---------------------------------------------------------------- verify
sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    elif command -v openssl >/dev/null 2>&1; then
        openssl dgst -sha256 "$1" | awk '{print $NF}'
    else
        return 1
    fi
}

EXPECTED=""
if [ -n "$MANIFEST_SHA" ]; then
    EXPECTED=$(printf '%s' "$MANIFEST_SHA" | tr 'A-Z' 'a-z')
    printf 'memnoth: checksum from manifest\n'
else
    set +e
    fetch_with_fallback "$CHECKSUM_URL" "$WORK/$ARTIFACT.sha256" "$FALLBACK_CHECKSUM_URL"
    CHECKSUM_STATUS=$?
    set -e

    if [ "$CHECKSUM_STATUS" -ne 0 ] || [ ! -s "$WORK/$ARTIFACT.sha256" ]; then
        fail "the release has no checksum at $CHECKSUM_URL; refusing to install an unverified binary"
    fi

    EXPECTED=$(awk '{print $1}' "$WORK/$ARTIFACT.sha256" | tr 'A-Z' 'a-z')
fi
ACTUAL=$(sha256_file "$WORK/$ARTIFACT" | tr 'A-Z' 'a-z') || fail "no sha256 tool found (sha256sum, shasum or openssl); refusing to install an unverified binary"

if [ -z "$EXPECTED" ] || [ -z "$ACTUAL" ]; then
    fail "could not read the checksum; refusing to install an unverified binary"
fi

if [ "$EXPECTED" != "$ACTUAL" ]; then
    rm -f "$WORK/$ARTIFACT"
    printf 'memnoth: checksum mismatch\n  expected %s\n  actual   %s\n' "$EXPECTED" "$ACTUAL" >&2
    fail "the download was discarded and nothing was installed"
fi
if [ "$INTERACTIVE" -eq 1 ]; then
    ui_ok "checksum" "sha256 ${ACTUAL%????????????????????????????????????????????????????}"
else
    printf 'memnoth: checksum ok\n'
fi

# ---------------------------------------------------------------- install
mkdir -p "$WORK/unpack"
if [ "$EXT" = "zip" ]; then
    $UNPACK_CMD "$WORK/$ARTIFACT" -d "$WORK/unpack" || fail "cannot unpack $ARTIFACT"
else
    $UNPACK_CMD "$WORK/$ARTIFACT" -C "$WORK/unpack" || fail "cannot unpack $ARTIFACT"
fi
# `BINARY` was read before it was ever set: under `set -u` the installer died
# here on every clean machine, which is the worst possible place for the one
# bug in an installer.
BINARY=$(find "$WORK/unpack" -type f -name "$BINARY_NAME" | head -n 1 || true)
if [ -z "${BINARY:-}" ] || [ ! -f "$BINARY" ]; then
    fail "the archive does not contain a memnoth binary"
fi

# Windows resolves an executable by its `.exe` extension; SUFFIX was derived
# from the target triple above, so it travels with the platform, not the caller.
MNN="$INSTALL_DIR/memnoth$SUFFIX"
MNSHORT="$INSTALL_DIR/mn$SUFFIX"

mkdir -p "$INSTALL_DIR" || fail "cannot create $INSTALL_DIR"
cp "$BINARY" "$MNN"
chmod 755 "$MNN"

# The server travels with the CLI. `memnoth mcp serve` execs `memnoth-mcp` from
# the directory it is running in, so a server left behind in the unpack dir is
# one the CLI never finds: it falls back to whatever `memnoth-mcp` is on PATH,
# and an older install there answers with an older tool surface. Archives built
# before the server was packaged do not carry one; that is reported by
# `memnoth mcp doctor`, not guessed at here.
SERVER_NAME="memnoth-mcp$SUFFIX"
SERVER=$(find "$WORK/unpack" -type f -name "$SERVER_NAME" | head -n 1 || true)
if [ -n "${SERVER:-}" ] && [ -f "$SERVER" ]; then
    cp "$SERVER" "$INSTALL_DIR/$SERVER_NAME"
    chmod 755 "$INSTALL_DIR/$SERVER_NAME"
fi

# `mn` is the same binary under the name people type. A relative symlink rather
# than a copy: one file to update, and moving the install directory keeps the
# pair working. A filesystem without symlinks falls back to a copy, because a
# missing short command is worse than a duplicated binary.
rm -f "$MNSHORT" 2> /dev/null || true
if [ -z "$SUFFIX" ] && ln -s memnoth "$INSTALL_DIR/mn" 2> /dev/null; then
    :
else
    cp "$MNN" "$MNSHORT" || fail "cannot create $MNSHORT"
    chmod 755 "$MNSHORT"
fi

if [ "$INTERACTIVE" -eq 1 ]; then
    ui_ok "installed" "$MNN"
    ui_ok "alias" "$MNSHORT"
    if [ -f "$INSTALL_DIR/$SERVER_NAME" ]; then
        ui_ok "mcp server" "$INSTALL_DIR/$SERVER_NAME"
    fi
    VERSION_LINE=$("$MNN" --version 2>/dev/null || true)
    [ -n "$VERSION_LINE" ] && ui_ok "version" "$VERSION_LINE"
else
    printf 'memnoth: installed %s (and %s)\n' "$MNN" "$MNSHORT"
fi
"$MNN" --version || fail "the installed binary does not run"
"$MNSHORT" --version > /dev/null || fail "the installed mn alias does not run"

# ------------------------------------------------------------ optional setup
# Opt-in only. The binaries are already installed by this point, so a failed
# setup must never turn a successful install into a failed one: report it with
# the captured last lines and point at the recoverable `mn setup` command.
if [ "$SETUP" -eq 1 ]; then
    printf '\nmemnoth: running setup --yes (opt-in)\n'
    SETUP_LOG="$WORK/setup.log"
    set +e
    "$MNN" setup --yes > "$SETUP_LOG" 2>&1
    SETUP_STATUS=$?
    set -e
    if [ "$SETUP_STATUS" -eq 0 ]; then
        printf 'memnoth: setup --yes completed\n'
        SETUP_OK=1
    else
        printf 'memnoth: warning: setup --yes exited %s; the binaries are installed and you can retry with `mn setup`.\n' "$SETUP_STATUS" >&2
        printf 'memnoth: setup output (last lines):\n' >&2
        tail -n 15 "$SETUP_LOG" >&2 2> /dev/null || true
        printf 'memnoth: setup reason shown above; the install itself succeeded\n' >&2
    fi
fi

# ------------------------------------------------------------ next steps
# Only copyable commands, no prose. The MCP line is printed only when the
# installed binary actually advertises both flags it needs.
if [ "$INTERACTIVE" -eq 1 ]; then
    printf '\n  %sNext%s\n' "$C_BOLD" "$C_RESET"
    printf '  %s$%s mn doctor\n' "$C_DIM" "$C_RESET"
    if [ "$SETUP_OK" -eq 1 ]; then
        printf '  %s$%s mn setup --yes  %s(already ran during install)%s\n' "$C_DIM" "$C_RESET" "$C_DIM" "$C_RESET"
    else
        printf '  %s$%s mn setup --yes\n' "$C_DIM" "$C_RESET"
    fi
else
    printf '\nmemnoth: Next:\n'
    printf '  mn doctor\n'
    if [ "$SETUP_OK" -eq 1 ]; then
        printf '  mn setup --yes  (already ran during install)\n'
    else
        printf '  mn setup --yes\n'
    fi
fi
MCP_HELP=$("$MNN" mcp add --help 2> /dev/null || true)
case "$MCP_HELP" in
    *--local*)
        case "$MCP_HELP" in
            *--clients*) printf '  mn mcp add --local --clients claude,cursor,codex,zed\n' ;;
        esac
        ;;
esac

case ":${PATH:-}:" in
    *":$INSTALL_DIR:"*) ;;
    *)
        printf '\nmemnoth: %s is not on PATH. Add it:\n  export PATH="%s:$PATH"\n' "$INSTALL_DIR" "$INSTALL_DIR" >&2
        ;;
esac
