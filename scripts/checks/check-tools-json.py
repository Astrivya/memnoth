#!/usr/bin/env python3
"""Drift guard for the generated Docker tools manifest.

`crates/memnoth-mcp/docker/tools.json` is generated from the live server's
`memory` profile (see `crates/memnoth-mcp/docker/generate-tools.py`) and
must never be edited by hand. This script is the static half of that
contract: no binary is run, it only compares names already on disk.

Actual `crates/memnoth-mcp/server.json` structure for the memory profile,
at `_meta["io.modelcontextprotocol.registry/publisher-provided"]
["profiles"]["memory"]`, is:

    {"toolCount": 22, "includes": ["vault_history", ...]}

`includes` lists 7 highlighted names, not every memory tool, so the
published manifest alone cannot supply the full expected name set. The
full set is the `memory` membership of `TOOL_PROFILES` in
`crates/memnoth-capability/src/profile.rs` -- the same table the Rust
manifest test asserts `toolCount` against. This guard therefore asserts:

  * the names in tools.json are exactly the memory-profile names in
    that table (no missing, extras, or duplicates), and
  * their count equals server.json's memory `toolCount`, and
  * every server.json memory `includes` name is present in tools.json.

If `includes` ever lists the full profile (its length reaches
`toolCount`), its set must also equal the tools.json set exactly.

Usage: check_tools_json.py [--tools PATH] [--server PATH]
                             [--profile-table PATH]
Exit: 0 when every asserted set matches, 1 on drift or malformed input.
Defaults point at the canonical in-tree files.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
TOOLS_JSON = ROOT / "crates" / "memnoth-mcp" / "docker" / "tools.json"
SERVER_JSON = ROOT / "crates" / "memnoth-mcp" / "server.json"
PROFILE_TABLE = ROOT / "crates" / "memnoth-capability" / "src" / "profile.rs"
PUBLISHER_META = "io.modelcontextprotocol.registry/publisher-provided"

# One TOOL_PROFILES row: ("name", &[Profile::..., ...]), possibly split
# across lines. Group 2 is the bracket body naming the owning profiles.
ROW = re.compile(r'"([^"]+)"\s*,\s*&\[(.*?)\]', re.DOTALL)


def display(path: Path) -> str:
    try:
        return str(path.relative_to(ROOT))
    except ValueError:
        return str(path)


def load_json(path: Path, label: str):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except OSError as error:
        sys.exit(f"tools-json: cannot read {label} {display(path)}: {error}")
    except json.JSONDecodeError as error:
        sys.exit(f"tools-json: {label} {display(path)} is not valid JSON: {error}")


def tools_names(path: Path) -> list[str]:
    data = load_json(path, "tools manifest")
    if not isinstance(data, list):
        sys.exit(f"tools-json: {display(path)} must be a JSON array of tool objects")
    names: list[str] = []
    for index, entry in enumerate(data):
        if not isinstance(entry, dict) or not isinstance(entry.get("name"), str):
            sys.exit(
                f"tools-json: entry {index} in {display(path)} has no string "
                f"'name': {entry!r}"
            )
        names.append(entry["name"])
    return names


def server_memory(path: Path) -> tuple[int, list[str]]:
    data = load_json(path, "server manifest")
    try:
        memory = data["_meta"][PUBLISHER_META]["profiles"]["memory"]
    except (KeyError, TypeError):
        sys.exit(
            f"tools-json: {display(path)} has no memory profile at "
            f"_meta[{PUBLISHER_META!r}]['profiles']['memory']"
        )
    if not isinstance(memory, dict):
        sys.exit(f"tools-json: memory profile in {display(path)} must be an object")
    tool_count = memory.get("toolCount")
    if not isinstance(tool_count, int) or isinstance(tool_count, bool):
        sys.exit(f"tools-json: server.json memory toolCount must be an integer, got {tool_count!r}")
    includes = memory.get("includes", [])
    if not isinstance(includes, list) or not all(isinstance(name, str) for name in includes):
        sys.exit(f"tools-json: server.json memory 'includes' must be a list of strings, got {includes!r}")
    return tool_count, includes


def memory_profile_names(path: Path) -> list[str]:
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as error:
        sys.exit(f"tools-json: cannot read profile table {display(path)}: {error}")
    marker = "pub const TOOL_PROFILES"
    start = text.find(marker)
    if start < 0:
        sys.exit(f"tools-json: {display(path)} has no {marker!r} table to read memory names from")
    tail = text[start:]
    end = tail.find("\n];")
    if end < 0:
        sys.exit(f"tools-json: TOOL_PROFILES table in {display(path)} has no closing '];'")
    names = [
        name for name, profiles in ROW.findall(tail[:end]) if "Profile::Memory" in profiles
    ]
    if not names:
        sys.exit(f"tools-json: no Profile::Memory rows parsed from {display(path)}")
    return names


def duplicates(names: list[str]) -> list[str]:
    seen: set[str] = set()
    repeated: set[str] = set()
    for name in names:
        if name in seen:
            repeated.add(name)
        seen.add(name)
    return sorted(repeated)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--tools", type=Path, default=TOOLS_JSON, help="tools.json to check")
    parser.add_argument("--server", type=Path, default=SERVER_JSON, help="server.json manifest")
    parser.add_argument(
        "--profile-table", type=Path, default=PROFILE_TABLE, help="profile.rs exposure table"
    )
    args = parser.parse_args()

    tool_list = tools_names(args.tools)
    tool_set = set(tool_list)
    tool_count, includes = server_memory(args.server)
    includes_set = set(includes)
    profile_list = memory_profile_names(args.profile_table)
    profile_set = set(profile_list)

    errors: list[str] = []

    repeated = duplicates(tool_list)
    if repeated:
        errors.append(f"duplicate tool names in {display(args.tools)}: {', '.join(repeated)}")

    repeated_includes = duplicates(includes)
    if repeated_includes:
        errors.append(
            f"duplicate names in server.json memory 'includes': {', '.join(repeated_includes)}"
        )

    if len(tool_list) != tool_count:
        errors.append(
            f"count drift: {display(args.tools)} lists {len(tool_list)} tools, "
            f"server.json memory toolCount is {tool_count}"
        )

    if len(profile_set) != tool_count:
        errors.append(
            f"count drift: memory profile table in {display(args.profile_table)} "
            f"names {len(profile_set)} tools, server.json memory toolCount is {tool_count}"
        )

    # Exact name-set equality against the profile table: catches a rename,
    # addition, or removal of any single tool, highlighted or not.
    only_in_tools = sorted(tool_set - profile_set)
    only_in_profile = sorted(profile_set - tool_set)
    if only_in_tools:
        errors.append(
            "in tools.json but not in the memory profile table "
            f"({display(args.profile_table)} TOOL_PROFILES): {', '.join(only_in_tools)}"
        )
    if only_in_profile:
        errors.append(
            "in the memory profile table but missing from tools.json: "
            f"{', '.join(only_in_profile)}"
        )

    # server.json publishes only a highlighted subset today; every name it
    # does publish must be present. If that list ever becomes the full
    # profile, require exact equality with it as well.
    missing_includes = sorted(includes_set - tool_set)
    if missing_includes:
        errors.append(
            "in server.json memory 'includes' but missing from tools.json: "
            f"{', '.join(missing_includes)}"
        )
    if len(includes_set) == tool_count and tool_set != includes_set:
        only_tools = sorted(tool_set - includes_set)
        only_server = sorted(includes_set - tool_set)
        if only_tools:
            errors.append(
                "tools.json is exhaustive against server.json 'includes' but has extras: "
                f"{', '.join(only_tools)}"
            )
        if only_server:
            errors.append(
                "server.json 'includes' names missing from tools.json: "
                f"{', '.join(only_server)}"
            )

    if errors:
        for error in errors:
            print(f"tools-json: DRIFT: {error}", file=sys.stderr)
        print(
            "tools-json: regenerate crates/memnoth-mcp/docker/tools.json with "
            "crates/memnoth-mcp/docker/generate-tools.py; do not edit it by hand",
            file=sys.stderr,
        )
        return 1

    print(
        f"tools-json: {len(tool_list)} memory tools in {display(args.tools)} match "
        f"server.json memory toolCount={tool_count}, the memory profile table "
        f"({len(profile_set)} names), and server.json 'includes' ({len(includes_set)} present)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
