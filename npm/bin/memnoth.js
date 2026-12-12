#!/usr/bin/env node
"use strict";

// Launcher for the full Memnoth product.
//
// This package ships one complete release per platform under
// `vendor/<platform>-<arch>/`: the `memnoth` CLI and the `memnoth-mcp` server
// beside it, because `memnoth mcp serve` execs the server from its own
// directory. Keeping both here is what makes this package the whole product
// rather than a launcher that silently falls back to an older PATH install.
//
// A package install is self-contained: there is no PATH fallback. If the
// bundled binary for this platform is missing, the install is broken and saying
// so is more useful than running whatever `memnoth` happens to be first. That
// also means a shell can still run a *different* `memnoth` from PATH before
// this shim is reached; `memnoth --version` here always reports the vendored
// binary. The child inherits the environment unchanged, including
// MEMNOTH_UPDATE_BASE for staging and the credentials a session needs.

const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");

function bundledBinary() {
  const name = process.platform === "win32" ? "memnoth.exe" : "memnoth";
  const candidate = path.join(
    __dirname,
    "..",
    "vendor",
    `${process.platform}-${process.arch}`,
    name,
  );
  return fs.existsSync(candidate) ? candidate : null;
}

const binary = bundledBinary();

if (!binary) {
  process.stderr.write(
    `memnoth: this package has no bundled binary for ${process.platform}-${process.arch}.\n` +
      "Reinstall @astrivya/memnoth, or use an installer from " +
      "https://github.com/astrivya/memnoth/releases for this platform.\n",
  );
  process.exit(127);
}

const child = spawn(binary, process.argv.slice(2), {
  stdio: "inherit",
  windowsHide: true,
});

child.on("error", (error) => {
  process.stderr.write(`memnoth: failed to start "${binary}": ${error.message}\n`);
  process.exit(1);
});

// Forward termination so the terminal agent stops with the host, not after it.
for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => {
    if (!child.killed) {
      child.kill(signal);
    }
  });
}

child.on("exit", (code, signal) => {
  if (signal) {
    process.exit(1);
  }
  process.exit(code === null ? 1 : code);
});
