//! Entry point for the read-only docs server.
//!
//! The docs directory comes from `--dir`, then `MEMNOTH_DOCS_DIR`, then the
//! default `content/docs` (see `memnoth_docs::docs_dir_from`). The transport
//! is stdio unless `--http` (or `--bind`/`--port`, which imply it) selects
//! the stateless HTTP endpoint instead; both loops live in the library.
//! `--version` prints the version and exits, and `--selftest` runs the
//! library's in-process checks and exits with their verdict, so a release
//! smoke test can ask both questions without starting a server.

use std::env;
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::process::ExitCode;

use memnoth_docs::{
    DOCS_DIR_ENV, DocsServer, Flag, HTTP_BIND_ENV, classify_flag, configured_docs_dir_from,
    docs_dir_from, http_bind_from, run_selftest, serve, serve_http, version_string,
};

const USAGE: &str = "\
memnoth-docs — read-only MCP server over a directory of markdown files

Usage:
    memnoth-docs [--dir <path>]                    stdio (default)
    memnoth-docs [--dir <path>] --http [<addr>]    HTTP
    memnoth-docs --version                         print version, exit
    memnoth-docs --selftest [--dir <path>]         run checks, exit

Options:
    --dir <path>     Directory of markdown files to serve.
                     Defaults to the MEMNOTH_DOCS_DIR environment variable,
                     or ./content/docs when neither is set.
    --http [<addr>]  Serve stateless HTTP instead of stdio: POST /mcp for
                     JSON-RPC, GET /healthz for a liveness check. <addr>
                     may be host:port, a bare port, or a bare host. With
                     no <addr> it binds 127.0.0.1:7843 — the port next to
                     the main MCP server's 7842, so both can run at once.
                     There is no authentication: a warning is printed to
                     stderr at startup, and the bind should stay on
                     loopback.
    --port <n>       Port for --http when <addr> names none (implies
                     --http). Default 7843.
    --bind <addr>    Alias for the --http address (implies --http).
    -h, --help       Show this help.
    --version        Print `memnoth-docs <version>` and exit.
    --selftest       Run in-process checks and exit nonzero on any failure:
                     initialize, tools/list and the docs_list, docs_search
                     and docs_read tools (plus an escape rejection) over a
                     hermetic temp fixture, with one additional check
                     against the --dir/MEMNOTH_DOCS_DIR directory when one
                     is configured. Prints one PASS/FAIL line per check.
                     No serving, no network; wins over --http/stdio.

Environment:
    MEMNOTH_DOCS_DIR        docs directory when --dir is not passed
    MEMNOTH_DOCS_HTTP_BIND  bind address for --http when neither
                            --http <addr> nor --bind names one

The stdio server speaks newline-delimited JSON-RPC on stdin/stdout. The
HTTP server is stateless — one request per connection, Content-Length
framing only (chunked bodies are rejected) — and needs no session
handshake beyond the usual initialize/tools-list exchange. Both expose
three read-only tools: docs_list, docs_search and docs_read.
";

fn main() -> ExitCode {
    let mut dir_arg: Option<String> = None;
    let mut bind_arg: Option<String> = None;
    let mut port_arg: Option<u16> = None;
    let mut http = false;
    let mut selftest = false;
    let mut args = env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        // Start flags first: --version answers at once (like --help), and
        // --selftest is recorded whatever else was parsed around it, so an
        // unknown argument after either still fails in the match below.
        match classify_flag(&arg) {
            Some(Flag::Version) => {
                println!("{}", version_string());
                return ExitCode::SUCCESS;
            }
            Some(Flag::SelfTest) => {
                selftest = true;
                continue;
            }
            None => {}
        }
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--dir" => match args.next() {
                Some(value) => dir_arg = Some(value),
                None => {
                    eprint!("--dir needs a value\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            stripped if stripped.starts_with("--dir=") => {
                dir_arg = Some(stripped["--dir=".len()..].to_string());
            }
            "--http" => {
                http = true;
                // The address is optional, like the main MCP server's
                // `--http`: take the next argument as the bind address
                // only when it cannot be another flag.
                if matches!(args.peek().map(String::as_str), Some(next) if !next.starts_with('-')) {
                    bind_arg = args.next();
                }
            }
            stripped if stripped.starts_with("--http=") => {
                http = true;
                bind_arg = Some(stripped["--http=".len()..].to_string());
            }
            "--bind" => match args.next() {
                Some(value) => {
                    http = true;
                    bind_arg = Some(value);
                }
                None => {
                    eprint!("--bind needs a value\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            stripped if stripped.starts_with("--bind=") => {
                http = true;
                bind_arg = Some(stripped["--bind=".len()..].to_string());
            }
            "--port" => match args.next() {
                Some(value) => match value.parse::<u16>() {
                    Ok(port) => {
                        http = true;
                        port_arg = Some(port);
                    }
                    Err(_) => {
                        eprint!("--port needs a port number, got `{value}`\n\n{USAGE}");
                        return ExitCode::from(2);
                    }
                },
                None => {
                    eprint!("--port needs a value\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            stripped if stripped.starts_with("--port=") => {
                let value = &stripped["--port=".len()..];
                match value.parse::<u16>() {
                    Ok(port) => {
                        http = true;
                        port_arg = Some(port);
                    }
                    Err(_) => {
                        eprint!("--port needs a port number, got `{value}`\n\n{USAGE}");
                        return ExitCode::from(2);
                    }
                }
            }
            other => {
                eprint!("unknown argument: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    if selftest {
        // No serving and no bind: the checks run in-process against a
        // hermetic fixture, with the configured directory (when one was
        // actually named, by --dir or the environment) checked alongside.
        // --http loses to --selftest on purpose.
        let env_dir = env::var(DOCS_DIR_ENV).ok();
        let configured = configured_docs_dir_from(dir_arg.as_deref(), env_dir.as_deref());
        let checks = run_selftest(configured.as_deref());
        let mut passed = !checks.is_empty();
        for check in &checks {
            println!("{}", check.line());
            passed &= check.passed;
        }
        return if passed {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    let env_dir = env::var(DOCS_DIR_ENV).ok();
    let root: PathBuf = docs_dir_from(dir_arg.as_deref(), env_dir.as_deref());
    let server = DocsServer::new(root);

    if http {
        let env_bind = env::var(HTTP_BIND_ENV).ok();
        let bind = http_bind_from(bind_arg.as_deref(), env_bind.as_deref(), port_arg);
        let listener = match std::net::TcpListener::bind(&bind) {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("memnoth-docs: cannot bind HTTP address {bind}: {error}");
                return ExitCode::FAILURE;
            }
        };
        let actual = listener
            .local_addr()
            .map(|address| address.to_string())
            .unwrap_or_else(|_| bind.clone());
        eprintln!(
            "memnoth-docs: WARNING: HTTP mode has no authentication. Listening on {actual} — \
             keep this bind on loopback and do not expose it to a network."
        );
        eprintln!(
            "memnoth-docs: serving {} at http://{actual}/mcp (GET /healthz)",
            server.root().display()
        );
        return match serve_http(&server, listener) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("memnoth-docs: {error}");
                ExitCode::FAILURE
            }
        };
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut locked_out = stdout.lock();
    match serve(&server, BufReader::new(stdin.lock()), &mut locked_out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("memnoth-docs: {error}");
            ExitCode::FAILURE
        }
    }
}
