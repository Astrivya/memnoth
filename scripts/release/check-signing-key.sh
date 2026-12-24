#!/usr/bin/env bash
# check-signing-key.sh — prove a minisign SECRET key belongs to the committed
# PUBLIC key before a release is signed with it.
#
#   bash scripts/release/check-signing-key.sh <secret-key-file> [minisign.pub]
#
# The public key defaults to the repository's minisign.pub (the parent of
# scripts/). The check is cryptographic, not textual, because the secret-key
# file does not carry its public half in plaintext:
#
#   1. Sign a fixed probe file with the secret key (non-interactively, the
#      shape dist.sh uses in CI).
#   2. Compare the key number embedded in the probe signature with the key
#      number in minisign.pub's decoded blob (algorithm || keynum || pubkey).
#   3. Verify the probe signature with minisign.pub itself. A key whose ID
#      collides but whose public half differs still fails here.
#
# Exit 0 only when all three agree. The secret is never printed, never copied;
# the probe and signature live in a temp dir removed on exit. The key number
# printed on success is public information (it is in minisign.pub).
#
# This is the preflight half of R-01: signing-preflight runs it before any
# build exists, so a rotated/typosquatted secret fails the release at the
# door instead of producing a bundle `mn update` refuses (or worse, a bundle
# signed by a key nobody ships).

set -euo pipefail

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)

usage() {
    cat <<'USAGE'
check-signing-key.sh — verify a minisign secret key matches minisign.pub

  check-signing-key.sh <secret-key-file> [minisign.pub]

Signs a probe with the secret key, compares the signature's key number with
minisign.pub, and verifies the probe signature under the public key. Exits
non-zero on any mismatch, malformed key, or missing minisign/python3. The
secret key is never printed. Requires the release key to be usable
non-interactively (as dist.sh uses it in CI).
USAGE
}

fail() {
    printf 'check-signing-key: FAIL: %s\n' "$1" >&2
    exit 1
}

note() {
    printf 'check-signing-key: %s\n' "$1"
}

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    usage >&2
    exit 2
fi
case "${1:-}" in
    -h | --help)
        usage
        exit 0
        ;;
esac

KEY_FILE=$1
PUBKEY_FILE=${2:-"$SCRIPT_DIR/../../minisign.pub"}

[ -f "$KEY_FILE" ] || fail "secret key file not found: $KEY_FILE"
[ -f "$PUBKEY_FILE" ] || fail "public key file not found: $PUBKEY_FILE"
command -v minisign > /dev/null 2>&1 || fail \
    "minisign is not installed; cannot prove the secret key matches $PUBKEY_FILE"
PY=$(command -v python3 || command -v python || true)
[ -n "$PY" ] || fail "neither python3 nor python is available to decode the key blobs"

WORK=$(mktemp -d 2> /dev/null || mktemp -d -t memnoth-check-key)
trap 'rm -rf "$WORK"' EXIT HUP INT TERM

PROBE="$WORK/probe.txt"
SIG_FILE="$WORK/probe.minisig"
printf 'memnoth signing-key check\n' > "$PROBE"

# dist.sh signs non-interactively, so the release key must work that way here
# too: try the no-password form first, then a plain attempt with stdin closed
# (a password-protected key fails fast instead of hanging on a prompt).
sign_probe() {
    if minisign -S -W -s "$KEY_FILE" -m "$PROBE" -x "$SIG_FILE" > /dev/null 2>&1; then
        return 0
    fi
    if command -v timeout > /dev/null 2>&1; then
        timeout 15 minisign -S -s "$KEY_FILE" -m "$PROBE" -x "$SIG_FILE" \
            < /dev/null > /dev/null 2>&1
    else
        minisign -S -s "$KEY_FILE" -m "$PROBE" -x "$SIG_FILE" \
            < /dev/null > /dev/null 2>&1
    fi
}
sign_probe || fail \
    "cannot sign a probe with $KEY_FILE (malformed secret key, or a key minisign cannot use non-interactively as dist.sh does); refusing to treat it as the release signing key"
[ -f "$SIG_FILE" ] || fail "minisign produced no probe signature"

# Key-number comparison on the decoded blobs. Signature blob:
# alg(2) || keynum(8, little-endian) || signature(64). Public-key blob:
# alg(2) || keynum(8) || pubkey(32). The algorithm bytes legitimately
# differ: a public key is tagged `Ed` while a signature over data is
# tagged `ED` (prehashed, minisign's default) or `Ed` (pure). What must
# match is the key number (bytes 2..10); step 3's verification is the
# cryptographic gate. The displayed ID is the little-endian value in hex.
KEY_ID=$("$PY" - "$SIG_FILE" "$PUBKEY_FILE" <<'PY' || fail \
    "probe signature key number does not match $PUBKEY_FILE (wrong signing key, or a malformed public key file)"
import base64
import sys


def blob(path):
    lines = [line.strip() for line in open(path, encoding="utf-8") if line.strip()]
    if len(lines) < 2:
        raise ValueError("key file has no base64 blob line: " + path)
    return base64.b64decode(lines[1])


try:
    sig = blob(sys.argv[1])
    pub = blob(sys.argv[2])
    if len(sig) < 74 or len(pub) < 42:
        raise ValueError("decoded key blob is truncated")
    if pub[0:2] != b"Ed" or sig[0:2] not in (b"Ed", b"ED"):
        raise ValueError("signature algorithm does not match the public key algorithm")
    if sig[2:10] != pub[2:10]:
        raise ValueError("key numbers differ")
except Exception as error:
    print(str(error), file=sys.stderr)
    sys.exit(1)
print(format(int.from_bytes(sig[2:10], "little"), "016x"))
PY
)
note "probe signature key number matches minisign.pub (key id $KEY_ID)"

if ! minisign -V -p "$PUBKEY_FILE" -x "$SIG_FILE" -m "$PROBE" > /dev/null 2>&1; then
    fail "probe signature does not verify under $PUBKEY_FILE; the secret key's public half is not the committed public key"
fi
note "probe signature verifies under $PUBKEY_FILE"

note "PASS: $KEY_FILE is the secret half of $PUBKEY_FILE (key id $KEY_ID)"
