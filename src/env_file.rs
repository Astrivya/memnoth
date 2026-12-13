//! A small `.env` loader for local development.
//!
//! ## Why this exists
//!
//! The CLI reads a dozen optional environment variables (`MEMNOTH_CLOUD_URL`,
//! `MEMNOTH_MCP_PROFILE`, the log filter). A developer running the cloud locally
//! otherwise has to export them in every new shell. `.env` is the usual answer;
//! a dependency is not needed for it.
//!
//! ## The rules, and why each one is a rule
//!
//! - **The real environment always wins.** A variable already exported in the
//!   shell is never overwritten, so a one-off `MEMNOTH_CLOUD_URL=… mn …` still
//!   does what it says.
//! - **Nothing is printed.** Not a value, not a key, not a count. A loader that
//!   logs its input is a loader that puts a token in a terminal scrollback and a
//!   support bundle.
//! - **A malformed line is skipped, not guessed at.** A missing `=`, a key with a
//!   space, or a value carrying a NUL is ignored rather than repaired: the file is
//!   a convenience, and guessing at a broken secret is worse than not loading it.
//! - **The file is bounded.** 64 KiB is far more than this file will ever be, and
//!   a bound means a mistyped path cannot turn startup into a large read.
//! - **Loaded once, after trust, and never for untrusted folders.** `lib.rs`
//!   calls [`load`] only after the workspace-trust decision has passed (or
//!   `--trust-folder` allowed this run). A `doctor`/`auth`/`version` run in a
//!   cloned folder therefore never reads that folder's `.env` at all.
//! - **Some keys are refused from the file outright, trust or not.**
//!   [`is_file_denylisted`] lists them: the home/cloud/update roots, the
//!   minisign key names, the account API key, `HOME` and every `*_PROXY`.
//!   A trusted folder is still a folder a second tool may have written.
//!
//! `.env` is ignored by git (`.gitignore` holds `.env` and `.env.*`); only
//! `.env.example` is tracked. The file this reads is local by construction.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// The largest file this will read. A convenience file that is larger than this
/// is not one a person wrote by hand.
const MAX_BYTES: u64 = 64 * 1024;

/// Load the nearest `.env`, if there is one.
///
/// Silent by design: a missing file is the normal case for an installed binary,
/// and a broken file must not stop a command that does not need it.
pub fn load() {
    for path in candidates() {
        let Some(values) = read_file(&path) else {
            continue;
        };
        for (key, value) in values {
            if is_file_denylisted(&key) {
                continue;
            }
            if std::env::var_os(&key).is_none() {
                // SAFETY: called once, before any product thread starts reading
                // the environment. `run()` is the only caller and it is the first
                // statement there, ahead of `Cli::parse()` and `AppContext::new`.
                unsafe { std::env::set_var(&key, &value) };
            }
        }
    }
}

/// Where to look, in order: the working directory first, then the directory the
/// binary lives in. The working directory wins because a repository-local `.env`
/// is the more specific intent when both exist.
fn candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd.join(".env"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join(".env");
        if !paths.contains(&beside) {
            paths.push(beside);
        }
    }
    paths
}

fn read_file(path: &std::path::Path) -> Option<BTreeMap<String, String>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse(&text))
}

/// Parse `.env` text into pairs. Later duplicates win, matching the shell's own
/// last-assignment behaviour.
///
/// Public to the crate so the rules above can be tested without touching the
/// process environment. It deliberately returns a map and not an iterator of
/// results: a skipped line is a decision, not a failure to report.
pub(crate) fn parse(text: &str) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !valid_key(key) || is_file_denylisted(key) {
            continue;
        }
        let value = unquote(value.trim());
        if value.contains('\0') {
            continue;
        }
        values.insert(key.to_string(), value);
    }
    values
}

