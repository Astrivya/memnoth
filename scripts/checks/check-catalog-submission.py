#!/usr/bin/env python3
"""Pre-submission check for the catalog definition beside the stdio image.

Defaults point at `crates/memnoth-mcp/docker/server.yaml`, the sibling
`tools.json` it references, and `crates/memnoth-mcp/server.json`. The
check is static: it reads files already on disk and runs no binary.

Checks, in order:

* `server.yaml` parses far enough to extract its top-level scalar
  fields. This script is standard-library only and imports no YAML
  library, so the parse is deliberately minimal: top-level
  `key: value` lines (quoted or bare, with trailing comments stripped),
  duplicate top-level fields, tab indentation, and unterminated quoted
  values are rejected; nested content is not interpreted beyond
  locating comments.
* Required fields are present and well formed: `name` in slash form
  (`namespace/name`), a `description` (or `about`), a `type`, an
  `image` whose tag starts with `sha-` and is not `latest`, and a
  `tools` reference naming an existing file. A `sha-` suffix that is
  still a `<placeholder>` or is not a hex commit SHA is a warning, not
  a pass-clean value: substitute the full commit SHA before submitting.
* The names in `tools.json` match the memory profile in `server.json`:
  no duplicates, the count equals the memory `toolCount`, and every
  highlighted name in the memory profile's `includes` list is present.
  The small JSON readers below duplicate, in miniature, the parsing
  style of `scripts/checks/check-tools-json.py`; nothing is imported from it.
* Every `UNVERIFIED` comment in `server.yaml` -- the header block
  beginning `UNVERIFIED AT SUBMISSION TIME` and inline trailing
  comments alike -- is printed as a submission-time checklist. These
  are confirmations to settle against the live catalog before opening
  the submission, not values this script can verify offline.

Exit codes:

* 0 -- no failures. Unverified items (and an incomplete `sha-` suffix)
  may still be present; they are reported as `WARN` lines.
* 1 -- a failure: unparseable or missing file, a required field missing
  or malformed, a dangling `tools` reference, or a tools/profile drift.
* 2 -- strict mode only (`--strict`): no failures, but unverified or
  placeholder warnings are present. Without `--strict` the same tree
  exits 0.

Usage: check_catalog_submission.py [--catalog PATH] [--tools PATH]
                                    [--server PATH] [--strict]
"""

from __future__ import annotations

import argparse
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
CATALOG_YAML = ROOT / "crates" / "memnoth-mcp" / "docker" / "server.yaml"
SERVER_JSON = ROOT / "crates" / "memnoth-mcp" / "server.json"
PUBLISHER_META = "io.modelcontextprotocol.registry/publisher-provided"

SLASH_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*/[A-Za-z0-9][A-Za-z0-9._-]*$")
TOP_LEVEL = re.compile(r"^([A-Za-z0-9_-]+):(?:[ \t]+(.*))?$")
HEX_SHA = re.compile(r"^[0-9a-fA-F]+$")


def display(path: Path) -> str:
    try:
        return str(path.relative_to(ROOT))
    except ValueError:
        return str(path)


def split_comment(line: str) -> tuple[str, str]:
    """Split a line into (code, comment) at a comment-start '# value'."""
    in_single = False
    in_double = False
    escaped = False
    for index, char in enumerate(line):
        if escaped:
            escaped = False
            continue
        if in_double and char == "\\":
            escaped = True
            continue
        if char == "'" and not in_double:
            in_single = not in_single
        elif char == '"' and not in_single:
            in_double = not in_double
        elif (
            char == "#"
            and not in_single
            and not in_double
            and (index == 0 or line[index - 1] in " \t")
        ):
            return line[:index].rstrip(), line[index + 1 :].strip()
    return line.rstrip(), ""


def unquote(raw_value: str) -> str:
    value = raw_value.strip()
    if len(value) >= 2 and value[0] == '"' and value[-1] == '"':
        try:
            decoded = json.loads(value)
        except json.JSONDecodeError:
            return value[1:-1]
        return decoded if isinstance(decoded, str) else value[1:-1]
    if len(value) >= 2 and value[0] == "'" and value[-1] == "'":
        return value[1:-1].replace("''", "'")
    return value


