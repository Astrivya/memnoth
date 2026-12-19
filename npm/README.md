# @astrivya/memnoth

The whole Memnoth product in one npm install: the `memnoth` terminal agent, the
short `mn` name, and the matching `memnoth-mcp` server bundled beside it.

```bash
npx -y @astrivya/memnoth --help
npm install --global @astrivya/memnoth    # or: bun add -g @astrivya/memnoth
memnoth --version
```

The package carries a native binary for Linux x64/arm64, macOS x64/arm64 and
Windows x64. The launcher is a plain script, not a downloader, so installs work
offline once the package is in the npm cache. Bun installs the same package;
its global shims run the launcher directly on Windows. On macOS and Linux the
installed launcher starts with `#!/usr/bin/env node` (Bun does not rewrite
module shebangs on POSIX yet), so Node.js 18 or newer must be on `PATH` for
`memnoth` from a Bun global install. On a Bun-only machine without Node, run
`bunx --bun @astrivya/memnoth --help` or use the installer at
<https://memnoth.astrivya.ai/download>.

## Versions, PATH and updates

The package version and the bundled binaries are assembled from the same
release tag. `memnoth --version` should print the same number as
`npm ls @astrivya/memnoth`. If it does not, your shell is resolving a *different*
`memnoth` earlier on `PATH` — an older installer install commonly shadows npm's
shim on Windows. Check with `where memnoth` (Windows) or `which memnoth`
(macOS/Linux) and put npm's shim first, or upgrade the older install. The
launcher itself never falls back to a binary on `PATH`.

`/update` reads the same signed manifest as the one-line installer. When the
release host has not published a newer build, it says so and points you at the
package commands; it never claims no update exists when a newer npm package is
available:

```bash
npm install -g @astrivya/memnoth@latest
bun add -g @astrivya/memnoth@latest
```

You can also install the signed release directly with the one-line command at
<https://memnoth.astrivya.ai/download>. `MEMNOTH_UPDATE_BASE` is inherited
unchanged by the launcher for staging; unset it if a stale override makes
`/update` read an old release mirror.

## Start a session

```bash
memnoth
```

`memnoth` opens the terminal UI in the current directory. Vault, code graph and
MCP setup are all in-product; run `memnoth --help` for the full command surface
and `memnoth doctor` when something does not work.

## MCP

`memnoth mcp add --local --clients claude,cursor,codex,zed,opencode` registers a
server for the clients you use. The bundled `memnoth-mcp` is what the CLI starts,
so this package needs no separate server install.

If you only want the standalone MCP server (no terminal agent), install
[`@astrivya/memnoth-mcp`](https://www.npmjs.com/package/@astrivya/memnoth-mcp)
instead.

## License

Apache-2.0. Source: <https://github.com/astrivya/memnoth>.
