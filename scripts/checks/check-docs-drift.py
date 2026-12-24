#!/usr/bin/env python3
"""Report drift between the CLI command surfaces that describe the same verbs.

Three comparisons, all over canonical command names (the space-joined
``cli_path``, e.g. ``projects access list``):

1. ``contract/command-surface.md`` verb rows vs the web docs tree
   (``web/content/docs/cli-reference/*.mdx`` headings, resolved relative to
   this script: ``../web/content/docs`` from the workspace root that holds
   this checkout). The web tree is optional: in a standalone CLI checkout
   it is absent, so that comparison is skipped with a SKIP line.
2. ``contract/commands.json`` vs ``contract/command-surface.md`` name sets.
   The JSON ``id`` is deliberately not used as the path: ids diverge from
   ``cli_path`` for some rows, while ``cli_path`` is exactly what the
   surface headings and the web headings print.
3. ``completions/memnoth.bash`` verb paths vs ``commands.json``. Bash group
   prefixes (paths that are a proper prefix of a JSON command) are not
   drift; a bash path that is neither a JSON command nor such a prefix is
   reported as present only in completions.

Usage: check_docs_drift.py [--strict] [--web-docs DIR]
Exit: 0 when no drift is found (a skipped web tree still exits 0), 1 when
drift is found, 2 when a required CLI input is missing or unparseable.
--strict turns a missing web tree (or missing bash completions) into a
failure instead of a skip.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

SCRIPT = Path(__file__).resolve()
CLI_ROOT = SCRIPT.parent.parent.parent
WORKSPACE_ROOT = CLI_ROOT.parent
SURFACE_MD = CLI_ROOT / "contract" / "command-surface.md"
COMMANDS_JSON = CLI_ROOT / "contract" / "commands.json"
BASH_COMPLETIONS = CLI_ROOT / "completions" / "memnoth.bash"
DEFAULT_WEB_DOCS = WORKSPACE_ROOT / "web" / "content" / "docs"

# `### \`memnoth agents list\`` -> "agents list"
HEADING = re.compile(r"^###\s+`memnoth\s+(.+?)`\s*$", re.MULTILINE)
# One bash completion transition:
#     memnoth__subcmd__agents,list)
#         cmd="memnoth__subcmd__agents__subcmd__list"
BASH_TRANSITION = re.compile(
    r'^\s*([A-Za-z0-9_]+),([^\s,\)]+)\)[ \t]*\n[ \t]*cmd="([^"]+)"', re.MULTILINE
)


def display(path: Path) -> str:
    try:
        return str(path.relative_to(CLI_ROOT))
    except ValueError:
        return str(path)


def heading_names(text: str) -> set[str]:
    return {" ".join(match.split()) for match in HEADING.findall(text) if match.split()}


def surface_names() -> tuple[set[str], int]:
    """(unique command names, raw heading count) from command-surface.md."""
    text = SURFACE_MD.read_text(encoding="utf-8")
    headings = HEADING.findall(text)
    return {" ".join(h.split()) for h in headings if h.split()}, len(headings)


def json_names() -> tuple[set[str], int]:
    """(command names, entries that needed the id fallback) from commands.json."""
    data = json.loads(COMMANDS_JSON.read_text(encoding="utf-8"))
    entries = data["commands"] if isinstance(data, dict) else data
    names: set[str] = set()
    fallback = 0
    for entry in entries:
        cli_path = entry.get("cli_path") if isinstance(entry, dict) else None
        if cli_path:
            names.add(" ".join(str(part) for part in cli_path))
        elif isinstance(entry, dict) and entry.get("id"):
            fallback += 1
            names.add(str(entry["id"]).replace(".", " "))
    return names, fallback


def web_names(docs_dir: Path) -> tuple[set[str], int] | None:
    """Command names from the web docs tree, or None when the tree is absent."""
    cli_ref = docs_dir / "cli-reference"
    if cli_ref.is_dir():
        files = sorted(cli_ref.glob("*.mdx")) + sorted(cli_ref.glob("*.md"))
    elif docs_dir.is_dir():
        files = sorted(docs_dir.rglob("*.mdx")) + sorted(docs_dir.rglob("*.md"))
    else:
        return None
    names: set[str] = set()
    for path in files:
        names |= heading_names(path.read_text(encoding="utf-8"))
    return names, len(files)


def bash_names() -> tuple[set[str], int] | None:
    """Full verb paths offered by the bash completion, or None when absent.

    The completion encodes each node as a ``cmd=`` name built from its
    parent's name; walking the transitions in file order rebuilds every
    path. Hyphenated words appear verbatim in the transition pattern (the
    left-hand side), so paths come from the words, not from splitting the
    encoded names.
    """
    if not BASH_COMPLETIONS.is_file():
        return None
    text = BASH_COMPLETIONS.read_text(encoding="utf-8")
    pending = BASH_TRANSITION.findall(text)
    encoding_to_path: dict[str, tuple[str, ...]] = {"memnoth": ()}
    paths: set[str] = set()
    while pending:
        remaining = []
        progressed = False
        for parent, word, encoded in pending:
            if parent in encoding_to_path:
                path = encoding_to_path[parent] + (word,)
                encoding_to_path[encoded] = path
                paths.add(" ".join(path))
                progressed = True
            else:
                remaining.append((parent, word, encoded))
        if not progressed:
            break
        pending = remaining
    return paths, len(pending)


def report_section(
    title: str,
    first_label: str,
    first_only: set[str],
    second_label: str,
    second_only: set[str],
) -> int:
    """Print one sorted drift section; return the number of drift lines."""
    print(
        f"docs-drift: [{title}] {first_label}: {len(first_only)}; "
        f"{second_label}: {len(second_only)}"
    )
    for name in sorted(first_only):
        print(f"  {first_label}: {name}")
    for name in sorted(second_only):
        print(f"  {second_label}: {name}")
    return len(first_only) + len(second_only)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--strict",
        action="store_true",
        help="treat a missing web docs tree or bash completions as drift (exit 1) "
        "instead of skipping that comparison",
    )
    parser.add_argument(
        "--web-docs",
        type=Path,
        default=DEFAULT_WEB_DOCS,
        help="web docs directory to compare against (default: %(default)s)",
    )
    args = parser.parse_args()

    for required in (SURFACE_MD, COMMANDS_JSON):
        if not required.is_file():
            print(f"docs-drift: required input missing: {display(required)}", file=sys.stderr)
            return 2
    try:
        surface, heading_count = surface_names()
        commands, fallback_count = json_names()
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"docs-drift: cannot parse CLI contract inputs: {exc}", file=sys.stderr)
        return 2

    drift = 0

    web = web_names(args.web_docs)
    if web is None:
        print(f"docs-drift: web docs: SKIP (no web tree at {args.web_docs})")
        if args.strict:
            drift += 1
    else:
        web_set, web_files = web
        print(
            f"docs-drift: web docs: {display(args.web_docs)} "
            f"({web_files} files, {len(web_set)} commands)"
        )

    print(
        f"docs-drift: {display(SURFACE_MD)}: {heading_count} headings / "
        f"{len(surface)} unique commands; {display(COMMANDS_JSON)}: "
        f"{len(commands)} commands"
        + (f" ({fallback_count} entries used the id fallback)" if fallback_count else "")
    )

    if web is not None:
        drift += report_section(
            "surface vs web",
            "missing in web",
            surface - web_set,
            "missing in CLI",
            web_set - surface,
        )

    drift += report_section(
        "commands.json vs surface",
        "missing in command-surface",
        commands - surface,
        "missing in commands.json",
        surface - commands,
    )

    bash = bash_names()
    if bash is None:
        print(f"docs-drift: completions: SKIP (no file at {display(BASH_COMPLETIONS)})")
        if args.strict:
            drift += 1
    else:
        bash_set, unresolved = bash
        prefixes = {
            " ".join(name.split()[:i])
            for name in commands
            for i in range(1, len(name.split()))
        }
        groups = (bash_set - commands) & prefixes
        print(
            f"docs-drift: {display(BASH_COMPLETIONS)}: {len(bash_set)} verb paths "
            f"({len(groups)} group prefix{'es' if len(groups) != 1 else ''})"
            + (f"; WARN {unresolved} transitions had no known parent encoding" if unresolved else "")
        )
        if bash_set or not unresolved:
            drift += report_section(
                "completions vs commands.json",
                "missing in completions",
                commands - bash_set,
                "in completions only",
                bash_set - commands - prefixes,
            )
            drift += report_section(
                "completions vs commands.json (top-level verbs)",
                "missing in completions (top-level verb)",
                {name.split()[0] for name in commands}
                - {name.split()[0] for name in bash_set},
                "in completions only (top-level verb)",
                {name.split()[0] for name in bash_set}
                - {name.split()[0] for name in commands},
            )

    if drift:
        print(f"docs-drift: FAIL ({drift} drift line{'s' if drift != 1 else ''})")
        return 1
    print("docs-drift: OK (no drift)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
