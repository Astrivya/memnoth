# @astrivya/memnoth

The whole Memnoth product in one npm install: the `memnoth` terminal agent, the
short `mn` name, and the matching `memnoth-mcp` server bundled beside it.

```bash
npx -y @astrivya/memnoth --help
npm install --global @astrivya/memnoth
memnoth --version
```

The package carries a native binary for Linux x64/arm64, macOS x64/arm64 and
Windows x64. The postinstall is a plain launcher, not a downloader, so installs
work offline once the package is in the npm cache.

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
