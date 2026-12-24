#!/usr/bin/env python3
"""Keep the Claude plugin skill copy generated from the one source skill.

The source of truth is `skills/memnoth/SKILL.md`. The plugin file is a
generated copy because the plugin loader expects a file at that path.
Run with `--write` to refresh the copy after editing the source.
"""
from __future__ import annotations

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
SOURCE = ROOT / "skills" / "memnoth" / "SKILL.md"
COPY = ROOT / ".claude-plugin" / "plugins" / "memnoth" / "skills" / "memnoth" / "SKILL.md"


def main(argv: list[str]) -> int:
    if not SOURCE.is_file():
        print(f"check-skill-copy: missing source {SOURCE}", file=sys.stderr)
        return 1
    src = SOURCE.read_bytes()
    if "--write" in argv:
        COPY.parent.mkdir(parents=True, exist_ok=True)
        COPY.write_bytes(src)
        print(f"check-skill-copy: wrote {COPY.relative_to(ROOT)}")
        return 0
    if not COPY.is_file():
        print(
            f"check-skill-copy: missing generated copy {COPY.relative_to(ROOT)}; "
            "run python3 scripts/checks/check-skill-copy.py --write",
            file=sys.stderr,
        )
        return 1
    if COPY.read_bytes() != src:
        print(
            "check-skill-copy: plugin SKILL.md drifted from skills/memnoth/SKILL.md; "
            "run python3 scripts/checks/check-skill-copy.py --write",
            file=sys.stderr,
        )
        return 1
    print("check-skill-copy: PASS (single source: skills/memnoth/SKILL.md)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
