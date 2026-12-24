#!/usr/bin/env python3
"""Read-only checker for this server's presence in the registry.

Loads the server descriptor, extracts its `name`, and asserts the name
uses the slash namespace form (`<namespace>/<server>`). A name that joins
the namespace and server with a dot instead of a slash is the defect this
check exists to catch, and it fails loudly here rather than at publish
time.

It then queries the registry API (no auth, 10s timeout):
  * detail: GET <registry>/v0.1/servers/<name>
  * search: GET <registry>/v0.1/servers?search=<server segment>
and reports found / not-found with the URLs used. A network failure is
reported as UNVERIFIED with exit 2 -- never silently treated as a pass,
and never dressed up as a definitive not-found either.

Usage:
    python3 scripts/checks/verify-registry-presence.py [--server PATH]
                                                [--timeout SECONDS]
                                                [--json]

Exit: 0 found, 1 fail (bad name form, malformed descriptor, or a
definitive not-found), 2 unverified (network failure).
Stdlib only. Read-only: nothing is written, no credentials are sent.
"""

from __future__ import annotations

import argparse
import json
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
DEFAULT_SERVER_JSON = ROOT / "crates" / "memnoth-mcp" / "server.json"
REGISTRY_BASE_URL = "https://registry.modelcontextprotocol.io"
DEFAULT_TIMEOUT_SECONDS = 10
USER_AGENT = "memnoth-verify-registry-presence/1"

EXIT_FOUND = 0
EXIT_FAIL = 1
EXIT_UNVERIFIED = 2


def display(path: Path) -> str:
    try:
        return str(path.relative_to(ROOT))
    except ValueError:
        return str(path)


def slash_form_problem(name: str) -> str | None:
    """Return a problem description, or None when `name` is slash-form.

    Slash form is exactly one `/` joining a non-empty namespace to a
    non-empty server segment. The namespace segment may itself contain
    dots; the defect this guards against is a dot where the slash
    belongs, i.e. no slash at all.
    """
    if not name:
        return "name is empty"
    if any(ch.isspace() for ch in name):
        return f"name {name!r} contains whitespace"
    if "\\" in name:
        return f"name {name!r} contains a backslash; expected '<namespace>/<server>'"
    slash_count = name.count("/")
    if slash_count == 0:
        if "." in name:
            return (
                f"name {name!r} uses dot form (namespace and server joined "
                f"by '.'); expected slash form '<namespace>/<server>'"
            )
        return (
            f"name {name!r} has no '/' separator; "
            f"expected slash form '<namespace>/<server>'"
        )
    if slash_count > 1:
        return (
            f"name {name!r} has {slash_count} '/' separators; "
            f"expected exactly one in '<namespace>/<server>'"
        )
    namespace, _, server_segment = name.partition("/")
    if not namespace:
        return f"name {name!r} has an empty namespace before '/'"
    if not server_segment:
        return f"name {name!r} has an empty server segment after '/'"
    return None


def server_name_of(entry) -> str | None:
    """Extract a server name from a registry payload entry, defensively."""
    if not isinstance(entry, dict):
        return None
    nested = entry.get("server")
    if isinstance(nested, dict) and isinstance(nested.get("name"), str):
        return nested["name"]
    if isinstance(entry.get("name"), str):
        return entry["name"]
    return None


def fetch_json(url: str, timeout: float) -> tuple[int, object]:
    """GET `url` as JSON. Returns (http_status, parsed_or_None).

    A 404 is a definitive answer and is returned, not raised. Any other
    HTTP error, transport failure, or undecodable body raises
    urllib.error.URLError / OSError / ValueError for the caller to
    classify as unverified.
    """
    request = urllib.request.Request(
        url,
        headers={"Accept": "application/json", "User-Agent": USER_AGENT},
    )
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            status = getattr(response, "status", 200)
            raw = response.read()
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return 404, None
        raise urllib.error.URLError(
            f"HTTP {error.code} from {url}"
        ) from error
    if status == 404:  # urlopen normally raises first; kept for safety
        return 404, None
    if status != 200:
        raise urllib.error.URLError(f"HTTP {status} from {url}")
    return status, json.loads(raw.decode("utf-8", "replace"))


