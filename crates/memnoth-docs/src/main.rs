//! Entry point for the read-only docs server.
//!
//! The docs directory comes from `--dir`, then `MEMNOTH_DOCS_DIR`, then the
//! default `content/docs` (see `memnoth_docs::docs_dir_from`). Everything
//! after that is the stdio loop in the library.

use std::env;
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::process::ExitCode;

use memnoth_docs::{DOCS_DIR_ENV, DocsServer, docs_dir_from, serve};

const USAGE: &str = "\
memnoth-docs — read-only MCP server over a directory of markdown files

Usage: memnoth-docs [--dir <path>]

Options:
  --dir <path>   Directory of markdown files to serve.
                 Defaults to the MEMNOTH_DOCS_DIR environment variable,
                 or ./content/docs when neither is set.
  -h, --help     Show this help.

The server speaks newline-delimited JSON-RPC on stdin/stdout and exposes
three read-only tools: docs_list, docs_search and docs_read.
";

fn main() -> ExitCode {
    let mut dir_arg: Option<String> = None;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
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
            other => {
                eprint!("unknown argument: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let env_dir = env::var(DOCS_DIR_ENV).ok();
    let root: PathBuf = docs_dir_from(dir_arg.as_deref(), env_dir.as_deref());
    let server = DocsServer::new(root);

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
