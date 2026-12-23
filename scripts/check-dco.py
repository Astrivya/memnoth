#!/usr/bin/env python3
"""Fail unless every non-merge commit in a pull request has a DCO sign-off.

Usage: check-dco.py <base-sha> <head-sha>

The check follows DCO.md and CONTRIBUTING.md: each commit must carry a
`Signed-off-by: Name <email>` trailer. Merge commits are skipped because they
are not authored contributions. The email must be a real address shape; this
is a statement check, not identity verification.
"""

from __future__ import annotations

import re
import subprocess
import sys

SIGNOFF = re.compile(
    r"^Signed-off-by:\s+\S.*\s+<[^<>\s@]+@[^<>\s@]+\.[^<>\s@]+>\s*$",
    re.MULTILINE,
)


def git(*args: str) -> str:
    result = subprocess.run(
        ["git", *args],
        check=False,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if result.returncode != 0:
        raise RuntimeError(
            f"git {' '.join(args)} failed ({result.returncode}): {result.stderr.strip()}"
        )
    return result.stdout


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print("usage: check-dco.py <base-sha> <head-sha>", file=sys.stderr)
        return 2

    base, head = argv[1], argv[2]
    try:
        commits = git("rev-list", "--no-merges", "--reverse", f"{base}..{head}").splitlines()
    except RuntimeError as exc:
        print(f"DCO check could not resolve the pull request range: {exc}", file=sys.stderr)
        return 1

    if not commits:
        print("DCO check: no non-merge commits in range")
        return 0

    missing: list[tuple[str, str]] = []
    for sha in commits:
        message = git("log", "-1", "--format=%B", sha)
        if not SIGNOFF.search(message):
            subject = git("log", "-1", "--format=%s", sha).strip()
            missing.append((sha, subject))

    if missing:
        print(
            f"DCO check failed: {len(missing)} of {len(commits)} commit(s) lack "
            "`Signed-off-by: Name <email>`.",
            file=sys.stderr,
        )
        for sha, subject in missing:
            print(f"  {sha[:12]} {subject}", file=sys.stderr)
        print(
            "Amend each commit with `git commit --amend -s` and rebase as needed; "
            "see DCO.md and CONTRIBUTING.md.",
            file=sys.stderr,
        )
        return 1

    print(f"DCO check passed: all {len(commits)} non-merge commit(s) are signed off")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
