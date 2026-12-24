#!/usr/bin/env bash
# Rollback drill for the self-updater, against a copy of a built binary.
#
#   scripts/release/rollback-drill.sh [path-to-memnoth]
#
# Everything runs under a temp HOME and a temp install directory. A local
# release tree (a bare path or a file:// URL — the updater maps both to the
# same local source) is staged under the temp directory and pointed at with
# MEMNOTH_UPDATE_BASE, so the drill needs no network and touches no real
# install. One residue on Windows: the updater's passive-notice cache
# (update.json) is resolved through the OS profile folder, which ignores
# HOME/USERPROFILE there, so a Windows run updates that one cache file's
# installed_version/last_check in the real profile. State, history and the
# install under test stay in the temp tree on every platform; on Unix the
# cache is temp-contained too. It is the rollback companion to
# scripts/release/rehearse-update.sh, which proves update-then-rollback on the
# `.old` slot alone and does not look at the history, list, or
# release-directory surfaces.
#
# What this drill proves, with real `mn update` invocations:
#   - `--history` empty state, then a recorded update entry after a real
#     `update --version <A> --no-verify` swap (checksum verified, signature
#     skipped and labelled; same labelled bypass the rehearsal script uses).
#   - `--list` rendering of the fixture manifest's previous_versions.
#   - `update --rollback` restoring both binaries byte-for-byte from the
#     `.old` slots the update left.
#   - The release-directory rollback refusing an unsigned fixture when no
#     `.old` slot exists, with the installed bytes untouched: the verified
#     path fails closed instead of swapping unverified bytes.
#
# What it does not prove, and does not claim to:
#   - A signature-verified update or rollback. That path needs a minisign
#     public key compiled into the binary under test and a signed
#     SHA256SUMS fixture; a plain dev/CI build has no compiled-in key, so
#     the drill can only show the refusal side (above). The positive path
#     is covered by the updater crate's own signature tests.
#   - A version *change*. Run-before-swap requires the payload binaries to
#     report the manifest's version, and one build reports one version, so
#     the update installs version A over version A. The fetch, checksum,
#     extract, swap, `.old` and history machinery is the real path; only
#     the version delta is neutral. A drill across two real builds would
#     need two builds, which a script like this one does not produce.
#   - History for the `.old` rollback itself. That branch records nothing
#     today (only a release-directory rollback appends a `kind: rollback`
#     entry); the drill asserts `--history` still reads cleanly afterwards
#     and leaves the gap visible rather than pinning it as intended.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)

fail() {
    printf 'rollback-drill: FAIL: %s\n' "$*" >&2
    exit 1
}

note() {
    printf 'rollback-drill: %s\n' "$*"
}

# Paths handed to the (possibly native Windows) binary: MSYS tools and a
# native executable disagree on spelling, so convert when cygpath exists.
native_path() {
    if command -v cygpath >/dev/null 2>&1; then
        cygpath -w "$1"
    else
        printf '%s' "$1"
    fi
}

digest_of() {
    sha256sum "$1" | awk '{print $1}'
}

assert_contains() {
    # $1 = haystack, $2 = needle, $3 = what is being claimed
    if ! printf '%s' "$1" | grep -Fq -- "$2"; then
        fail "expected $3 to contain: $2"
    fi
}

# --- Locate the binary under test and its companion server ------------------ #
source_bin=${1:-}
if [ -z "$source_bin" ]; then
    # Prefer this host's executable spelling. On MSYS2/Cygwin a bare-name
    # test (`[ -f .../memnoth ]`) false-matches memnoth.exe because stat
    # appends .exe there, and the updater would then swap the .exe while
    # this script asserted the bare name's .old slot. Require the server
    # sibling under the same spelling before accepting a candidate.
    host_suffix=
    case "$(uname -s 2>/dev/null || true)" in
        MSYS*|MINGW*|CYGWIN*) host_suffix='.exe' ;;
    esac
    other_suffix='.exe'
    [ -n "$host_suffix" ] && other_suffix=
    for dir in ${CARGO_TARGET_DIR:+"$CARGO_TARGET_DIR/debug"} \
        "$here/../../target/debug" "$here/../../target/release"; do
        for sfx in "$host_suffix" "$other_suffix"; do
            candidate="$dir/memnoth$sfx"
            if [ -f "$candidate" ] && [ -f "$dir/memnoth-mcp$sfx" ]; then
                source_bin=$candidate
                break 2
            fi
        done
    done
