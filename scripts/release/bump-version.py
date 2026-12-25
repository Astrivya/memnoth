#!/usr/bin/env python3
"""Bump every version surface a Memnoth release publishes.

The CLI version is written in more places than one manifest: the root package
and workspace tables, every member crate (including `fuzz`, which the version
test does not scan), `Cargo.lock`, the generated command reference and man
page, both npm manifests, the MCP registry document, the issue templates, and
the changelog. Missing one ships a binary, an archive, a package, or a site
page that disagree about what was released.

Usage:
    scripts/release/bump-version.py 0.1.5
    scripts/release/bump-version.py --bump patch
    scripts/release/bump-version.py --check 0.1.5
    scripts/release/bump-version.py --dry-run 0.1.5

The old version is read from the root `[package]` table. The new one is
validated as SemVer (a leading `v`, as in a tag, is accepted and stripped).
Pre-release and build identifiers are preserved and compared by SemVer
precedence, not string order.

Behaviour:
  * every tracked `Cargo.toml` with an explicit `[package] version` is
    updated, at any depth (`crates/`, `fuzz/`, future members), together
    with every inter-crate `memnoth-*` dependency pin in those manifests
    (external dependency pins are never touched);
  * only the exact workspace package entries in `Cargo.lock` are changed;
  * the changelog's `[Unreleased]` section becomes `[<new>] - <date>` and a
    fresh empty `[Unreleased]` heading is left above it;
  * the sibling `web/contract/changelog.md` is copied when that checkout
    exists (disable with `--no-web`); the generated web page is not rebuilt
    here because it belongs to the web repository;
  * before writing, every tracked file containing the old version must be
    recognised. A new version surface fails the bump instead of being missed
    (override with `--allow-unhandled`, which lists what it skipped);
  * all writes are transactional: any failure restores every file;
  * `--check` reads only and exits non-zero on drift, without needing a target
    (it then checks that every surface agrees with the root version).

Exit codes:
    0  success (or, for --check, no drift)
    1  drift, validation error, or an unhandled version surface
    2  usage error
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent

SEMVER_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
    r"(?:-((?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)"
    r"(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*))?"
    r"(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$"
)

TABLE_RE = re.compile(r"^\[([^\]]+)\]\s*$")
VERSION_LINE_RE = re.compile(r'^(\s*version\s*=\s*")([^"]+)(".*)$')

# Files and directories that cannot contain a product version surface even
# though a version-shaped string may appear in them.
SCAN_EXCLUDED_DIRS = {
    ".git",
    "target",
    "node_modules",
    "console-dist",
    ".memnoth",
    "__pycache__",
}
# The changelog deliberately keeps every old version. It is handled explicitly
# by promotion, not by replacement.
CHANGELOG = Path("CHANGELOG.md")


class BumpError(Exception):
    """A validation or write failure that should be reported without a traceback."""


@dataclass(frozen=True)
class SemVer:
    major: int
    minor: int
    patch: int
    prerelease: tuple[str, ...]
    build: str

    @classmethod
    def parse(cls, raw: str) -> "SemVer":
        value = raw.strip()
        if value.startswith("v"):
            value = value[1:]
        match = SEMVER_RE.match(value)
        if not match:
            raise BumpError(
                f"{raw!r} is not a SemVer version (expected MAJOR.MINOR.PATCH"
                " with optional -prerelease and +build)"
            )
        prerelease = tuple(match.group(4).split(".")) if match.group(4) else ()
        return cls(
            int(match.group(1)),
            int(match.group(2)),
            int(match.group(3)),
            prerelease,
            match.group(5) or "",
        )

    @property
    def text(self) -> str:
        base = f"{self.major}.{self.minor}.{self.patch}"
        if self.prerelease:
            base += "-" + ".".join(self.prerelease)
        if self.build:
            base += "+" + self.build
        return base

    def precedence(self) -> tuple:
        """SemVer precedence: build metadata is ignored; absence beats a prerelease."""
        if not self.prerelease:
            pre = (1,)
        else:
            parts: list[tuple[int, int | str]] = []
            for item in self.prerelease:
                parts.append((0, int(item)) if item.isdigit() else (1, item))
            pre = (0, tuple(parts))
        return (self.major, self.minor, self.patch, pre)

    def bumped(self, part: str) -> "SemVer":
        if part == "major":
            return SemVer(self.major + 1, 0, 0, (), "")
        if part == "minor":
            return SemVer(self.major, self.minor + 1, 0, (), "")
        if part == "patch":
            # Bumping a prerelease's patch moves to its release: 1.2.3-rc.1
            # -> 1.2.3, not 1.2.4. Bumping a released patch moves up one.
            if self.prerelease:
                return SemVer(self.major, self.minor, self.patch, (), "")
            return SemVer(self.major, self.minor, self.patch + 1, (), "")
        raise BumpError(f"unknown bump part {part!r}")


def read_text(path: Path) -> str:
    try:
        with path.open("r", encoding="utf-8", newline="") as handle:
            return handle.read()
    except FileNotFoundError as error:
        raise BumpError(f"missing required file: {path.relative_to(ROOT)}") from error


def read_bytes(path: Path) -> bytes:
    try:
        return path.read_bytes()
    except FileNotFoundError as error:
        raise BumpError(f"missing required file: {path.relative_to(ROOT)}") from error


def line_ending(text: str) -> str:
    return "\r\n" if "\r\n" in text else "\n"


def display(path: Path) -> str:
    """A readable path for CLI files and the sibling web copy."""
    for base in (ROOT, ROOT.parent):
        try:
            return str(path.relative_to(base))
        except ValueError:
            continue
    return str(path)


def table_version(text: str, table: str) -> str | None:
    """Return the `version` in exactly `[table]`, never a dependency pin."""
    inside = False
    for line in text.splitlines():
        stripped = line.strip()
        heading = TABLE_RE.match(stripped)
        if heading:
            inside = heading.group(1) == table
            continue
        if inside:
            match = VERSION_LINE_RE.match(line.rstrip("\r\n"))
            if match:
                return match.group(2)
    return None


def replace_table_version(
    text: str,
    table: str,
    new: str,
    path: Path,
) -> tuple[str, bool, str | None]:
    """Replace the version line inside `[table]`, preserving CRLF and suffix.

    Member manifests are repaired to the target even when they had drifted,
    which is how `fuzz/Cargo.toml` stops shipping an older version than the
    binary. The caller decides whether a surprise value on the root is fatal.
    """
    lines = text.splitlines(keepends=True)
    inside = False
    for index, line in enumerate(lines):
        stripped = line.strip()
        heading = TABLE_RE.match(stripped)
        if heading:
            inside = heading.group(1) == table
            continue
        if not inside:
            continue
        match = VERSION_LINE_RE.match(line.rstrip("\r\n"))
        if not match:
            continue
        found = match.group(2)
        ending = line[len(line.rstrip("\r\n")) :]
        lines[index] = f"{match.group(1)}{new}{match.group(3)}{ending}"
        return "".join(lines), True, found
    return text, False, None


def tracked_files(pattern: str | None = None) -> list[Path]:
    """Tracked paths from git, with a filesystem fallback for source archives."""
    if shutil.which("git"):
        command = ["git", "ls-files", "-z"]
        if pattern:
            command.append(pattern)
        result = subprocess.run(command, cwd=ROOT, capture_output=True, check=False)
        if result.returncode == 0:
            names = [name for name in result.stdout.decode("utf-8", "replace").split("\0") if name]
            return [ROOT / name for name in names]
    files: list[Path] = []
    for path in ROOT.rglob("*"):
        if not path.is_file():
            continue
        relative = path.relative_to(ROOT)
        if any(part in SCAN_EXCLUDED_DIRS for part in relative.parts):
            continue
        if pattern and not path.match(pattern):
            continue
        files.append(path)
    return files


def files_containing(needle: str) -> list[Path]:
    """Every tracked text file containing `needle`, including ignored checked-out tools."""
    found: list[Path] = []
    for path in tracked_files():
        relative = path.relative_to(ROOT)
        if any(part in SCAN_EXCLUDED_DIRS for part in relative.parts):
            continue
        try:
            data = path.read_bytes()
        except OSError:
            continue
        if b"\0" in data:
            continue
        if needle.encode("utf-8") in data:
            found.append(path)
    return found


def cargo_manifests() -> list[Path]:
    # `git ls-files Cargo.toml` matches only the root path, so list every
    # tracked file and filter locally. That picks up crates/, fuzz/ and future
    # members without a second glob that git may interpret differently.
    manifests = [path for path in tracked_files() if path.name == "Cargo.toml"]
    manifests.sort(key=lambda path: (path != ROOT / "Cargo.toml", str(path)))
    if ROOT / "Cargo.toml" not in manifests:
        raise BumpError("the root Cargo.toml is not tracked")
    return manifests


def package_name(text: str) -> str | None:
    inside = False
    for line in text.splitlines():
        stripped = line.strip()
        heading = TABLE_RE.match(stripped)
        if heading:
            inside = heading.group(1) == "package"
            continue
        if inside:
            match = re.match(r'^name\s*=\s*"([^"]+)"', stripped)
            if match:
                return match.group(1)
    return None


# Inter-crate dependency pins: `memnoth-foo = { version = "X", path = ... }`.
# These are workspace-internal version requirements, so they move with the
# workspace version. They sat at 0.2.1 while every member package was bumped
# to 0.2.7 by hand for several releases — cargo accepts the range, so nothing
# complained, and a published crate could resolve against a stale pin. The
# bump updates them with everything else (non-memnoth pins are untouched).
INTERCRATE_PIN_RE = re.compile(
    r'(?m)^([ \t]*)(memnoth-[\w-]+)([ \t]*=[ \t]*\{[^}\n]*?\bversion\b[ \t]*=[ \t]*")([^"]+)(")'
)


def replace_intercrate_pins(text: str, new: str) -> str:
    return INTERCRATE_PIN_RE.sub(
        lambda match: f"{match.group(1)}{match.group(2)}{match.group(3)}{new}{match.group(5)}",
        text,
    )


def intercrate_pin_versions(text: str) -> list[tuple[str, str]]:
    """(crate name, pinned version) for every inter-crate dependency pin."""
    return [(match.group(2), match.group(4)) for match in INTERCRATE_PIN_RE.finditer(text)]


def update_manifests(
    old: str, new: str, files: dict[Path, bytes], repairs: list[str]
) -> list[Path]:
    changed: list[Path] = []
    for path in cargo_manifests():
        original = read_text(path)
        updated = original
        if path == ROOT / "Cargo.toml":
            # The root is the source of truth for the old version. A mismatch
            # there is not drift to repair silently; the caller named a target
            # based on this value.
            updated, package_done, package_found = replace_table_version(
                updated, "package", new, path
            )
            if package_found != old:
                raise BumpError(
                    f"Cargo.toml [package] changed while bumping ({package_found!r});"
                    " rerun the tool"
                )
            updated, workspace_done, workspace_found = replace_table_version(
                updated, "workspace.package", new, path
            )
            if workspace_found != old:
                raise BumpError(
                    f"Cargo.toml [workspace.package] states {workspace_found!r}, not {old!r}"
                )
            if not (package_done and workspace_done):
                raise BumpError(
                    "Cargo.toml must state the version in both [package] and"
                    " [workspace.package]"
                )
            updated = replace_intercrate_pins(updated, new)
        else:
            current = table_version(original, "package")
            if current is None:
                # A member that inherits the workspace version has no copy to
                # drift. The root tables are the source of truth — but its
                # inter-crate pins still state a version and still move.
                updated = replace_intercrate_pins(updated, new)
                if updated != original:
                    files[path] = updated.encode("utf-8")
                    changed.append(path)
                continue
            updated, done, found = replace_table_version(updated, "package", new, path)
            if not done:
                raise BumpError(f"could not find the [package] version in {path.relative_to(ROOT)}")
            if found != old:
                repairs.append(f"{path.relative_to(ROOT)}: {found} -> {new}")
            updated = replace_intercrate_pins(updated, new)
        if updated != original:
            files[path] = updated.encode("utf-8")
            changed.append(path)
    return changed


def lock_package_names(manifests: list[Path]) -> tuple[set[str], dict[Path, str]]:
    names: set[str] = set()
    versions: dict[Path, str] = {}
    for path in manifests:
        text = read_text(path)
        name = package_name(text)
        version = table_version(text, "package")
        if name and version:
            names.add(name)
            versions[path] = version
    return names, versions


def update_lock(
    old: str, new: str, names: set[str], files: dict[Path, bytes], repairs: list[str]
) -> Path:
    path = ROOT / "Cargo.lock"
    text = read_text(path)
    blocks = re.split(r"(?m)(?=^\[\[package\]\]\s*$)", text)
    seen: set[str] = set()
    updated_blocks: list[str] = []
    for block in blocks:
        name_match = re.search(r'^name = "([^"]+)"\s*$', block, re.MULTILINE)
        if not name_match:
            updated_blocks.append(block)
            continue
        name = name_match.group(1)
        if name not in names:
            updated_blocks.append(block)
            continue
        version_match = re.search(r'^version = "([^"]+)"\s*$', block, re.MULTILINE)
        if not version_match:
            raise BumpError(f"Cargo.lock entry {name!r} has no version")
        found = version_match.group(1)
        if found != old:
            repairs.append(f"Cargo.lock {name}: {found} -> {new}")
        block = (
            block[: version_match.start(1)]
            + new
            + block[version_match.end(1) :]
        )
        seen.add(name)
        updated_blocks.append(block)
    missing = names - seen
    if missing:
        raise BumpError(
            "Cargo.lock is missing workspace package(s): " + ", ".join(sorted(missing))
        )
    updated = "".join(updated_blocks)
    if updated != text:
        files[path] = updated.encode("utf-8")
    return path


def update_json_versions(path: Path, old: str, new: str, files: dict[Path, bytes]) -> bool:
    text = read_text(path)
    # Any SemVer in a version field is a product surface. Matching only the old
    # value would leave a drifted package manifest untouched and make the bump
    # look successful while publishing the wrong number.
    pattern = re.compile(
        r'^(\s*"version"\s*:\s*")'
        r'(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)'
        r'(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?'
        r'(")(,?.*)$',
        re.MULTILINE,
    )
    updated, count = pattern.subn(rf"\g<1>{new}\g<2>\g<3>", text)
    if count == 0:
        return False
    # Validate before accepting the replacement: a malformed manifest must not
    # be written just because a regex matched a version-looking string.
    json.loads(updated)
    files[path] = updated.encode("utf-8")
    return True


def update_generated_text(path: Path, old: str, new: str, files: dict[Path, bytes]) -> bool:
    text = read_text(path)
    updated = text
    semver = r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?"
    if path.name == "command-surface.md":
        # `[ \t]*`, not `\s*`: in MULTILINE mode `\s` also eats the blank line
        # that separates the version from the generated body. Keep any CR so a
        # Windows checkout does not lose its line endings.
        updated = re.sub(
            rf"(?m)^Version:[ \t]*{semver}[ \t]*(\r?)$",
            lambda match: f"Version: {new}{match.group(1)}",
            updated,
            count=1,
        )
    elif path.suffix == ".1":
        updated = re.sub(
            rf'(?m)^\.TH memnoth 1  "memnoth {semver}"(\r?)$',
            lambda match: f'.TH memnoth 1  "memnoth {new}"{match.group(1)}',
            updated,
            count=1,
        )
        updated = re.sub(
            rf"(?m)^v{semver}[ \t]*(\r?)$",
            lambda match: f"v{new}{match.group(1)}",
            updated,
            count=1,
        )
        # The generator ends the man page with a newline. A replacement that
        # preserves a missing final newline would leave `--check` stale by one
        # byte even though every line matches.
        if updated and not updated.endswith("\n"):
            updated += "\n"
    else:
        raise BumpError(f"no generated-text handler for {path.relative_to(ROOT)}")
    if updated == text:
        return False
    files[path] = updated.encode("utf-8")
    return True


def update_issue_templates(old: str, new: str, files: dict[Path, bytes]) -> bool:
    changed = False
    pattern = re.compile(r"\bmemnoth\s+\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?")
    for path in tracked_files("*.yml"):
        relative = path.relative_to(ROOT)
        if relative.parts[:2] != (".github", "ISSUE_TEMPLATE"):
            continue
        text = read_text(path)
        updated, count = pattern.subn(f"memnoth {new}", text)
        if count:
            files[path] = updated.encode("utf-8")
            changed = True
    return changed


def promote_changelog(
    new: str,
    date: dt.date,
    allow_empty: bool,
    files: dict[Path, bytes],
) -> bool:
    path = ROOT / CHANGELOG
    text = read_text(path)
    eol = line_ending(text)
    lines = text.splitlines(keepends=True)
    unreleased = None
    for index, line in enumerate(lines):
        if line.strip() == "## [Unreleased]":
            unreleased = index
            break
    if unreleased is None:
        raise BumpError("CHANGELOG.md has no `## [Unreleased]` heading")
    if f"## [{new}]" in text:
        raise BumpError(f"CHANGELOG.md already has a section for {new}")
    next_heading = len(lines)
    for index in range(unreleased + 1, len(lines)):
        if lines[index].startswith("## ["):
            next_heading = index
            break
    body = [line for line in lines[unreleased + 1 : next_heading] if line.strip()]
    if not body and not allow_empty:
        raise BumpError(
            "the [Unreleased] section has no notes; write the release notes first,"
            " or pass --allow-empty-notes"
        )
    heading = f"## [Unreleased]{eol}{eol}## [{new}] - {date.isoformat()}{eol}"
    promoted = lines[:unreleased] + [heading] + lines[unreleased + 1 :]
    updated = "".join(promoted)
    if updated != text:
        files[path] = updated.encode("utf-8")
    return True


def web_paths() -> tuple[Path, Path] | None:
    web = ROOT.parent / "web"
    contract = web / "contract" / "changelog.md"
    page_script = web / "scripts" / "gen-changelog.mjs"
    if contract.is_file() and page_script.is_file():
        return contract, page_script
    return None


def apply_web_changelog(files: dict[Path, bytes]) -> Path | None:
    paths = web_paths()
    if paths is None:
        return None
    contract, _ = paths
    changelog = ROOT / CHANGELOG
    # The promoted changelog lives in `files` until write_all runs. Reading the
    # disk here would copy the previous release and fail the post-write check.
    files[contract] = files.get(changelog, read_bytes(changelog))
    return contract


def validate_targets(
    new: str,
    names: set[str],
    manifests: list[Path],
    require_changelog: bool = True,
    require_web: bool = True,
) -> list[str]:
    """Re-read every surface after a write; return human-readable drift lines."""
    drift: list[str] = []
    expected = new
    for path in manifests:
        text = read_text(path)
        version = table_version(text, "package")
        if version is not None and version != expected:
            drift.append(f"{path.relative_to(ROOT)}: {version} != {expected}")
        for crate, pinned in intercrate_pin_versions(text):
            if pinned != expected:
                drift.append(
                    f"{path.relative_to(ROOT)}: inter-crate pin {crate} = {pinned} != {expected}"
                )
    root_text = read_text(ROOT / "Cargo.toml")
    for table in ("package", "workspace.package"):
        version = table_version(root_text, table)
        if version != expected:
            drift.append(f"Cargo.toml [{table}]: {version} != {expected}")
    lock_text = read_text(ROOT / "Cargo.lock")
    for name in sorted(names):
        match = re.search(
            rf'^name = "{re.escape(name)}"\s*$\nversion = "([^"]+)"',
            lock_text,
            re.MULTILINE,
        )
        if not match:
            drift.append(f"Cargo.lock: package {name!r} not found")
        elif match.group(1) != expected:
            drift.append(f"Cargo.lock {name}: {match.group(1)} != {expected}")
    if require_changelog:
        changelog = read_text(ROOT / CHANGELOG)
        if f"## [{new}]" not in changelog:
            drift.append(f"CHANGELOG.md: no section for {new}")
    surface = read_text(ROOT / "contract" / "command-surface.md")
    if f"Version: {expected}" not in surface:
        drift.append(f"contract/command-surface.md: does not name {expected}")
    man = read_text(ROOT / "contract" / "memnoth.1")
    if f'.TH memnoth 1  "memnoth {expected}"' not in man or f"\nv{expected}" not in man:
        drift.append(f"contract/memnoth.1: does not name {expected}")
    for path in (ROOT / "npm" / "package.json", ROOT / "crates" / "memnoth-mcp" / "npm" / "package.json"):
        data = json.loads(read_text(path))
        if data.get("version") != expected:
            drift.append(f"{path.relative_to(ROOT)}: {data.get('version')} != {expected}")
    server = json.loads(read_text(ROOT / "crates" / "memnoth-mcp" / "server.json"))
    for label, value in (
        ("server.json root", server.get("version")),
        ("server.json package", server.get("packages", [{}])[0].get("version")),
    ):
        if value != expected:
            drift.append(f"{label}: {value} != {expected}")
    issue_version = re.compile(r"\bmemnoth\s+(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)")
    for path in tracked_files("*.yml"):
        relative = path.relative_to(ROOT)
        if relative.parts[:2] != (".github", "ISSUE_TEMPLATE"):
            continue
        found = issue_version.findall(read_text(path))
        if found and any(version != expected for version in found):
            drift.append(f"{relative}: names {', '.join(found)}, not {expected}")
    paths = web_paths()
    if require_web and paths and paths[0].is_file():
        if paths[0].read_bytes() != (ROOT / CHANGELOG).read_bytes():
            drift.append("web/contract/changelog.md: does not match CHANGELOG.md")
    return drift


def restore(originals: dict[Path, bytes]) -> None:
    for path, data in originals.items():
        path.write_bytes(data)


def write_all(files: dict[Path, bytes]) -> dict[Path, bytes]:
    originals: dict[Path, bytes] = {}
    for path in files:
        originals[path] = read_bytes(path) if path.exists() else b""
    try:
        for path, data in files.items():
            path.write_bytes(data)
        subprocess.run(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
            cwd=ROOT,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            check=True,
        )
    except FileNotFoundError:
        # A release bump can run on a machine without cargo. The lock was
        # edited directly, so warn rather than pretending it was verified.
        print("warning: cargo not found; Cargo.lock was not checked by cargo", file=sys.stderr)
    except subprocess.CalledProcessError as error:
        message = error.stderr.decode("utf-8", "replace").strip() or "cargo metadata failed"
        restore(originals)
        raise BumpError(f"cargo rejected the bumped lockfile; restored every file:\n{message}")
    except Exception:
        restore(originals)
        raise
    return originals


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Bump every Memnoth version surface, transactionally.",
        epilog="Run from anywhere; paths are resolved from this script.",
    )
    parser.add_argument("version", nargs="?", help="new version, for example 0.1.5 (leading v accepted)")
    parser.add_argument(
        "--bump",
        choices=("major", "minor", "patch"),
        help="derive the new version from the current one instead of naming it",
    )
    parser.add_argument("--date", help="changelog date, YYYY-MM-DD (default: today, UTC)")
    parser.add_argument("--check", action="store_true", help="read-only drift check")
    parser.add_argument("--dry-run", action="store_true", help="print the plan without writing")
    parser.add_argument("--no-changelog", action="store_true", help="do not promote [Unreleased]")
    parser.add_argument(
        "--allow-empty-notes",
        action="store_true",
        help="promote an [Unreleased] section with no entries",
    )
    parser.add_argument(
        "--allow-downgrade",
        action="store_true",
        help="allow a version lower than the current one",
    )
    parser.add_argument(
        "--allow-unhandled",
        action="store_true",
        help="do not fail when a tracked file names the old version outside a known surface",
    )
    parser.add_argument("--no-web", action="store_true", help="do not copy the sibling web changelog")
    parser.add_argument("--quiet", action="store_true", help="print only errors and the final version")
    parser.add_argument("--self-test", action="store_true", help="run the version-parser tests and exit")
    return parser.parse_args(argv)


def self_test() -> None:
    """Fast, dependency-free checks for the parsing rules a release depends on."""
    cases = {
        "0.1.5": "0.1.5",
        "v0.1.5": "0.1.5",
        "1.2.3-rc.1": "1.2.3-rc.1",
        "1.2.3-rc.1+build.5": "1.2.3-rc.1+build.5",
    }
    for raw, expected in cases.items():
        assert SemVer.parse(raw).text == expected, raw
    for bad in ("0.1", "01.2.3", "1.2.3.4", "1.2.x"):
        try:
            SemVer.parse(bad)
        except BumpError:
            pass
        else:
            raise AssertionError(f"accepted invalid SemVer {bad!r}")
    assert SemVer.parse("1.2.3-rc.1").bumped("patch").text == "1.2.3"
    assert SemVer.parse("1.2.3").bumped("patch").text == "1.2.4"
    assert SemVer.parse("1.2.3-rc.1").precedence() < SemVer.parse("1.2.3").precedence()
    text = '[package]\r\nversion = "0.1.4"\r\n\r\n[dependencies]\r\nother = { version = "0.1.4" }\r\n'
    updated, done, found = replace_table_version(text, "package", "0.1.5", ROOT / "Cargo.toml")
    assert done and found == "0.1.4"
    assert 'version = "0.1.5"' in updated
    assert 'other = { version = "0.1.4" }' in updated, "dependency pin was rewritten"
    assert "\r\n" in updated, "CRLF was not preserved"
    # Inter-crate (memnoth-*) pins move with the workspace version; pins of
    # external crates do not.
    pin_text = (
        '[dependencies]\n'
        'memnoth-engine = { version = "0.1.4", path = "../memnoth-engine" }\n'
        'memnoth-mcp = { version = "0.1.4", path = "../memnoth-mcp", default-features = false }\n'
        'other = { version = "0.1.4" }\n'
    )
    pin_updated = replace_intercrate_pins(pin_text, "0.1.5")
    assert 'memnoth-engine = { version = "0.1.5"' in pin_updated, "inter-crate pin not updated"
    assert 'memnoth-mcp = { version = "0.1.5"' in pin_updated, "inter-crate pin not updated"
    assert 'other = { version = "0.1.4" }' in pin_updated, "external pin was rewritten"
    assert intercrate_pin_versions(pin_text) == [
        ("memnoth-engine", "0.1.4"),
        ("memnoth-mcp", "0.1.4"),
    ]


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    if args.self_test:
        self_test()
        if not args.quiet:
            print("bump-version self-test: ok")
        return 0
    try:
        current_text = table_version(read_text(ROOT / "Cargo.toml"), "package")
        if not current_text:
            raise BumpError("Cargo.toml has no [package] version")
        current = SemVer.parse(current_text)

        if args.check and args.version is None and args.bump is None:
            target = current
        elif args.bump and args.version:
            raise BumpError("pass either a version or --bump, not both")
        elif args.bump:
            target = current.bumped(args.bump)
        elif args.version:
            target = SemVer.parse(args.version)
        else:
            raise BumpError("pass a version, --bump, or --check")

        if args.check and args.version is None and args.bump is None:
            # Checking the current root version should still detect every other
            # surface disagreeing with it. No writes and no downgrade rule.
            pass
        elif target.text == current.text and not args.check:
            raise BumpError(f"the tree is already at {current.text}")
        elif target.precedence() < current.precedence() and not args.allow_downgrade:
            raise BumpError(
                f"refusing to downgrade {current.text} -> {target.text};"
                " pass --allow-downgrade if that is intended"
            )

        date = dt.date.today()
        if args.date:
            try:
                date = dt.date.fromisoformat(args.date)
            except ValueError as error:
                raise BumpError(f"--date must be YYYY-MM-DD, got {args.date!r}") from error

        if args.check:
            manifests = cargo_manifests()
            names, _ = lock_package_names(manifests)
            drift = validate_targets(
                target.text,
                names,
                manifests,
                require_changelog=not args.no_changelog,
                require_web=not args.no_web,
            )
            if drift:
                for line in drift:
                    print(f"DRIFT: {line}", file=sys.stderr)
                return 1
            if not args.quiet:
                print(f"all version surfaces agree on {target.text}")
            return 0

        manifests = cargo_manifests()
        names, _manifest_versions = lock_package_names(manifests)
        files: dict[Path, bytes] = {}
        repairs: list[str] = []
        changed_manifests = update_manifests(current.text, target.text, files, repairs)
        lock = update_lock(current.text, target.text, names, files, repairs)
        json_changed = [
            path
            for path in tracked_files("*.json")
            if path.name in {"package.json", "server.json"}
            and update_json_versions(path, current.text, target.text, files)
        ]
        generated = [
            path
            for path in (ROOT / "contract" / "command-surface.md", ROOT / "contract" / "memnoth.1")
            if update_generated_text(path, current.text, target.text, files)
        ]
        issues_changed = update_issue_templates(current.text, target.text, files)
        if not args.no_changelog:
            promote_changelog(target.text, date, args.allow_empty_notes, files)
        web_contract = None
        if not args.no_web and not args.check:
            web_contract = apply_web_changelog(files)

        handled = {
            path.resolve()
            for path in changed_manifests + [lock] + json_changed + generated
        }
        handled.add((ROOT / CHANGELOG).resolve())
        handled.update(
            path.resolve()
            for path in tracked_files("*.yml")
            if path.relative_to(ROOT).parts[:2] == (".github", "ISSUE_TEMPLATE")
        )
        # This script's own help text and self-test name a historical example
        # version on purpose. It is not a version surface to rewrite, or the
        # second release would fail on the first release's example.
        self_path = Path(__file__).resolve()
        unhandled = [
            path
            for path in files_containing(current.text)
            if path.resolve() not in handled and path.resolve() != self_path
        ]
        if unhandled and not args.allow_unhandled:
            listing = "\n".join(f"  {path.relative_to(ROOT)}" for path in unhandled)
            raise BumpError(
                "these tracked files still name the old version but are not a known surface:\n"
                f"{listing}\n"
                "Add a handler, or pass --allow-unhandled only if the text is historical."
            )
        if unhandled and not args.quiet:
            for path in unhandled:
                print(f"warning: unhandled version text left in {path.relative_to(ROOT)}", file=sys.stderr)

        if args.dry_run:
            if not args.quiet:
                print(f"would bump {current.text} -> {target.text} on {date.isoformat()}")
                for line in repairs:
                    print(f"  repair {line}")
                for path in sorted(files, key=str):
                    if path.is_relative_to(ROOT):
                        print(f"  {display(path)}")
                if web_contract:
                    print(f"  {display(web_contract)} (web changelog copy)")
            return 0

        originals = write_all(files)
        drift = validate_targets(
            target.text,
            names,
            manifests,
            require_changelog=not args.no_changelog,
            require_web=not args.no_web,
        )
        if drift:
            restore(originals)
            for line in drift:
                print(f"DRIFT: {line}", file=sys.stderr)
            print("bump-version: restored every file after the post-write check failed", file=sys.stderr)
            return 1

        if not args.quiet:
            print(f"bumped {current.text} -> {target.text} ({date.isoformat()})")
            for line in repairs:
                print(f"  repaired {line}")
            for path in sorted(files, key=str):
                if path.is_relative_to(ROOT):
                    print(f"  {display(path)}")
            if web_contract:
                print(f"  {display(web_contract)} (web changelog copy)")
                print("next: cd ../web && npm run docs:changelog")
        return 0
    except BumpError as error:
        print(f"bump-version: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("bump-version: interrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