def parse_top_level(text: str) -> tuple[dict[str, str], list[str]]:
    """Extract top-level scalar fields; collect minimal parse errors."""
    fields: dict[str, str] = {}
    errors: list[str] = []
    for lineno, raw_line in enumerate(text.splitlines(), start=1):
        stripped = raw_line.strip()
        if not stripped:
            continue
        indent = raw_line[: len(raw_line) - len(raw_line.lstrip(" \t"))]
        if "\t" in indent:
            errors.append(f"line {lineno}: tab indentation is not valid")
        code, _comment = split_comment(raw_line)
        if not code.strip():
            continue
        if raw_line[0] in " \t":
            continue  # nested content: not a top-level scalar field
        match = TOP_LEVEL.match(code.strip())
        if not match:
            errors.append(
                f"line {lineno}: cannot parse top-level field: {stripped!r}"
            )
            continue
        key, raw_value = match.group(1), (match.group(2) or "").strip()
        if key in fields:
            errors.append(f"line {lineno}: duplicate top-level field {key!r}")
            continue
        if raw_value[:1] == '"' and not (len(raw_value) >= 2 and raw_value[-1] == '"'):
            errors.append(f"line {lineno}: unterminated quoted value for {key!r}")
            continue
        if raw_value[:1] == "'" and not (len(raw_value) >= 2 and raw_value[-1] == "'"):
            errors.append(f"line {lineno}: unterminated quoted value for {key!r}")
            continue
        fields[key] = unquote(raw_value)
    return fields, errors


def unverified_items(lines: list[str]) -> list[tuple[str, int]]:
    """Collect UNVERIFIED comment texts as (text, first line) checklist rows.

    Covers the `UNVERIFIED AT SUBMISSION TIME` header block (bulleted
    items, with wrapped continuation lines joined) and standalone or
    trailing `UNVERIFIED` comments elsewhere in the file. Trailing
    comments are prefixed with their field key when one is visible.
    """
    items: list[tuple[str, int]] = []
    seen: set[str] = set()
    last_index: int | None = None

    def add(text: str, lineno: int) -> None:
        nonlocal last_index
        normalized = " ".join(text.lower().split())
        if not normalized or normalized in seen:
            last_index = None
            return
        seen.add(normalized)
        items.append((text.strip(), lineno))
        last_index = len(items) - 1

    in_header = False
    pending_index: int | None = None
    pending_lineno = -1
    for lineno, raw_line in enumerate(lines, start=1):
        code, comment = split_comment(raw_line)
        if pending_index is not None:
            if (
                lineno == pending_lineno + 1
                and not code.strip()
                and comment
                and "UNVERIFIED" not in comment
            ):
                text, first_line = items[pending_index]
                items[pending_index] = (f"{text} {comment}".strip(), first_line)
                pending_lineno = lineno
                continue
            pending_index = None
        if "UNVERIFIED AT SUBMISSION TIME" in comment:
            in_header = True
            last_index = None
            continue
        if in_header:
            if not comment and not code.strip():
                in_header = False
                last_index = None
                continue
            if not comment:
                in_header = False
                last_index = None
                continue
            if comment.startswith("- "):
                add(comment[2:], lineno)
            elif comment == "-":
                add("", lineno)
            elif last_index is not None:
                text, first_line = items[last_index]
                items[last_index] = (f"{text} {comment}".strip(), first_line)
            continue
        if "UNVERIFIED" in comment:
            text = re.sub(
                r"^UNVERIFIED\s*:?\s*", "", comment[comment.index("UNVERIFIED") :]
            ).strip()
            prefix = ""
            key_match = re.match(r"^\s*(?:-\s+)?([A-Za-z0-9_-]+):", code)
            if key_match:
                prefix = f"{key_match.group(1)}: "
            before = len(items)
            add(prefix + text if text else prefix + "(see the comment on this line)", lineno)
            if len(items) > before and not code.strip():
                # A standalone comment may wrap onto the next comment line.
                pending_index = len(items) - 1
                pending_lineno = lineno
    return [(text, lineno) for text, lineno in items if text]


def load_json(path: Path, label: str, errors: list[str]):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except OSError as error:
        errors.append(f"cannot read {label} {display(path)}: {error}")
        return None
    except json.JSONDecodeError as error:
        errors.append(f"{label} {display(path)} is not valid JSON: {error}")
        return None