fi
if [ -z "$source_bin" ] || [ ! -f "$source_bin" ]; then
    printf 'rollback-drill: pass the path to a built memnoth binary, or build one first (cargo build)\n' >&2
    exit 2
fi

if [[ "$source_bin" == *.exe ]]; then suffix='.exe'; else suffix=''; fi
cli_name="memnoth$suffix"
server_name="memnoth-mcp$suffix"
server_src="$(dirname "$source_bin")/$server_name"
if [ ! -f "$server_src" ]; then
    printf 'rollback-drill: no %s beside %s (the updater swaps both halves)\n' "$server_name" "$source_bin" >&2
    exit 2
fi

triple=${MEMNOTH_DRILL_TRIPLE:-$(rustc -vV 2>/dev/null | sed -n 's/^host: //p')}
if [ -z "$triple" ]; then
    printf 'rollback-drill: set MEMNOTH_DRILL_TRIPLE (rustc not found)\n' >&2
    exit 2
fi

version_a=$("$source_bin" --version 2>/dev/null | awk '{print $2}')
case "$version_a" in
    ''|*[!0-9A-Za-z.+-]*) fail "could not parse a version from $source_bin --version" ;;
esac
note "version A: $version_a (payload for every step; see header on version deltas)"

# --- Temp HOME, temp install dir, temp release tree -------------------------- #
work=$(mktemp -d "${TMPDIR:-/tmp}/memnoth-rollback-drill.XXXXXX")
trap 'rm -rf "$work" || true' EXIT

home_dir="$work/home"
state_dir="$home_dir/.memnoth"
install_dir="$work/install"
dist="$work/dist"
payload="$work/payload"
mkdir -p "$state_dir" "$install_dir" "$dist/latest" "$payload"

# The state directory is addressed three ways by different code paths:
# MEMNOTH_HOME verbatim, else USERPROFILE/HOME plus .memnoth. Point all
# three at the temp tree so no step can read or write a real home.
export MEMNOTH_HOME
MEMNOTH_HOME=$(native_path "$state_dir")
export HOME USERPROFILE
HOME=$(native_path "$home_dir")
USERPROFILE=$(native_path "$home_dir")
export NO_UPDATE_NOTIFIER=1

# Install the current build into the temp install dir, the way the
# installers would: both binaries, side by side.
cp "$source_bin" "$install_dir/$cli_name"
cp "$server_src" "$install_dir/$server_name"
chmod +x "$install_dir/$cli_name" "$install_dir/$server_name" 2>/dev/null || true
installed_cli="$install_dir/$cli_name"
installed_version=$("$installed_cli" --version 2>/dev/null | awk '{print $2}')
[ "$installed_version" = "$version_a" ] || fail "installed copy reports $installed_version, expected $version_a"
cli_digest_before=$(digest_of "$installed_cli")
server_digest_before=$(digest_of "$install_dir/$server_name")
note "installed A into a temp dir; digests recorded"

# --- --history: empty state in a fresh home ---------------------------------- #
history_out=$("$installed_cli" update --history 2>&1)
assert_contains "$history_out" "No updates have been recorded" "empty --history output"
[ ! -e "$state_dir/update-history.jsonl" ] || fail "history file exists in a fresh home"
note "--history empty state ok"

# --- Stage the local release tree -------------------------------------------- #
# The payload is the same build in an archive, exactly as a release builds
# it; the manifest advertises A under previous_versions so the list and
# release-directory surfaces have a target to name.
cp "$source_bin" "$payload/$cli_name"
cp "$server_src" "$payload/$server_name"
archive="memnoth-$triple.tar.gz"
tar -czf "$dist/latest/$archive" -C "$payload" "$cli_name" "$server_name"
digest=$(digest_of "$dist/latest/$archive")
mkdir -p "$dist/v$version_a"
cp "$dist/latest/$archive" "$dist/v$version_a/$archive"
printf '%s  %s\n' "$digest" "$archive" > "$dist/SHA256SUMS"
published=$(date -u +%Y-%m-%dT%H:%M:%SZ)
dist_base="file://$(native_path "$dist")"
cat > "$dist/latest/manifest.json" <<JSON
{
  "version": "$version_a",
  "channel": "stable",
  "targets": [
    { "triple": "$triple", "filename": "$archive", "sha256": "$digest" }
  ],
  "checksums": { "sha256": "$digest" },
  "signatures": { "minisign": null, "cosign": null },
  "published_at": "$published",
  "notes": "local rollback drill",
  "previous_versions": [
    { "version": "$version_a", "url": "v$version_a" }
  ]
}
JSON
cp "$dist/latest/manifest.json" "$dist/v$version_a/manifest.json"
export MEMNOTH_UPDATE_BASE="$dist_base"
note "local release tree staged at $dist_base"

