#!/usr/bin/env python3
"""Repository structure guardrails for the CLI tree.

Fails on root clutter, orphan source modules, oversized folders/files, a
non-shipped Markdown file inside the tree, mixed script naming, or split
packaging / CI data ownership. Public-safe: it only inspects file layout.
"""
from __future__ import annotations

import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent

FORBIDDEN_ROOT = [
    "C:", "W:", "mem-temp", "temp", ".smoke", ".memnoth", ".astrivya", ".cargo",
    "win.log", "dist",
]
FORBIDDEN_PATHS = [
    "crates/memnoth-coord/coord.db",
    "ci/__pycache__",
    "src/project_graph_sync",
    "crates/memnoth-codegraph/tests",
    "fuzz/artifacts/config",
]

ALLOWED_MARKDOWN = [
    re.compile(r"^[^/]+\.md$"),                       # CLI root docs
    re.compile(r"^docs/.+\.md$"),                     # public, repo-specific docs shipped in CLI/docs
    re.compile(r"^src/[^/]+/README\.md$"),            # inline folder docs beside the code
    re.compile(r"^contract/[^/]+\.md$"),
    re.compile(r"^skills/memnoth/SKILL\.md$"),
    re.compile(r"^\.claude-plugin/.*/SKILL\.md$"),
    re.compile(r"^\.github/.*\.md$"),
    re.compile(r"^crates/README\.md$"),
    re.compile(r"^fuzz/corpus/.*\.md$"),
    re.compile(r"^crates/memnoth-mcp/npm/README\.md$"),  # shipped npm package file
    re.compile(r"^npm/README\.md$"),                     # shipped npm package file
]

SCRIPT_NAME = re.compile(r"^[a-z0-9][a-z0-9.-]*\.(sh|ps1|py|mjs)$")


def fail(errors: list[str], message: str) -> None:
    errors.append(message)


def check_clutter(errors: list[str]) -> None:
    root_names = {p.name for p in ROOT.iterdir()}
    for name in FORBIDDEN_ROOT:
        if name in root_names:
            fail(errors, f"root clutter present: {name}")
    for rel in FORBIDDEN_PATHS:
        if (ROOT / rel).exists():
            fail(errors, f"forbidden path present: {rel}")
    detached = ROOT.parent / "detached"
    if detached.is_dir():
        for name in ("findbar.rs", "text_geom.rs"):
            if (ROOT / "src/tui" / name).exists():
                fail(errors, f"detached orphan is back in src: src/tui/{name}")


def resolve_mod(src: Path, name: str, path_attr: str | None) -> Path | None:
    if path_attr:
        cand = (src.parent / path_attr).resolve()
        return cand if cand.exists() else None
    base = src.parent if src.name in ("mod.rs", "lib.rs", "main.rs") else src.parent / src.stem
    for cand in (base / f"{name}.rs", base / name / "mod.rs"):
        if cand.exists():
            return cand.resolve()
    return None


def check_orphans(errors: list[str]) -> set[Path]:
    src_root = ROOT / "src"
    if not src_root.is_dir():
        return set()
    entries = [ROOT / "src/lib.rs", ROOT / "src/main.rs"]
    entries += sorted((ROOT / "src/bin").glob("*.rs")) if (ROOT / "src/bin").is_dir() else []
    seen: set[Path] = set()
    queue = [p.resolve() for p in entries if p.exists()]
    mod_re = re.compile(r'(?:#\[path\s*=\s*"([^"]+)"\]\s*)?(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*;')
    inc_re = re.compile(r'include!\("([^"]+)"\)')
    while queue:
        cur = queue.pop()
        if cur in seen or not cur.is_file():
            continue
        seen.add(cur)
        try:
            text = cur.read_text(encoding="utf-8")
        except Exception:
            continue
        for m in mod_re.finditer(text):
            target = resolve_mod(cur, m.group(2), m.group(1))
            if target and target not in seen:
                queue.append(target)
        for m in inc_re.finditer(text):
            target = (cur.parent / m.group(1)).resolve()
            if target.exists() and target not in seen:
                queue.append(target)
    for p in src_root.rglob("*.rs"):
        rp = p.resolve()
        if rp not in seen:
            fail(errors, f"orphan source module not reachable from lib/main: {rp.relative_to(ROOT.resolve())}")
    return seen


def check_budgets(errors: list[str]) -> None:
    # folder budgets: direct .rs count
    for base, limit in ((ROOT / "src", 32), (ROOT / "tests", 40)):
        if not base.is_dir():
            continue
        for d in [base] + [p for p in base.rglob("*") if p.is_dir()]:
            direct = len(list(d.glob("*.rs")))
            if direct > limit:
                fail(errors, f"folder file budget exceeded ({direct} > {limit}): {d.relative_to(ROOT)}")
    # root entry budget
    entries = [p for p in ROOT.iterdir() if p.name not in (".git", "target")]
    if len(entries) > 45:
        fail(errors, f"CLI root entry budget exceeded ({len(entries)} > 45)")


def check_markdown(errors: list[str]) -> None:
    for p in ROOT.rglob("*.md"):
        rel = p.relative_to(ROOT).as_posix()
        if any(pat.match(rel) for pat in ALLOWED_MARKDOWN):
            continue
        fail(errors, f"non-shipped Markdown is not allowed in the CLI tree: {rel}")


def check_scripts(errors: list[str]) -> None:
    scripts = ROOT / "scripts"
    if scripts.is_dir():
        for p in scripts.rglob("*"):
            if not p.is_file():
                continue
            if p.suffix.lower() in {".sh", ".ps1", ".py", ".mjs"} and not SCRIPT_NAME.match(p.name):
                fail(errors, f"script name is not kebab-case: {p.relative_to(ROOT)}")
    if (ROOT / "scripts/formula").exists() or (ROOT / "scripts/winget").exists():
        fail(errors, "packaging files must live under packaging/ only")
    ci = ROOT / "ci"
    if ci.is_dir():
        for p in ci.iterdir():
            if p.is_file() and p.suffix in {".json", ".jsonl", ".py"}:
                fail(errors, f"ci/ must not mix data and tools at top level: ci/{p.name}")


def main() -> int:
    errors: list[str] = []
    check_clutter(errors)
    check_orphans(errors)
    check_budgets(errors)
    check_markdown(errors)
    check_scripts(errors)
    if errors:
        for e in errors:
            print("check-structure: FAIL:", e, file=sys.stderr)
        return 1
    print("check-structure: PASS (root, modules, budgets, docs policy, scripts, ci layout)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
