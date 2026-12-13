#!/usr/bin/env python3
"""Regenerate tools.json beside this script from the live server.

tools.json is a generated artifact: the `memory` profile's tool definitions
exactly as the server returns them from tools/list over stdio. A catalog
build can list the tools from this file without running the server, so it
must never be edited by hand -- regenerate it instead.

Regeneration (from the CLI repository root):

    cargo build -p memnoth-mcp
    python crates/memnoth-mcp/docker/generate-tools.py

Optional arguments: the memnoth-mcp binary path and the output path. The
binary is otherwise taken from $MEMNOTH_MCP_BIN, then from the cargo target
directory ($CARGO_TARGET_DIR or ./target) under debug/. The profile is
$MEMNOTH_MCP_PROFILE, defaulting to "memory" to match the stdio image.

The script speaks the stdio handshake (initialize, initialized
notification, tools/list) against a throwaway vault and fails closed: on
any handshake or shape error it exits non-zero and writes nothing.
"""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

# The legacy initialize lifecycle the stdio transport negotiates.
PROTOCOL_VERSION = "2025-11-25"
DEFAULT_PROFILE = "memory"


def find_binary(explicit: str | None) -> Path:
    candidates: list[Path] = []
    if explicit:
        candidates.append(Path(explicit))
    elif os.environ.get("MEMNOTH_MCP_BIN"):
        candidates.append(Path(os.environ["MEMNOTH_MCP_BIN"]))
    else:
        root = Path(__file__).resolve().parents[3]
        target = Path(os.environ.get("CARGO_TARGET_DIR", root / "target"))
        suffix = ".exe" if os.name == "nt" else ""
        candidates.append(target / "debug" / f"memnoth-mcp{suffix}")
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    searched = ", ".join(str(c) for c in candidates)
    raise SystemExit(
        f"memnoth-mcp binary not found (searched: {searched}); "
        "build it first with `cargo build -p memnoth-mcp`"
    )


def send(proc: subprocess.Popen, payload: dict) -> None:
    line = json.dumps(payload, ensure_ascii=False) + "\n"
    proc.stdin.write(line.encode("utf-8"))
    proc.stdin.flush()


def read_reply(proc: subprocess.Popen, want_id: int) -> dict:
    while True:
        raw = proc.stdout.readline()
        if not raw:
            raise RuntimeError(
                f"server closed stdout before replying to request {want_id}"
            )
        reply = json.loads(raw.decode("utf-8"))
        if reply.get("id") != want_id:
            continue  # a notification queued ahead of the reply
        if "error" in reply:
            raise RuntimeError(f"request {want_id} failed: {reply['error']}")
        result = reply.get("result")
        if not isinstance(result, dict):
            raise RuntimeError(f"request {want_id} returned no result object")
        return result


def fetch_tools(binary: Path, profile: str) -> list:
    with tempfile.TemporaryDirectory(prefix="memnoth-tools-") as work:
        db = str(Path(work) / "vault.db")
        env = {**os.environ, "MEMNOTH_MCP_PROFILE": profile}
        proc = subprocess.Popen(
            [str(binary), "--db", db],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
        )
        try:
            send(
                proc,
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": PROTOCOL_VERSION,
                        "capabilities": {},
                        "clientInfo": {
                            "name": "generate-tools",
                            "version": "0",
                        },
                    },
                },
            )
            read_reply(proc, 1)
            send(proc, {"jsonrpc": "2.0", "method": "notifications/initialized"})

            tools: list = []
            request_id = 2
            cursor = None
            while True:
                params = {} if cursor is None else {"cursor": cursor}
                send(
                    proc,
                    {
                        "jsonrpc": "2.0",
                        "id": request_id,
                        "method": "tools/list",
                        "params": params,
                    },
                )
                result = read_reply(proc, request_id)
                page = result.get("tools")
                if not isinstance(page, list):
                    raise RuntimeError("tools/list result has no tools array")
                tools.extend(page)
                cursor = result.get("nextCursor")
                if not cursor:
                    break
                request_id += 1
        finally:
            if proc.stdin and not proc.stdin.closed:
                proc.stdin.close()
            try:
                proc.wait(timeout=30)
            except subprocess.TimeoutExpired:
                proc.kill()
    for tool in tools:
        if not isinstance(tool, dict) or not isinstance(tool.get("name"), str):
            raise RuntimeError(f"tools/list returned a malformed tool entry: {tool!r}")
    return tools


def main(argv: list[str]) -> int:
    binary = find_binary(argv[1] if len(argv) > 1 else None)
    output = (
        Path(argv[2])
        if len(argv) > 2
        else Path(__file__).resolve().with_name("tools.json")
    )
    profile = os.environ.get("MEMNOTH_MCP_PROFILE") or DEFAULT_PROFILE
    try:
        tools = fetch_tools(binary, profile)
    except (RuntimeError, ValueError) as error:
        print(f"generate-tools: {error}", file=sys.stderr)
        return 1
    if not tools:
        print("generate-tools: tools/list returned no tools", file=sys.stderr)
        return 1
    text = json.dumps(tools, ensure_ascii=False, indent=2) + "\n"
    output.write_bytes(text.encode("utf-8"))
    print(f"wrote {len(tools)} tools (profile '{profile}') to {output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