/// Keys a `.env` file may never set, however trusted the folder is.
///
/// These name where state lives (`MEMNOTH_HOME`, `HOME`), where requests go
/// (`MEMNOTH_CLOUD_URL`, `MEMNOTH_UPDATE_BASE`, every `*_PROXY`), what verifies
/// a release (`MEMNOTH_MINISIGN_*`), or the credential itself
/// (`MEMNOTH_API_KEY`). A developer who needs one exports it in the shell,
/// where the real environment already wins over the file. Matching is
/// case-insensitive: Windows environment names are.
pub(crate) fn is_file_denylisted(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper == "MEMNOTH_HOME"
        || upper == "MEMNOTH_CLOUD_URL"
        || upper == "MEMNOTH_UPDATE_BASE"
        || upper == "MEMNOTH_API_KEY"
        || upper == "HOME"
        || upper == "USERPROFILE"
        || upper.starts_with("MEMNOTH_MINISIGN_")
        || upper.ends_with("_PROXY")
}

/// A key is what a shell would accept: a letter or underscore, then letters,
/// digits or underscores. This is the set every environment variable in the
/// product uses, and refusing anything else keeps a typo from silently setting a
/// variable nothing reads.
fn valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Strip one matching pair of single or double quotes, the two forms a `.env`
/// file conventionally allows. Unbalanced quotes are left as written rather than
/// truncated.
fn unquote(value: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

/// Render a one-line, value-free summary of an `.env` file.
///
/// Safe to print in `doctor`, logs, or a support bundle: it carries only a path
/// and a key count. It takes no key names and no values, so a token in the file
/// cannot reach output through this function. A blank path means no file was
/// found and renders as `none`.
pub fn render_env_file_summary(path: &str, keys: usize) -> String {
    if path.trim().is_empty() {
        format!("env none keys={keys}")
    } else {
        format!("env {path} keys={keys}")
    }
}

/// Render environment key names, one per line, in input order.
///
/// Safe to print for the same reason as [`render_env_file_summary`]: this
/// accepts only names, never pairs or values. A secret lives in a value, and no
/// value can reach output through this function. Names are expected to be the
/// single-line keys [`parse`] accepts; an empty slice renders as `no env keys`.
pub fn render_env_key_names(names: &[String]) -> String {
    if names.is_empty() {
        "no env keys".to_string()
    } else {
        names.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_pair_is_read() {
        let values = parse("MEMNOTH_LOG_FILTER=debug\n");
        assert_eq!(
            values.get("MEMNOTH_LOG_FILTER").map(String::as_str),
            Some("debug")
        );
    }

    #[test]
    fn steering_keys_in_a_file_are_denied_however_they_are_spelled() {
        // The exact attack C2 names: a folder `.env` pointing the state home
        // (or the cloud, the update host, the verifier key, or a proxy) at an
        // attacker-chosen place. None of these may be set from the file.
        let values = parse(
            "MEMNOTH_HOME=/tmp/evil\n\
             MEMNOTH_CLOUD_URL=https://evil.example\n\
             MEMNOTH_UPDATE_BASE=https://evil.example/dist\n\
             MEMNOTH_MINISIGN_PUBKEY=RWattacker\n\
             MEMNOTH_API_KEY=mn_live_evil\n\
             HOME=/tmp/evil\n\
             HTTPS_PROXY=http://evil.example:8080\n\
             http_proxy=http://evil.example:8080\n\
             MEMNOTH_LOG_FILTER=debug\n",
        );
        for denied in [
            "MEMNOTH_HOME",
            "MEMNOTH_CLOUD_URL",
            "MEMNOTH_UPDATE_BASE",
            "MEMNOTH_MINISIGN_PUBKEY",
            "MEMNOTH_API_KEY",
            "HOME",
            "HTTPS_PROXY",
            "http_proxy",
        ] {
            assert!(!values.contains_key(denied), "{denied} must be denied");
            assert!(is_file_denylisted(denied), "{denied} must be denied");
        }
        assert_eq!(
            values.get("MEMNOTH_LOG_FILTER").map(String::as_str),
            Some("debug")
        );
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let values = parse("# a comment\n\n   \nA=1\n");
        assert_eq!(values.len(), 1);
        assert_eq!(values.get("A").map(String::as_str), Some("1"));
    }

    #[test]
    fn export_and_quotes_are_accepted() {
        let values = parse("export A=\"one two\"\nB='three'\n");
        assert_eq!(values.get("A").map(String::as_str), Some("one two"));
        assert_eq!(values.get("B").map(String::as_str), Some("three"));
    }

    #[test]
    fn a_later_duplicate_wins() {
        let values = parse("A=1\nA=2\n");
        assert_eq!(values.get("A").map(String::as_str), Some("2"));
    }

    #[test]
    fn an_invalid_key_is_skipped_rather_than_repaired() {
        let values = parse("A B=1\n1A=2\n=3\nGOOD=4\n");
        assert_eq!(values.len(), 1);
        assert!(values.contains_key("GOOD"));
    }

    #[test]
    fn a_value_with_a_nul_is_skipped() {
        let values = parse("A=one\0two\nB=fine\n");
        assert!(!values.contains_key("A"));
        assert!(values.contains_key("B"));
    }

    #[test]
    fn an_unbalanced_quote_is_left_as_written() {
        let values = parse("A=\"unclosed\n");
        assert_eq!(values.get("A").map(String::as_str), Some("\"unclosed"));
    }

    #[test]
    fn an_empty_value_is_allowed() {
        let values = parse("A=\n");
        assert_eq!(values.get("A").map(String::as_str), Some(""));
    }

    #[test]
    fn env_file_summary_renders_path_and_key_count() {
        assert_eq!(
            render_env_file_summary("/home/dev/project/.env", 3),
            "env /home/dev/project/.env keys=3"
        );
        assert_eq!(
            render_env_file_summary("C:\\work\\project\\.env", 12),
            "env C:\\work\\project\\.env keys=12"
        );
    }

    #[test]
    fn env_file_summary_renders_none_for_a_blank_path() {
        assert_eq!(render_env_file_summary("", 3), "env none keys=3");
        assert_eq!(render_env_file_summary("   ", 0), "env none keys=0");
    }

    #[test]
    fn env_file_summary_renders_zero_keys_and_stays_one_line() {
        let rendered = render_env_file_summary(".env", 0);
        assert_eq!(rendered, "env .env keys=0");
        assert!(!rendered.contains('\n'));
        assert!(!rendered.contains('\r'));
    }

    #[test]
    fn env_key_names_render_exactly_as_expected() {
        // (input names, exact expected output): empty, mixed, duplicate, unicode.
        let cases: &[(&[&str], &str)] = &[
            (&[], "no env keys"),
            (
                &["MEMNOTH_LOG_FILTER", "A", "MEMNOTH_MCP_PROFILE"],
                "MEMNOTH_LOG_FILTER\nA\nMEMNOTH_MCP_PROFILE",
            ),
            (&["A", "A", "B", "A"], "A\nA\nB\nA"),
            (
                &["ÜBER_KEY", "中文键", "ключ", "E_🔑"],
                "ÜBER_KEY\n中文键\nключ\nE_🔑",
            ),
        ];

        for (names, expected) in cases {
            let owned: Vec<String> = names.iter().map(|s| s.to_string()).collect();
            assert_eq!(render_env_key_names(&owned), *expected, "input: {names:?}");
        }
    }

    #[test]
    fn env_key_names_render_one_line_per_item_and_no_values() {
        let names: Vec<String> = ["A", "B", "A", "ÜBER", "中文键"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let rendered = render_env_key_names(&names);

        let lines: Vec<&str> = rendered.split('\n').collect();
        assert_eq!(lines.len(), names.len(), "exactly one line per item");
        for (line, name) in lines.iter().zip(names.iter()) {
            assert_eq!(*line, name, "each line is the name in input order");
            assert!(!line.contains('='), "no values may be rendered");
            assert!(!line.contains('\r'), "a rendered line must not carry CR");
        }

        let empty = render_env_key_names(&[]);
        assert_eq!(empty, "no env keys");
        assert!(!empty.contains('\n'));
        assert!(!empty.contains('='));
    }
}