def tool_names(path: Path, errors: list[str]) -> list[str] | None:
    data = load_json(path, "tools manifest", errors)
    if data is None:
        return None
    if not isinstance(data, list):
        errors.append(f"{display(path)} must be a JSON array of tool objects")
        return None
    names: list[str] = []
    for index, entry in enumerate(data):
        if not isinstance(entry, dict) or not isinstance(entry.get("name"), str):
            errors.append(
                f"entry {index} in {display(path)} has no string 'name': {entry!r}"
            )
            return None
        names.append(entry["name"])
    return names


def server_memory(path: Path, errors: list[str]) -> tuple[int, list[str]] | None:
    data = load_json(path, "server manifest", errors)
    if data is None:
        return None
    try:
        memory = data["_meta"][PUBLISHER_META]["profiles"]["memory"]
    except (KeyError, TypeError):
        errors.append(
            f"{display(path)} has no memory profile at "
            f"_meta[{PUBLISHER_META!r}]['profiles']['memory']"
        )
        return None
    if not isinstance(memory, dict):
        errors.append(f"memory profile in {display(path)} must be an object")
        return None
    tool_count = memory.get("toolCount")
    if not isinstance(tool_count, int) or isinstance(tool_count, bool):
        errors.append(
            f"server.json memory toolCount must be an integer, got {tool_count!r}"
        )
        return None
    includes = memory.get("includes", [])
    if not isinstance(includes, list) or not all(
        isinstance(name, str) for name in includes
    ):
        errors.append(
            f"server.json memory 'includes' must be a list of strings, got {includes!r}"
        )
        return None
    return tool_count, includes


def duplicates(names: list[str]) -> list[str]:
    seen: set[str] = set()
    repeated: set[str] = set()
    for name in names:
        if name in seen:
            repeated.add(name)
        seen.add(name)
    return sorted(repeated)