def load_name(path: Path, report: dict) -> str | None:
    """Load the descriptor and extract `name`; record problems as FAIL."""
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except OSError as error:
        report["error"] = f"cannot read {display(path)}: {error}"
        return None
    except json.JSONDecodeError as error:
        report["error"] = f"{display(path)} is not valid JSON: {error}"
        return None
    if not isinstance(data, dict):
        report["error"] = f"{display(path)} must be a JSON object"
        return None
    name = data.get("name")
    if not isinstance(name, str) or not name:
        report["error"] = f"{display(path)} has no non-empty string 'name'"
        return None
    return name


def probe_detail(url: str, expected_name: str, timeout: float, report: dict) -> bool:
    """Detail probe. True only on a 200 whose name matches exactly."""
    report["detail_url"] = url
    try:
        status, payload = fetch_json(url, timeout)
    except (urllib.error.URLError, OSError, ValueError) as error:
        report["detail_status"] = "unverified"
        report["detail_error"] = str(error)
        report["network_errors"].append(f"detail: {error}")
        return False
    report["detail_http_status"] = status
    if status == 404:
        report["detail_status"] = "not_found"
        return False
    live_name = server_name_of(payload)
    if live_name is None:
        report["detail_status"] = "unverified"
        report["detail_error"] = "200 response carried no server name"
        report["network_errors"].append(
            "detail: 200 response carried no server name"
        )
        return False
    if live_name != expected_name:
        report["detail_status"] = "mismatch"
        report["detail_live_name"] = live_name
        return False
    report["detail_status"] = "found"
    return True


def probe_search(url: str, expected_name: str, timeout: float, report: dict) -> bool:
    """Search probe. True only when an exact name match is in the results."""
    report["search_url"] = url
    try:
        status, payload = fetch_json(url, timeout)
    except (urllib.error.URLError, OSError, ValueError) as error:
        report["search_status"] = "unverified"
        report["search_error"] = str(error)
        report["network_errors"].append(f"search: {error}")
        return False
    report["search_http_status"] = status
    if status == 404:
        report["search_status"] = "not_found"
        report["search_count"] = 0
        return False
    if not isinstance(payload, dict):
        report["search_status"] = "unverified"
        report["search_error"] = "response was not a JSON object"
        report["network_errors"].append("search: response was not a JSON object")
        return False
    metadata = payload.get("metadata")
    count = metadata.get("count") if isinstance(metadata, dict) else None
    if isinstance(count, int) and not isinstance(count, bool):
        report["search_count"] = count
    entries = payload.get("servers")
    if entries is None:
        entries = payload.get("results")
    if not isinstance(entries, list):
        report["search_status"] = "unverified"
        report["search_error"] = "response carried no results list"
        report["network_errors"].append("search: response carried no results list")
        return False
    if report["search_count"] is None:
        report["search_count"] = len(entries)
    exact = any(server_name_of(entry) == expected_name for entry in entries)
    report["search_exact_match"] = exact
    report["search_status"] = "found" if exact else "not_found"
    return exact