# --- --list ------------------------------------------------------------------ #
if ! list_out=$("$installed_cli" update --list 2>&1); then
    printf '%s\n' "$list_out" >&2
    fail "--list exited non-zero"
fi
assert_contains "$list_out" "$version_a" "--list output"
assert_contains "$list_out" "Previous versions:" "--list output"
note "--list ok"

# --- Real update (labelled --no-verify bypass; checksum still verified) ------ #
if ! update_out=$("$installed_cli" update --no-verify --version "$version_a" 2>&1); then
    printf '%s\n' "$update_out" >&2
    fail "update exited non-zero"
fi
assert_contains "$update_out" "Updated" "update receipt"
for name in "$cli_name" "$server_name"; do
    [ -f "$install_dir/$name.old" ] || fail "update left no .old slot for $name"
done
(
    cd "$install_dir"
    printf '%s  %s.old\n' "$cli_digest_before" "$cli_name" | sha256sum -c - >/dev/null
    printf '%s  %s.old\n' "$server_digest_before" "$server_name" | sha256sum -c - >/dev/null
) || fail ".old slots do not hold the pre-update bytes"
note "update ok: .old slots hold the previous bytes"

# --- History recorded the update --------------------------------------------- #
[ -f "$state_dir/update-history.jsonl" ] || fail "update recorded no history in the temp home"
history_file=$(cat "$state_dir/update-history.jsonl")
assert_contains "$history_file" "\"kind\":\"update\"" "history file"
assert_contains "$history_file" "$version_a" "history file"
history_out=$("$installed_cli" update --history 2>&1)
assert_contains "$history_out" "update" "--history output"
assert_contains "$history_out" "$version_a" "--history output"
note "--history shows the recorded update"

# --- Rollback from the .old slots -------------------------------------------- #
"$installed_cli" update --rollback >/dev/null 2>&1 || fail ".old rollback exited non-zero"
# On Windows the swap helper runs after this process exits; poll briefly
# instead of sleeping a fixed interval (the Unix path lands immediately).
for _ in $(seq 1 30); do
    [ ! -e "$install_dir/$cli_name.old" ] && [ ! -e "$install_dir/$server_name.old" ] && break
    sleep 1
done
for name in "$cli_name" "$server_name"; do
    [ ! -e "$install_dir/$name.old" ] || fail "rollback did not land: $name.old still present"
done
[ "$(digest_of "$installed_cli")" = "$cli_digest_before" ] || fail "CLI bytes after rollback differ from before the update"
[ "$(digest_of "$install_dir/$server_name")" = "$server_digest_before" ] || fail "server bytes after rollback differ from before the update"
restored_version=$("$installed_cli" --version 2>/dev/null | awk '{print $2}')
[ "$restored_version" = "$version_a" ] || fail "restored binary reports $restored_version, expected $version_a"
note ".old rollback ok: both binaries restored byte-for-byte"

# The .old branch writes no history entry today (see header); the history
# surface must still read cleanly.
"$installed_cli" update --history >/dev/null 2>&1 || fail "--history fails after rollback"

# --- Release-directory rollback refuses an unsigned fixture ------------------ #
# With no .old slot, --rollback falls back to the verified path: pick the
# newest previous_versions entry and reinstall it under full verification.
# This fixture is unsigned and this build has no compiled-in key, so the
# only correct outcome is refusal before any swap. A positive verified
# rollback needs a build with a key compiled in plus a signed SHA256SUMS —
# neither can be produced here (see header).
if refused_out=$("$installed_cli" update --rollback 2>&1); then
    fail "release-directory rollback unexpectedly succeeded against an unsigned fixture"
fi
printf '%s' "$refused_out" | grep -qi 'signature' || fail "refusal did not name the signature problem: $refused_out"
[ ! -e "$install_dir/$cli_name.old" ] || fail "refused rollback left a .old slot behind"
[ "$(digest_of "$installed_cli")" = "$cli_digest_before" ] || fail "refused rollback changed the installed CLI bytes"
note "verified rollback refuses unsigned fixture, bytes untouched"

printf 'rollback drill: PASS\n'
printf 'rollback drill: proved update+history recording, --list, .old rollback, fail-closed verified path\n'
printf 'rollback drill: not proved signature-verified rollback or a version delta (see header)\n'