def fail(errors: list[str], message: str) -> None:
    errors.append(message)
    print(f"catalog-submission: FAIL: {message}")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Pre-submission check for the catalog definition."
    )
    parser.add_argument("--catalog", type=Path, default=CATALOG_YAML, help="server.yaml to check")
    parser.add_argument(
        "--tools",
        type=Path,
        default=None,
        help="tools.json to check (default: the file the catalog 'tools' field references)",
    )
    parser.add_argument("--server", type=Path, default=SERVER_JSON, help="server.json manifest")
    parser.add_argument(
        "--strict",
        action="store_true",
        help="exit 2 when unverified/placeholder warnings are present but nothing failed",
    )
    args = parser.parse_args()

    print(f"catalog-submission: checking {display(args.catalog)}")
    errors: list[str] = []

    try:
        text = args.catalog.read_text(encoding="utf-8")
    except OSError as error:
        fail(errors, f"cannot read catalog definition {display(args.catalog)}: {error}")
        print(f"catalog-submission: result: FAIL ({len(errors)} failure(s))")
        return 1

    fields, parse_errors = parse_top_level(text)
    for message in parse_errors:
        fail(errors, f"server.yaml does not parse: {message}")
    if not parse_errors:
        print("catalog-submission: PASS: server.yaml top-level fields parse")

    # name: required, slash form.
    name = fields.get("name", "")
    if not name:
        fail(errors, "missing required field 'name'")
    elif not SLASH_NAME.match(name):
        fail(errors, f"name must be in slash form namespace/name, got {name!r}")
    else:
        print(f"catalog-submission: PASS: name is in slash form: {name}")

    # description (or about): required summary text under either key.
    if fields.get("description"):
        print(
            "catalog-submission: PASS: description present "
            f"({len(fields['description'])} characters)"
        )
    elif fields.get("about"):
        print(
            "catalog-submission: PASS: about present "
            f"({len(fields['about'])} characters)"
        )
    else:
        fail(errors, "missing required field 'description' (or 'about')")

    # type: required; its enum value is itself an unverified item below.
    if fields.get("type"):
        print(f"catalog-submission: PASS: type present: {fields['type']}")
    else:
        fail(errors, "missing required field 'type'")

    # image: required, sha- tag, never latest.
    placeholder_warning = False
    image = fields.get("image", "")
    if not image:
        fail(errors, "missing required field 'image'")
    else:
        last_slash = image.rfind("/")
        tag_colon = image.find(":", last_slash + 1)
        tag = image[tag_colon + 1 :] if tag_colon >= 0 else ""
        if not tag:
            fail(
                errors,
                f"image must carry a ':sha-<rev>' tag (never 'latest'), got {image!r}",
            )
        elif tag.lower() == "latest":
            fail(errors, f"image tag must not be 'latest', got {image!r}")
        elif not tag.startswith("sha-"):
            fail(errors, f"image tag must start with 'sha-', got {image!r}")
        elif not tag[len("sha-") :]:
            fail(errors, f"image tag 'sha-' has an empty suffix, got {image!r}")
        else:
            print(f"catalog-submission: PASS: image uses a sha- tag (not latest): {image}")
            suffix = tag[len("sha-") :]
            if "<" in suffix or ">" in suffix:
                placeholder_warning = True
                print(
                    "catalog-submission: WARN: image tag still contains a "
                    "placeholder; substitute the full commit SHA at submission time"
                )
            elif not HEX_SHA.match(suffix):
                placeholder_warning = True
                print(
                    "catalog-submission: WARN: image sha- suffix is not a hex "
                    f"commit SHA ({suffix!r}); confirm it is the full commit SHA"
                )

    # tools: required reference to an existing file beside the catalog.
    tools_ref = fields.get("tools", "")
    if args.tools is not None:
        tools_path = args.tools
    elif tools_ref:
        ref_path = Path(tools_ref)
        tools_path = ref_path if ref_path.is_absolute() else args.catalog.parent / ref_path
    else:
        tools_path = args.catalog.parent / "tools.json"

    if not tools_ref and args.tools is None:
        fail(errors, "missing required field 'tools'")
    elif not tools_path.is_file():
        fail(
            errors,
            f"tools reference does not exist: {tools_ref!r} "
            f"(resolved to {display(tools_path)})",
        )
    else:
        print(
            f"catalog-submission: PASS: tools reference exists: "
            f"{display(tools_path)}"
            + (f" (from 'tools: {tools_ref}')" if tools_ref else "")
        )

    # tools.json names against the server.json memory profile (count and
    # highlighted names; see check_tools_json.py for the full-name guard).
    if tools_path.is_file():
        load_start = len(errors)
        names = tool_names(tools_path, errors)
        memory = server_memory(args.server, errors)
        for message in errors[load_start:]:
            print(f"catalog-submission: FAIL: {message}")
        if names is not None and memory is not None:
            tool_count, includes = memory
            repeated = duplicates(names)
            if repeated:
                fail(errors, f"duplicate tool names in {display(tools_path)}: {', '.join(repeated)}")
            elif not names:
                fail(errors, f"{display(tools_path)} lists no tools")
            elif len(names) != tool_count:
                fail(
                    errors,
                    f"count drift: {display(tools_path)} lists {len(names)} tools, "
                    f"server.json memory toolCount is {tool_count}",
                )
            else:
                print(
                    f"catalog-submission: PASS: {len(names)} tools in "
                    f"{display(tools_path)} match server.json memory "
                    f"toolCount={tool_count}"
                )
            missing_includes = sorted(set(includes) - set(names))
            if missing_includes:
                fail(
                    errors,
                    "in server.json memory 'includes' but missing from "
                    f"{display(tools_path)}: {', '.join(missing_includes)}",
                )
            elif includes:
                print(
                    f"catalog-submission: PASS: all {len(set(includes))} highlighted "
                    f"server.json memory names are present in {display(tools_path)}"
                )

    # UNVERIFIED comments: checklist of submission-time confirmations.
    items = unverified_items(text.splitlines())
    warning_count = len(items) + (1 if placeholder_warning else 0)
    if items:
        print(
            f"catalog-submission: unverified submission-time confirmations "
            f"({len(items)}):"
        )
        for item_text, lineno in items:
            print(f"  [ ] {item_text} (line {lineno})")
        print(
            f"catalog-submission: WARN: {len(items)} unverified item(s) "
            "need confirmation against the live catalog at submission time"
        )
    else:
        print("catalog-submission: PASS: no UNVERIFIED comments in server.yaml")
    if placeholder_warning:
        print(
            "catalog-submission: WARN: 1 placeholder/incomplete image tag "
            "item needs substitution at submission time"
        )

    if errors:
        print(f"catalog-submission: result: FAIL ({len(errors)} failure(s))")
        return 1
    if args.strict and warning_count:
        print(
            f"catalog-submission: result: UNVERIFIED (strict): no failures, "
            f"but {warning_count} warning(s) present; exit 2"
        )
        return 2
    if warning_count:
        print(
            f"catalog-submission: result: PASS with warnings ({warning_count} "
            "warning(s)); re-run with --strict to gate on them"
        )
    else:
        print("catalog-submission: result: PASS (ready)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