def emit(report: dict, as_json: bool) -> int:
    if as_json:
        print(json.dumps(report, indent=2))
        return int(report["exit_code"])

    def line(label: str, text: str) -> None:
        print(f"registry-presence: {label}: {text}")

    line("server.json", report["server_json"])
    if report.get("error"):
        line("FAIL", report["error"])
    elif report.get("name") is not None:
        line("name", report["name"])
    if report.get("name_form_problem"):
        line("FAIL", f"name form: {report['name_form_problem']}")
    elif report.get("name") is not None:
        line("name form", "OK (slash namespace form '<namespace>/<server>')")
    if report.get("detail_url"):
        detail_text = f"{report.get('detail_status')} {report['detail_url']}"
        if report.get("detail_http_status") is not None:
            detail_text += f" (HTTP {report['detail_http_status']})"
        if report.get("detail_live_name"):
            detail_text += f" live name {report['detail_live_name']!r}"
        if report.get("detail_error"):
            detail_text += f" -- {report['detail_error']}"
        line("detail", detail_text)
    if report.get("search_url"):
        search_text = f"{report.get('search_status')} {report['search_url']}"
        if report.get("search_http_status") is not None:
            search_text += f" (HTTP {report['search_http_status']})"
        if report.get("search_count") is not None:
            search_text += f" count={report['search_count']}"
        if report.get("search_count") is not None:
            match_text = "yes" if report.get("search_exact_match") else "no"
            search_text += f" exact-match={match_text}"
        if report.get("search_error"):
            search_text += f" -- {report['search_error']}"
        line("search", search_text)
    for error in report.get("network_errors", []):
        line("network", error)

    verdict = report["verdict"]
    exit_code = int(report["exit_code"])
    if verdict == "FOUND":
        line("verdict", "FOUND")
    elif verdict == "NOT_FOUND":
        line("verdict", "NOT FOUND")
    elif verdict == "UNVERIFIED":
        line("verdict", "UNVERIFIED (network failure; presence not proven either way)")
    else:
        line("verdict", "FAIL")
    return exit_code


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Check this server's presence in the registry (read-only)."
    )
    parser.add_argument(
        "--server",
        type=Path,
        default=DEFAULT_SERVER_JSON,
        help="server.json descriptor to read the name from",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=DEFAULT_TIMEOUT_SECONDS,
        help=f"per-request HTTP timeout in seconds (default {DEFAULT_TIMEOUT_SECONDS})",
    )
    parser.add_argument(
        "--json", action="store_true", help="emit a single JSON result object"
    )
    args = parser.parse_args()

    report: dict = {
        "server_json": display(args.server),
        "name": None,
        "name_form_ok": False,
        "name_form_problem": None,
        "detail_url": None,
        "detail_http_status": None,
        "detail_status": None,
        "detail_live_name": None,
        "detail_error": None,
        "search_url": None,
        "search_http_status": None,
        "search_status": None,
        "search_count": None,
        "search_exact_match": None,
        "search_error": None,
        "network_errors": [],
        "error": None,
        "verdict": "FAIL",
        "exit_code": EXIT_FAIL,
    }

    name = load_name(args.server, report)
    if name is None:
        return emit(report, args.json)
    report["name"] = name

    problem = slash_form_problem(name)
    if problem is not None:
        report["name_form_problem"] = problem
        report["error"] = problem
        return emit(report, args.json)
    report["name_form_ok"] = True

    quoted_name = urllib.parse.quote(name, safe="/")
    detail_url = f"{REGISTRY_BASE_URL}/v0.1/servers/{quoted_name}"
    server_segment = name.partition("/")[2]
    search_url = (
        f"{REGISTRY_BASE_URL}/v0.1/servers?"
        + urllib.parse.urlencode({"search": server_segment})
    )

    detail_found = probe_detail(detail_url, name, args.timeout, report)
    search_found = probe_search(search_url, name, args.timeout, report)

    if detail_found or search_found:
        report["verdict"] = "FOUND"
        report["exit_code"] = EXIT_FOUND
    elif report["network_errors"]:
        report["verdict"] = "UNVERIFIED"
        report["exit_code"] = EXIT_UNVERIFIED
        report["error"] = (
            "network failure: " + "; ".join(report["network_errors"])
        )
    else:
        report["verdict"] = "NOT_FOUND"
        report["exit_code"] = EXIT_FAIL
        report["error"] = f"no registry listing for {name!r} at {detail_url}"
    return emit(report, args.json)


if __name__ == "__main__":
    raise SystemExit(main())
